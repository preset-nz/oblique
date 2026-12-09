import { readFile } from '@tauri-apps/plugin-fs';
import { useProjectMetaStore } from '@/project/projectMeta';
import * as backgroundSource from '@/scene/backgroundSource';
import * as cache from '@/scene/cache';
import { hasDocumentPinnedMask, resolvedDriverInput, resolvedMaskInput } from '@/scene/maskInputs';
import * as sources from '@/scene/sources';
import { useSceneStore } from '@/scene/store';
import {
  isPixelNode,
  isTextNode,
  isVectorNode,
  type Modifier,
  type PixelNode,
  type Scene,
  type SceneNode,
  type TextNode,
} from '@/scene/types';

/**
 * Restoring a whole scene (Epic 21 story 1; the snapshot undo of Epic 13 it came from
 * is gone): rhizome's mirror uses it (undo, redo, open and the reconcile all rebuild the
 * scene through here). The dirty flags are recomputed from an old-vs-new diff,
 * never trusted from the target.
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
 * Cook-affecting fields only (dirty rule 4): modifiers (maskId changes ride
 * along via the modifiers JSON), the mask DEFINITIONS those modifiers
 * reference (same maskId, edited geometry/feather — invisible to the
 * modifiers array, so compared explicitly), (pixel nodes)
 * sourcePath/sourceSize, and (vector nodes) paths/fillRule — a vector node's
 * raster comes entirely from those two fields (vectorRasterize.ts), so an
 * undo/redo across a path-editing.md edit must register here or
 * `restoreScene` leaves the node clean while a stale cached bitmap (from
 * before/after the edit it's undoing) keeps painting.
 *
 * A mask reference resolves through `Scene.maskRefs` (cook.ts's
 * `makeRasterizeFor` rule): a `VectorMaskRef` plus the referenced vector
 * node's live paths/fillRule — the referenced GEOMETRY is part of the
 * consumer's cook inputs (vector-modifier-masks.md cross-node dirty), so an
 * undo that only changes the referenced vector node's paths must dirty the
 * consumer too, not just the vector node. A pixel driver (layer-as-driver.md)
 * resolves to everything its raster comes from, so an undo on the driver's own
 * stack or place dirties its consumers as well.
 */
function resolvedMaskInputIn(maskId: string | undefined, scene: Scene): unknown {
  return resolvedMaskInput(
    maskId,
    (id) => scene.maskRefs?.[id],
    (id) => scene.nodes.find((n) => n.id === id),
  );
}

function resolvedDriverInputIn(driver: Modifier['driver'], scene: Scene): unknown {
  return resolvedDriverInput(
    driver,
    (id) => scene.maskRefs?.[id],
    (id) => scene.nodes.find((n) => n.id === id),
  );
}

function hasDocumentPinnedMaskIn(node: SceneNode, scene: Scene): boolean {
  return hasDocumentPinnedMask(node.modifiers, (id) => scene.maskRefs?.[id]);
}

function textInputs(n: TextNode): unknown {
  return {
    content: n.content,
    font: n.font,
    fontSize: n.fontSize,
    tracking: n.tracking,
    kerning: n.kerning,
    lineHeight: n.lineHeight,
    align: n.align,
    fill: n.fill,
    stroke: n.stroke,
    position: n.position,
  };
}

