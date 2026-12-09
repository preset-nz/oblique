import { create, type StoreApi, type UseBoundStore } from 'zustand';
import * as backgroundSource from './backgroundSource';
import * as cache from './cache';
import {
  fillRuleForMarquee,
  isMaskableMarquee,
  type MarqueeShape,
  marqueeToVectorPaths,
  selectionLabel,
  useMarqueeStateStore,
} from './marquee';
import { driverRefusal, followRefusal, hasDocumentPinnedMask, pixelDriversOf } from './maskInputs';
import {
  type BlendMode,
  IDENTITY_TRANSFORM_2D,
  isGeneratorNode,
  isPixelMaskRef,
  isPixelNode,
  isSelectionNode,
  isTextNode,
  isVectorMaskRef,
  isVectorNode,
  type MaskRef,
  type Modifier,
  type ModifierDriver,
  type NodeOutput,
  type PixelGenerator,
  type PixelMaskRef,
  type PixelNode,
  type Scene,
  type SceneNode,
  type TextNode,
  type Transform2D,
  type VectorMaskRef,
  type VectorNode,
  type VectorPath,
} from './types';

/** Document px a duplicate is offset from its original (x and y), so it doesn't hide exactly underneath it. */
export const DUPLICATE_OFFSET_PX = 16;

function makeEmptyScene(): Scene {
  return {
    id: crypto.randomUUID(),
    nodes: [],
    cameras: [],
    defaultCameraId: null,
    resolution: 'working',
    documentSize: [0, 0],
  };
}

function dirtyBoth(): SceneNode['dirty'] {
  return { draft: true, working: true };
}

/**
 * Display label for a text node (text-node-model.md): the first non-blank line,
 * trimmed and cut to 32 characters with a trailing `…`, or `'Text'` when there is none.
 */
export function textLabel(content: string): string {
  const line = content
    .split('\n')
    .map((l) => l.trim())
    .find((l) => l.length > 0);
  if (!line) return 'Text';
  const chars = Array.from(line);
  return chars.length > 32 ? `${chars.slice(0, 32).join('')}…` : line;
}

/** The text fields `setTextProps` may change (`output`/`visible` etc. go through `setNodeProp`). */
export type TextPropPatch = Partial<
  Pick<
    TextNode,
    | 'content'
    | 'font'
    | 'fontSize'
    | 'tracking'
    | 'kerning'
    | 'lineHeight'
    | 'align'
    | 'fill'
    | 'stroke'
    | 'position'
  >
>;

export interface NodePropPatch {
  visible?: boolean;
  blendMode?: BlendMode;
  opacity?: number;
  label?: string;
  /**
   * Compositing semantics only — the raster is the same either way
   * (mask-span-scoping.md); no dirty flag, per dirty rule 4, same posture
   * as `visible`/`blendMode`/`opacity`.
   */
  output?: NodeOutput;
}

interface SceneState {
  scene: Scene;

  /**
   * Transient (lock-state-machine.md) — node ids whose full-res bake cook is
   * currently in flight. NOT scene state: never persisted, never touched by
   * undo/redo. Lets a second `lockNode` call on the same node no-op and
   * feeds the future lock-ui.md progress affordance.
   */
  bakingNodeIds: Set<string>;

  /** Insert a new pixel node at the top of the stack (index 0). */
  addPixelNode: (
    partial: Pick<PixelNode, 'sourcePath' | 'sourceSize'> & Partial<PixelNode>,
  ) => string;

  /**
   * Insert a generator layer at the top of the stack (index 0), selected by the caller (Epic 30):
   * a pixel layer whose source is the op `op`, page-sized, with `sourcePath` `''`. `params` are
   * the op's defaults (the caller reads them from the ops cache; Rust holds the same). Dirtied
   * on creation so the scheduler cooks it. Returns the new node id.
   */
  addGeneratorLayer: (op: string, params: PixelGenerator['params'], label?: string) => string;

  /**
   * Sets a generator layer's param. No-op on a missing, non-generator or locked layer. Dirties
   * the layer at both levels, as a modifier's param does.
   */
  setGeneratorParam: (nodeId: string, key: string, value: number | string | boolean) => void;

  /**
   * Insert a new vector node at the top of the stack (index 0). No
   * `sourcePath`/`sourceSize` — its raster spans `Scene.documentSize`
   * (vector-node-model.md's Sizing note). Dirtied on creation like
   * `addPixelNode` so the scheduler cooks its first raster.
   */
  addVectorNode: (partial: Pick<VectorNode, 'paths' | 'fillRule'> & Partial<VectorNode>) => string;

  /**
   * Insert a new text node at the top of the stack (index 0), the same as
   * `addVectorNode`. Defaults per text-node-model.md; dirtied on creation so the
   * scheduler cooks its first raster.
   */
  addTextNode: (
    partial: Pick<TextNode, 'content' | 'font' | 'position'> & Partial<TextNode>,
  ) => string;

  /**
   * Merges a text-property patch (text-node-model.md). No-op on a missing,
   * non-text or locked node, and on a patch that changes nothing (same state
   * object returned, so history records nothing). Dirties the node and any
   * node whose modifier mask references it. The label follows `content` only
   * while it is still the auto label.
   */
  setTextProps: (nodeId: string, patch: TextPropPatch) => void;

  /**
   * Convert to Outlines (convert-to-outlines.md): replaces a text node, at the
   * same stack index, with a `VectorNode` carrying `paths` (document space,
   * supplied by the caller so the store stays free of IPC) and `fillRule:
   * 'nonzero'`. The new node has a NEW id; `output`, `modifiers` (same ids, so
   * their `maskId`s stay valid), `visible`, `blendMode`, `opacity`, `label` and
   * `transform2d` carry over. Every `maskRefs` entry pointing at the text is
   * repointed to the new id and its consumers are dirtied. One `set()`, so
   * history records one step. Returns the new id, or `null` (state untouched)
   * for a missing, non-text or locked node.
   */
  convertTextToOutlines: (nodeId: string, paths: VectorPath[]) => string | null;

  /**
   * Replaces a vector node's `paths` wholesale (path-editing.md) — one
   * coarse action for the whole story's editing surface: drag an anchor or
   * handle, cycle an anchor's mode, insert an anchor on a segment, delete an
   * anchor. Each completes in a single call on pointerup/click (never
   * per-pointermove), so the always-on history subscription captures one
   * undo step per edit with no `beginTransaction` needed. Dirties the node
   * (raster changes -> recook, dirty rule 1). No-op on a non-vector node id.
   *
   * Cross-node dirty (vector-modifier-masks.md, the epic's first case of
   * editing node A recooking node B): any OTHER node carrying a modifier
   * whose `maskId` resolves to a `maskRefs` entry pointing at this vector
   * node is dirtied too — its own paths/params didn't change, but the
   * rasterised mask plane it cooks with did.
   */
  setVectorPaths: (nodeId: string, paths: VectorPath[]) => void;

  /**
   * Sets a vector node's `fillRule` (vectors-tab.md's node-level control).
   * Same dirty posture as `setVectorPaths` — the fill rule changes how
   * overlapping/self-intersecting paths rasterise, so it's a raster change
   * (dirty rule 1), not a compositing-only toggle like `output`. Shares the
   * cross-node maskRef dirty with `setVectorPaths` (`dirtyMaskRefConsumers`)
   * — any modifier whose live vector mask resolves to this node also
   * recooks. No-op on a non-vector node id.
   */
  setVectorFillRule: (nodeId: string, fillRule: VectorNode['fillRule']) => void;

