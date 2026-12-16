import { beforeEach, describe, expect, it, vi } from 'vitest';

// the `Channel` and `invoke` of Tauri, so importing the module (which subscribes) works headlessly
const tauri = vi.hoisted(() => ({
  invoke: vi.fn(async (_cmd: string, _args?: unknown): Promise<unknown> => undefined),
  channels: [] as { onmessage: (m: unknown) => void }[],
}));
vi.mock('@tauri-apps/api/core', () => ({
  invoke: tauri.invoke,
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
    constructor() {
      tauri.channels.push(this);
    }
  },
}));
const notify = vi.hoisted(() => vi.fn());
vi.mock('@preset.nz/ux-kit', () => ({ notify }));

import { useLastCookStore } from '@/app/lastCook';
import { clearFrame, getFrameBuffer } from '@/canvas/frameBuffer';
import { staleLookupFor } from '@/compositor/composite';
import * as cache from '@/scene/cache';
import { getHistogram, histogramKey } from '@/scene/histograms';
import { encodeFrame, tryDecodeFrame } from '@/sidecar/frame';
import {
  cookLayerBitmap,
  cookLayerFull,
  cookLayerPixels,
  pauseCookFeed,
  putPendingFile,
  receive,
  subscribeCookFeed,
} from './cookFeed';

// no ImageData or createImageBitmap in node: a bitmap is a record of what it was made from
class FakeImageData {
  constructor(
    public data: Uint8ClampedArray,
    public width: number,
    public height: number,
  ) {}
}
vi.stubGlobal('ImageData', FakeImageData);
vi.stubGlobal('createImageBitmap', async (img: FakeImageData) => ({
  width: img.width,
  height: img.height,
  data: img.data,
  close: () => {},
}));

// no OffscreenCanvas in node either: a buffer records what was drawn into it
const drawn: {
  canvas: unknown;
  bitmap: { width: number; height: number; data: Uint8ClampedArray };
}[] = [];
class FakeCanvas {
  constructor(
    public width: number,
    public height: number,
  ) {}
  getContext() {
    return {
      clearRect: () => {},
      drawImage: (bitmap: { width: number; height: number; data: Uint8ClampedArray }) =>
        drawn.push({ canvas: this, bitmap }),
    };
  }
}
vi.stubGlobal('OffscreenCanvas', FakeCanvas);

const rgba = (w: number, h: number) => new Uint8Array(w * h * 4).map((_, i) => i % 251);
const layerFrame = (extra: Record<string, unknown>, w = 2, h = 1) =>
  encodeFrame({ kind: 'layer', width: w, height: h, ...extra }, rgba(w, h));
const asMessage = (bytes: Uint8Array): ArrayBuffer =>
  bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer;
const bins = () => ({
  luma: new Array(256).fill(1),
  r: new Array(256).fill(2),
  g: new Array(256).fill(3),
  b: new Array(256).fill(4),
});

beforeEach(() => {
  drawn.length = 0;
  clearFrame();
  cache.clearAll();
  cache.setStale([]);
  useLastCookStore.setState({ last: null });
  notify.mockClear();
});

describe('subscribing', () => {
  it('registers one raw channel with the cook loop', async () => {
    tauri.invoke.mockClear();
    await subscribeCookFeed();
    expect(tauri.invoke).toHaveBeenCalledWith('cook_subscribe', {
      channel: tauri.channels.at(-1),
    });
  });

  it('hands what the channel gets to the cache', async () => {
    await subscribeCookFeed();
    tauri.channels.at(-1)?.onmessage(asMessage(layerFrame({ id: 'a', level: 'draft' })));
    await receive(asMessage(encodeFrame({ kind: 'stale', layers: {} })));
    expect(cache.get('a', 'draft')).toBeDefined();
  });
});

