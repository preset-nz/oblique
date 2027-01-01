import { create, type StoreApi, type UseBoundStore } from 'zustand';
import * as backgroundSource from './backgroundSource';
import type * as cache from './cache';
import {
  fillRuleForMarquee,
  isMaskableMarquee,
  type MarqueeShape,
  marqueeToVectorPaths,
  selectionLabel,
  useMarqueeStateStore,
} from './marquee';
import { driverRefusal, followRefusal } from './maskInputs';
import {
  type BlendMode,
  IDENTITY_TRANSFORM_2D,
  isGeneratorNode,
  isPixelMaskRef,
  isPixelNode,
  isScriptNode,
  isSelectionNode,
  isTextNode,
  isVectorMaskRef,
  isVectorNode,
  type MaskRef,
  type Modifier,
  type ModifierDriver,
  type NodeOutput,
  type OpGenerator,
  type PixelMaskRef,
  type PixelNode,
  type Scene,
  type SceneNode,
  type ScriptGenerator,
  type ScriptSprite,
  type ScriptValueKey,
  type TextNode,
  type Transform2D,
  type VectorMaskRef,
  type VectorNode,
  type VectorPath,
} from './types';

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

/** One layer's new placement, for `setNodeTransforms`. */
export interface TransformMove {
  id: string;
  transform2d: Transform2D;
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
  addGeneratorLayer: (op: string, params: OpGenerator['params'], label?: string) => string;

  /**
   * Layer > Add > Script (sketchbook story 1): a page-sized layer whose source is the Python file
   * `file` (as typed: absolute, or relative to the saved document), on top of the stack. It
   * stores no control value: the controls are described by Rust from the file, and only what is
   * changed is stored. Returns the new node id.
   */
  addScriptLayer: (file: string, label?: string) => string;

  /**
   * Sets one of a script layer's own values: its `params` (the whole list, so a drag is one undo
   * step), `seed`, `units`, `colour` or `lineWidth`. No-op on a missing, non-script or locked layer.
   */
  setScriptValue: <K extends ScriptValueKey>(
    nodeId: string,
    key: K,
    value: ScriptGenerator[K],
  ) => void;

  /**
   * Points a script layer at another Python file, as typed (absolute, or relative to the saved
   * document; never trimmed or resolved). No-op on a missing, non-script or locked layer, and for
   * the file it already has. The rest of the layer, and its `params`, stay.
   */
  setScriptFile: (nodeId: string, file: string) => void;

  /**
   * Adds one of the layer's own sprites (sketchbook story 2): another pixel layer's cooked
   * pixels, or a picture file as typed. It takes the next sprite number. Refused (no-op) for a
   * locked or non-script layer, a layer that is the script's own or reads it (a cycle), and one
   * already in the set. Rust holds the same checks and names the reason.
   */
  addScriptSprite: (nodeId: string, source: { layer: string } | { file: string }) => void;
  /** Removes the sprite at `index` of the script's own sprites (the later ones renumber). */
  removeScriptSprite: (nodeId: string, index: number) => void;
  /** Moves the sprite at `index` to `to` (clamped): sprite numbers follow the order. */
  moveScriptSprite: (nodeId: string, index: number, to: number) => void;
  /**
   * The script's sprites as Rust holds them. The update brings them to the store; nothing else
   * calls it.
   */
  setScriptSprites: (nodeId: string, sprites: ScriptSprite[]) => void;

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
   * `addVectorNode`. Defaults per text-node-model.md.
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
   * repointed to the new id. One `set()`, so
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
   * undo step per edit with no `beginTransaction` needed. No-op on a non-vector
   * node id. Rust's cook loop sees what a mask over this shape needs.
   */
  setVectorPaths: (nodeId: string, paths: VectorPath[]) => void;

  /**
   * Sets a vector node's `fillRule` (vectors-tab.md's node-level control).
   * The fill rule changes how overlapping/self-intersecting paths rasterise.
   * No-op on a non-vector node id.
   */
  setVectorFillRule: (nodeId: string, fillRule: VectorNode['fillRule']) => void;

