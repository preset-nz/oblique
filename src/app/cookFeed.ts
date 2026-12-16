import { notify } from '@preset.nz/ux-kit';
import { Channel, invoke } from '@tauri-apps/api/core';
import { useLastCookStore } from '@/app/lastCook';
import { drawFrame } from '@/canvas/frameBuffer';
import * as cache from '@/scene/cache';
import { histogramFromWire, histogramKey, setHistogram } from '@/scene/histograms';
import type { RasterRect } from '@/scene/rasterRect';
import { encodeFrame, type Frame, tryDecodeFrame } from '@/sidecar/frame';

/**
 * What Rust's cook loop sends the webview (Epic 29 story 5b, guidance
 * features/29-render-cli/app-cook-in-rust.md, "The IPC shape"). The loop (`oblique_cook::live`)
 * watches the document and cooks stale layers over the one sidecar; this is the end that files
 * the results where the compositor reads them:
 *
 * - `frame` (Epic 29 story 6): the document composited in Rust at WORKING, drawn into the
 *   viewport's buffer (`canvas/frameBuffer.ts`). A frame a newer one has overtaken is not drawn;
 * - `thumb`: a layer's DRAFT bitmap for the layer list, into `cache.setThumb`;
 * - `layer`: a cooked bitmap, into `cache.set` with the rect it was cooked over. Rust no longer
 *   sends it down the channel. The answers of `cookLayerFull` (the full-size cook) and
 *   `cookLayerBitmap` / `cookLayerPixels` (what Rust holds, on demand: a save's bake, smart
 *   select's input, Create Depth Map) are `layer` frames decoded by `placedFrom`, not by this
 *   case; deferred: story 6 step 6 deletes the case and keeps `placedFrom`;
 * - `stale`: every layer that is stale at some level (`cache.setStale`), which the compositor's
 *   freshness rule reads instead of a dirty flag;
 * - `histograms`: the bins under each modifier that asked for them;
 * - `lastCook`: the status bar's readout;
 * - `failed`: one toast per burst of failures (Rust counts the burst).
 *
 * Every message is one frame in the sidecar's format on a raw `Channel`, so no byte crosses the
 * bridge as a JSON number array. They are applied one at a time, in the order they were sent:
 * a `layer`'s bitmap is made asynchronously, and the `stale` that follows it must not overtake it.
 *
 * Module scope, outside the scene and outside React, like `sidecar/singleton.ts`: React 19
 * StrictMode double-invokes effects, and a second subscription would replace the first.
 */

type Level = 'draft' | 'working' | 'baked';
const LEVELS: readonly Level[] = ['draft', 'working', 'baked'];

const isLevel = (v: unknown): v is Level => LEVELS.includes(v as Level);

function toBytes(message: unknown): Uint8Array {
  if (message instanceof ArrayBuffer) return new Uint8Array(message);
  if (message instanceof Uint8Array) return message;
  return new Uint8Array(message as number[]); // defensive: JSON fallback shape
}

/** The bitmap a `layer`, `thumb` or `frame` message carries: straight-alpha RGBA8, `width * height * 4`. */
async function bitmapFrom(frame: Frame): Promise<ImageBitmap> {
  const { width, height } = frame.header as { width?: unknown; height?: unknown };
  if (typeof width !== 'number' || typeof height !== 'number') {
    throw new Error(`a ${String(frame.header.kind)} frame without a size`);
  }
  const { payload } = frame;
  if (payload.byteLength !== width * height * 4) {
    throw new Error(
      `a ${width}x${height} ${String(frame.header.kind)} frame carries ${payload.byteLength} bytes`,
    );
  }
  // a view over the message, no copy: the bytes are straight-alpha RGBA8, as the sidecar sends them
  const data = new Uint8ClampedArray(
    payload.buffer as ArrayBuffer,
    payload.byteOffset,
    payload.byteLength,
  );
  return createImageBitmap(new ImageData(data, width, height));
}