describe('layer frames', () => {
  it('a placed layer lands in the cache with its rect', async () => {
    const rect = { x: -4, y: 2, w: 20, h: 10 };
    await receive(asMessage(layerFrame({ id: 't', level: 'working', rect })));
    expect(cache.get('t', 'working')).toMatchObject({ width: 2, height: 1 });
    expect(cache.getRect('t', 'working')).toEqual(rect);
  });

  it('a pixel layer has no rect', async () => {
    await receive(asMessage(layerFrame({ id: 'p', level: 'draft' })));
    expect(cache.get('p', 'draft')).toBeDefined();
    expect(cache.getRect('p', 'draft')).toBeUndefined();
  });

  it('holds the bytes the frame carried, straight alpha', async () => {
    await receive(asMessage(layerFrame({ id: 'p', level: 'draft' })));
    const bitmap = cache.get('p', 'draft') as unknown as { data: Uint8ClampedArray };
    expect(Array.from(bitmap.data)).toEqual(Array.from(rgba(2, 1)));
  });

  it('a rehydrated bake lands at baked', async () => {
    await receive(asMessage(layerFrame({ id: 'l', level: 'baked' })));
    expect(cache.get('l', 'baked')).toBeDefined();
  });

  it('a frame whose payload is not width * height * 4 is dropped, and the next one lands', async () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const bad = encodeFrame(
      { kind: 'layer', id: 'x', level: 'draft', width: 4, height: 4 },
      rgba(1, 1),
    );
    await receive(asMessage(bad));
    await receive(asMessage(layerFrame({ id: 'y', level: 'draft' })));
    expect(cache.get('x', 'draft')).toBeUndefined();
    expect(cache.get('y', 'draft')).toBeDefined();
    spy.mockRestore();
  });

  it('a stale that follows a layer is applied after the layer', async () => {
    void receive(asMessage(layerFrame({ id: 'a', level: 'draft' })));
    void receive(asMessage(encodeFrame({ kind: 'stale', layers: { a: ['working'] } })));
    await receive(
      asMessage(
        encodeFrame({
          kind: 'lastCook',
          nodeLabel: 'x',
          level: 'draft',
          totalMs: 1,
          sidecarMs: 1,
          width: 1,
          height: 1,
        }),
      ),
    );
    expect(cache.get('a', 'draft')).toBeDefined();
    expect(cache.isStale('a', 'working')).toBe(true);
  });
});

describe('frame messages (Rust composites the picture)', () => {
  const frame = (w: number, h: number, extra: Record<string, unknown> = {}) =>
    asMessage(
      encodeFrame(
        { kind: 'frame', width: w, height: h, docWidth: w * 2, docHeight: h * 2, ...extra },
        rgba(w, h),
      ),
    );

  it('a frame lands in the buffer canvas at its own size, bytes as sent', async () => {
    await receive(frame(3, 2));
    const buffer = getFrameBuffer() as unknown as FakeCanvas;
    expect([buffer.width, buffer.height]).toEqual([3, 2]);
    expect(drawn).toHaveLength(1);
    expect(Array.from(drawn[0].bitmap.data)).toEqual(Array.from(rgba(3, 2)));
  });

  it('the next frame of the same size reuses the buffer, a new size makes another', async () => {
    await receive(frame(3, 2));
    const first = getFrameBuffer();
    await receive(frame(3, 2));
    expect(getFrameBuffer()).toBe(first);
    await receive(frame(6, 4));
    expect(getFrameBuffer()).not.toBe(first);
    expect((getFrameBuffer() as unknown as FakeCanvas).width).toBe(6);
  });

  it('a frame that a newer one has overtaken is not drawn', async () => {
    void receive(frame(2, 1));
    void receive(frame(2, 1));
    await receive(frame(4, 2));
    expect(drawn.map((d) => d.bitmap.width)).toEqual([4]);
  });

  it('a frame does not touch the layer cache', async () => {
    await receive(frame(2, 1));
    expect(cache.getThumb('a')).toBeUndefined();
    expect(cache.get('a', 'working')).toBeUndefined();
  });

  it('a frame with the wrong payload size is dropped and the next one lands', async () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    await receive(asMessage(encodeFrame({ kind: 'frame', width: 4, height: 4 }, rgba(1, 1))));
    expect(getFrameBuffer()).toBeNull();
    await receive(frame(2, 1));
    expect(getFrameBuffer()).not.toBeNull();
    spy.mockRestore();
  });
});

