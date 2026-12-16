import { create } from 'zustand';
import type { RasterRect } from './rasterRect';

/** Anything with a `.close()`, so tests can stub `ImageBitmap` without a real one. */
export interface Closable {
  close?: () => void;
}

/*
 * What the webview holds of the cook (Epic 29 story 6): the thumbnail map (`getThumb`, `setThumb`,
 * `getThumbSeq`), the version store and `PlacedBitmap`. Rust holds every other cooked bitmap, and
 * the webview asks for one on demand (`cookLayerBitmap` in `app/cookFeed.ts`).
 */

/**
 * Each layer's DRAFT bitmap for the layer list's thumbnail: Rust pushes it as a `thumb` message
 * when the DRAFT cook finishes. Keyed by layer id; DRAFT is one eighth of the size, so it is
 * small. Module scope, deliberately outside React/Zustand state: bitmaps are non-serialisable and
 * change far more often than anything worth rendering on. Consumers subscribe to
 * `useCacheVersionStore` to know "something cooked" without holding bitmaps themselves.
 */
const thumbMap = new Map<string, ImageBitmap>();

/** Write order of each thumbnail (monotonic, no clock): which of two thumbnails is the newer. */
const thumbSeqMap = new Map<string, number>();
let writeSeq = 0;

/** A cooked bitmap and the rect it was cooked over (absent rect = the logical frame). */
export interface PlacedBitmap {
  bitmap: ImageBitmap;
  rect?: RasterRect;
}

interface CacheVersionState {
  cacheVersion: number;
  bump: () => void;
}

export const useCacheVersionStore = create<CacheVersionState>((set) => ({
  cacheVersion: 0,
  bump: () => set((s) => ({ cacheVersion: s.cacheVersion + 1 })),
}));

function closeBitmap(bitmap: (ImageBitmap & Closable) | undefined): void {
  bitmap?.close?.();
}

/** The layer's thumbnail bitmap (its DRAFT cook), if Rust has sent one. */
export function getThumb(nodeId: string): ImageBitmap | undefined {
  return thumbMap.get(nodeId);
}

/** Write order of the layer's thumbnail; `undefined` when it has none. */
export function getThumbSeq(nodeId: string): number | undefined {
  return thumbSeqMap.get(nodeId);
}

/** Store a layer's thumbnail, closing the one it replaces. */
export function setThumb(nodeId: string, bitmap: ImageBitmap): void {
  closeBitmap(thumbMap.get(nodeId));
  thumbMap.set(nodeId, bitmap);
  thumbSeqMap.set(nodeId, ++writeSeq);
  useCacheVersionStore.getState().bump();
}

/** Close and drop a layer's thumbnail. */
export function clearNode(nodeId: string): void {
  const had = thumbMap.has(nodeId);
  closeBitmap(thumbMap.get(nodeId));
  thumbMap.delete(nodeId);
  thumbSeqMap.delete(nodeId);
  if (had) useCacheVersionStore.getState().bump();
}

/** Test-only escape hatch: drop everything. */
export function clearAll(): void {
  for (const nodeId of [...thumbMap.keys()]) clearNode(nodeId);
}
