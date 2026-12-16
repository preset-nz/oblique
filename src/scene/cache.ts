import { create } from 'zustand';
import type { RasterRect } from './rasterRect';

/** Anything with a `.close()`, so tests can stub `ImageBitmap` without a real one. */
export interface Closable {
  close?: () => void;
}

/*
 * What is live in this module (Epic 29 story 6): the thumbnail map (`getThumb`, `setThumb`,
 * `getThumbSeq`), `clearNode`, `clearAll`, the version store and `PlacedBitmap`. Rust holds every
 * other cooked bitmap, and the webview asks for one on demand (`cookLayerBitmap` in
 * `app/cookFeed.ts`). The per-level maps below (`get`, `set`, `getSeq`, `getRect`, `isStale`,
 * `setStale`, `clearLevel`) are read and written only by `src/cook/`, `src/compositor/` and
 * `src/dev/`, which still compile against them and which step 6 deletes; no live code touches
 * them. deferred: story 6 step 6 removes them with those folders.
 */
export interface NodeCacheEntry {
  draft?: ImageBitmap;
  working?: ImageBitmap;
  baked?: ImageBitmap;
}

type CacheLevel = keyof NodeCacheEntry;

/**
 * Module-scope map, deliberately outside React/Zustand state: bitmaps are
 * non-serialisable and mutate far more often than anything worth rendering
 * on. Consumers subscribe to `useCacheVersionStore` to know "something
 * cooked" without holding bitmaps themselves.
 */
const cacheMap = new Map<string, NodeCacheEntry>();

/**
 * Monotonic write counter, and the sequence number each cached bitmap was
 * written at. The compositor's freshness rule (composite.ts
 * `pickBestAvailable`) needs to answer "which of these two bitmaps was
 * cooked more recently?" when *every* level is stale mid-scrub — highest
 * res is the wrong tie-break there, newest is. Sequence numbers, not
 * timestamps: no clock, no resolution worries, and strictly ordered.
 */
let writeSeq = 0;
const seqMap = new Map<string, number>();

function seqKey(nodeId: string, level: CacheLevel): string {
  return `${level}:${nodeId}`;
}

/**
 * The raster rect each cached bitmap was cooked over (layer-overflow.md), keyed like `seqMap`.
 * Stored with the bitmap, never re-derived from current geometry: `pickBestAvailable` can hand
 * the compositor a bitmap from before the last keystroke, and drawing it into the new rect would
 * stretch it. Absent means the layer's logical frame (`sourceSize` for pixel, the page otherwise).
 */
const rectMap = new Map<string, RasterRect>();

/**
 * Which levels of each layer Rust's cook says are stale (Epic 29 story 5b): every layer that is
 * stale at some level, replaced wholesale by each `stale` message (`app/cookFeed.ts`). The
 * compositor's freshness rule reads it (`staleLookupFor`), so it follows the keys Rust cooks by
 * and no dirty flag is read. A layer Rust hasn't mentioned is fresh: nothing is stale until it is
 * said to be, so for at most one draft tick after an edit the compositor may trust the bitmap it
 * would have shown anyway.
 */
const staleMap = new Map<string, ReadonlySet<CacheLevel>>();

/**
 * Each layer's DRAFT bitmap for the layer list's thumbnail (Epic 29 story 6): Rust pushes it as a
 * `thumb` message when the DRAFT cook finishes. The compositor's pictures are Rust's now, so this
 * is the one per-layer bitmap the layer list still reads. Keyed by layer id; DRAFT is one eighth
 * of the size, so it is small.
 */
const thumbMap = new Map<string, ImageBitmap>();
const thumbSeqMap = new Map<string, number>();

/** A cooked bitmap and the rect it was cooked over (the full-size cook's result; absent rect = the logical frame). */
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

/** Write order of the bitmap at a node/level — higher is newer; `undefined` when nothing is cached there. */
export function getSeq(nodeId: string, level: CacheLevel): number | undefined {
  return seqMap.get(seqKey(nodeId, level));
}

