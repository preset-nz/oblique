/**
 * Dev only (Epic 29 story 7). What File > Export did in the webview before it moved to Rust: cook
 * every visible node at full resolution and run the on-screen compositor into a full-size canvas.
 * It is kept as the parity reference, imported by `dev/renderDump.ts` only: the dump's `cook` mode
 * writes `cook/composite.rgba` and `cook/export.png` from it, which `oblique render` and the app's
 * export are held to. It goes with `compositeScene` when the preview moves (story 6).
 *
 * Nothing in the app calls it: Export PNG and Export Proof… go through `project/export.ts` to
 * Rust (`src-tauri/src/export.rs`).
 */
import { notify } from '@preset.nz/ux-kit';
import {
  type CacheLookup,
  type Composite2DContext,
  type CreateScratch,
  compositeScene,
  type RectLookup,
} from '@/compositor/composite';
import { cookNodeFullRes } from '@/cook/cook';
import * as cache from '@/scene/cache';
import { useSceneStore } from '@/scene/store';
import type { Scene } from '@/scene/types';

/** The subset of `OffscreenCanvas` the reference needs: the real thing, stubbed in tests. */
export interface ExportCanvas {
  getContext(id: '2d'): Composite2DContext | null;
  convertToBlob(options: { type: string }): Promise<Blob>;
}

/** The edges the reference reaches out through, injected for tests. */
export interface ExportDeps {
  getScene: () => Scene;
  /**
   * One-shot full-res cook of a single node — never a cache read, never a fallback. Its bitmap
   * comes with the raster rect it was cooked over (layer-overflow.md), drawn by the composite.
   */
  cookFullRes: (nodeId: string) => Promise<cache.PlacedBitmap>;
  /**
   * The shared `baked` cache slot (lock-state-machine.md): a locked node's frozen bitmap is
   * reused as-is instead of cooking it again, with the rect it was baked over. `undefined` (not
   * yet rehydrated) falls back to `cookFullRes`, same as an active node.
   */
  getBaked: (nodeId: string) => cache.PlacedBitmap | undefined;
  createCanvas: (width: number, height: number) => ExportCanvas;
  blobToBytes: (blob: Blob) => Promise<Uint8Array>;
}

export const tauriExportDeps: ExportDeps = {
  getScene: () => useSceneStore.getState().scene,
  cookFullRes: (nodeId) => cookNodeFullRes(nodeId),
  getBaked: (nodeId) => {
    const bitmap = cache.get(nodeId, 'baked');
    return bitmap ? { bitmap, rect: cache.getRect(nodeId, 'baked') } : undefined;
  },
  createCanvas: (width, height) => new OffscreenCanvas(width, height),
  blobToBytes: async (blob) => new Uint8Array(await blob.arrayBuffer()),
};

/**
 * Visible nodes — export must cook mask-output nodes too, or the compositor
 * has no clip bitmap and masked spans vanish from the PNG
 * (mask-span-scoping.md). Mask nodes are never *drawn* as content; the
 * span walk only reads their raster for `destination-in`.
 */
export function exportableNodes(scene: Scene) {
  return scene.nodes.filter((n) => n.visible);
}

export interface ExportProgress {
  done: number;
  total: number;
}

/** What the reference shows while it cooks (the app's toast, before the move). */
export interface ProgressToast {
  show(message: string): void;
  dismiss(): void;
}

/**
 * The cook-and-composite half of the old export: cook each visible node at full
 * resolution (one-shot, never touches the shared draft/working/baked caches —
 * see `cookNodeFullRes`), then run the *exact same* `compositeScene` routine
 * used on-screen into a full-size canvas, via a local-map cache lookup so no
 * node's export cook is ever backed by a lower-res cache bitmap. Cancellable
 * between node cooks.
 *
 * Resolves to `null` when cancelled; throws if any node's full-res cook fails — never silently
 * substitutes a draft-level bitmap. Every one-shot cooked bitmap is closed before it returns or
 * throws — the canvas holds its own pixels.
 */
export async function renderFullRes(
  deps: ExportDeps,
  onProgress: ((progress: ExportProgress) => void) | undefined,
  cancelled: { current: boolean },
  progressToast: ProgressToast,
  scene: Scene = deps.getScene(),
): Promise<ExportCanvas | null> {
  const [docW, docH] = scene.documentSize;
  const nodes = exportableNodes(scene);

  const bitmaps = new Map<string, cache.PlacedBitmap>();
  // One-shot cooks only — never the shared `baked` cache bitmap reused below
  // for locked nodes, which must survive this export (still the live cache
  // entry future paints/exports read).
  const ownedBitmaps = new Set<string>();
  try {
    for (let i = 0; i < nodes.length; i++) {
      if (cancelled.current) {
        progressToast.dismiss();
        notify({ message: 'Export cancelled' });
        return null;
      }
      const node = nodes[i];
      progressToast.show(`Exporting ${i + 1} / ${nodes.length} — ${node.label}`);
      onProgress?.({ done: i, total: nodes.length });

      // Locking makes export cheaper (lock-state-machine.md): a locked
      // node's frozen bake is reused as-is instead of recooking it.
      const baked = node.state === 'locked' ? deps.getBaked(node.id) : undefined;
      if (baked) {
        bitmaps.set(node.id, baked);
      } else {
        bitmaps.set(node.id, await deps.cookFullRes(node.id));
        ownedBitmaps.add(node.id);
      }
    }

    if (cancelled.current) {
      progressToast.dismiss();
      notify({ message: 'Export cancelled' });
      return null;
    }
    onProgress?.({ done: nodes.length, total: nodes.length });

    const canvas = deps.createCanvas(docW, docH);
    const ctx = canvas.getContext('2d');
    if (!ctx) throw new Error('OffscreenCanvas 2d context unavailable');

    // Local-map lookup, 'baked' level only — this is what guarantees export
    // never draws a draft/working bitmap: any level other than 'baked'
    // resolves to `undefined`, so `pickBestAvailable` has nothing to
    // cascade to (composite.ts's best-available-cache fallback never fires).
    const getCache: CacheLookup = (nodeId, level) =>
      level === 'baked' ? bitmaps.get(nodeId)?.bitmap : undefined;
    // Each bitmap's own rect, from the same map: never the live cache's (layer-overflow.md).
    const getRect: RectLookup = (nodeId, level) =>
      level === 'baked' ? bitmaps.get(nodeId)?.rect : undefined;

    // Masked spans composite into scratch canvases; build them from the same
    // injected canvas factory as the main surface (the real ExportCanvas is
    // an OffscreenCanvas, which drawImage accepts as a source).
    const createScratch: CreateScratch = (w, h) => {
      const scratchCanvas = deps.createCanvas(Math.max(1, w), Math.max(1, h));
      const scratchCtx = scratchCanvas.getContext('2d');
      if (!scratchCtx) throw new Error('OffscreenCanvas 2d context unavailable');
      return { ctx: scratchCtx, canvas: scratchCanvas as unknown as CanvasImageSource };
    };

    compositeScene(ctx, scene, 'baked', getCache, createScratch, getRect);
    return canvas;
  } finally {
    for (const [nodeId, { bitmap }] of bitmaps) {
      if (!ownedBitmaps.has(nodeId)) continue; // shared baked cache bitmap — never close
      (bitmap as ImageBitmap & { close?: () => void }).close?.();
    }
  }
}
