import { cookLayerPixels, type LayerPixels } from '@/app/cookFeed';
import { useSceneStore } from '@/scene/store';
import { IDENTITY_TRANSFORM_2D, isPixelNode, type SceneNode } from '@/scene/types';
import { type BufferFrame, frameFor } from './coords';

export interface TargetPayload {
  /** RGBA8 bytes, `width * height * 4`. */
  image: Uint8Array;
  width: number;
  height: number;
  /** Maps this payload's document-space geometry (points/box/polygons) to/from its buffer pixel space — `coords.ts`. */
  frame: BufferFrame;
}

/**
 * Edges injected for tests, same pattern as `cook.ts`'s `CookDeps`. The cooked pixels are Rust's:
 * `getPixels` asks for them (`cook_layer_bitmap`, WORKING) and says `undefined` when Rust has no
 * true picture of the layer to give.
 */
export interface SelectPayloadDeps {
  getNode: (nodeId: string) => SceneNode | undefined;
  /** The node's WORKING cook: its straight-alpha RGBA8 bytes, size and the raster rect it was cooked over (layer-overflow.md; absent = the node's logical frame). */
  getPixels: (nodeId: string) => Promise<LayerPixels | undefined>;
  getDocumentSize: () => [number, number];
}

/** ImageBitmap -> RGBA8 bytes, drawn at the bitmap's own size (it's already the cook target — no further downscale). */
export function readBitmap(bitmap: ImageBitmap): Uint8Array {
  const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
  const ctx = canvas.getContext('2d');
  if (!ctx) throw new Error('OffscreenCanvas 2d context unavailable');
  ctx.drawImage(bitmap, 0, 0);
  const imageData = ctx.getImageData(0, 0, bitmap.width, bitmap.height);
  return new Uint8Array(
    imageData.data.buffer,
    imageData.data.byteOffset,
    imageData.data.byteLength,
  );
}

export const productionSelectPayloadDeps: SelectPayloadDeps = {
  getNode: (nodeId) => useSceneStore.getState().scene.nodes.find((n) => n.id === nodeId),
  // a rejection is Rust's words for "nothing true to give" (still cooking, source missing): the
  // tool says it has nothing to segment, as it always has for a layer that hasn't cooked
  getPixels: (nodeId) => cookLayerPixels(nodeId, 'working').catch(() => undefined),
  getDocumentSize: () => useSceneStore.getState().scene.documentSize,
};

type FrameDeps = Pick<SelectPayloadDeps, 'getNode' | 'getPixels' | 'getDocumentSize'>;

/** Shared by `getTargetFrame` and `getTargetPayload` — the pixel lookup and frame maths neither needs the other to duplicate. */
async function resolveTargetFrame(
  nodeId: string,
  deps: FrameDeps,
): Promise<{ pixels: LayerPixels; frame: BufferFrame } | undefined> {
  const node = deps.getNode(nodeId);
  if (!node || (node.type !== 'pixel' && node.type !== 'vector' && node.type !== 'text'))
    return undefined;

  const pixels = await deps.getPixels(nodeId);
  if (!pixels) return undefined;

  const extent = isPixelNode(node) ? node.sourceSize : deps.getDocumentSize();
  const frame = frameFor(
    extent,
    [pixels.width, pixels.height],
    node.transform2d ?? IDENTITY_TRANSFORM_2D,
    pixels.rect,
  );
  return { pixels, frame };
}

/**
 * The target node's document<->buffer mapping frame, for callers that only need `frame` (the
 * outline-prompt seed at tool activation). `undefined` on the same conditions as
 * `getTargetPayload`.
 */
export async function getTargetFrame(
  nodeId: string,
  deps: FrameDeps = productionSelectPayloadDeps,
): Promise<BufferFrame | undefined> {
  return (await resolveTargetFrame(nodeId, deps))?.frame;
}

/**
 * The target node's cooked RGBA8 bytes at WORKING resolution, plus the
 * frame needed to map its geometry to/from document space. `undefined` when
 * the node isn't a pixel/vector node, or Rust has no WORKING cook of it to
 * give — the tool has nothing to segment (the caller is expected to
 * surface this as a hint, not a crash).
 */
export async function getTargetPayload(
  nodeId: string,
  deps: SelectPayloadDeps = productionSelectPayloadDeps,
): Promise<TargetPayload | undefined> {
  const resolved = await resolveTargetFrame(nodeId, deps);
  if (!resolved) return undefined;
  const { pixels, frame } = resolved;
  return { image: pixels.data, width: pixels.width, height: pixels.height, frame };
}
