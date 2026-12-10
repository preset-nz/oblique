import { Channel, invoke } from '@tauri-apps/api/core';
import type { ProofOptions } from './proofSheet';

/**
 * The only file that `invoke`s the export commands (a sanctioned `invoke` caller beside the
 * sidecar transport; see the depcruise rule). Not frame IPC. The export itself runs in Rust
 * (`src-tauri/src/export.rs`, Epic 29 story 7): the webview asks for a destination, hands over
 * the request and hears progress; no pixels or PNG bytes cross this boundary.
 */

/** What to export. The Rust side reads it as `ExportRequest` (camelCase). */
export type ExportRequest =
  | {
      kind: 'png';
      /** The file to write, from the save dialog. */
      path: string;
    }
  | {
      kind: 'proof';
      path: string;
      /** The dialog's options; `margin: null` is the default one for the document. */
      proof: Omit<ProofOptions, 'margin'> & { margin: number | null };
    };

/** What comes back on the channel, in order: progress, then `done` or `cancelled`. */
export type ExportEvent =
  | { event: 'progress'; done: number; total: number; label: string }
  | { event: 'done'; width: number; height: number }
  | { event: 'cancelled' };

/**
 * Exports the open document. Resolves once the file is written (after `done`) or the export was
 * cancelled (after `cancelled`); rejects with Rust's own message, naming the layer where it can,
 * on anything else.
 */
export function runExport(
  request: ExportRequest,
  onEvent: (e: ExportEvent) => void,
): Promise<void> {
  const channel = new Channel<ExportEvent>();
  channel.onmessage = onEvent;
  return invoke<void>('export_run', { request, onEvent: channel });
}

/** Stops the running export, if any; `runExport` then resolves after a `cancelled` event. */
export function cancelExport(): Promise<void> {
  return invoke<void>('export_cancel');
}
