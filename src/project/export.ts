import { dismissNotification, notify } from '@preset.nz/ux-kit';
import { save as saveDialog } from '@tauri-apps/plugin-dialog';
import { writeFile } from '@tauri-apps/plugin-fs';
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
import { cancelExport, type ExportEvent, runExport } from './exportIpc';
import { filenameOf } from './import';
import { useProjectMetaStore } from './io';
import {
  defaultProofMargin,
  type ProofContext,
  type ProofOptions,
  paintProof,
  proofLayout,
} from './proofSheet';

/** The subset of `OffscreenCanvas` export needs — satisfied by the real thing, stubbed in tests. */
export interface ExportCanvas {
  getContext(id: '2d'): Composite2DContext | null;
  convertToBlob(options: { type: string }): Promise<Blob>;
}

/**
 * What Export PNG needs from outside: the document's size, the save dialog, and the export that
 * runs in Rust (`exportIpc.ts`). Injected for tests (same pattern as `ImportDeps`/`ProjectIoDeps`).
 */
export interface NativeExportDeps {
  getScene: () => Scene;
  pickSavePath: (suggestedName: string) => Promise<string | null>;
  run: (path: string, onEvent: (e: ExportEvent) => void) => Promise<void>;
  cancel: () => Promise<void>;
}

export const tauriNativeExportDeps: NativeExportDeps = {
  getScene: () => useSceneStore.getState().scene,
  pickSavePath: (suggestedName) => realPickSavePath(suggestedName),
  run: (path, onEvent) => runExport({ kind: 'png', path }, onEvent),
  cancel: cancelExport,
};

/**
 * The webview-side render, deps for Export Proof… until the proof moves to Rust (Epic 29 story 7b):
 * file-system + browser edges injected for tests.
 */
export interface ExportDeps {
  getScene: () => Scene;
  /**
   * One-shot full-res cook of a single node — never a cache read, never a fallback. Its bitmap
   * comes with the raster rect it was cooked over (layer-overflow.md), drawn by the composite.
   */
  cookFullRes: (nodeId: string) => Promise<cache.PlacedBitmap>;
  /**
   * The shared `baked` cache slot (lock-state-machine.md) — locking makes
   * export cheaper: a locked node's frozen bitmap is reused as-is instead of
   * cooking it again, with the rect it was baked over. `undefined` (not yet
   * rehydrated) falls back to `cookFullRes`, same as an active node.
   */
  getBaked: (nodeId: string) => cache.PlacedBitmap | undefined;
  createCanvas: (width: number, height: number) => ExportCanvas;
  blobToBytes: (blob: Blob) => Promise<Uint8Array>;
  pickSavePath: (suggestedName: string) => Promise<string | null>;
  writeFile: (path: string, bytes: Uint8Array) => Promise<void>;
}

function realCreateCanvas(width: number, height: number): ExportCanvas {
  return new OffscreenCanvas(width, height);
}

async function realBlobToBytes(blob: Blob): Promise<Uint8Array> {
  return new Uint8Array(await blob.arrayBuffer());
}

async function realPickSavePath(suggestedName: string): Promise<string | null> {
  return saveDialog({
    defaultPath: suggestedName,
    filters: [{ name: 'PNG image', extensions: ['png'] }],
  });
}

export const tauriExportDeps: ExportDeps = {
  getScene: () => useSceneStore.getState().scene,
  cookFullRes: (nodeId) => cookNodeFullRes(nodeId),
  getBaked: (nodeId) => {
    const bitmap = cache.get(nodeId, 'baked');
    return bitmap ? { bitmap, rect: cache.getRect(nodeId, 'baked') } : undefined;
  },
  createCanvas: realCreateCanvas,
  blobToBytes: realBlobToBytes,
  pickSavePath: realPickSavePath,
  writeFile,
};

/** Suggested export filename, derived from the current project path (or a generic default). */
export function suggestedExportName(projectPath: string | null): string {
  if (!projectPath) return 'untitled.png';
  const base = filenameOf(projectPath).replace(/\.oblique$/i, '');
  return `${base || 'untitled'}.png`;
}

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

/**
 * The cook-and-composite half of every export: cook each visible node at full
 * resolution (one-shot, never touches the shared draft/working/baked caches —
 * see `cookNodeFullRes`), then run the *exact same* `compositeScene` routine
 * used on-screen into a full-size canvas, via a local-map cache lookup so no
 * node's export cook is ever backed by a lower-res cache bitmap. Cancellable
 * between node cooks; progress is reported on `progressToast`.
 *
 * Resolves to `null` when cancelled (the cancel toast has already been
 * shown); throws if any node's full-res cook fails — never silently
 * substitutes a draft-level bitmap (epic acceptance). Every one-shot cooked
 * bitmap is closed before it returns or throws — the canvas holds its own
 * pixels.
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

/** Shared by both exports: a document with no size has nothing to export. */
function hasExportableSize(scene: Scene): boolean {
  const [docW, docH] = scene.documentSize;
  if (docW > 0 && docH > 0) return true;
  notify({
    message: 'Nothing to export',
    kind: 'error',
    description: 'Import an image or set a document size first.',
  });
  return false;
}

