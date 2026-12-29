/**
 * Oblique's `Scene` and rhizome's tree, both ways (Epic 21 story 1). Pure, so it is checked
 * without the app (adapter.test.ts).
 *
 * The tree, as `crates/oblique-model/src/lib.rs` defines it:
 * - `/document/document`: `sceneId`, `documentSize`, `resolution`, `note`, `background`.
 * - `/layers` with the order `stack` (index 0 = top); `/layers/<id>`: a layer named by its
 *   Oblique id. `transform2d` is split into `transform2d.position` / `.scale` / `.rotation`,
 *   and absent unless set.
 * - `/layers/<id>/<modifier id>`: a modifier of type `op.<name>`; `enabled` is its own, every
 *   op param lives under `params.<name>` so it can never meet it.
 * - A generator layer's `generator` reference points at a child of type `op.<name>` that is not in
 *   `modifiers` (Epic 30); its params are stored as a modifier's are.
 * - A modifier's mask is a binding onto its `mask` slot from a vector or text layer, or from a
 *   pixel layer that drives it (layer-as-driver.md), its values telling which.
 *
 * `sceneFromRows` is the adapter the app runs. `rowsFromScene` is the same mapping the other
 * way, as Rust's `add_layer` writes it: a TypeScript statement of the contract, used by the
 * tests and the fake host. It is not what produces the real rows, so a round trip through it
 * only shows that the two TypeScript halves agree; the Rust tests hold the other side.
 */
import type {
  MaskRef,
  Modifier,
  ModifierDriver,
  OpGenerator,
  PaletteStop,
  PixelGenerator,
  PixelMaskRef,
  Scene,
  SceneBackground,
  SceneNode,
  ScriptGenerator,
  ScriptSprite,
  Transform2D,
  VectorMaskRef,
} from '@/scene/types';
import { DEFAULT_PALETTE } from '@/scene/types';
import type { Row, Update, View } from './transport';

/** Where an op's params live on a modifier (`param_key` in oblique-model/src/lib.rs). */
export const PARAM_PREFIX = 'params.';

export const DOCUMENT_PATH = '/document/document';
export const LAYERS_PATH = '/layers';
export const layerPath = (id: string): string => `${LAYERS_PATH}/${id}`;
/** A modifier's path: under its layer, named by its id. */
export const modifierPath = (layerId: string, modId: string): string =>
  `${layerPath(layerId)}/${modId}`;

export const val = (r: Row, key: string): unknown => r.values?.[key];
export const isSet = (r: Row, key: string): boolean => r.set?.includes(key) ?? false;

const TEXT_KEYS = [
  'content',
  'font',
  'fontSize',
  'tracking',
  'kerning',
  'lineHeight',
  'align',
  'fill',
  'stroke',
  'position',
] as const;

const LAYER_KEYS = ['label', 'state', 'output', 'visible', 'blendMode', 'opacity'] as const;

/** The layer props a commands-first edit writes (`setNodeProp`'s keys). */
export const PROP_KEYS = ['visible', 'blendMode', 'opacity', 'label', 'output'] as const;

export function transform2d(r: Row): Transform2D | undefined {
  if (
    !['transform2d.position', 'transform2d.scale', 'transform2d.rotation'].some((k) => isSet(r, k))
  )
    return undefined;
  const [x, y] = val(r, 'transform2d.position') as [number, number];
  const [scaleX, scaleY] = val(r, 'transform2d.scale') as [number, number];
  return { x, y, scaleX, scaleY, rotation: val(r, 'transform2d.rotation') as number };
}

/** The tree's value keys for a transform (what a drag writes). */
export function transformChanges(
  at: string,
  t: Transform2D,
): { at: string; key: string; value: unknown }[] {
  return [
    { at, key: 'transform2d.position', value: [t.x, t.y] },
    { at, key: 'transform2d.scale', value: [t.scaleX, t.scaleY] },
    { at, key: 'transform2d.rotation', value: t.rotation },
  ];
}