  /**
   * Bakes the node full-res once and freezes it (lock-state-machine.md): one
   * undoable scene change (`state: 'locked'`), committed only after
   * `cookFullRes` resolves. `cookFullRes` is caller-injected rather than
   * imported here — `cookNodeFullRes` lives in `src/cook/`, and `scene/` must
   * never import `cook/` (architecture's "scene is the bottom" rule; `cook/`
   * already imports this store, so the reverse import would be circular).
   * A production caller (a future UI trigger) wires the real
   * `cookNodeFullRes` in. While the cook is in flight the node id sits in
   * `bakingNodeIds`; a second call on the same (or already-locked) node
   * no-ops. On failure the promise rejects, the node stays `active`, and
   * `bakingNodeIds` is cleared regardless — the caller surfaces the error
   * (same posture as export's own cook-failure handling).
   */
  lockNode: (
    nodeId: string,
    cookFullRes: (nodeId: string) => Promise<cache.PlacedBitmap>,
  ) => Promise<void>;

  /**
   * Unlocks a node (lock-state-machine.md): `state: 'active'`, the baked
   * cache slot dropped, both dirty flags set so the normal draft/working
   * cook resumes. Synchronous, undoable like any other mutation. No-op on an
   * already-active (or missing) node id.
   */
  unlockNode: (nodeId: string) => void;

  /**
   * Tier-1 duplicate (duplicate-node.md): an independent copy of the node and
   * its whole modifier stack, inserted at the original's own index (directly
   * above it). Pure scene surgery — the decoded source bitmap is
   * `scene/duplicateNode.ts`'s job. Returns the new node id, or `null` when
   * `id` isn't in the scene.
   */
  duplicateNode: (id: string) => string | null;
  removeNode: (id: string) => void;
  reorderNode: (id: string, toIndex: number) => void;
  setNodeProp: (id: string, patch: NodePropPatch) => void;

  /**
   * Replaces a node's `transform2d` wholesale (move/scale/rotate drag).
   * Compositing-only — no dirty flag, no recook (dirty rule 4 extends to
   * transform2d; node-transform-2d.md).
   */
  setNodeTransform: (id: string, transform2d: Transform2D) => void;

  /**
   * A document resize's placement of a LOCKED text or vector layer (layer-overflow.md, Georg
   * 2026-11-21): Rust's `document.set_size` steps its transform, and each node-pinned mask's
   * `attachTransform` it consumes (`attachTransforms`, by mask ref id), so it stays where it was
   * on the page, and the webview follows here. Only rhizome's echo of a resize calls it: it is
   * the one way past `setNodeTransform`'s lock guard, and a transform edit by hand on a locked
   * layer is still refused (by that guard, and by Rust). No dirty flag on the layer: its bake is
   * drawn at the rect it was baked over, inside the new frame. No-op on an active, missing or
   * pixel layer, or when nothing differs.
   */
  keepLockedInPlace: (
    id: string,
    transform2d: Transform2D | undefined,
    attachTransforms: Record<string, Transform2D>,
  ) => void;

  /**
   * Sets `scene.documentSize`. Compositing-only for pixel layers (rule 4). A text or vector
   * layer's raster rect starts from the page (layer-overflow.md), so a real size change marks
   * each unlocked one dirty and it redraws over a rect that holds the new page; a locked one
   * keeps its bake, drawn at the rect it was baked over. Keeping a rotated or scaled one in place
   * is the transform's job, done in the same undo step where the size lands (Rust's
   * `document.set_size`).
   */
  setDocumentSize: (size: [number, number]) => void;

  /**
   * Sets/clears the document background colour (background-colour.md).
   * `null` clears back to `undefined` (today's transparent behaviour).
   * Compositing-only — no dirty flag, no recook (dirty rule 4, same posture
   * as `setDocumentSize`): the compositor reads `scene.background` directly
   * on every composite, so toggling it recomposites for free.
   */
  setBackgroundColor: (color: string | null) => void;

  /**
   * Sets the document background to an image (background-image.md).
   * Compositing-only, same posture as `setBackgroundColor`. Scene state only
   * — the caller decodes the file and hands the bitmap to
   * `scene/backgroundSource.ts` (`set`) BEFORE calling this, so the first
   * recomposite after the scene change already has the pixels. `setBackgroundColor`
   * (none/colour) drops the held bitmap.
   */
  setBackgroundImage: (sourcePath: string, sourceSize: [number, number]) => void;

  /**
   * Writes a pixel node's source (image-source.md) — one mutation, so one undo step.
   * `sourcePath` is stored verbatim; `sourceSize`, when given, becomes the node's own.
   * Under rhizome the app's version of this sends `layer.set_source`, and Rust alone decides
   * the fit (the new `transform2d` and the refitted node-space `attachTransform`s, in
   * `crates/oblique-model/src/lib.rs`); the update coming back calls THIS with `decided`, what
   * Rust chose, so the store changes once. `decided.maskRefs` replaces those mask refs by id.
   * No fit is computed here. Dirties the node at both levels. No-op for a missing,
   * non-pixel or locked node. The caller owns the source bitmap (`scene/replaceSource.ts`).
   */
  setPixelSource: (
    id: string,
    sourcePath: string,
    sourceSize?: [number, number],
    decided?: { transform2d?: Transform2D; maskRefs?: Record<string, MaskRef> },
  ) => void;

  /**
   * Sets the composition note (composition-note.md). An empty string removes
   * the `note` key so saved files stay clean. Compositing-irrelevant — no
   * dirty flag on any node — but a real, undoable, saveable scene edit.
   */
  setNote: (note: string) => void;

  addModifier: (nodeId: string, type: string, defaults: Modifier['params']) => string;
  removeModifier: (nodeId: string, modId: string) => void;
  reorderModifier: (nodeId: string, modId: string, toIndex: number) => void;
  setModifierParam: (
    nodeId: string,
    modId: string,
    key: string,
    value: number | string | boolean,
  ) => void;
  setModifierEnabled: (nodeId: string, modId: string, enabled: boolean) => void;