/**
 * The export progress snackbar. The kit's `notify()` has no update call, so a
 * progress change is dismiss-then-notify; the toast is persistent so it stays
 * until the export finishes, fails, or is cancelled.
 */
export interface ProgressToast {
  show(message: string): void;
  dismiss(): void;
}

function startProgressToast(count: number, onCancel: () => void): ProgressToast {
  let id: string | null = null;
  const progressToast: ProgressToast = {
    show(message) {
      progressToast.dismiss();
      id = notify({
        message,
        persistent: true,
        action: {
          label: 'Cancel',
          onClick: onCancel,
        },
      });
    },
    dismiss() {
      if (id === null) return;
      dismissNotification(id);
      id = null;
    },
  };
  progressToast.show(`Exporting 0 / ${count}`);
  return progressToast;
}

/** One export at a time: a second ask while one runs is ignored (Rust refuses it too). */
let exporting = false;

/**
 * File > Export PNG. Asks for the destination first (committing to a long cook before the user has
 * confirmed reads as "nothing happened"), then the Rust side does the rest: cook through the app's
 * sidecar, composite, encode, write. A failed cook aborts the whole export with an error toast;
 * nothing is ever substituted at a lower resolution.
 */
export async function exportPng(
  deps: NativeExportDeps = tauriNativeExportDeps,
  onProgress?: (progress: ExportProgress) => void,
): Promise<void> {
  if (exporting) return;
  const scene = deps.getScene();
  if (!hasExportableSize(scene)) return;

  const path = await deps.pickSavePath(suggestedExportName(useProjectMetaStore.getState().path));
  if (!path) return;

  exporting = true;
  const progressToast = startProgressToast(exportableNodes(scene).length, () => {
    void deps.cancel();
  });
  const heard = { cancelled: false };
  try {
    await deps.run(path, (e) => {
      if (e.event === 'progress') {
        progressToast.show(`Exporting ${e.done + 1} / ${e.total} — ${e.label}`);
        onProgress?.({ done: e.done, total: e.total });
      } else if (e.event === 'cancelled') {
        heard.cancelled = true;
      }
    });
    progressToast.dismiss();
    if (heard.cancelled) {
      notify({ message: 'Export cancelled' });
    } else {
      notify({ message: `Exported ${filenameOf(path)}`, kind: 'success' });
    }
  } catch (err) {
    progressToast.dismiss();
    notify({
      message: 'Export failed',
      kind: 'error',
      description: err instanceof Error ? err.message : String(err),
    });
  } finally {
    exporting = false;
  }
}

/** Suggested proof filename: `<name>-proof.png`. */
export function suggestedProofName(projectPath: string | null): string {
  return suggestedExportName(projectPath).replace(/\.png$/i, '-proof.png');
}

/**
 * File → Export Proof…: the same full-res render as `exportPng`, wrapped in a
 * margin canvas carrying registration marks and colour bars
 * (`proofSheet.ts`). The work area is drawn once at native size, so its
 * pixels match a plain export. A `margin` of `null` means the default (8 % of
 * the document's short edge).
 */
export async function exportProof(
  options: Omit<ProofOptions, 'margin'> & { margin: number | null },
  deps: ExportDeps = tauriExportDeps,
  onProgress?: (progress: ExportProgress) => void,
): Promise<void> {
  const scene = deps.getScene();
  if (!hasExportableSize(scene)) return;
  const [docW, docH] = scene.documentSize;
  const opts: ProofOptions = {
    ...options,
    margin: options.margin ?? defaultProofMargin(docW, docH),
  };

  const path = await deps.pickSavePath(suggestedProofName(useProjectMetaStore.getState().path));
  if (!path) return;

  const cancelled = { current: false };
  const progressToast = startProgressToast(exportableNodes(scene).length, () => {
    cancelled.current = true;
  });
  try {
    const work = await renderFullRes(deps, onProgress, cancelled, progressToast, scene);
    if (!work) return;

    const layout = proofLayout(docW, docH, opts);
    const sheet = deps.createCanvas(layout.width, layout.height);
    const ctx = sheet.getContext('2d');
    if (!ctx) throw new Error('OffscreenCanvas 2d context unavailable');
    // The real context is a full CanvasRenderingContext2D; `ExportCanvas`
    // only types the compositor's subset of it.
    paintProof(ctx as unknown as ProofContext, work as unknown as CanvasImageSource, layout, opts);

    const blob = await sheet.convertToBlob({ type: 'image/png' });
    const bytes = await deps.blobToBytes(blob);

    await deps.writeFile(path, bytes);
    progressToast.dismiss();
    notify({ message: `Exported ${filenameOf(path)}`, kind: 'success' });
  } catch (err) {
    progressToast.dismiss();
    notify({
      message: 'Export failed',
      kind: 'error',
      description: err instanceof Error ? err.message : String(err),
    });
  }
}