// ---------------------------------------------------------------- rows -> scene

function modifierFrom(rows: Map<string, Row>, m: Row, maskRefs: Record<string, MaskRef>): Modifier {
  const params: Modifier['params'] = {};
  for (const k of m.set ?? [])
    if (k.startsWith(PARAM_PREFIX)) params[k.slice(PARAM_PREFIX.length)] = val(m, k) as never;
  const mod: Modifier = {
    id: m.name,
    type: m.type.replace(/^op\./, ''),
    enabled: val(m, 'enabled') as boolean,
    params,
  };
  const driver = m.bindings?.find((b) => b.on.slot === 'driver');
  if (driver) {
    const source = rows.get(driver.source);
    mod.driver = driverFrom(source, driver.values ?? {});
  }
  const mask = m.bindings?.find((b) => b.on.slot === 'mask');
  if (mask) {
    const v = mask.values ?? {};
    const source = rows.get(mask.source);
    const ref: MaskRef = source?.type === 'pixel' ? pixelRef(source, v) : vectorRef(source, v);
    maskRefs[ref.id] = ref;
    mod.maskId = ref.id;
  }
  return mod;
}

/** A mask bound from a vector or text layer. */
function vectorRef(source: Row | undefined, v: Record<string, unknown>): VectorMaskRef {
  const ref: VectorMaskRef = {
    id: v.refId as string,
    nodeId: source?.name ?? '',
    featherPx: v.featherPx as number,
    expand: v.expand as number,
    invert: v.invert as boolean,
  };
  if (v.space != null) ref.space = v.space as VectorMaskRef['space'];
  if (v.attachTransform != null) ref.attachTransform = v.attachTransform as Transform2D;
  return ref;
}

/** A mask driven by a pixel layer (layer-as-driver.md): the source's type says which kind. */
function pixelRef(source: Row, v: Record<string, unknown>): PixelMaskRef {
  return {
    id: v.refId as string,
    kind: 'pixel',
    nodeId: source.name,
    channel: v.channel as PixelMaskRef['channel'],
    low: v.low as number,
    high: v.high as number,
    invert: v.invert as boolean,
  };
}

/** A modifier's driver (Epic 27): the binding's own values, less the `refId` a mask needs. */
function driverFrom(source: Row | undefined, v: Record<string, unknown>): ModifierDriver {
  return {
    kind: v.kind as string,
    nodeId: source?.name ?? '',
    channel: v.channel as ModifierDriver['channel'],
    low: v.low as number,
    high: v.high as number,
    invert: v.invert as boolean,
  };
}

/** A driver as the values its binding carries (Rust's `driver_values`, less `refId`). */
export function driverBindingValues(d: ModifierDriver): Record<string, unknown> {
  return { kind: d.kind, channel: d.channel, low: d.low, high: d.high, invert: d.invert };
}

/** A mask ref as the values its binding carries (Rust's `mask_values` / `driver_values`). */
export function maskBindingValues(ref: MaskRef): Record<string, unknown> {
  if (ref.kind === 'pixel') {
    return {
      refId: ref.id,
      channel: ref.channel,
      low: ref.low,
      high: ref.high,
      invert: ref.invert,
    };
  }
  return {
    refId: ref.id,
    featherPx: ref.featherPx,
    expand: ref.expand,
    invert: ref.invert,
    ...(ref.space ? { space: ref.space } : {}),
    ...(ref.attachTransform ? { attachTransform: ref.attachTransform } : {}),
  };
}

/** A script's stored palette; fewer than two stops reads as black to white, as Rust reads it. */
function palette(g: Row): PaletteStop[] {
  const stops = (val(g, 'palette') ?? []) as PaletteStop[];
  return stops.length >= 2 ? stops : DEFAULT_PALETTE.map((s) => ({ ...s }));
}