  /**
   * Attach (or replace) a modifier's *live* vector mask (vector-modifier-
   * masks.md): `maskId` resolves to a new/reused `Scene.maskRefs` entry
   * pointing at `vectorNodeId`, carrying its own feather/expand/invert.
   * Reuses the modifier's existing maskId when present — replacing a mask
   * is the same dirty/recook path as editing it. Returns the mask id.
   */
  setModifierVectorMask: (
    nodeId: string,
    modId: string,
    vectorNodeId: string,
    ref: Omit<VectorMaskRef, 'id' | 'nodeId'>,
  ) => string;
  /**
   * "Mask from layer" (layer-as-driver.md): `maskId` resolves to a new/reused `PixelMaskRef`
   * driven by `driverNodeId`'s cooked raster, with its own channel, levels and invert. Sent
   * again with the same driver and new numbers it is the edit of those. Reuses the modifier's
   * existing maskId when present, like `setModifierVectorMask`. Refused (`undefined`, nothing
   * mutated) for a locked consumer, a driver that isn't a pixel layer, or one that would close
   * a cycle (`driverRefusal`).
   */
  setModifierPixelMask: (
    nodeId: string,
    modId: string,
    driverNodeId: string,
    ref: Omit<PixelMaskRef, 'id' | 'nodeId' | 'kind'>,
  ) => string | undefined;
  /** Detach and delete a modifier's mask (either kind). */
  removeModifierMask: (nodeId: string, modId: string) => void;
  /**
   * "Blur follows a layer" and its kin (Epic 27): `driverNodeId`'s cooked raster sets the op's
   * value of `kind` per pixel. Sent again with the same kind and layer and new numbers it is
   * the edit of those. Refused (`false`, nothing mutated) for a locked consumer, a layer that
   * isn't a pixel layer, or one that would close a cycle (`followRefusal`). The caller checks
   * the op offers `kind`; Rust refuses one that doesn't.
   */
  setModifierDriver: (
    nodeId: string,
    modId: string,
    driverNodeId: string,
    driver: Omit<ModifierDriver, 'nodeId'>,
  ) => boolean;
  /** Takes the driver off a modifier. The layer that was driving stays. */
  removeModifierDriver: (nodeId: string, modId: string) => void;
  /**
   * "Follows layer" (mask-follows-node.md): switches a modifier's mask ref
   * between `'node'` (snapshots the consumer's CURRENT transform2d into
   * `attachTransform`) and `'document'` (clears both fields). One `set`, so one
   * history step, and the consumer is dirtied once. No-op (nothing dirtied)
   * when the modifier has no resolvable mask, the ref is already in `space`,
   * or the consumer is locked.
   */
  setMaskSpace: (nodeId: string, modId: string, space: 'document' | 'node') => void;

  /**
   * "Mask from selection" (marquees-as-vectors.md): converts a marquee into
   * a hidden `VectorNode` (`visible: false`, `output: 'image'`, labelled
   * `Selection (rect|ellipse|lasso)`) and attaches it to the modifier as a
   * live `VectorMaskRef` — composing `addVectorNode` + `setModifierVectorMask`
   * plus the replace-cleanup rule below. Same locked-consumer guard as
   * `setModifierVectorMask` (returns `undefined`,
   * nothing mutated, on a locked target).
   *
   * Replace rule: if the modifier already carried a selection-derived vector
   * mask, the PREVIOUS vector node is deleted in the same call iff (a) its
   * is a selection node (`isSelectionNode`: the selection role, or the legacy
   * `Selection (` label) and (b) no other `maskRefs` entry still
   * points at it after the swap — otherwise it's either user-authored or
   * shared, and neither is ours to remove.
   *
   * One edit: creation + attach + replace-cleanup are a single undo step on
   * rhizome (`mask.from_marquee`), so the caller opens no transaction. It
   * composes the store's own actions, never the ones installed over them.
   */
  applyMarqueeAsVectorMask: (
    nodeId: string,
    modId: string,
    marquee: MarqueeShape,
    params: { featherPx: number; expand: number; invert: boolean },
  ) => { vectorNodeId: string; maskId: string } | undefined;

  /**
   * "Save Selection" (save-selection.md): commits a marquee to a hidden selection `VectorNode`
   * (`role: 'selection'`, `visible: false`, `output: 'image'`, labelled by `selectionLabel`) at
   * the top of the stack, bound to nothing. Returns its id; `undefined` for a marquee that
   * isn't maskable (nothing mutated). Clearing the marquee and selecting the node are the
   * caller's (`saveActiveSelection`). One edit: `selection.save` on rhizome.
   */
  saveMarqueeAsSelection: (marquee: MarqueeShape) => string | undefined;

  markDirty: (nodeId: string, level: 'draft' | 'working') => void;
  clearDirty: (nodeId: string, level: 'draft' | 'working') => void;

  loadScene: (scene: Scene) => void;

  /** Replaces the scene with a fresh empty one (roadmap "New" command). */
  resetScene: () => void;
}

function updateNode(nodes: SceneNode[], id: string, fn: (node: SceneNode) => SceneNode) {
  return nodes.map((n) => (n.id === id ? fn(n) : n));
}

/**
 * The lock-state-machine.md mutation guard, shared by every store action that
 * dirties the cook (modifier add/remove/reorder/param-set/enable-toggle,
 * transform2d changes, path edits, mask apply) — "guard once at the store
 * boundary", not scattered per-callsite in the UI. Compositing-only actions
 * (`setNodeProp`, `reorderNode`) never call this; they stay writable on a
 * locked node per the epic's decision.
 */
function isLocked(nodes: SceneNode[], id: string): boolean {
  return nodes.find((n) => n.id === id)?.state === 'locked';
}

/**
 * Cross-node dirty (vector-modifier-masks.md, shared by `setVectorPaths` and
 * `setVectorFillRule`): any OTHER node carrying a modifier whose `maskId`
 * resolves to a `maskRefs` entry pointing at `vectorNodeId` is dirtied too —
 * its own paths/params didn't change, but the rasterised mask plane it cooks
 * with did.
 */
function dirtyMaskRefConsumers(
  nodes: SceneNode[],
  maskRefs: Scene['maskRefs'],
  vectorNodeId: string,
): SceneNode[] {
  const affectedRefIds = new Set(
    Object.values(maskRefs ?? {})
      .filter((ref) => ref.nodeId === vectorNodeId)
      .map((ref) => ref.id),
  );
  if (affectedRefIds.size === 0) return nodes;
  return nodes.map((n) => {
    if (n.id === vectorNodeId) return n;
    const referencesEditedNode = n.modifiers.some((m) => m.maskId && affectedRefIds.has(m.maskId));
    return referencesEditedNode ? { ...n, dirty: dirtyBoth() } : n;
  });
}

/**
 * Reconciles `Scene.maskRefs` (live vector references, many:1 with a
 * VectorNode allowed) and every node's modifiers' `maskId` in one pass,
 * after any mutation that can orphan one side of that link (deleting a
 * node, a modifier, or a VectorNode a maskRef still points at):
 *
 * 1. Drop `maskRefs` entries no modifier references any more.
 * 2. ALSO drop `maskRefs` entries whose `nodeId` no longer exists —
 *    pruning rather than "keep + warn", because a dangling reference to a
 *    vector node that no longer exists is materially indistinguishable
 *    from no mask at all (the sidecar receives nothing to fill either way),
 *    so silently keeping a broken maskId around is dishonest, not gentle.
 * 3. Clear any modifier's `maskId` that no longer resolves into the
 *    surviving table (this is what actually removes a stale maskId string
 *    from a modifier whose vector-node target was deleted — step 2 alone
 *    only prunes the `maskRefs` table, not the modifier that pointed at it).
 *
 * Returns the same `maskRefs` object reference when nothing was pruned so
 * scene identity is preserved.
 */