/** The rect a `layer` frame was cooked over (absent for a pixel layer). */
function rectFrom(frame: Frame): RasterRect | undefined {
  const { width, height, rect } = frame.header as {
    width: number;
    height: number;
    rect?: Partial<RasterRect>;
  };
  if (!rect) return undefined;
  return { x: rect.x ?? 0, y: rect.y ?? 0, w: rect.w ?? width, h: rect.h ?? height };
}

/** The bitmap of a `layer` frame, and the rect it was cooked over (absent for a pixel layer). */
async function placedFrom(frame: Frame): Promise<cache.PlacedBitmap> {
  const bitmap = await bitmapFrom(frame);
  const placed: cache.PlacedBitmap = { bitmap };
  const rect = rectFrom(frame);
  if (rect) placed.rect = rect;
  return placed;
}

async function apply(frame: Frame): Promise<void> {
  const h = frame.header;
  switch (h.kind) {
    case 'frame': {
      const bitmap = await bitmapFrom(frame);
      drawFrame(bitmap);
      bitmap.close?.();
      return;
    }
    case 'thumb': {
      if (typeof h.id !== 'string') return;
      cache.setThumb(h.id, await bitmapFrom(frame));
      return;
    }
    case 'layer': {
      if (typeof h.id !== 'string' || !isLevel(h.level)) return;
      const { bitmap, rect } = await placedFrom(frame);
      cache.set(h.id, h.level, bitmap, rect);
      return;
    }
    case 'stale': {
      const layers = (h.layers ?? {}) as Record<string, unknown[]>;
      cache.setStale(
        Object.entries(layers).map(([id, levels]) => [id, levels.filter(isLevel)] as const),
      );
      return;
    }
    case 'histograms': {
      for (const e of (h.entries ?? []) as {
        layer?: unknown;
        modifier?: unknown;
        bins?: unknown;
      }[]) {
        const bins = histogramFromWire(e.bins);
        if (typeof e.layer === 'string' && typeof e.modifier === 'string' && bins) {
          setHistogram(histogramKey(e.layer, e.modifier), bins);
        }
      }
      return;
    }
    case 'lastCook': {
      if (!isLevel(h.level)) return;
      useLastCookStore.getState().publish({
        nodeLabel: String(h.nodeLabel ?? ''),
        level: h.level,
        totalMs: Number(h.totalMs),
        sidecarMs: Number(h.sidecarMs),
        width: Number(h.width),
        height: Number(h.height),
      });
      return;
    }
    case 'failed': {
      notify({ message: 'Cook failed', kind: 'error', description: String(h.message ?? '') });
      return;
    }
  }
}

let queue: Promise<void> = Promise.resolve();
let paused = false;
/** How many `frame` messages have arrived: the one with the highest number is the only one drawn. */
let newestFrame = 0;

/**
 * Takes one message off the channel. They are applied in arrival order; one that can't be
 * decoded or applied is logged and the ones after it still land. A `frame` that a newer `frame`
 * has overtaken by the time its turn comes is skipped, never decoded: a 4096² frame is 16 MB, and
 * drawing every one of a backlog would only show the picture late.
 */
export function receive(message: unknown): Promise<void> {
  let decoded: ReturnType<typeof tryDecodeFrame> = null;
  let decodeError: unknown;
  try {
    decoded = tryDecodeFrame(toBytes(message));
  } catch (err) {
    decodeError = err;
  }
  const frameNumber = decoded?.frame.header.kind === 'frame' ? ++newestFrame : 0;
  queue = queue.then(async () => {
    if (paused) return;
    if (frameNumber !== 0 && frameNumber !== newestFrame) return;
    try {
      if (decodeError) throw decodeError;
      if (decoded) await apply(decoded.frame);
    } catch (err) {
      console.error('[cookFeed]', err);
    }
  });
  return queue;
}