/** A script's sprites in their order. An entry naming neither a layer nor a file is skipped. */
function spritesFrom(rows: Map<string, Row>, g: Row): ScriptSprite[] {
  const out: ScriptSprite[] = [];
  for (const id of g.orders?.sprites ?? []) {
    const row = rows.get(id);
    if (!row) continue;
    const bound = row.bindings?.find((b) => b.on.slot === 'layer');
    const layer = bound ? rows.get(bound.source)?.name : undefined;
    const file = row.refs?.file?.file;
    if (!layer && !file) continue;
    out.push({
      id: row.name,
      name: (val(row, 'name') as string | undefined) ?? '',
      ...(layer ? { layer } : { file }),
    });
  }
  return out;
}

/** The script node's control values that are stored: an unset one is absent, not the tree's default. */
function storedControls(g: Row): Pick<ScriptGenerator, 'seed' | 'units' | 'colour' | 'lineWidth'> {
  const out: Record<string, unknown> = {};
  for (const key of ['seed', 'units', 'colour', 'lineWidth']) {
    if (isSet(g, key)) out[key] = val(g, key);
  }
  return out;
}

/** The generator a pixel layer's `generator` reference points at, as a scene value. */
function generatorFrom(rows: Map<string, Row>, r: Row): PixelGenerator | undefined {
  const id = r.refs?.generator?.node;
  const g = id ? rows.get(id) : undefined;
  if (!g) return undefined;
  if (g.type === 'script') {
    return {
      kind: 'script',
      id: g.name,
      file: g.refs?.file?.file ?? '',
      params: (val(g, 'params') ?? []) as ScriptGenerator['params'],
      ...storedControls(g),
      palette: palette(g),
      sprites: spritesFrom(rows, g),
    };
  }
  const params: OpGenerator['params'] = {};
  for (const k of g.set ?? [])
    if (k.startsWith(PARAM_PREFIX)) params[k.slice(PARAM_PREFIX.length)] = val(g, k) as never;
  return { id: g.name, op: g.type.replace(/^op\./, ''), params };
}

export function layerNode(
  rows: Map<string, Row>,
  r: Row,
  maskRefs: Record<string, MaskRef>,
): SceneNode {
  const modifiers = (r.orders?.modifiers ?? []).map((mid) =>
    modifierFrom(rows, rows.get(mid) as Row, maskRefs),
  );
  const node: Record<string, unknown> = {
    id: r.name,
    type: r.type,
    label: val(r, 'label'),
    state: val(r, 'state'),
    output: val(r, 'output'),
    visible: val(r, 'visible'),
    blendMode: val(r, 'blendMode'),
    opacity: val(r, 'opacity'),
    cameraId: null,
    modifiers,
  };
  const t = transform2d(r);
  if (t) node.transform2d = t;
  if (isSet(r, 'transform')) node.transform = val(r, 'transform');
  if (r.type === 'pixel') {
    node.sourcePath = r.refs?.source?.file ?? '';
    node.sourceSize = val(r, 'sourceSize');
    const generator = generatorFrom(rows, r);
    if (generator) node.generator = generator;
  } else if (r.type === 'vector') {
    node.paths = val(r, 'paths');
    node.fillRule = val(r, 'fillRule');
    // absent means a drawn layer: the key exists only on a saved selection
    if (val(r, 'role') === 'selection') node.role = 'selection';
  } else {
    for (const k of TEXT_KEYS) node[k] = val(r, k);
  }
  return node as unknown as SceneNode;
}