function pruneMaskState(
  nodes: SceneNode[],
  maskRefs: Scene['maskRefs'],
): { nodes: SceneNode[]; maskRefs: Scene['maskRefs'] } {
  const nodeIds = new Set(nodes.map((n) => n.id));
  const referenced = new Set<string>();
  for (const node of nodes) {
    for (const modifier of node.modifiers) {
      if (modifier.maskId) referenced.add(modifier.maskId);
    }
  }

  let prunedRefs = maskRefs;
  if (maskRefs) {
    const kept = Object.entries(maskRefs).filter(
      ([id, ref]) => referenced.has(id) && nodeIds.has(ref.nodeId),
    );
    if (kept.length !== Object.keys(maskRefs).length) prunedRefs = Object.fromEntries(kept);
  }

  const clearedNodes = nodes.map((n) => {
    let changed = false;
    const modifiers = n.modifiers.map((m) => {
      let next = m;
      if (next.maskId && !prunedRefs?.[next.maskId]) {
        changed = true;
        const { maskId: _dropped, ...rest } = next;
        next = rest;
      }
      // a driver whose layer is gone (Epic 27) goes with it, as a mask does
      if (next.driver && !nodeIds.has(next.driver.nodeId)) {
        changed = true;
        const { driver: _gone, ...rest } = next;
        next = rest;
      }
      return next;
    });
    // A modifier that lost its mask cooks unmasked from now on: dirty, so the masked cache
    // doesn't keep painting (a locked consumer keeps its bake and its clean flags).
    if (!changed) return n;
    return n.state === 'locked' ? { ...n, modifiers } : { ...n, modifiers, dirty: dirtyBoth() };
  });

  return { nodes: clearedNodes, maskRefs: prunedRefs };
}

function copyPath(path: VectorPath): VectorPath {
  return {
    ...path,
    anchors: path.anchors.map((a) => ({
      ...a,
      point: { ...a.point },
      ...(a.handleIn ? { handleIn: { ...a.handleIn } } : {}),
      ...(a.handleOut ? { handleOut: { ...a.handleOut } } : {}),
    })),
  };
}

/**
 * Builds the independent copy for `duplicateNode`: fresh ids throughout, fresh
 * params/path/font objects, masks re-keyed (same shape `nodeId`, new ref id).
 * Returns the extended `maskRefs` table (or the input untouched when no
 * modifier carried a resolvable mask).
 */
function copyNode(
  original: SceneNode,
  newId: string,
  maskRefs: Scene['maskRefs'],
): { node: SceneNode; maskRefs: Scene['maskRefs'] } {
  let nextRefs = maskRefs;
  const modifiers = original.modifiers.map((m): Modifier => {
    const { maskId, ...rest } = m;
    const copy: Modifier = { ...rest, id: crypto.randomUUID(), params: { ...m.params } };
    const ref = maskId ? maskRefs?.[maskId] : undefined;
    if (ref) {
      // Same `nodeId`: both modifiers mask against one shape; feather/expand/invert stay per-ref.
      const newMaskId = crypto.randomUUID();
      // `attachTransform` (node-pinned refs) is copied verbatim — the copy's
      // local frame is the original's, so its mask travels with it — but as
      // a fresh object so the two refs never share one.
      nextRefs = {
        ...nextRefs,
        [newMaskId]: isPixelMaskRef(ref)
          ? { ...ref, id: newMaskId }
          : {
              ...ref,
              id: newMaskId,
              ...(ref.attachTransform ? { attachTransform: { ...ref.attachTransform } } : {}),
            },
      };
      copy.maskId = newMaskId;
    }
    if (m.driver) copy.driver = { ...m.driver };
    return copy; // a dangling maskId is dropped, as pruneMaskState does
  });

  const base = original.transform2d ?? IDENTITY_TRANSFORM_2D;
  const node: SceneNode = {
    ...original,
    id: newId,
    label: `${original.label} copy`,
    state: 'active', // never 'locked': the bake belongs to the original's id
    modifiers,
    transform2d: {
      ...base,
      x: base.x + DUPLICATE_OFFSET_PX,
      y: base.y + DUPLICATE_OFFSET_PX,
    },
    dirty: dirtyBoth(),
  };
  if (isVectorNode(original)) {
    (node as VectorNode).paths = original.paths.map(copyPath);
  } else if (isTextNode(original)) {
    const text = node as TextNode;
    text.font = { ...original.font };
    text.position = { ...original.position };
    text.stroke = original.stroke ? { ...original.stroke } : null;
  } else if (isPixelNode(original)) {
    (node as PixelNode).sourceSize = [...original.sourceSize];
    // a generator layer's copy draws with a generator of its own: a new child id, its own params
    if (original.generator) {
      (node as PixelNode).generator = {
        ...original.generator,
        id: crypto.randomUUID(),
        params: { ...original.generator.params },
      };
    }
  }
  return { node, maskRefs: nextRefs };
}

/**
 * Live drivers (layer-as-driver.md): a layer whose cook reads a pixel driver's raster is dirty
 * at every level its driver is, through chains of drivers too. Applied to every scene the store
 * writes (the `set` below), so no action has to remember it: an edit to the driver's own stack,
 * a replaced source, an unlock, an undo landing on it, all dirty its consumers in the same
 * mutation. The reverse never happens: nothing here reads a consumer to dirty a driver.
 *
 * A consumer's flag clearing while its driver is still dirty is raised again at once: its
 * cook read a raster that is about to change. Locked consumers are left alone (their bake
 * stands, dirty rule for locks). Returns `scene` itself when nothing changes.
 */
export function withDriverDirty(scene: Scene): Scene {
  const refs = scene.maskRefs ?? {};
  const anyDriver =
    Object.values(refs).some(isPixelMaskRef) ||
    scene.nodes.some((n) => n.modifiers.some((m) => m.driver));
  if (!anyDriver) return scene;
  const getRef = (id: string) => refs[id];
  const dirty = new Map(scene.nodes.map((n) => [n.id, n.dirty]));
  let changed = false;
  // A fixed point over the chains; each pass can only raise flags, so it ends within as many
  // passes as there are layers.
  for (let pass = 0; pass <= scene.nodes.length; pass++) {
    let raised = false;
    for (const n of scene.nodes) {
      if (n.state === 'locked') continue;
      const own = dirty.get(n.id) as SceneNode['dirty'];
      let { draft, working } = own;
      for (const driverId of pixelDriversOf(n, getRef)) {
        const d = dirty.get(driverId);
        if (d?.draft) draft = true;
        if (d?.working) working = true;
      }
      if (draft !== own.draft || working !== own.working) {
        dirty.set(n.id, { draft, working });
        raised = true;
        changed = true;
      }
    }
    if (!raised) break;
  }
  if (!changed) return scene;
  return {
    ...scene,
    nodes: scene.nodes.map((n) => {
      const d = dirty.get(n.id) as SceneNode['dirty'];
      return d === n.dirty ? n : { ...n, dirty: d };
    }),
  };
}

/**
 * `scene.nodes` with `id` placed at `transform2d`. Compositing-only — no dirty flag per dirty
 * rule 4 (see Transform2D's doc comment in scene/types.ts) — with TWO narrow, deliberate
 * exceptions for vector masks (VectorMaskRef's doc comment): (a) the moved node carries a
 * DOCUMENT-pinned mask — it must re-rasterise in its new frame (node-pinned masks,
 * mask-follows-node.md, read their own attachTransform and travel with the pixels: no recook),
 * unless it is locked (a locked node never carries a dirty flag); (b) the moved node IS a vector
 * node some maskRefs entry points at, or a pixel driver — every consumer's mask must
 * re-rasterise at the shape's new composited position (same cross-node dirty as
 * setVectorPaths). Shared by `setNodeTransform` and a resize's `keepLockedInPlace`.
 */
