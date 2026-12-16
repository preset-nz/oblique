import type { Resolution, SceneNode } from '@/scene/types';
import { isPixelNode } from '@/scene/types';

/**
 * The size maths of the picture buffer: what a resolution level scales to, and how big a node or
 * the document is at it. Pure, so the viewport, the hit tests, the mask display transform and the
 * eyedropper share one set of numbers (they held it in `compositor/` until Rust took the
 * compositing over, Epic 29 story 6). Nothing here draws.
 */

const LEVEL_FACTOR: Record<Resolution, number> = {
  baked: 1,
  working: 1 / 2,
  draft: 1 / 8,
};

/** Downscale factor for a resolution level, relative to a node's own `sourceSize`. */
export function resolutionFactorFor(level: Resolution): number {
  return LEVEL_FACTOR[level];
}

/** Destination draw size for a node at `level`: its own `sourceSize`, scaled by the level's factor. */
export function destSizeFor(
  node: SceneNode,
  level: Resolution,
  documentSize: [number, number],
): [number, number] {
  const factor = resolutionFactorFor(level);
  // A vector or text node's logical frame is documentSize (no sourceSize of its own): it is the
  // pivot, and its bitmap may reach past it (the raster rect, layer-overflow.md).
  // Mesh/splat nodes will get their own source-size concept in Milestone B.
  // Only PixelNode carries sourceSize today.
  const [srcW, srcH] = isPixelNode(node) ? node.sourceSize : documentSize;
  return [srcW * factor, srcH * factor];
}

/** Composite-buffer size at `level`: document size scaled by the level's factor, minimum 1px per side. */
export function computeBufferSize(docW: number, docH: number, level: Resolution): [number, number] {
  const factor = resolutionFactorFor(level);
  return [Math.max(1, Math.round(docW * factor)), Math.max(1, Math.round(docH * factor))];
}

/** Reuse `buffer` if it's already the right size, else allocate a new one. */
export function ensureBuffer(
  buffer: OffscreenCanvas | null,
  width: number,
  height: number,
): OffscreenCanvas {
  if (buffer && buffer.width === width && buffer.height === height) return buffer;
  return new OffscreenCanvas(width, height);
}
