import type { FontRef } from '@/fonts/types';

export type Resolution = 'draft' | 'working' | 'baked';
export type NodeType = 'pixel' | 'vector' | 'text' | 'mesh' | 'splat';
export type NodeState = 'active' | 'locked';
export type NodeOutput = 'image' | 'mask' | 'transform' | 'data';
export type BlendMode =
  | 'normal'
  | 'multiply'
  | 'screen'
  | 'overlay'
  | 'darken'
  | 'lighten'
  | 'difference';

export interface Modifier {
  id: string;
  type: string; // op name from sidecar list_ops
  enabled: boolean;
  params: Record<string, number | string | boolean>;
  maskId?: string; // resolves against Scene.maskRefs (vector-modifier-masks.md); per-MODIFIER scope, deliberately not per-node
  /**
   * A layer that sets one of the op's values per pixel (Epic 27, blur-radius.md): "Blur follows a
   * layer". Held on the modifier itself, not in `maskRefs`: a modifier has at most one, and it
   * may sit beside a mask. See `ModifierDriver`.
   */
  driver?: ModifierDriver;
}

/**
 * A modifier mask that stays *live* against a VectorNode's current paths
 * (vector-modifier-masks.md) — the epic's "editable forever" half.
 *
 * `featherPx`/`expand`/`invert` live HERE, not on the `VectorNode` — the
 * story's explicit call: the reference decides how soft/expanded/inverted
 * the mask reads, the node just supplies geometry. That is also what makes
 * reuse free: many `VectorMaskRef` entries (one per modifier that wants its
 * own feather/invert) can point at the same `nodeId`.
 *
 * Vector masks are DOCUMENT-PINNED by default (Georg's call, 2026-07-06
 * dogfood): the mask reads where the shape sits in the document. The
 * rasteriser maps document space into the consumer's local buffer through
 * the consumer's CURRENT transform2d at cook time (cook.ts passes it), so
 * moving the consumer re-rasterises the mask in its new frame — a
 * deliberate, narrow exception to the "transform2d never recooks" rule
 * (dirty rule 4), scoped to nodes with a document-pinned mask
 * (`store.ts`'s `setNodeTransform`).
 *
 * `space: 'node'` is the second mode (features/05-selection/
 * mask-follows-node.md): the shape is bound to the consumer's frame as it
 * was at attach time. `attachTransform` is a snapshot DECLARED on the
 * reference (never inferred from history), the rasteriser inverts it
 * instead of the consumer's current transform, so moving the consumer
 * carries the mask with the pixels and never recooks.
 */
export interface VectorMaskRef {
  id: string;
  /** Absent on a vector ref (and in every file from before pixel drivers); see `PixelMaskRef`. */
  kind?: never;
  nodeId: string; // a VectorNode's or TextNode's id (Epic 20)
  featherPx: number;
  expand: number;
  invert: boolean;
  /**
   * Frame the mask geometry is read in. `'document'` (absent = the original
   * behaviour): the shape sits where it is on the page. `'node'`: bound to
   * the consumer's frame at attach time via `attachTransform`.
   */
  space?: 'document' | 'node';
  /** The consumer's `transform2d` snapshot taken when this ref was created or switched to `'node'`. Present iff `space === 'node'`. */
  attachTransform?: Transform2D;
}

/**
 * A modifier mask driven by a pixel layer (Epic 17 story 6, layer-as-driver.md): the driver's
 * COOKED raster (its own stack applied) becomes the single-channel mask plane `cook` already
 * takes. Live: editing the driver's stack or moving it recooks the consumer, never the
 * reverse, and the scheduler cooks a driver before its consumer.
 *
 * `kind: 'pixel'` tells it from a `VectorMaskRef`, which has no `kind` (so vector refs and
 * every file from before this story stay as they were). Always document-space: the driver's
 * pixels are sampled where it sits on the page, through both layers' `transform2d`.
 *
 * `channel`: Rec. 709 luminance (the `desaturate` weights, on the stored sRGB bytes) or alpha.
 * `low`/`high`: the channel levels (0..1) that map to mask 0 and 1, linear between; `invert`
 * flips the result afterwards.
 */