function placeNode(scene: Scene, id: string, transform2d: Transform2D): SceneNode[] {
  const maskRefs = scene.maskRefs ?? {};
  const refsAtMovedNode = new Set(
    Object.values(maskRefs)
      .filter((ref) => ref.nodeId === id)
      .map((ref) => ref.id),
  );
  return scene.nodes.map((n) => {
    if (n.id === id) {
      const hasDocPinnedMask = hasDocumentPinnedMask(n.modifiers, (mid) => maskRefs[mid]);
      return hasDocPinnedMask && n.state !== 'locked'
        ? { ...n, transform2d, dirty: dirtyBoth() }
        : { ...n, transform2d };
    }
    const consumesMovedShape = n.modifiers.some(
      (m) => (m.maskId && refsAtMovedNode.has(m.maskId)) || m.driver?.nodeId === id,
    );
    return consumesMovedShape ? { ...n, dirty: dirtyBoth() } : n;
  });
}

type SetScene = (
  partial:
    | SceneState
    | Partial<SceneState>
    | ((state: SceneState) => SceneState | Partial<SceneState>),
) => void;

// Typed outright: `applyMarqueeAsVectorMask` reaches the store's own initial actions through it,
// and an inferred type would depend on itself.
type SceneStore = UseBoundStore<StoreApi<SceneState>>;

