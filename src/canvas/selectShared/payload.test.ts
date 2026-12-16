import { beforeEach, describe, expect, it, vi } from 'vitest';

// the Tauri bridge sits behind `cookFeed`: the test stands in for Rust's answer
const feed = vi.hoisted(() => ({
  cookLayerPixels: vi.fn(),
}));
vi.mock('@/app/cookFeed', () => feed);

import { useSceneStore } from '@/scene/store';
import type { PixelNode, Scene } from '@/scene/types';
import { getTargetFrame, getTargetPayload, productionSelectPayloadDeps } from './payload';

const pixel = (id: string): PixelNode => ({
  id,
  label: id,
  type: 'pixel',
  state: 'active',
  output: 'image',
  cameraId: null,
  modifiers: [],
  visible: true,
  blendMode: 'normal',
  opacity: 1,
  dirty: { draft: false, working: false },
  sourcePath: `/tmp/${id}.png`,
  sourceSize: [8, 4],
});

const scene = (): Scene => ({
  id: 's',
  nodes: [pixel('a')],
  cameras: [],
  defaultCameraId: null,
  resolution: 'working',
  documentSize: [8, 4],
});

beforeEach(() => {
  feed.cookLayerPixels.mockReset();
  useSceneStore.setState({ scene: scene() });
});

describe('the smart select payload (what Rust holds, on demand)', () => {
  it("gets the layer's WORKING bytes from Rust, not from a cache in the webview", async () => {
    const data = new Uint8Array(4 * 2 * 4).map((_, i) => i);
    feed.cookLayerPixels.mockResolvedValueOnce({ width: 4, height: 2, data });

    const payload = await getTargetPayload('a');

    expect(feed.cookLayerPixels).toHaveBeenCalledWith('a', 'working');
    expect(payload?.image).toBe(data);
    expect([payload?.width, payload?.height]).toEqual([4, 2]);
    // the frame maps the 8x4 layer onto the 4x2 buffer
    expect(payload?.frame).toMatchObject({ extent: [8, 4], bufferSize: [4, 2] });
  });

  it("maps a vector or text layer's overflow rect into the frame", async () => {
    const rect = { x: -4, y: 0, w: 16, h: 4 };
    feed.cookLayerPixels.mockResolvedValueOnce({
      width: 8,
      height: 2,
      data: new Uint8Array(8 * 2 * 4),
      rect,
    });
    expect((await getTargetFrame('a'))?.raster).toEqual(rect);
  });

  it("has nothing to give while Rust refuses (still cooking, no source): the tool says so, it doesn't throw", async () => {
    feed.cookLayerPixels.mockRejectedValueOnce(new Error('"a" is still cooking after 30 seconds'));
    expect(await getTargetPayload('a')).toBeUndefined();
    feed.cookLayerPixels.mockRejectedValueOnce(new Error('no'));
    expect(await getTargetFrame('a')).toBeUndefined();
  });

  it('asks Rust for nothing when the node is not a pixel, vector or text layer, or is gone', async () => {
    expect(await getTargetPayload('missing')).toBeUndefined();
    expect(feed.cookLayerPixels).not.toHaveBeenCalled();
    expect(productionSelectPayloadDeps.getNode('a')?.id).toBe('a');
  });
});
