import { readFile } from '@tauri-apps/plugin-fs';
import { useProjectMetaStore } from '@/project/projectMeta';
import * as backgroundSource from '@/scene/backgroundSource';
import * as cache from '@/scene/cache';
import * as sources from '@/scene/sources';
import { useSceneStore } from '@/scene/store';
import { isPixelNode, type PixelNode, type Scene } from '@/scene/types';

/**
 * Restoring a whole scene (Epic 21 story 1; the snapshot undo of Epic 13 it came from
 * is gone): rhizome's mirror uses it (undo, redo, open and the reconcile all rebuild the
 * scene through here).
 */

/**
 * File-system edge injected for tests, same pattern as `project/import.ts`'s
 * `ImportDeps` — kept as a local, minimal shape (rather than importing
 * `project/import.ts`) so `scene/` doesn't depend on `project/`.
 */
export interface HistoryRehydrateDeps {
  readFile: (path: string) => Promise<Uint8Array>;
  decode: (bytes: Uint8Array) => Promise<{ width: number; height: number } & sources.Closable>;
}

async function realDecode(
  bytes: Uint8Array,
): Promise<{ width: number; height: number } & sources.Closable> {
  const blob = new Blob([bytes as BlobPart]);
  return createImageBitmap(blob);
}

export const productionRehydrateDeps: HistoryRehydrateDeps = {
  readFile: (path) => readFile(path),
  decode: realDecode,
};

/**
 * Restores `target` wholesale (per the epic's design). What it keeps beside the scene:
 *
 * - Node absent from `current` (undo-of-delete / redo-of-add): the source
 *   bitmap was evicted by `deleteNode` — re-decode it from `sourcePath`
 *   (same contract as `project/import.ts`'s project-load re-hydration).
 * - Node present in both with a changed `sourcePath`: re-decode it too.
 * - The document background's held bitmap is reconciled with `target.background`
 *   (dropped for none/colour, re-decoded for an image whose path isn't held).
 * - Node present in `current` but absent from `target` (undo-of-add /
 *   redo-of-delete): evict its cache + decoded source so nothing leaks.
 */
export async function restoreScene(
  current: Scene,
  target: Scene,
  deps: HistoryRehydrateDeps = productionRehydrateDeps,
  /** Where the restored scene goes. History passes one that keeps its own capture off. */
  apply: (scene: Scene) => void = (scene) => useSceneStore.getState().loadScene(scene),
): Promise<void> {
  const currentById = new Map(current.nodes.map((n) => [n.id, n]));
  const targetById = new Map(target.nodes.map((n) => [n.id, n]));

  for (const id of currentById.keys()) {
    if (!targetById.has(id)) {
      cache.clearNode(id);
      sources.remove(id);
    }
  }

  // Re-decode a pixel node's source when it has none held (undo-of-delete) OR
  // when its path differs from the one on screen: a replace (image-source.md)
  // leaves the NEW bitmap under the same node id, so undoing/redoing across it
  // must swap the pixels, not just the path/size.
  const projectPath = useProjectMetaStore.getState().path;
  await Promise.all(
    target.nodes
      .filter((node): node is PixelNode => {
        // a generator layer has no file: nothing to decode, nothing that can go missing
        if (!isPixelNode(node) || node.generator) return false;
        if (!sources.get(node.id)) return true;
        const previous = currentById.get(node.id);
        return !!previous && isPixelNode(previous) && previous.sourcePath !== node.sourcePath;
      })
      .map(async (node) => {
        // sourcePath kept verbatim — paintScene's striped placeholder covers a
        // failure, same re-hydration contract as project load.
        const load = await sources.loadSource(node.sourcePath, projectPath, deps);
        if (!load.ok) sources.remove(node.id); // never cook a stale bitmap for a missing path
        sources.applySourceLoad(node.id, load);
      }),
  );

  // The document background's decoded bitmap lives outside the scene, so an
  // undo/redo across a background change must reconcile the holder too, or
  // undoing "set image" keeps painting it and redo shows nothing
  // (background-image.md). Same decode deps as the pixel sources above.
  await backgroundSource.reconcile(target.background, deps, projectPath);

  apply(target);
}