  /**
   * Bakes the node full-res once and freezes it (lock-state-machine.md): one
   * undoable scene change (`state: 'locked'`), committed only after
   * `cookFullRes` resolves. `cookFullRes` is caller-injected rather than
   * imported here, so `scene/` never imports `app/` (architecture's "scene is the
   * bottom" rule); the layer list passes `cookLayerFull`, which asks Rust's
   * cook loop for the bake. While the cook is in flight the node id sits in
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
   * cache slot dropped. Synchronous, undoable like any other mutation. No-op on an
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
   * Several layers placed at once, one undo step with or without a gesture: a move with more
   * than one layer picked (layer-groups.md, slice 1). A locked layer among them refuses all.
   */
  setNodeTransforms: (moves: readonly TransformMove[]) => void;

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
   * layer's raster rect starts from the page (layer-overflow.md), so a real size change redraws
   * each unlocked one over a rect that holds the new page (Rust's cook); a locked one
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
   * history step. No-op when the modifier has no resolvable mask, the ref is already in `space`,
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
    // A modifier that lost its mask cooks unmasked from now on.
    if (!changed) return n;
    return { ...n, modifiers };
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
    // in place, on top of the original (triage 14): the original's own placement, as a fresh object
    transform2d: { ...base },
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
    if (isScriptNode(original)) {
      (node as PixelNode).generator = {
        ...original.generator,
        id: crypto.randomUUID(),
        params: original.generator.params.map((p) => ({ ...p })),
      };
    } else if (isGeneratorNode(original)) {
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
 * `scene.nodes` with `id` placed at `transform2d`. Compositing-only (see Transform2D's doc
 * comment in scene/types.ts); Rust's preview re-rasterises a mask that follows the move.
 * Shared by `setNodeTransform` and a resize's `keepLockedInPlace`.
 */
function placeNode(scene: Scene, id: string, transform2d: Transform2D): SceneNode[] {
  return scene.nodes.map((n) => (n.id === id ? { ...n, transform2d } : n));
}

// Typed outright: `applyMarqueeAsVectorMask` reaches the store's own initial actions through it,
// and an inferred type would depend on itself.
type SceneStore = UseBoundStore<StoreApi<SceneState>>;

export const useSceneStore: SceneStore = create<SceneState>((rawSet, get) => {
  const set = rawSet;
  return {
    scene: makeEmptyScene(),
    bakingNodeIds: new Set<string>(),

    lockNode: async (nodeId, cookFullRes) => {
      if (get().bakingNodeIds.has(nodeId)) return; // already baking — no-op
      const node = get().scene.nodes.find((n) => n.id === nodeId);
      if (!node || node.state === 'locked') return;

      set((s) => ({ bakingNodeIds: new Set(s.bakingNodeIds).add(nodeId) }));
      try {
        // The full cook proves the layer bakes, and leaves its bitmap with Rust's cook loop
        // (`last_full`), which makes it the bake once the lock commits. The webview keeps none.
        const { bitmap } = await cookFullRes(nodeId);
        (bitmap as cache.Closable).close?.();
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
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              state: 'active',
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
        sourcePath: '',
        sourceSize: [...get().scene.documentSize],
        generator: { id: crypto.randomUUID(), op, params: { ...params } },
      };
      set((s) => ({ scene: { ...s.scene, nodes: [node, ...s.scene.nodes] } }));
      return id;
    },

    addScriptLayer: (file, label) => {
      const id = crypto.randomUUID();
      const node: PixelNode = {
        id,
        label: label ?? 'Script',
        type: 'pixel',
        state: 'active',
        output: 'image',
        cameraId: null,
        modifiers: [],
        visible: true,
        blendMode: 'normal',
        opacity: 1,
        sourcePath: '',
        sourceSize: [...get().scene.documentSize],
        generator: {
          kind: 'script',
          id: crypto.randomUUID(),
          file,
          params: [],
          sprites: [],
        },
      };
      set((s) => ({ scene: { ...s.scene, nodes: [node, ...s.scene.nodes] } }));
      return id;
    },

    setScriptValue: (nodeId, key, value) => {
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        const node = s.scene.nodes.find((n) => n.id === nodeId);
        if (
          !node ||
          !isScriptNode(node) ||
          JSON.stringify(node.generator[key]) === JSON.stringify(value)
        ) {
          return s;
        }
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              generator: { ...(n as PixelNode).generator, [key]: value } as ScriptGenerator,
            })),
          },
        };
      });
    },

    setScriptFile: (nodeId, file) => {
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        const node = s.scene.nodes.find((n) => n.id === nodeId);
        if (!node || !isScriptNode(node) || node.generator.file === file) return s;
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              generator: { ...(n as PixelNode).generator, file } as ScriptGenerator,
            })),
          },
        };
      });
    },

    addScriptSprite: (nodeId, source) => {
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s; // guarded (lock-state-machine.md)
        const node = s.scene.nodes.find((n) => n.id === nodeId);
        if (!node || !isScriptNode(node)) return s;
        const layer = 'layer' in source ? s.scene.nodes.find((n) => n.id === source.layer) : null;
        if ('layer' in source && (!layer || !isPixelNode(layer) || layer.id === nodeId)) return s;
        const dup = node.generator.sprites.some((sp) =>
          'layer' in source ? sp.layer === source.layer : sp.file === source.file,
        );
        if (dup) return s;
        const sprite: ScriptSprite =
          'layer' in source
            ? { id: crypto.randomUUID(), name: layer?.label ?? '', layer: source.layer }
            : {
                id: crypto.randomUUID(),
                name: source.file.slice(source.file.lastIndexOf('/') + 1),
                file: source.file,
              };
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              generator: {
                ...(n as PixelNode).generator,
                sprites: [...node.generator.sprites, sprite],
              } as ScriptGenerator,
            })),
          },
        };
      });
    },

    removeScriptSprite: (nodeId, index) => {
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s;
        const node = s.scene.nodes.find((n) => n.id === nodeId);
        if (!node || !isScriptNode(node) || !node.generator.sprites[index]) return s;
        const sprites = node.generator.sprites.filter((_, i) => i !== index);
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              generator: { ...(n as PixelNode).generator, sprites } as ScriptGenerator,
            })),
          },
        };
      });
    },

    moveScriptSprite: (nodeId, index, to) => {
      set((s) => {
        if (isLocked(s.scene.nodes, nodeId)) return s;
        const node = s.scene.nodes.find((n) => n.id === nodeId);
        if (!node || !isScriptNode(node) || !node.generator.sprites[index]) return s;
        const sprites = [...node.generator.sprites];
        const [moved] = sprites.splice(index, 1);
        sprites.splice(Math.min(Math.max(to, 0), sprites.length), 0, moved);
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              generator: { ...(n as PixelNode).generator, sprites } as ScriptGenerator,
            })),
          },
        };
      });
    },

    setScriptSprites: (nodeId, sprites) => {
      set((s) => {
        const node = s.scene.nodes.find((n) => n.id === nodeId);
        if (!node || !isScriptNode(node)) return s;
        if (JSON.stringify(node.generator.sprites) === JSON.stringify(sprites)) return s;
        return {
          scene: {
            ...s.scene,
            nodes: updateNode(s.scene.nodes, nodeId, (n) => ({
              ...n,
              generator: { ...(n as PixelNode).generator, sprites } as ScriptGenerator,
            })),
          },
        };
      });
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
        const nodes = updateNode(s.scene.nodes, nodeId, (n) => ({
          ...(n as TextNode),
          ...Object.fromEntries(entries),
          label,
        }));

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
        const nodes = replaced;
        return { scene: { ...s.scene, nodes, ...(maskRefs ? { maskRefs } : {}) } };
      });
      return newId;
    },

    setVectorPaths: (nodeId, paths) => {
      set((s) => {
        const target = s.scene.nodes.find((n) => n.id === nodeId);
        if (target?.type !== 'vector') return s;
        if (target.state === 'locked') return s; // path edits guarded (lock-state-machine.md)

        const nodes = updateNode(s.scene.nodes, nodeId, (n) => ({
          ...(n as VectorNode),
          paths,
        }));

        return { scene: { ...s.scene, nodes } };
      });
    },

    setVectorFillRule: (nodeId, fillRule) => {
      set((s) => {
        const target = s.scene.nodes.find((n) => n.id === nodeId);
        if (target?.type !== 'vector') return s;
        if (target.state === 'locked') return s; // guarded (lock-state-machine.md)

        const nodes = updateNode(s.scene.nodes, nodeId, (n) => ({
          ...(n as VectorNode),
          fillRule,
        }));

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

    setNodeTransforms: (moves) => {
      set((s) => {
        if (moves.some((m) => isLocked(s.scene.nodes, m.id))) return s;
        let scene = s.scene;
        for (const m of moves) scene = { ...scene, nodes: placeNode(scene, m.id, m.transform2d) };
        return { scene };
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
        // a generator layer's `sourceSize` is the page (layer-overflow.md's keep-in-place step
        // is Rust's)
        const nodes = changed
          ? s.scene.nodes.map((n) =>
              isGeneratorNode(n) ? { ...n, sourceSize: [size[0], size[1]] as [number, number] } : n,
            )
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
              return { ...n, modifiers };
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

    loadScene: (scene) => {
      // Verbatim.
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
