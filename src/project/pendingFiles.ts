/**
 * Files a layer made in an Untitled document keeps in memory until the first Save gives them a
 * place to live (Create Depth Map, Epic 17 story 5; an imported EXR). A pending file is named by
 * a placeholder source path, `pending://<kind>/<file>`, which is the layer's `sourcePath` until then.
 * `scene/sources.ts` decodes the bytes where a path would be read, so display, undo and redo
 * need nothing more.
 *
 * Module scope, outside the scene, like the source bitmaps: bytes never go in the scene object.
 *
 * Nothing is swept when a layer goes (undo of the layer, delete): redo, or undoing a later
 * Save, needs the bytes again. They are dropped only when a document is opened, which includes
 * New and closing to a new one (`project/io.ts`, `opened`).
 *
 * `setPending` also sends the bytes to Rust, which the cook reads (Epic 29 story 5b) and which
 * writes them out as part of a save and repoints the layer (`src-tauri/src/document/held.rs`).
 * Rust drops its copies itself when a document is opened.
 */
import { putPendingFile } from '@/app/cookFeed';

export const PENDING_SCHEME = 'pending://';

const files = new Map<string, Uint8Array>();

/** True for a placeholder path, whether or not its bytes are still held. */
export const isPendingPath = (path: string): boolean => path.startsWith(PENDING_SCHEME);

export function setPending(path: string, bytes: Uint8Array): void {
  files.set(path, bytes);
  // Rust can't read a `pending://` path itself. A save refuses a layer whose bytes it lacks.
  putPendingFile(path, bytes).catch((err) =>
    console.error('[pending] Rust did not take', path, err),
  );
}

export function getPending(path: string): Uint8Array | undefined {
  return files.get(path);
}

/** A new document starts, or the open one is replaced: nothing from the old one is wanted. */
export function clearPending(): void {
  files.clear();
}