/** The whole scene from rows (by id), or `null` when the document or its layers are missing. */
export function sceneFromRows(rows: Map<string, Row>): Scene | null {
  const all = [...rows.values()];
  const doc = all.find((r) => r.path === DOCUMENT_PATH);
  const layers = all.find((r) => r.path === LAYERS_PATH);
  if (!doc || !layers) return null;
  const maskRefs: Record<string, MaskRef> = {};
  const nodes = (layers.orders?.stack ?? []).map((id) =>
    layerNode(rows, rows.get(id) as Row, maskRefs),
  );
  const s: Scene = {
    id: val(doc, 'sceneId') as string,
    nodes,
    cameras: [],
    defaultCameraId: null,
    resolution: val(doc, 'resolution') as Scene['resolution'],
    documentSize: val(doc, 'documentSize') as [number, number],
    maskRefs,
  };
  if (isSet(doc, 'note')) s.note = val(doc, 'note') as string;
  if (isSet(doc, 'background')) s.background = val(doc, 'background') as SceneBackground;
  return s;
}

// ---------------------------------------------------------------- scene -> rows

const rowId = {
  document: 'row:document',
  layers: 'row:layers',
  layer: (id: string) => `row:layer:${id}`,
  modifier: (layer: string, id: string) => `row:modifier:${layer}:${id}`,
};

function valued(row: Row, key: string, value: unknown): void {
  row.values = { ...row.values, [key]: value };
  row.set = [...(row.set ?? []), key];
}

/** One layer's rows (the layer, then its modifiers), as `add_layer` writes them. */
export function layerRows(node: SceneNode, scene: Scene): Row[] {
  const id = node.id;
  const at = layerPath(id);
  const n = node as unknown as Record<string, unknown>;
  const layer: Row = {
    id: rowId.layer(id),
    path: at,
    name: id,
    type: node.type,
    role: 'node',
    parent: rowId.layers,
  };
  for (const key of LAYER_KEYS) valued(layer, key, n[key]);
  if (node.transform2d) {
    const t = node.transform2d;
    valued(layer, 'transform2d.position', [t.x, t.y]);
    valued(layer, 'transform2d.scale', [t.scaleX, t.scaleY]);
    valued(layer, 'transform2d.rotation', t.rotation);
  }
  if (node.transform) valued(layer, 'transform', node.transform);
  if (node.type === 'pixel') {
    // a generator layer has no file: its source is the generator child (below)
    if (!n.generator) layer.refs = { source: { file: n.sourcePath as string } };
    valued(layer, 'sourceSize', n.sourceSize);
  } else if (node.type === 'vector') {
    valued(layer, 'paths', n.paths);
    valued(layer, 'fillRule', n.fillRule);
    if (n.role === 'selection') valued(layer, 'role', 'selection');
  } else {
    for (const k of TEXT_KEYS) valued(layer, k, n[k]);
  }

  const modifiers: Row[] = node.modifiers.map((m) => {
    const row: Row = {
      id: rowId.modifier(id, m.id),
      path: `${at}/${m.id}`,
      name: m.id,
      type: `op.${m.type}`,
      role: 'node',
      parent: layer.id,
    };
    valued(row, 'enabled', m.enabled);
    for (const [k, v] of Object.entries(m.params)) valued(row, `${PARAM_PREFIX}${k}`, v);
    const ref = m.maskId ? scene.maskRefs?.[m.maskId] : undefined;
    const bindings: NonNullable<Row['bindings']> = [];
    if (ref) {
      bindings.push({
        on: { slot: 'mask' },
        source: rowId.layer(ref.nodeId),
        values: maskBindingValues(ref),
      });
    }
    if (m.driver) {
      bindings.push({
        on: { slot: 'driver' },
        source: rowId.layer(m.driver.nodeId),
        values: driverBindingValues(m.driver),
      });
    }
    if (bindings.length > 0) row.bindings = bindings;
    return row;
  });
  if (modifiers.length > 0) layer.orders = { modifiers: modifiers.map((m) => m.id) };
  const generator = (n.generator as PixelGenerator | undefined)
    ? generatorRow(n.generator as PixelGenerator, layer)
    : undefined;
  if (generator) layer.refs = { ...layer.refs, generator: { node: generator.id } };
  const own = n.generator as PixelGenerator | undefined;
  const sprites = generator && own?.kind === 'script' ? spriteRows(own, generator) : [];
  return [layer, ...(generator ? [generator] : []), ...sprites, ...modifiers];
}