export const useSceneStore: SceneStore = create<SceneState>((rawSet, get) => {
  // Every scene the store writes passes through `withDriverDirty` (layer-as-driver.md).
  const set: SetScene = (partial) =>
    rawSet((state) => {
      const next = typeof partial === 'function' ? partial(state) : partial;
      if (next.scene === undefined || next.scene === state.scene) return next;
      return { ...next, scene: withDriverDirty(next.scene) };
    });
  return {
    scene: makeEmptyScene(),
    bakingNodeIds: new Set<string>(),

    lockNode: async (nodeId, cookFullRes) => {
      if (get().bakingNodeIds.has(nodeId)) return; // already baking — no-op
      const node = get().scene.nodes.find((n) => n.id === nodeId);
      if (!node || node.state === 'locked') return;

      set((s) => ({ bakingNodeIds: new Set(s.bakingNodeIds).add(nodeId) }));
      try {
        // the rect the bake was cooked over travels with it (layer-overflow.md)
        const { bitmap, rect } = await cookFullRes(nodeId);
        cache.set(nodeId, 'baked', bitmap, rect);
        set((s) => ({
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({ ...n, state: 'locked' })),
          },
        }));
      } finally {
        set((s) => {
          const next = new Set(s.bakingNodeIds);
          next.delete(nodeId);
          return { bakingNodeIds: next };
        });
      }
    },

    unlockNode: (nodeId) => {
      set((s) => {
        const target = s.scene.nodes.find((n) => n.id === nodeId);
        if (target?.state !== 'locked') return s;
        cache.clearLevel(nodeId, 'baked');
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              state: 'active',
              dirty: dirtyBoth(),
            })),
          },
        };
      });
    },

    addPixelNode: (partial) => {
      const id = crypto.randomUUID();
      const node: PixelNode = {
        id,
        label: partial.label ?? 'Layer',
        type: 'pixel',
        state: partial.state ?? 'active',
        output: partial.output ?? 'image',
        transform: partial.transform,
        cameraId: partial.cameraId ?? null,
        modifiers: partial.modifiers ?? [],
        visible: partial.visible ?? true,
        blendMode: partial.blendMode ?? 'normal',
        opacity: partial.opacity ?? 1,
        dirty: dirtyBoth(),
        sourcePath: partial.sourcePath,
        sourceSize: partial.sourceSize,
      };
      set((s) => ({ scene: { ...s.scene, nodes: [node, ...s.scene.nodes] } }));
      return id;
    },

    addGeneratorLayer: (op, params, label) => {
      const id = crypto.randomUUID();
      const node: PixelNode = {
        id,
        label: label ?? 'Layer',
        type: 'pixel',
        state: 'active',
        output: 'image',
        cameraId: null,
        modifiers: [],
        visible: true,
        blendMode: 'normal',
        opacity: 1,
        dirty: dirtyBoth(),
        sourcePath: '',
        sourceSize: [...get().scene.documentSize],
        generator: { id: crypto.randomUUID(), op, params: { ...params } },
      };
      set((s) => ({ scene: { ...s.scene, nodes: [node, ...s.scene.nodes] } }));
      return id;
    },

    setGeneratorParam: (nodeId, key, value) => {
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        const node = s.scene.nodes.find((n) => n.id === nodeId);
        if (!node || !isGeneratorNode(node) || node.generator.params[key] === value) return s;
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              generator: {
                ...(n as PixelNode).generator,
                params: { ...(n as PixelNode).generator?.params, [key]: value },
              },
              dirty: dirtyBoth(),
            })),
          },
        };
      });
    },

    addVectorNode: (partial) => {
      const id = crypto.randomUUID();
      const node: VectorNode = {
        id,
        label: partial.label ?? 'Vector',
        type: 'vector',
        state: partial.state ?? 'active',
        output: partial.output ?? 'image',
        transform: partial.transform,
        cameraId: partial.cameraId ?? null,
        modifiers: partial.modifiers ?? [],
        visible: partial.visible ?? true,
        blendMode: partial.blendMode ?? 'normal',
        opacity: partial.opacity ?? 1,
        dirty: dirtyBoth(),
        paths: partial.paths,
        fillRule: partial.fillRule,
        ...(partial.role ? { role: partial.role } : {}),
      };
      set((s) => ({ scene: { ...s.scene, nodes: [node, ...s.scene.nodes] } }));
      return id;
    },

    addTextNode: (partial) => {
      const id = crypto.randomUUID();
      const node: TextNode = {
        id,
        label: partial.label ?? textLabel(partial.content),
        type: 'text',
        state: partial.state ?? 'active',
        output: partial.output ?? 'image',
        transform: partial.transform,
        cameraId: partial.cameraId ?? null,
        modifiers: partial.modifiers ?? [],
        visible: partial.visible ?? true,
        blendMode: partial.blendMode ?? 'normal',
        opacity: partial.opacity ?? 1,
        dirty: dirtyBoth(),
        content: partial.content,
        font: partial.font,
        fontSize: partial.fontSize ?? 72,
        tracking: partial.tracking ?? 0,
        kerning: partial.kerning ?? 100,
        lineHeight: partial.lineHeight ?? 1.2,
        align: partial.align ?? 'left',
        fill: partial.fill === undefined ? '#ffffff' : partial.fill,
        stroke: partial.stroke === undefined ? null : partial.stroke,
        position: partial.position,
      };
      set((s) => ({ scene: { ...s.scene, nodes: [node, ...s.scene.nodes] } }));
      return id;
    },

    setTextProps: (nodeId, patch) => {
      set((s) => {
        const target = s.scene.nodes.find((n) => n.id === nodeId);
        if (target?.type !== 'text') return s;
        if (target.state === 'locked') return s; // guarded (lock-state-machine.md)
        const text = target as TextNode;

        const entries = (Object.entries(patch) as [keyof TextPropPatch, unknown][]).filter(
          ([, value]) => value !== undefined,
        );
        const changed = entries.some(
          ([key, value]) => JSON.stringify(value) !== JSON.stringify(text[key]),
        );
        if (!changed) return s;

        const label =
          patch.content !== undefined && text.label === textLabel(text.content)
            ? textLabel(patch.content)
            : text.label;
        const withOwnDirty = updateNode(s.scene.nodes, nodeId, (n) => ({
          ...(n as TextNode),
          ...Object.fromEntries(entries),
          label,
          dirty: dirtyBoth(),
        }));
        const nodes = dirtyMaskRefConsumers(withOwnDirty, s.scene.maskRefs, nodeId);

        return { scene: { ...s.scene, nodes } };
      });
    },

    convertTextToOutlines: (nodeId, paths) => {
      const before = get().scene;
      const index = before.nodes.findIndex((n) => n.id === nodeId);
      const target = before.nodes[index];
      if (target?.type !== 'text' || target.state === 'locked') return null;

      const newId = crypto.randomUUID();
      set((s) => {
        const text = target;
        const vector: VectorNode = {
          id: newId,
          label: text.label,
          type: 'vector',
          state: 'active',
          output: text.output,
          cameraId: text.cameraId ?? null,
          modifiers: text.modifiers,
          visible: text.visible,
          blendMode: text.blendMode,
          opacity: text.opacity,
          ...(text.transform2d ? { transform2d: text.transform2d } : {}),
          dirty: dirtyBoth(),
          paths,
          fillRule: 'nonzero',
        };
        const replaced = s.scene.nodes.map((n, i) => (i === index ? vector : n));

        let maskRefs = s.scene.maskRefs;
        if (maskRefs && Object.values(maskRefs).some((ref) => ref.nodeId === nodeId)) {
          maskRefs = Object.fromEntries(
            Object.entries(maskRefs).map(([id, ref]) => [
              id,
              ref.nodeId === nodeId ? { ...ref, nodeId: newId } : ref,
            ]),
          );
        }
        const nodes = dirtyMaskRefConsumers(replaced, maskRefs, newId);
        return { scene: { ...s.scene, nodes, ...(maskRefs ? { maskRefs } : {}) } };
      });
      return newId;
    },

    setVectorPaths: (nodeId, paths) => {
      set((s) => {
        const target = s.scene.nodes.find((n) => n.id === nodeId);
        if (target?.type !== 'vector') return s;
        if (target.state === 'locked') return s; // path edits guarded (lock-state-machine.md)

        const withOwnDirty = updateNode(s.scene.nodes, nodeId, (n) => ({
          ...(n as VectorNode),
          paths,
          dirty: dirtyBoth(),
        }));
        const nodes = dirtyMaskRefConsumers(withOwnDirty, s.scene.maskRefs, nodeId);

        return { scene: { ...s.scene, nodes } };
      });
    },

    setVectorFillRule: (nodeId, fillRule) => {
      set((s) => {
        const target = s.scene.nodes.find((n) => n.id === nodeId);
        if (target?.type !== 'vector') return s;
        if (target.state === 'locked') return s; // guarded (lock-state-machine.md)

        const withOwnDirty = updateNode(s.scene.nodes, nodeId, (n) => ({
          ...(n as VectorNode),
          fillRule,
          dirty: dirtyBoth(),
        }));
        const nodes = dirtyMaskRefConsumers(withOwnDirty, s.scene.maskRefs, nodeId);

        return { scene: { ...s.scene, nodes } };
      });
    },

    duplicateNode: (id) => {
      const original = get().scene.nodes.find((n) => n.id === id);
      if (!original) return null;
      const newId = crypto.randomUUID();
      set((s) => {
        const index = s.scene.nodes.findIndex((n) => n.id === id);
        const source = s.scene.nodes[index];
        const { node, maskRefs } = copyNode(source, newId, s.scene.maskRefs);
        const nodes = [...s.scene.nodes];
        nodes.splice(index, 0, node);
        return { scene: { ...s.scene, nodes, ...(maskRefs ? { maskRefs } : {}) } };
      });
      return newId;
    },

    removeNode: (id) => {
      set((s) => {
        const nodes = s.scene.nodes.filter((n) => n.id !== id);
        const pruned = pruneMaskState(nodes, s.scene.maskRefs);
        return {
          scene: { ...s.scene, nodes: pruned.nodes, maskRefs: pruned.maskRefs },
        };
      });
    },

    reorderNode: (id, toIndex) => {
      // Compositing-only mutation — order affects the composite, not any
      // node's own cache, so no dirty flag per dirty rule 4.
      set((s) => {
        const nodes = [...s.scene.nodes];
        const fromIndex = nodes.findIndex((n) => n.id === id);
        if (fromIndex === -1) return s;
        const [node] = nodes.splice(fromIndex, 1);
        nodes.splice(toIndex, 0, node);
        return { scene: { ...s.scene, nodes } };
      });
    },

    setNodeProp: (id, patch) => {
      // Compositing-only mutation (visible/blendMode/opacity/label/output) — no
      // dirty flag per dirty rule 4.
      set((s) => ({
        scene: { ...s.scene, nodes: updateNode(s.scene.nodes, id, (n) => ({ ...n, ...patch })) },
      }));
    },

    setNodeTransform: (id, transform2d) => {
      // Compositing-only, with the two mask exceptions `placeNode` names.
      set((s) => {
        if (isLocked(s.scene.nodes, id)) return s; // guarded (lock-state-machine.md)
        return { scene: { ...s.scene, nodes: placeNode(s.scene, id, transform2d) } };
      });
    },

    keepLockedInPlace: (id, transform2d, attachTransforms) => {
      set((s) => {
        const node = s.scene.nodes.find((n) => n.id === id);
        if (
          node?.state !== 'locked' ||
          (node.type !== 'text' && node.type !== 'vector' && !isGeneratorNode(node))
        ) {
          return s;
        }
        const placed =
          transform2d && JSON.stringify(transform2d) !== JSON.stringify(node.transform2d)
            ? placeNode(s.scene, id, transform2d)
            : s.scene.nodes;
        // only the node-pinned refs this layer consumes take a new snapshot
        const own = new Set(node.modifiers.flatMap((m) => (m.maskId ? [m.maskId] : [])));
        let maskRefs = s.scene.maskRefs;
        for (const [refId, attachTransform] of Object.entries(attachTransforms)) {
          const ref = maskRefs?.[refId];
          if (!ref || !own.has(refId) || !isVectorMaskRef(ref) || ref.space !== 'node') continue;
          if (JSON.stringify(ref.attachTransform) === JSON.stringify(attachTransform)) continue;
          maskRefs = { ...maskRefs, [refId]: { ...ref, attachTransform } };
        }
        if (placed === s.scene.nodes && maskRefs === s.scene.maskRefs) return s;
        return { scene: { ...s.scene, nodes: placed, ...(maskRefs ? { maskRefs } : {}) } };
      });
    },

    setDocumentSize: (size) => {
      set((s) => {
        const [w, h] = s.scene.documentSize;
        const changed = size[0] !== w || size[1] !== h;
        // text and vector layers re-cook at the new page; so does a generator layer, whose
        // `sourceSize` is the page (layer-overflow.md's keep-in-place step is Rust's)
        const nodes = changed
          ? s.scene.nodes.map((n) => {
              if (isGeneratorNode(n)) {
                const sourceSize: [number, number] = [size[0], size[1]];
                // a locked layer's bake stands, so it isn't dirtied, but Rust moved its size too
                return n.state !== 'locked'
                  ? { ...n, sourceSize, dirty: dirtyBoth() }
                  : { ...n, sourceSize };
              }
              return (n.type === 'text' || n.type === 'vector') && n.state !== 'locked'
                ? { ...n, dirty: dirtyBoth() }
                : n;
            })
          : s.scene.nodes;
        return { scene: { ...s.scene, documentSize: size, nodes } };
      });
    },

    setBackgroundColor: (color) => {
      // Choosing none/colour leaves no image to hold (background-image.md).
      backgroundSource.clear();
      set((s) => ({
        scene: {
          ...s.scene,
          background: color === null ? undefined : { type: 'color', color },
        },
      }));
    },

    setBackgroundImage: (sourcePath, sourceSize) => {
      set((s) => ({
        scene: { ...s.scene, background: { type: 'image', sourcePath, sourceSize } },
      }));
    },

    setPixelSource: (id, sourcePath, sourceSize, decided) => {
      set((s) => {
        const node = s.scene.nodes.find((n) => n.id === id);
        if (!node || !isPixelNode(node) || node.state === 'locked') return s;
        const maskRefs = decided?.maskRefs
          ? { ...s.scene.maskRefs, ...decided.maskRefs }
          : s.scene.maskRefs;
        return {
          scene: {
            ...s.scene,
            ...(maskRefs ? { maskRefs } : {}),
            nodes: updateNode(s.scene.nodes, id, (n) => ({
              ...n,
              sourcePath,
              ...(sourceSize ? { sourceSize } : {}),
              ...(decided?.transform2d ? { transform2d: decided.transform2d } : {}),
              dirty: dirtyBoth(),
            })),
          },
        };
      });
    },

    setNote: (note) => {
      set((s) => {
        if (note === (s.scene.note ?? '')) return s;
        const { note: _previous, ...rest } = s.scene;
        return { scene: note === '' ? rest : { ...rest, note } };
      });
    },

    addModifier: (nodeId, type, defaults) => {
      const modId = crypto.randomUUID();
      const modifier: Modifier = { id: modId, type, enabled: true, params: defaults };
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              modifiers: [...n.modifiers, modifier],
              dirty: dirtyBoth(),
            })),
          },
        };
      });
      return modId;
    },

    removeModifier: (nodeId, modId) => {
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        const nodes = updateNode(s.scene.nodes, nodeId, (n) => ({
          ...n,
          modifiers: n.modifiers.filter((m) => m.id !== modId),
          dirty: dirtyBoth(),
        }));
        const pruned = pruneMaskState(nodes, s.scene.maskRefs);
        return {
          scene: { ...s.scene, nodes: pruned.nodes, maskRefs: pruned.maskRefs },
        };
      });
    },

    reorderModifier: (nodeId, modId, toIndex) => {
      // Unlike node reorder, modifier order changes the pixel result —
      // dirty per dirty rule 4.
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => {
              const modifiers = [...n.modifiers];
              const fromIndex = modifiers.findIndex((m) => m.id === modId);
              if (fromIndex === -1) return n;
              const [modifier] = modifiers.splice(fromIndex, 1);
              modifiers.splice(toIndex, 0, modifier);
              return { ...n, modifiers, dirty: dirtyBoth() };
            }),
          },
        };
      });
    },

    setModifierParam: (nodeId, modId, key, value) => {
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              modifiers: n.modifiers.map((m) =>
                m.id === modId ? { ...m, params: { ...m.params, [key]: value } } : m,
              ),
              dirty: dirtyBoth(),
            })),
          },
        };
      });
    },

    setModifierEnabled: (nodeId, modId, enabled) => {
      // Toggling a modifier changes the pixel result — dirty per dirty rule 4.
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              modifiers: n.modifiers.map((m) => (m.id === modId ? { ...m, enabled } : m)),
              dirty: dirtyBoth(),
            })),
          },
        };
      });
    },

    setModifierVectorMask: (nodeId, modId, vectorNodeId, ref) => {
      // Reuse the existing maskId if the modifier already has one — a
      // replace IS an edit, and keeping the id stable means undo restores
      // land on the same entry. Dirty per rule 4: masking changes the pixel
      // result exactly like a param edit.
      // A first mask takes the modifier's own id: one mask per modifier, so it is unique, and
      // Rust's `mask.attach` picks the same (oblique-model/src/lib.rs `mask_ref_id`), so the id needs
      // no round trip.
      const existing = get()
        .scene.nodes.find((n) => n.id === nodeId)
        ?.modifiers.find((m) => m.id === modId)?.maskId;
      const maskId = existing ?? modId;
      set((s) => {
        // Guarded on the CONSUMER's lock state (lock-state-machine.md) — the
        // referenced vector node's own lock state is irrelevant here, mirrors
        // every other guard being keyed on the mutated node's target id.
        if (isLocked(s.scene.nodes, nodeId)) return s;
        return {
          scene: {
            ...s.scene,
            maskRefs: {
              ...s.scene.maskRefs,
              [maskId]: { id: maskId, nodeId: vectorNodeId, ...ref },
            },
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              modifiers: n.modifiers.map((m) => (m.id === modId ? { ...m, maskId } : m)),
              dirty: dirtyBoth(),
            })),
          },
        };
      });
      return maskId;
    },

    setModifierPixelMask: (nodeId, modId, driverNodeId, ref) => {
      const scene = get().scene;
      const consumer = scene.nodes.find((n) => n.id === nodeId);
      const modifier = consumer?.modifiers.find((m) => m.id === modId);
      if (!consumer || !modifier || consumer.state === 'locked') return undefined;
      const refusal = driverRefusal(
        nodeId,
        driverNodeId,
        (id) => scene.nodes.find((n) => n.id === id),
        (id) => scene.maskRefs?.[id],
      );
      if (refusal) return undefined;
      // the id rule `setModifierVectorMask` and Rust's `mask_ref_id` share
      const maskId = modifier.maskId ?? modId;
      const next: PixelMaskRef = {
        id: maskId,
        kind: 'pixel',
        nodeId: driverNodeId,
        channel: ref.channel,
        low: ref.low,
        high: ref.high,
        invert: ref.invert,
      };
      set((s) => ({
        scene: {
          ...s.scene,
          maskRefs: { ...s.scene.maskRefs, [maskId]: next },
          nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
            ...n,
            modifiers: n.modifiers.map((m) => (m.id === modId ? { ...m, maskId } : m)),
            dirty: dirtyBoth(),
          })),
        },
      }));
      return maskId;
    },

    removeModifierMask: (nodeId, modId) => {
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        const nodes = updateNode(s.scene.nodes, nodeId, (n) => ({
          ...n,
          modifiers: n.modifiers.map((m) => {
            if (m.id !== modId) return m;
            const { maskId: _dropped, ...rest } = m;
            return rest;
          }),
          dirty: dirtyBoth(),
        }));
        const pruned = pruneMaskState(nodes, s.scene.maskRefs);
        return {
          scene: { ...s.scene, nodes: pruned.nodes, maskRefs: pruned.maskRefs },
        };
      });
    },

    setModifierDriver: (nodeId, modId, driverNodeId, driver) => {
      const scene = get().scene;
      const consumer = scene.nodes.find((n) => n.id === nodeId);
      const modifier = consumer?.modifiers.find((m) => m.id === modId);
      if (!consumer || !modifier || consumer.state === 'locked') return false;
      const refusal = followRefusal(
        nodeId,
        driverNodeId,
        (id) => scene.nodes.find((n) => n.id === id),
        (id) => scene.maskRefs?.[id],
      );
      if (refusal) return false;
      const next: ModifierDriver = {
        kind: driver.kind,
        nodeId: driverNodeId,
        channel: driver.channel,
        low: driver.low,
        high: driver.high,
        invert: driver.invert,
      };
      set((s) => ({
        scene: {
          ...s.scene,
          nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
            ...n,
            modifiers: n.modifiers.map((m) => (m.id === modId ? { ...m, driver: next } : m)),
            dirty: dirtyBoth(),
          })),
        },
      }));
      return true;
    },

    removeModifierDriver: (nodeId, modId) => {
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        const has = s.scene.nodes
          .find((n) => n.id === nodeId)
          ?.modifiers.some((m) => m.id === modId && m.driver);
        if (!has) return s;
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              modifiers: n.modifiers.map((m) => {
                if (m.id !== modId) return m;
                const { driver: _dropped, ...rest } = m;
                return rest;
              }),
              dirty: dirtyBoth(),
            })),
          },
        };
      });
    },

    setMaskSpace: (nodeId, modId, space) => {
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        const consumer = s.scene.nodes.find((n) => n.id === nodeId);
        const maskId = consumer?.modifiers.find((m) => m.id === modId)?.maskId;
        const ref = maskId ? s.scene.maskRefs?.[maskId] : undefined;
        // a pixel driver is always document-space (layer-as-driver.md): nothing to switch
        if (!consumer || !maskId || !ref || isPixelMaskRef(ref)) return s;
        if ((ref.space ?? 'document') === space) return s;

        const { space: _space, attachTransform: _attach, ...base } = ref;
        const next: VectorMaskRef =
          space === 'node'
            ? {
                ...base,
                space: 'node',
                attachTransform: { ...(consumer.transform2d ?? IDENTITY_TRANSFORM_2D) },
              }
            : base;
        return {
          scene: {
            ...s.scene,
            maskRefs: { ...s.scene.maskRefs, [maskId]: next },
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({ ...n, dirty: dirtyBoth() })),
          },
        };
      });
    },

    applyMarqueeAsVectorMask: (nodeId, modId, marquee, params) => {
      if (isLocked(get().scene.nodes, nodeId)) return undefined;

      // Snapshot what the modifier's mask pointed at BEFORE this call, so the
      // replace-cleanup rule below can tell whether a previously-converted
      // selection node is now orphaned.
      const existingMaskId = get()
        .scene.nodes.find((n) => n.id === nodeId)
        ?.modifiers.find((m) => m.id === modId)?.maskId;
      const previousVectorNodeId = existingMaskId
        ? get().scene.maskRefs?.[existingMaskId]?.nodeId
        : undefined;

      // The label rule (a `polygons` marquee's own label, or `Selection (kind)`) is
      // `selectionLabel`'s.
      const label = selectionLabel(marquee);
      // The store's own actions, not whatever is installed over them: on rhizome the installed
      // `addVectorNode`, `setModifierVectorMask` and `removeNode` each send a command of their
      // own, and this is one edit that `rhizome.ts` sends as one `mask.from_marquee`.
      const own = useSceneStore.getInitialState();
      const vectorNodeId = own.addVectorNode({
        paths: marqueeToVectorPaths(marquee),
        // evenodd, not nonzero: only `polygons` marquees can carry holes
        // (colour-range-select.md) and `trace.py` is winding-agnostic, so
        // evenodd is the only rule that reliably cuts them — see
        // `fillRuleForMarquee`'s own comment in `scene/marquee.ts`.
        fillRule: fillRuleForMarquee(marquee),
        label,
        visible: false,
        output: 'image',
        role: 'selection',
      });

      // Node-pinned by default (mask-follows-node.md): a selection made on the
      // image belongs to the image, so snapshot the consumer's transform now.
      const consumerTransform = get().scene.nodes.find((n) => n.id === nodeId)?.transform2d;
      const maskId = own.setModifierVectorMask(nodeId, modId, vectorNodeId, {
        featherPx: params.featherPx,
        expand: params.expand,
        invert: params.invert,
        space: 'node',
        attachTransform: { ...(consumerTransform ?? IDENTITY_TRANSFORM_2D) },
      });

      if (previousVectorNodeId && previousVectorNodeId !== vectorNodeId) {
        const s = get();
        const previousNode = s.scene.nodes.find((n) => n.id === previousVectorNodeId);
        const stillReferenced = Object.values(s.scene.maskRefs ?? {}).some(
          (ref) => ref.nodeId === previousVectorNodeId,
        );
        if (previousNode && isSelectionNode(previousNode) && !stillReferenced) {
          own.removeNode(previousVectorNodeId);
        }
      }

      return { vectorNodeId, maskId };
    },

    saveMarqueeAsSelection: (marquee) => {
      if (!isMaskableMarquee(marquee)) return undefined;
      // The store's own addVectorNode, not the one installed over it: on rhizome that would
      // send a `layer.add` of its own, and this is one edit that `rhizome.ts` sends as one
      // `selection.save`.
      return useSceneStore.getInitialState().addVectorNode({
        paths: marqueeToVectorPaths(marquee),
        fillRule: fillRuleForMarquee(marquee),
        label: selectionLabel(marquee),
        visible: false,
        output: 'image',
        role: 'selection',
      });
    },

    markDirty: (nodeId, level) => {
      set((s) => ({
        scene: {
          ...s.scene,
          nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
            ...n,
            // Rule 1: dirtying draft also dirties working.
            // Rule 2: dirtying working touches only working.
            dirty:
              level === 'draft' ? { draft: true, working: true } : { ...n.dirty, working: true },
          })),
        },
      }));
    },

    clearDirty: (nodeId, level) => {
      set((s) => ({
        scene: {
          ...s.scene,
          nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
            ...n,
            dirty: { ...n.dirty, [level]: false },
          })),
        },
      }));
    },

    loadScene: (scene) => {
      // Verbatim — no dirty rewrite. Recook-on-load is the persistence
      // story's job (deferred: project-persistence.md).
      set({ scene });
      // A marquee is transient editing state over the OLD scene; carrying it
      // across a whole-scene swap leaves a selection floating over nothing
      // (Georg, 2026-09-10: Cmd+N mid colour-select). The canvas tool stores
      // clear themselves when their target node disappears (selectShared/
      // clearWhenTargetGone.ts); the marquee store lives here, so this is
      // the one place that can clear it without scene/ importing canvas/.
      useMarqueeStateStore.getState().clear();
    },

    resetScene: () => {
      set({ scene: makeEmptyScene() });
      useMarqueeStateStore.getState().clear();
    },
  };
});