/** Read the cached bitmap for a node/level, if any. */
export function get(nodeId: string, level: CacheLevel): ImageBitmap | undefined {
  return cacheMap.get(nodeId)?.[level];
}

/** The rect the bitmap at a node/level was cooked over; `undefined` = the logical frame (or nothing cached). */
export function getRect(nodeId: string, level: CacheLevel): RasterRect | undefined {
  return rectMap.get(seqKey(nodeId, level));
}

/**
 * Store a cooked bitmap, closing whatever it replaces at that level. `rect` is where the bitmap
 * sits in the layer's own space; every text or vector write passes it.
 */
export function set(
  nodeId: string,
  level: CacheLevel,
  bitmap: ImageBitmap,
  rect?: RasterRect,
): void {
  const entry = cacheMap.get(nodeId) ?? {};
  closeBitmap(entry[level]);
  entry[level] = bitmap;
  cacheMap.set(nodeId, entry);
  seqMap.set(seqKey(nodeId, level), ++writeSeq);
  if (rect) rectMap.set(seqKey(nodeId, level), { ...rect });
  else rectMap.delete(seqKey(nodeId, level));
  useCacheVersionStore.getState().bump();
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

/** True when Rust's cook says `level` of the node is stale. BAKED is never stale: no key stands behind it. */
export function isStale(nodeId: string, level: CacheLevel): boolean {
  return level !== 'baked' && (staleMap.get(nodeId)?.has(level) ?? false);
}

/**
 * Replaces what is stale with Rust's latest word on it (`[layer, levels]` pairs; a layer with no
 * levels is fresh). A change bumps the cache version: which bitmap the compositor draws can
 * depend on it, with no bitmap written.
 */
export function setStale(entries: Iterable<readonly [string, readonly CacheLevel[]]>): void {
  const next = new Map<string, ReadonlySet<CacheLevel>>();
  for (const [id, levels] of entries) {
    if (levels.length > 0) next.set(id, new Set(levels));
  }
  let same = next.size === staleMap.size;
  if (same) {
    for (const [id, levels] of next) {
      const was = staleMap.get(id);
      if (!was || was.size !== levels.size || [...levels].some((l) => !was.has(l))) {
        same = false;
        break;
      }
    }
  }
  if (same) return;
  staleMap.clear();
  for (const [id, levels] of next) staleMap.set(id, levels);
  useCacheVersionStore.getState().bump();
}

/** Evict and close a single level's bitmap for a node. */
export function clearLevel(nodeId: string, level: CacheLevel): void {
  const entry = cacheMap.get(nodeId);
  if (!entry) return;
  closeBitmap(entry[level]);
  delete entry[level];
  seqMap.delete(seqKey(nodeId, level));
  rectMap.delete(seqKey(nodeId, level));
  useCacheVersionStore.getState().bump();
}

/** Evict and close every level's bitmap for a node, then drop the entry. */
export function clearNode(nodeId: string): void {
  staleMap.delete(nodeId);
  closeBitmap(thumbMap.get(nodeId));
  thumbMap.delete(nodeId);
  thumbSeqMap.delete(nodeId);
  const entry = cacheMap.get(nodeId);
  if (!entry) return;
  closeBitmap(entry.draft);
  closeBitmap(entry.working);
  closeBitmap(entry.baked);
  cacheMap.delete(nodeId);
  seqMap.delete(seqKey(nodeId, 'draft'));
  seqMap.delete(seqKey(nodeId, 'working'));
  seqMap.delete(seqKey(nodeId, 'baked'));
  for (const level of ['draft', 'working', 'baked'] as const) rectMap.delete(seqKey(nodeId, level));
  useCacheVersionStore.getState().bump();
}

/** Test-only escape hatch: drop everything without a version bump per-call. */
export function clearAll(): void {
  staleMap.clear();
  for (const nodeId of [...cacheMap.keys(), ...thumbMap.keys()]) clearNode(nodeId);
}
