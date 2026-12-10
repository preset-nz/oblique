import { dismissNotification, notify } from '@preset.nz/ux-kit';
import { save as saveDialog } from '@tauri-apps/plugin-dialog';
import { useSceneStore } from '@/scene/store';
import type { Scene } from '@/scene/types';
import { cancelExport, type ExportEvent, type ExportRequest, runExport } from './exportIpc';
import { filenameOf } from './import';
import { useProjectMetaStore } from './io';
import type { ProofOptions } from './proofSheet';

/**
 * What Export PNG and Export Proof… need from outside: the document's size, the save dialog, and the export that
 * runs in Rust (`exportIpc.ts`). Injected for tests (same pattern as `ImportDeps`/`ProjectIoDeps`).
 */
export interface NativeExportDeps {
  getScene: () => Scene;
  pickSavePath: (suggestedName: string) => Promise<string | null>;
  run: (request: ExportRequest, onEvent: (e: ExportEvent) => void) => Promise<void>;
  cancel: () => Promise<void>;
}

export const tauriNativeExportDeps: NativeExportDeps = {
  getScene: () => useSceneStore.getState().scene,
  pickSavePath: (suggestedName) => realPickSavePath(suggestedName),
  run: runExport,
  cancel: cancelExport,
};

async function realPickSavePath(suggestedName: string): Promise<string | null> {
  return saveDialog({
    defaultPath: suggestedName,
    filters: [{ name: 'PNG image', extensions: ['png'] }],
  });
}

/** Suggested export filename, derived from the current project path (or a generic default). */
export function suggestedExportName(projectPath: string | null): string {
  if (!projectPath) return 'untitled.png';
  const base = filenameOf(projectPath).replace(/\.oblique$/i, '');
  return `${base || 'untitled'}.png`;
}

/** Visible nodes: the layers Rust cooks, one progress step each (the Rust export's `Progress.total`). */
function exportableNodes(scene: Scene) {
  return scene.nodes.filter((n) => n.visible);
}

export interface ExportProgress {
  done: number;
  total: number;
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
 * Asks for the destination first (committing to a long cook before the user has confirmed reads as
 * "nothing happened"), then the Rust side does the rest: cook through the app's sidecar, composite,
 * (wrap in the proof's margin,) encode, write. A failed cook aborts the whole export with an error
 * toast; nothing is ever substituted at a lower resolution.
 */
async function exportNative(
  deps: NativeExportDeps,
  suggestedName: (projectPath: string | null) => string,
  request: (path: string) => ExportRequest,
  onProgress?: (progress: ExportProgress) => void,
): Promise<void> {
  if (exporting) return;
  const scene = deps.getScene();
  if (!hasExportableSize(scene)) return;

  const path = await deps.pickSavePath(suggestedName(useProjectMetaStore.getState().path));
  if (!path) return;

  exporting = true;
  const progressToast = startProgressToast(exportableNodes(scene).length, () => {
    void deps.cancel();
  });
  const heard = { cancelled: false };
  try {
    await deps.run(request(path), (e) => {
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

/** File > Export PNG. */
export function exportPng(
  deps: NativeExportDeps = tauriNativeExportDeps,
  onProgress?: (progress: ExportProgress) => void,
): Promise<void> {
  return exportNative(deps, suggestedExportName, (path) => ({ kind: 'png', path }), onProgress);
}

/** Suggested proof filename: `<name>-proof.png`. */
export function suggestedProofName(projectPath: string | null): string {
  return suggestedExportName(projectPath).replace(/\.png$/i, '-proof.png');
}

/**
 * File > Export Proof…: the same render as `exportPng`, wrapped in a margin carrying registration
 * marks and colour bars, all in Rust (`oblique-render`'s `proof.rs`). The work area is copied once
 * at native size, so its pixels match a plain export. A `margin` of `null` means the default (8 %
 * of the document's short edge), which Rust resolves.
 */
export function exportProof(
  options: Omit<ProofOptions, 'margin'> & { margin: number | null },
  deps: NativeExportDeps = tauriNativeExportDeps,
  onProgress?: (progress: ExportProgress) => void,
): Promise<void> {
  return exportNative(
    deps,
    suggestedProofName,
    (path) => ({ kind: 'proof', path, proof: options }),
    onProgress,
  );
}