export interface PixelMaskRef {
  id: string;
  kind: 'pixel';
  nodeId: string; // a PixelNode's id
  channel: 'luminance' | 'alpha';
  low: number;
  high: number;
  invert: boolean;
  // The shape-only fields, absent here, so code that reads them off either kind still checks.
  featherPx?: never;
  expand?: never;
  space?: never;
  attachTransform?: never;
}

/**
 * A modifier's driver (Epic 27): the layer `nodeId`'s cooked raster, read as `channel` through
 * `low` and `high` and then inverted or not, the same reading as a `PixelMaskRef`'s. `kind`
 * names which of the op's drivers it is (`OpDescriptor.drivers`, `radius` for Gaussian Blur).
 * Always document-space, like a pixel mask.
 */
export type ModifierDriver = Pick<
  PixelMaskRef,
  'nodeId' | 'channel' | 'low' | 'high' | 'invert'
> & {
  kind: string;
};

/** What `Modifier.maskId` resolves to: a shape (vector or text layer) or a pixel layer. */
export type MaskRef = VectorMaskRef | PixelMaskRef;

export function isPixelMaskRef(ref: MaskRef | undefined): ref is PixelMaskRef {
  return ref?.kind === 'pixel';
}

export function isVectorMaskRef(ref: MaskRef | undefined): ref is VectorMaskRef {
  return ref !== undefined && !isPixelMaskRef(ref);
}

/**
 * Uniform 2D node transform (Epic 05, node-transform-2d.md, locked
 * 2026-07-04) — move/scale/rotate, identical across every node type.
 * Applied by the compositor at draw time only: compositing-only, never
 * dirties, never recooks (dirty rule 4 extends to it). `x`/`y` are
 * document-space (full/BAKED resolution) pixels — a translation added on
 * top of the node's default draw-at-origin position, not an absolute
 * canvas position. `rotation` is radians, applied around the node's own
 * centre. Distinct from the 3D `transform: mat4` field below (camera/world
 * space, Milestone B) — different field, no interaction between them.
 */
export interface Transform2D {
  x: number;
  y: number;
  scaleX: number;
  scaleY: number;
  rotation: number; // radians
}

export const IDENTITY_TRANSFORM_2D: Transform2D = {
  x: 0,
  y: 0,
  scaleX: 1,
  scaleY: 1,
  rotation: 0,
};

export interface SceneNode {
  id: string;
  label: string;
  type: NodeType;
  state: NodeState;
  output: NodeOutput;
  transform?: number[]; // mat4, 3D nodes only (Milestone B)
  transform2d?: Transform2D; // optional, identity when absent — see Transform2D above
  cameraId?: string | null;
  modifiers: Modifier[];
  visible: boolean;
  blendMode: BlendMode;
  opacity: number; // 0-1
  // NOTE: caches are NOT here — see cache.ts. Scene stays JSON-serialisable.
}

/**
 * A generator layer's source (Epic 30): an op that draws the page instead of a file. It is a
 * child of the layer in the tree, but not one of its `modifiers`: the cook runs it first, on a
 * transparent page, and the modifiers act on what it drew. Params as a modifier's are.
 */
export interface OpGenerator {
  kind?: 'op';
  id: string;
  op: string; // op name from sidecar list_ops, category `generate`
  params: Record<string, number | string | boolean>;
}

/** One stored script param: its name and exactly one of the value fields. Only values are stored; the schema comes from describing the file. */
export interface ScriptParam {
  name: string;
  number?: number;
  flag?: boolean;
  choice?: string;
  colour?: [number, number, number, number];
}

/**
 * A script generator (sketchbook story 1): a Python file that places points and lines, which Rust
 * draws. `file` is as typed, relative to the saved document like `sourcePath`. The webview never
 * runs or describes a script: Rust owns both.
 */
export interface ScriptGenerator {
  kind: 'script';
  id: string;
  file: string;
  params: ScriptParam[];
  /** These four are absent until set, and used only when the script declares them; until one is
   * stored, the script's own default applies. */
  seed?: number;
  units?: 'mm' | 'px' | 'unit';
  colour?: [number, number, number, number];
  lineWidth?: number;
  /** The gradient a point's `value` is read through when it has no colour (stops by position). */
  palette: PaletteStop[];
  /** The layer's own sprites, in set order: sprite numbers 4 and up (0 to 3 are built in). */
  sprites: ScriptSprite[];
}