/** A script's sprite rows, as `layer.add_sprite` writes them, and the order on the script row. */
function spriteRows(g: ScriptGenerator, script: Row): Row[] {
  if (g.sprites.length === 0) return [];
  const rows = g.sprites.map((sp): Row => {
    const row: Row = {
      id: rowId.modifier(script.name, sp.id),
      path: `${script.path}/${sp.id}`,
      name: sp.id,
      type: 'sprite',
      role: 'node',
      parent: script.id,
    };
    valued(row, 'name', sp.name);
    if (sp.file !== undefined) row.refs = { file: { file: sp.file } };
    if (sp.layer !== undefined) {
      row.bindings = [{ on: { slot: 'layer' }, source: rowId.layer(sp.layer), values: {} }];
    }
    return row;
  });
  script.orders = { ...script.orders, sprites: rows.map((r) => r.id) };
  return rows;
}

/** A generator's row: a child of its layer, in no order, as `add_generator` writes it. */
function generatorRow(g: PixelGenerator, layer: Row): Row {
  if (g.kind === 'script') {
    const script: Row = {
      id: rowId.modifier(layer.name, g.id),
      path: `${layer.path}/${g.id}`,
      name: g.id,
      type: 'script',
      role: 'node',
      parent: layer.id,
      refs: { file: { file: g.file } },
    };
    valued(script, 'params', g.params);
    for (const key of ['seed', 'units', 'colour', 'lineWidth'] as const) {
      if (g[key] !== undefined) valued(script, key, g[key]);
    }
    valued(script, 'palette', g.palette);
    return script;
  }
  const row: Row = {
    id: rowId.modifier(layer.name, g.id),
    path: `${layer.path}/${g.id}`,
    name: g.id,
    type: `op.${g.op}`,
    role: 'node',
    parent: layer.id,
  };
  for (const [k, v] of Object.entries(g.params)) valued(row, `${PARAM_PREFIX}${k}`, v);
  return row;
}

/** The `/document/document` and `/layers` rows. */
export function documentRows(scene: Scene): { document: Row; layers: Row } {
  const document: Row = {
    id: rowId.document,
    path: DOCUMENT_PATH,
    name: 'document',
    type: 'document',
    role: 'node',
    parent: null,
    values: {
      sceneId: scene.id,
      documentSize: scene.documentSize,
      resolution: scene.resolution,
    },
    set: ['sceneId', 'documentSize', 'resolution'],
  };
  if (scene.note !== undefined) valued(document, 'note', scene.note);
  if (scene.background) valued(document, 'background', scene.background);
  const layers: Row = {
    id: rowId.layers,
    path: LAYERS_PATH,
    name: 'layers',
    type: 'layers',
    role: 'category',
    parent: null,
    orders: { stack: scene.nodes.map((n) => rowId.layer(n.id)) },
  };
  return { document, layers };
}

export function rowsFromScene(scene: Scene): Map<string, Row> {
  const { document, layers } = documentRows(scene);
  const rows = new Map<string, Row>([
    [document.id, document],
    [layers.id, layers],
  ]);
  for (const node of scene.nodes) for (const r of layerRows(node, scene)) rows.set(r.id, r);
  return rows;
}

// ---------------------------------------------------------------- stack order

/**
 * The `reorderNode(id, to)` calls (splice out, splice in) that turn the layer order `current`
 * into `target`, for the same layers in another order. A move (what `layer.reorder` does) is
 * one call; anything else falls back to placing each layer in turn. Empty when the two lists
 * don't hold the same layers: an add or a remove is not a reorder.
 */