/**
 * Stops filing what Rust sends. The parity dump (`dev/renderDump.ts`) runs today's TypeScript
 * cook as its reference and can't have Rust's bitmaps land over it.
 */
export function pauseCookFeed(): void {
  paused = true;
}

/** Registers the webview's channel with Rust's cook loop; a second call (a reload) replaces the first. */
export async function subscribeCookFeed(): Promise<void> {
  const channel = new Channel<ArrayBuffer>();
  channel.onmessage = (message) => {
    void receive(message);
  };
  await invoke('cook_subscribe', { channel });
}

/**
 * The bytes of a `pending://` file, which only the webview holds (Create Depth Map in an Untitled
 * document), to Rust's cook: one raw frame, header `{path}`, payload the PNG. Not awaited by the
 * caller: the loop cooks nothing from the layer until it has them, and says nothing.
 */
export async function putPendingFile(path: string, bytes: Uint8Array): Promise<void> {
  await invoke('cook_pending_put', encodeFrame({ path }, bytes));
}

/** What a command that answers with one `layer` frame says, or the words it rejected with. */
async function layerFrameFrom(
  command: string,
  layer: string,
  args: Record<string, unknown>,
): Promise<Frame> {
  let reply: unknown;
  try {
    reply = await invoke(command, args);
  } catch (err) {
    throw new Error(
      typeof err === 'string' ? err : err instanceof Error ? err.message : String(err),
    );
  }
  const frame = tryDecodeFrame(toBytes(reply))?.frame;
  if (frame?.header.kind !== 'layer') {
    throw new Error(`the cook of "${layer}" came back as something else than a layer`);
  }
  return frame;
}

/**
 * One layer cooked at its full size, ahead of everything queued (Lock & Bake, Create Depth Map).
 * Rejects with the cook's own words, which name the layer.
 */
export async function cookLayerFull(layer: string): Promise<cache.PlacedBitmap> {
  return placedFrom(await layerFrameFrom('cook_layer_full', layer, { layer }));
}

/**
 * A layer's cooked bitmap at a level, from what Rust holds (Epic 29 story 6): the bake a save
 * writes, the baked picture Create Depth Map reads. Nothing is cooked for it. Rust waits for its
 * cook loop to finish what it has in hand (a locked layer's bake only when it is absent), then
 * answers or rejects with words naming the layer: never a stale or missing picture passed off as
 * the real one. The caller owns the bitmap and closes it.
 */
export async function cookLayerBitmap(layer: string, level: Level): Promise<cache.PlacedBitmap> {
  return placedFrom(await layerFrameFrom('cook_layer_bitmap', layer, { layer, level }));
}

/** A layer's cooked pixels as they came, straight-alpha RGBA8 (`width * height * 4`). */
export interface LayerPixels {
  width: number;
  height: number;
  data: Uint8Array;
  rect?: RasterRect;
}

/**
 * [`cookLayerBitmap`] as bytes, with no bitmap in between (smart select and colour select read
 * pixels, and a canvas round trip would premultiply them). The bytes are a copy of the message.
 */
export async function cookLayerPixels(layer: string, level: Level): Promise<LayerPixels> {
  const frame = await layerFrameFrom('cook_layer_bitmap', layer, { layer, level });
  const { width, height } = frame.header as { width?: unknown; height?: unknown };
  if (typeof width !== 'number' || typeof height !== 'number') {
    throw new Error(`the cook of "${layer}" came back without a size`);
  }
  if (frame.payload.byteLength !== width * height * 4) {
    throw new Error(
      `the ${width}x${height} cook of "${layer}" carries ${frame.payload.byteLength} bytes`,
    );
  }
  const pixels: LayerPixels = { width, height, data: frame.payload.slice() };
  const rect = rectFrom(frame);
  if (rect) pixels.rect = rect;
  return pixels;
}

subscribeCookFeed().catch((err) => console.error('[cookFeed] could not subscribe', err));