describe('thumb messages (the layer list)', () => {
  it('a thumb lands in the thumbnail map by layer id and not in the layer cache', async () => {
    await receive(
      asMessage(encodeFrame({ kind: 'thumb', id: 'a', width: 2, height: 1 }, rgba(2, 1))),
    );
    const thumb = cache.getThumb('a') as unknown as { data: Uint8ClampedArray };
    expect(Array.from(thumb.data)).toEqual(Array.from(rgba(2, 1)));
    expect(cache.get('a', 'draft')).toBeUndefined();
    expect(cache.getThumbSeq('a')).toBeDefined();
  });

  it('a newer thumb replaces the older, and clearing the node drops it', async () => {
    const send = () =>
      receive(asMessage(encodeFrame({ kind: 'thumb', id: 'a', width: 2, height: 1 }, rgba(2, 1))));
    await send();
    const first = cache.getThumbSeq('a') ?? 0;
    await send();
    expect(cache.getThumbSeq('a')).toBeGreaterThan(first);
    cache.clearNode('a');
    expect(cache.getThumb('a')).toBeUndefined();
  });
});

describe('stale frames drive the compositor', () => {
  it('staleLookupFor reads what Rust said, and never calls baked stale', async () => {
    await receive(
      asMessage(
        encodeFrame({ kind: 'stale', layers: { a: ['draft', 'working'], b: ['working'] } }),
      ),
    );
    const stale = staleLookupFor();
    expect(stale('a', 'draft')).toBe(true);
    expect(stale('a', 'working')).toBe(true);
    expect(stale('b', 'draft')).toBe(false);
    expect(stale('b', 'working')).toBe(true);
    expect(stale('a', 'baked')).toBe(false);
    expect(stale('c', 'working')).toBe(false);
  });

  it('each stale frame replaces the last', async () => {
    await receive(asMessage(encodeFrame({ kind: 'stale', layers: { a: ['working'] } })));
    await receive(asMessage(encodeFrame({ kind: 'stale', layers: {} })));
    expect(cache.isStale('a', 'working')).toBe(false);
  });
});

describe('the other frames', () => {
  it('histograms land under the layer and modifier key', async () => {
    await receive(
      asMessage(
        encodeFrame({
          kind: 'histograms',
          entries: [{ layer: 'a', modifier: 'm1', bins: bins() }],
        }),
      ),
    );
    expect(getHistogram(histogramKey('a', 'm1'))?.luma).toHaveLength(256);
  });

  it('a histogram that is not 256 counts in four channels is dropped', async () => {
    await receive(
      asMessage(
        encodeFrame({
          kind: 'histograms',
          entries: [{ layer: 'a', modifier: 'bad', bins: { luma: [1] } }],
        }),
      ),
    );
    expect(getHistogram(histogramKey('a', 'bad'))).toBeUndefined();
  });

  it('lastCook publishes the readout', async () => {
    await receive(
      asMessage(
        encodeFrame({
          kind: 'lastCook',
          nodeLabel: 'Photo',
          level: 'working',
          totalMs: 12.5,
          sidecarMs: 8,
          width: 640,
          height: 480,
        }),
      ),
    );
    expect(useLastCookStore.getState().last).toEqual({
      nodeLabel: 'Photo',
      level: 'working',
      totalMs: 12.5,
      sidecarMs: 8,
      width: 640,
      height: 480,
    });
  });

  it('a failed frame is one toast', async () => {
    await receive(asMessage(encodeFrame({ kind: 'failed', message: 'the sidecar exited' })));
    expect(notify).toHaveBeenCalledTimes(1);
    expect(notify).toHaveBeenCalledWith({
      message: 'Cook failed',
      kind: 'error',
      description: 'the sidecar exited',
    });
  });
});