export function reorderMoves(current: string[], target: string[]): { id: string; to: number }[] {
  if (current.length !== target.length || !target.every((id) => current.includes(id))) return [];
  const cur = [...current];
  const moves: { id: string; to: number }[] = [];
  const move = (list: string[], id: string, to: number) => {
    list.splice(list.indexOf(id), 1);
    list.splice(to, 0, id);
  };
  const differs = (k: number) => cur[k] !== target[k];
  const first = cur.findIndex((_, k) => differs(k));
  if (first === -1) return [];
  const last = cur.length - 1 - [...cur].reverse().findIndex((_, k) => differs(cur.length - 1 - k));
  for (const [id, to] of [
    [cur[first], last],
    [cur[last], first],
  ] as const) {
    const trial = [...cur];
    move(trial, id, to);
    if (trial.every((x, k) => x === target[k])) return [{ id, to }];
  }
  for (let k = 0; k < target.length; k++) {
    if (cur[k] === target[k]) continue;
    move(cur, target[k], k);
    moves.push({ id: target[k], to: k });
  }
  return moves;
}

// ---------------------------------------------------------------- the mirror

/** The document as rows, by id (rhizome decision 48): a view, then updates. */
export class Mirror {
  readonly rows = new Map<string, Row>();
  private ids = new Map<string, string>();
  seq = 0;
  generation = 0;

  load(view: View): void {
    this.rows.clear();
    this.ids.clear();
    for (const r of view.rows) this.put(r);
    this.seq = view.seq;
    this.generation = view.generation;
  }

  /** `true` when `u` was next in line and applied; `false` when it is stale or leaves a gap. */
  apply(u: Update): 'applied' | 'stale' | 'gap' {
    if (u.generation !== this.generation || u.seq <= this.seq) return 'stale';
    if (u.seq !== this.seq + 1) return 'gap';
    this.seq = u.seq;
    for (const id of u.removed) this.drop(id);
    for (const r of u.rows) this.put(r);
    return 'applied';
  }

  byPath(path: string): Row | undefined {
    const id = this.ids.get(path);
    return id === undefined ? undefined : this.rows.get(id);
  }

  scene(): Scene | null {
    return sceneFromRows(this.rows);
  }

  private put(r: Row): void {
    const old = this.rows.get(r.id);
    if (old && old.path !== r.path) this.ids.delete(old.path);
    this.rows.set(r.id, r);
    this.ids.set(r.path, r.id);
  }

  private drop(id: string): void {
    const old = this.rows.get(id);
    if (old && this.ids.get(old.path) === id) this.ids.delete(old.path);
    this.rows.delete(id);
  }
}

// ---------------------------------------------------------------- comparing

/**
 * A scene's meaning for the reconcile: no scene id (a new document's
 * is rhizome's node id, a fresh store's is a random UUID, and nothing reads it), numbers as
 * numbers, absent and empty `maskRefs` the same.
 */
export function normal(scene: Scene): unknown {
  const s = JSON.parse(JSON.stringify(scene)) as Record<string, unknown>;
  delete s.id;
  s.maskRefs ??= {};
  return s;
}

export function firstDifference(a: unknown, b: unknown, at = ''): string | null {
  if (Object.is(a, b)) return null;
  if (a && b && typeof a === 'object' && typeof b === 'object') {
    if (Array.isArray(a) !== Array.isArray(b)) return `${at}: list vs not`;
    if (Array.isArray(a) && Array.isArray(b) && a.length !== b.length)
      return `${at}: ${a.length} vs ${b.length} items`;
    const x = a as Record<string, unknown>;
    const y = b as Record<string, unknown>;
    for (const k of new Set([...Object.keys(x), ...Object.keys(y)])) {
      const d = firstDifference(x[k], y[k], Array.isArray(a) ? `${at}[${k}]` : `${at}.${k}`);
      if (d) return d;
    }
    return null;
  }
  return `${at}: ${JSON.stringify(a)} vs ${JSON.stringify(b)}`;
}