/** One stop of a script layer's palette: `at` is 0 to 1, `colour` is r, g, b, a (alpha unused). */
export interface PaletteStop {
  at: number;
  colour: [number, number, number, number];
}

/** One of a script layer's own sprites: another layer's cooked pixels, or a picture file. */
export interface ScriptSprite {
  /** The sprite node's own name: stable for the entry, whatever it points at. */
  id: string;
  /** What the row shows: the layer's label, or the file's name, as stored when it was added. */
  name: string;
  /** The pixel layer it draws, by node id. */
  layer?: string;
  /** The picture file, as typed. */
  file?: string;
}

/** The sprites a script draws before its own: Dot, Streak, Ring, Puff (sprite numbers 0 to 3). */
export const BUILTIN_SPRITES = ['Dot', 'Streak', 'Ring', 'Puff'] as const;

/** The script node's own values, the ones `values.set` writes. */
export type ScriptValueKey = 'params' | 'seed' | 'units' | 'colour' | 'lineWidth' | 'palette';

/** Black at 0 to white at 1: what a script has until its palette is edited. */
export const DEFAULT_PALETTE: PaletteStop[] = [
  { at: 0, colour: [0, 0, 0, 1] },
  { at: 1, colour: [1, 1, 1, 1] },
];

export type PixelGenerator = OpGenerator | ScriptGenerator;

export function isScriptGenerator(g: PixelGenerator): g is ScriptGenerator {
  return g.kind === 'script';
}

export interface PixelNode extends SceneNode {
  type: 'pixel';
  sourcePath: string; // as typed: absolute (`/…`) or relative to the saved .oblique's folder; resolve via project/resolvePath.ts; bytes re-decoded on load
  sourceSize: [number, number]; // document-space dimensions
  /** Set on a generator layer: `sourcePath` is then `''` and `sourceSize` follows the page. */
  generator?: PixelGenerator;
}

export function isPixelNode(node: SceneNode): node is PixelNode {
  return node.type === 'pixel';
}

/** A pixel layer whose source is an op, not a file (nothing to decode, nothing to go missing). */
export function isGeneratorNode(node: SceneNode): node is PixelNode & { generator: OpGenerator } {
  return isPixelNode(node) && node.generator !== undefined && !isScriptGenerator(node.generator);
}

/** A pixel layer whose source is a Python file (sketchbook story 1). */
export function isScriptNode(node: SceneNode): node is PixelNode & { generator: ScriptGenerator } {
  return isPixelNode(node) && node.generator !== undefined && isScriptGenerator(node.generator);
}

/**
 * A single document-space `{x, y}` control point — anchors, tangent handles,
 * and lasso points all share this shape.
 */
export interface Point2D {
  x: number;
  y: number;
}

/**
 * One point on a `VectorPath` (vector-node-model.md). `point` is the anchor
 * itself; `handleIn`/`handleOut` are the incoming/outgoing cubic Bezier
 * control points, document-space absolute coordinates (not deltas) — absence
 * of a handle means that side is a corner (straight segment, no curvature).
 * A symmetric/smooth anchor is just both handles present and consistent;
 * this story stores geometry only, no smoothing metadata (path-editing.md's
 * job).
 */
export interface AnchorPoint {
  point: Point2D;
  handleIn?: Point2D;
  handleOut?: Point2D;
}

/**
 * An ordered list of anchors forming one contour. `closed` connects the
 * last anchor back to the first (using the last anchor's `handleOut` and
 * the first anchor's `handleIn`, same as any other segment) — an open path
 * never gets a closing segment.
 */
export interface VectorPath {
  anchors: AnchorPoint[];
  closed: boolean;
}

/**
 * A vector shape node (vector-node-model.md): `paths` rasterise to the
 * node's *source pixels* at cook time (Rust's `rasterize_vector`) — same role a
 * decoded file plays for `PixelNode`. No `sourcePath`/`sourceSize`: the
 * raster always spans `Scene.documentSize` at the cook target's resolution
 * factor (cheap and correct for masks; bounding-box tightness is a later
 * concern if memory ever hurts). `fillRule` matches the Canvas 2D `Path2D`
 * fill rule of the same name.
 */