describe('cookLayerFull', () => {
  it('decodes the baked frame the command answers with', async () => {
    tauri.invoke.mockResolvedValueOnce(asMessage(layerFrame({ id: 'a', level: 'baked' })));
    const placed = await cookLayerFull('a');
    expect(tauri.invoke).toHaveBeenLastCalledWith('cook_layer_full', { layer: 'a' });
    expect(placed.bitmap).toMatchObject({ width: 2, height: 1 });
    expect(placed.rect).toBeUndefined();
  });

  it('carries a text or vector layer rect with it', async () => {
    const rect = { x: -8, y: 0, w: 40, h: 30 };
    tauri.invoke.mockResolvedValueOnce(asMessage(layerFrame({ id: 't', level: 'baked', rect })));
    expect((await cookLayerFull('t')).rect).toEqual(rect);
  });

  it('does not touch the cache: the caller decides where the bitmap goes', async () => {
    tauri.invoke.mockResolvedValueOnce(asMessage(layerFrame({ id: 'z', level: 'baked' })));
    await cookLayerFull('z');
    expect(cache.get('z', 'baked')).toBeUndefined();
  });

  it('rejects with the command words, which name the layer', async () => {
    tauri.invoke.mockRejectedValueOnce('"Photo" has no decoded source loaded');
    await expect(cookLayerFull('p')).rejects.toThrow('"Photo" has no decoded source loaded');
  });
});

describe('cookLayerBitmap and cookLayerPixels (what Rust holds, on demand)', () => {
  it('asks for the layer at a level and decodes the frame it answers with', async () => {
    const rect = { x: -8, y: 0, w: 40, h: 30 };
    tauri.invoke.mockResolvedValueOnce(asMessage(layerFrame({ id: 't', level: 'baked', rect })));
    const placed = await cookLayerBitmap('t', 'baked');
    expect(tauri.invoke).toHaveBeenLastCalledWith('cook_layer_bitmap', {
      layer: 't',
      level: 'baked',
    });
    expect(placed.bitmap).toMatchObject({ width: 2, height: 1 });
    expect(placed.rect).toEqual(rect);
  });

  it('gives the pixels as they came: straight-alpha RGBA8, a copy, with the rect', async () => {
    const message = asMessage(layerFrame({ id: 'a', level: 'working', rect: { x: 1, y: 2 } }));
    tauri.invoke.mockResolvedValueOnce(message);
    const pixels = await cookLayerPixels('a', 'working');
    expect(tauri.invoke).toHaveBeenLastCalledWith('cook_layer_bitmap', {
      layer: 'a',
      level: 'working',
    });
    expect([pixels.width, pixels.height]).toEqual([2, 1]);
    expect(Array.from(pixels.data)).toEqual(Array.from(rgba(2, 1)));
    // a rect with parts missing falls back to the layer's own size
    expect(pixels.rect).toEqual({ x: 1, y: 2, w: 2, h: 1 });
    // a copy: the bytes don't alias the message
    expect(pixels.data.buffer).not.toBe(message);
  });

  it('rejects with the words Rust gave, naming the layer, so nothing stale is passed off', async () => {
    tauri.invoke.mockRejectedValueOnce('"Photo" is still cooking after 30 seconds');
    await expect(cookLayerBitmap('p', 'baked')).rejects.toThrow('"Photo" is still cooking');
    tauri.invoke.mockRejectedValueOnce('the WORKING cook of "Photo" is out of date');
    await expect(cookLayerPixels('p', 'working')).rejects.toThrow('out of date');
  });

  it('does not touch the cache', async () => {
    tauri.invoke.mockResolvedValueOnce(asMessage(layerFrame({ id: 'z', level: 'working' })));
    await cookLayerPixels('z', 'working');
    expect(cache.get('z', 'working')).toBeUndefined();
  });
});

describe('putPendingFile', () => {
  it('sends one raw frame: the path in the header, the PNG as the payload', async () => {
    const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 1, 2, 3]);
    tauri.invoke.mockClear();
    await putPendingFile('pending://depth/x.png', png);
    const [command, body] = tauri.invoke.mock.calls[0] as [string, Uint8Array];
    expect(command).toBe('cook_pending_put');
    const frame = tryDecodeFrame(body)?.frame;
    expect(frame?.header.path).toBe('pending://depth/x.png');
    expect(Array.from(frame?.payload ?? [])).toEqual(Array.from(png));
  });
});

describe('pausing', () => {
  it('stops filing what Rust sends (the parity dump runs its own cook)', async () => {
    pauseCookFeed();
    await receive(asMessage(layerFrame({ id: 'q', level: 'draft' })));
    expect(cache.get('q', 'draft')).toBeUndefined();
  });
});