function cookAffectingChanged(a: SceneNode, b: SceneNode, sceneA: Scene, sceneB: Scene): boolean {
  if (JSON.stringify(a.modifiers) !== JSON.stringify(b.modifiers)) return true;
  const refA = a.modifiers.map((m) => resolvedMaskInputIn(m.maskId, sceneA));
  const refB = b.modifiers.map((m) => resolvedMaskInputIn(m.maskId, sceneB));
  if (JSON.stringify(refA) !== JSON.stringify(refB)) return true;
  // the layer a driver follows (Epic 27): an undo that only changes its stack or place recooks
  const driverA = a.modifiers.map((m) => resolvedDriverInputIn(m.driver, sceneA));
  const driverB = b.modifiers.map((m) => resolvedDriverInputIn(m.driver, sceneB));
  if (JSON.stringify(driverA) !== JSON.stringify(driverB)) return true;
  // Document-pinned vector masks rasterise through the consumer's CURRENT
  // transform2d (store.ts setNodeTransform's rule-4 exception), so for a
  // node with such a mask the transform IS a cook input — an undo that only
  // moves it must recook it or the mask paints in the old frame. Node-pinned
  // refs (mask-follows-node.md) read their own attachTransform instead, so
  // they don't count.
  if (
    (hasDocumentPinnedMaskIn(a, sceneA) || hasDocumentPinnedMaskIn(b, sceneB)) &&
    JSON.stringify(a.transform2d) !== JSON.stringify(b.transform2d)
  ) {
    return true;
  }
  // a generator's op and params draw the layer's source, as a file's pixels do a picture's
  const pa = isPixelNode(a)
    ? { sourcePath: a.sourcePath, sourceSize: a.sourceSize, generator: a.generator }
    : undefined;
  const pb = isPixelNode(b)
    ? { sourcePath: b.sourcePath, sourceSize: b.sourceSize, generator: b.generator }
    : undefined;
  if (JSON.stringify(pa) !== JSON.stringify(pb)) return true;
  // A text node's raster comes entirely from these fields (+ the Rust geometry
  // they key), so an undo across a setTextProps edit must register here.
  const ta = isTextNode(a) ? textInputs(a) : undefined;
  const tb = isTextNode(b) ? textInputs(b) : undefined;
  if (JSON.stringify(ta) !== JSON.stringify(tb)) return true;
  // A text or vector raster's rect starts from the page (layer-overflow.md): an undo or redo
  // across a document resize redraws it, as the resize itself does (store `setDocumentSize`).
  if (
    (isTextNode(b) || isVectorNode(b)) &&
    (sceneA.documentSize[0] !== sceneB.documentSize[0] ||
      sceneA.documentSize[1] !== sceneB.documentSize[1])
  ) {
    return true;
  }
  const va = isVectorNode(a) ? { paths: a.paths, fillRule: a.fillRule } : undefined;
  const vb = isVectorNode(b) ? { paths: b.paths, fillRule: b.fillRule } : undefined;
  return JSON.stringify(va) !== JSON.stringify(vb);
}

/**
 * Restores `target` wholesale (per the epic's design), but recomputes every
 * node's `dirty` flag from an old-vs-restored diff rather than trusting
 * `target`'s own frozen flags (which may be stale — already-cleared by a
 * cook that ran after this snapshot was taken, or still-dirty from a cook
 * that hadn't finished yet):
 *
 * - Node absent from `current` (undo-of-delete / redo-of-add): the source
 *   bitmap was evicted by `deleteNode` — re-decode it from `sourcePath`
 *   (same contract as `project/import.ts`'s project-load re-hydration)
 *   before the scheduler's next cook can find it, then mark dirty.
 * - Node present in both with changed modifiers/sourcePath/sourceSize: mark
 *   dirty (recook).
 * - Node present in both, unchanged cook-affecting fields: leave clean —
 *   pure compositing fields (visible/opacity/blendMode/order) never dirty
 *   per dirty rule 4.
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

  const nodes = target.nodes.map((node) => {
    const previous = currentById.get(node.id);

    // Lock/unlock reconciliation (lock-state-machine.md) — an ordinary
    // undoable scene change like any other, but the cache-map side effect
    // (module-level, outside the snapshot) has to be driven explicitly here:
    if (previous?.state === 'locked' && node.state !== 'locked') {
      // locked -> active (undo of a lock, or redo of an unlock): drop the
      // baked bitmap and resume the normal draft/working cook.
      cache.clearLevel(node.id, 'baked');
      return { ...node, dirty: { draft: true, working: true } };
    }
    if (node.state === 'locked') {
      // A locked node NEVER carries a dirty flag (dirty rule: baked is only
      // cleared by explicit unlock) — even if `previous` disagrees on
      // modifiers/paths/etc (e.g. redo of a lock after further edits while
      // active). If its baked cache is missing (unlock cleared it, or this
      // is the first time this session sees it locked), the scheduler's
      // rehydrate path — the single recovery mechanism — cooks it, not this
      // function.
      return { ...node, dirty: { draft: false, working: false } };
    }

    const dirty =
      !previous || cookAffectingChanged(previous, node, current, target)
        ? { draft: true, working: true }
        : { draft: false, working: false };
    return { ...node, dirty };
  });

  apply({ ...target, nodes });
}