export interface VectorNode extends SceneNode {
  type: 'vector';
  paths: VectorPath[];
  fillRule: 'nonzero' | 'evenodd';
  /**
   * `'selection'` for a saved selection (Epic 26, save-selection.md); absent means a drawn
   * layer. Mirrors the Rust `role` choice, which has `layer` for the absent case.
   */
  role?: 'selection';
}

export function isVectorNode(node: SceneNode): node is VectorNode {
  return node.type === 'vector';
}

/**
 * A saved selection: a vector node with the selection role or, in a document from before the
 * role, one labelled the way `mask.from_marquee` labelled them (`Selection (…)`). No upgrade on
 * open: this is the one fallback. Rust's twin is `is_selection` (oblique-model/src/lib.rs).
 */
export function isSelectionNode(node: SceneNode): node is VectorNode {
  return isVectorNode(node) && (node.role === 'selection' || node.label.startsWith('Selection ('));
}

/**
 * A live text node (Epic 20, text-node-model.md). Like a vector node its raster
 * spans `Scene.documentSize`; the glyph geometry is shaped in Rust (anchor space)
 * and cached outside the scene (textGeometryCache.ts). `font` is the WANTED font,
 * never rewritten by substitution. `position` is the first line's alphabetic
 * baseline at the align anchor, in document space.
 */
export interface TextNode extends SceneNode {
  type: 'text';
  content: string; // '\n' = line break; no wrapping
  font: FontRef;
  fontSize: number; // document px (em size)
  tracking: number; // 1/1000 em, added after every glyph cluster
  kerning: number; // percent of the font's kern pairs, 0–200, default 100
  lineHeight: number; // multiple of fontSize (default 1.2)
  align: 'left' | 'center' | 'right';
  fill: string | null; // CSS hex; null = no fill
  stroke: { color: string; width: number } | null; // width in document px, centred on the outline
  position: Point2D;
}

export function isTextNode(node: SceneNode): node is TextNode {
  return node.type === 'text';
}

// Epic 08 will replace this with the real Camera type (guidance: design/scene-data-model.md, Camera);
// `never` keeps `cameras` strictly empty (and tsc-clean) until then.
export type Camera = never;

/**
 * Document-level background ("paper" — background-colour.md), always the
 * lowest thing in the composite: painted before the node walk starts, so it
 * can't be masked, reordered, blend-moded, or deleted like a node could.
 * Discriminated union: `color` is a CSS hex string (solid only — no
 * gradient/pattern); `image` (background-image.md) is drawn at native size,
 * top-left at the document origin, its decoded bitmap held outside the scene
 * (`scene/backgroundSource.ts`) — only the path and size persist.
 */
export type SceneBackground =
  | { type: 'color'; color: string }
  | { type: 'image'; sourcePath: string; sourceSize: [number, number] };

export interface Scene {
  id: string;
  nodes: SceneNode[]; // index 0 = TOP of stack (layer-panel order)
  cameras: Camera[]; // typed properly in Epic 08; empty array until then
  defaultCameraId: string | null;
  resolution: Resolution; // current global cook target ('working' default)
  documentSize: [number, number];
  /**
   * Live modifier masks (vector-modifier-masks.md; pixel drivers from
   * layer-as-driver.md), what `Modifier.maskId` resolves against. Optional so pre-Epic-06
   * `.oblique` files load verbatim — treat absence as empty. Entries are
   * pruned when their modifier, node, or referenced layer goes (see
   * `store.ts`'s `pruneMaskState`).
   */
  maskRefs?: Record<string, MaskRef>;
  /**
   * Document background (background-colour.md). Optional so pre-existing
   * `.oblique` files load verbatim — absence means today's behaviour
   * (transparent, whatever the bottom node paints). Not a node: no z-order,
   * no blend mode, no lock state, no visibility toggle beyond set/none.
   */
  background?: SceneBackground;
  /**
   * Free-text composition note (composition-note.md): what the piece is for.
   * Optional so older `.oblique` files load verbatim — absence means empty,
   * and an empty note is never written (`setNote('')` removes the key).
   * Per-document, not per-node; compositing-irrelevant (never dirties).
   */
  note?: string;
}
