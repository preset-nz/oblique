import {
  type CheckboxFieldDef,
  type ColorFieldDef,
  type FieldDef,
  type NumberFieldDef,
  type PropertySchema,
  registerScope,
  type Scope,
  type SelectFieldDef,
  type SliderFieldDef,
} from '@preset.nz/facets';
import { useSceneStore } from '@/scene/store';
import {
  isGeneratorNode,
  isScriptNode,
  type ScriptGenerator,
  type ScriptParam,
} from '@/scene/types';
import type {
  OpDescriptor,
  OpParamSpec,
  ScriptControlSpec,
  ScriptParamSpec,
} from '@/sidecar/opsCache';

/**
 * `number`/`slider` FieldDefs generated from an `int`-typed `OpParamSpec`
 * carry this marker. `InputNumber`'s Alt (×0.1) multiplier goes fractional
 * for whole-step params (`grain.seed`, `grain.size`); the renderer wiring in
 * `modifierFieldRenderers.tsx` reads this flag to floor the effective
 * increment at one whole step. `InputNumber`/`inputNumberMath` stay generic —
 * this is a call-site concern of the modifier scope's translation, per the
 * story's design note.
 */
export interface ModifierNumberFieldDef extends NumberFieldDef {
  integerStep?: boolean;
  /** Hover text for the label, from the op's `ParamSpec.description`. */
  description?: string;
}

export interface ModifierSliderFieldDef extends SliderFieldDef {
  integerStep?: boolean;
  description?: string;
}

export interface ModifierSelectFieldDef extends SelectFieldDef {
  description?: string;
}

export interface ModifierColorFieldDef extends ColorFieldDef {
  description?: string;
}

/** One end of a curve: the param that sets it, and the range that puts it on the curve's 0..1 axis. */
export interface CurveEnd {
  path: string;
  min: number;
  max: number;
  step: number;
}

/**
 * What a curve field holds: its own param (`gamma`) and the four params that set the ends, in the
 * params' own units (levels: 0 to 255). `outBlack` and `outWhite` are how high the ends sit. `read`
 * builds it from the five, and a write of it changes only the params that differ from what the
 * modifier has.
 */
export interface CurveValue {
  black: number;
  white: number;
  gamma: number;
  outBlack: number;
  outWhite: number;
}

export type CurveKey = keyof CurveValue;
export const CURVE_KEYS: readonly CurveKey[] = ['black', 'white', 'gamma', 'outBlack', 'outWhite'];

/** Which key of the sidecar's `curve` map names the param behind each end key (gamma is the field's own). */
const CURVE_ROLE: Record<Exclude<CurveKey, 'gamma'>, keyof NonNullable<OpParamSpec['curve']>> = {
  black: 'black',
  white: 'white',
  outBlack: 'out_black',
  outWhite: 'out_white',
};

/** The param each key of a curve value is stored in: the roles' params, and the field's own for gamma. */
function curveParamNames(
  spec: OpParamSpec & { curve: NonNullable<OpParamSpec['curve']> },
): Record<CurveKey, string> {
  return {
    black: spec.curve[CURVE_ROLE.black],
    white: spec.curve[CURVE_ROLE.white],
    outBlack: spec.curve[CURVE_ROLE.outBlack],
    outWhite: spec.curve[CURVE_ROLE.outWhite],
    gamma: spec.name,
  };
}

/**
 * A float param the op's backend asks to be drawn as a curve (`widget: 'curve'`, with `curve`
 * naming the end params; levels). A custom field kind: `modifierFieldRenderers.tsx` registers the
 * renderer, which draws the curve and keeps the param's own number field with it. `min`/`max`/
 * `step` are the param's (gamma's) own; the four ends are the end params'.
 */
export type ModifierCurveFieldDef = {
  kind: 'curve';
  id: string;
  path: string;
  label?: string;
  description?: string;
  min?: number;
  max?: number;
  step?: number;
  black: CurveEnd;
  white: CurveEnd;
  outBlack: CurveEnd;
  outWhite: CurveEnd;
  disabledWhen?: FieldDef['disabledWhen'];
};

/** The selected stack row: one modifier instance on one scene node. */
export interface ModifierSelection {
  nodeId: string;
  modId: string;
}

function curveEnd(params: OpParamSpec[], name: string): CurveEnd | undefined {
  const end = params.find((p) => p.name === name);
  return end && end.min !== undefined && end.max !== undefined
    ? { path: name, min: end.min, max: end.max, step: end.step ?? 1 }
    : undefined;
}

function paramToField(spec: OpParamSpec, params: OpParamSpec[]): FieldDef {
  const base = {
    id: spec.name,
    path: spec.name,
    label: spec.label ?? spec.name,
    // Presentation-only greying (Epic 18 story 5) — no per-op special-casing,
    // this is a straight pass-through of whatever the op's home backend sent.
    ...(spec.disabledWhen ? { disabledWhen: spec.disabledWhen } : {}),
  };

  // Oblique's own number/slider/select/colour renderers show this as a label
  // tooltip. Builtin `checkbox` params keep the plain facets renderer (its
  // `BaseField` has no description; a shared package), so bools get the label only.
  const described = spec.description ? { description: spec.description } : {};

  switch (spec.type) {
    case 'bool':
      return { ...base, kind: 'checkbox' } satisfies CheckboxFieldDef;

    case 'color':
      return { ...base, ...described, kind: 'color' } satisfies ModifierColorFieldDef;

    case 'enum':
      return {
        ...base,
        ...described,
        kind: 'select',
        options: (spec.choices ?? []).map((choice) => ({
          value: choice,
          label: spec.choice_labels?.[choice] ?? choice,
        })),
      } satisfies ModifierSelectFieldDef;

    case 'int':
    case 'float': {
      const integerStep = spec.type === 'int';
      const shared = {
        ...base,
        ...described,
        min: spec.min,
        max: spec.max,
        step: spec.step ?? (integerStep ? 1 : 0.1),
        integerStep,
      };
      const black = spec.curve && curveEnd(params, spec.curve.black);
      const white = spec.curve && curveEnd(params, spec.curve.white);
      const outBlack = spec.curve && curveEnd(params, spec.curve.out_black);
      const outWhite = spec.curve && curveEnd(params, spec.curve.out_white);
      // a curve needs its ends named by the backend; without them it stays a number field
      if (spec.widget === 'curve' && !integerStep && black && white && outBlack && outWhite) {
        return {
          ...base,
          ...described,
          kind: 'curve',
          min: spec.min,
          max: spec.max,
          step: shared.step,
          black,
          white,
          outBlack,
          outWhite,
        } satisfies ModifierCurveFieldDef;
      }
      return spec.widget === 'slider'
        ? ({ ...shared, kind: 'slider' } satisfies ModifierSliderFieldDef)
        : ({ ...shared, kind: 'number' } satisfies ModifierNumberFieldDef);
    }
  }
}

/**
 * Translates a sidecar `list_ops` descriptor into a `PropertySchema` — one
 * group (the modifier itself) with one `FieldDef` per param. Op param
 * metadata always lives in the op's home backend; this function contains no
 * per-op-name special-casing, so a brand-new op with novel params renders
 * fully editable the moment `list_ops` reports it.
 */
export function opParamsToSchema(descriptor: OpDescriptor): PropertySchema {
  return {
    version: 1,
    groups: [
      {
        // No title: the StackRow header already shows the op label right
        // above this panel.
        id: descriptor.name,
        rows: descriptor.params.map((spec) => paramToField(spec, descriptor.params)),
      },
    ],
  };
}

/** Registry key for a given op type's modifier scope — one scope per op, since each op's schema differs. */
export function modifierScopeKey(opType: string): string {
  return `modifier:${opType}`;
}

function isCurveValue(value: unknown): value is CurveValue {
  if (typeof value !== 'object' || value === null) return false;
  const v = value as Record<string, unknown>;
  return CURVE_KEYS.every((key) => typeof v[key] === 'number');
}

/** The stored params a scope reads from: what a modifier or a generator layer's generator holds. */
type ParamsOf = (selection: ModifierSelection) => Record<string, unknown> | undefined;
/** The write a scope commits through: `setModifierParam`, or `setGeneratorParam`. */
type WriteParam = (
  selection: ModifierSelection,
  key: string,
  value: number | string | boolean,
) => void;

function readParams(
  descriptor: OpDescriptor,
  stored: Record<string, unknown> | undefined,
): Record<string, unknown> {
  const values: Record<string, unknown> = {};
  for (const spec of descriptor.params) {
    // Resolution-dependent (`scale: 'spatial'`) params are stored and edited
    // in document space always; the cook request scales them below this
    // layer (unchanged from Epic 02) — no conversion needed here.
    values[spec.name] = stored?.[spec.name] ?? spec.default;
  }
  // A curve field holds its ends too (levels' gamma: black, white and gamma), read from the
  // params the backend names, so typing in a sibling field moves the curve.
  for (const spec of descriptor.params) {
    if (spec.widget !== 'curve' || !spec.curve) continue;
    const names = curveParamNames({ ...spec, curve: spec.curve });
    values[spec.name] = {
      black: values[names.black],
      white: values[names.white],
      gamma: values[spec.name],
      outBlack: values[names.outBlack],
      outWhite: values[names.outWhite],
    };
  }
  return values;
}

function buildScope(
  descriptor: OpDescriptor,
  paramsOf: ParamsOf,
  writeParam: WriteParam,
): Scope<ModifierSelection, Record<string, unknown>> {
  return {
    schema: opParamsToSchema(descriptor),
    read: (selection) => readParams(descriptor, paramsOf(selection)),
    write: (path, value, selection) => {
      const spec = descriptor.params.find((p) => p.name === path);
      if (spec?.widget === 'curve' && spec.curve && isCurveValue(value)) {
        // One write of the curve's value: only the params that differ are set, each through
        // the scope's own write, so a drag of one end never touches the others.
        const current = readParams(descriptor, paramsOf(selection))[path] as CurveValue;
        const names = curveParamNames({ ...spec, curve: spec.curve });
        for (const key of CURVE_KEYS) {
          if (value[key] === current[key]) continue;
          writeParam(selection, names[key], value[key]);
        }
        return;
      }
      writeParam(selection, path, value as number | string | boolean);
    },
  };
}

/**
 * Builds the `modifier` scope for one op type: `read` pulls the selected
 * modifier's params (falling back to the spec defaults for anything not yet
 * set); `write` commits through `setModifierParam`, which dirties the node
 * per the cook-pipeline dirty rule.
 */
export function buildModifierScope(
  descriptor: OpDescriptor,
): Scope<ModifierSelection, Record<string, unknown>> {
  return buildScope(
    descriptor,
    (selection) => {
      const node = useSceneStore.getState().scene.nodes.find((n) => n.id === selection.nodeId);
      return node?.modifiers.find((m) => m.id === selection.modId)?.params;
    },
    (selection, key, value) =>
      useSceneStore.getState().setModifierParam(selection.nodeId, selection.modId, key, value),
  );
}

/** Registry key for a generator op's scope: the op's fields as a generator layer's Image section shows them. */
export function generatorScopeKey(opType: string): string {
  return `generator:${opType}`;
}

/**
 * The scope for a generator layer's generator (Epic 30): the same fields as the op's modifier
 * scope (`opParamsToSchema`), read from and written to the layer's `generator` through
 * `setGeneratorParam`. `modId` is the generator's id.
 */
export function buildGeneratorScope(
  descriptor: OpDescriptor,
): Scope<ModifierSelection, Record<string, unknown>> {
  return buildScope(
    descriptor,
    (selection) => {
      const node = useSceneStore.getState().scene.nodes.find((n) => n.id === selection.nodeId);
      return node && isGeneratorNode(node) && node.generator.id === selection.modId
        ? node.generator.params
        : undefined;
    },
    (selection, key, value) =>
      useSceneStore.getState().setGeneratorParam(selection.nodeId, key, value),
  );
}

/** Registers a `modifier:<opType>` scope for every op in the merged registry. Call whenever the ops cache updates. */
export function registerModifierScopes(ops: OpDescriptor[]): void {
  for (const descriptor of ops) {
    registerScope(modifierScopeKey(descriptor.name), buildModifierScope(descriptor));
    registerScope(generatorScopeKey(descriptor.name), buildGeneratorScope(descriptor));
  }
}

/** Registry key for one script layer's scope: what its file declares. */
export function scriptScopeKey(layerId: string): string {
  return `script:${layerId}`;
}

const HEX = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i;

/** `#rrggbb` to the stored colour `[r, g, b, a]` in 0..1, keeping `alpha`. */
export function hexToColour(hex: string, alpha = 1): [number, number, number, number] {
  const m = HEX.exec(hex);
  if (!m) return [0, 0, 0, alpha];
  return [
    Number.parseInt(m[1], 16) / 255,
    Number.parseInt(m[2], 16) / 255,
    Number.parseInt(m[3], 16) / 255,
    alpha,
  ];
}

/** The stored colour as `#rrggbb` (the alpha stays in the store). */
export function colourToHex(colour: readonly number[]): string {
  const part = (v: number | undefined) =>
    Math.round(Math.min(1, Math.max(0, v ?? 0)) * 255)
      .toString(16)
      .padStart(2, '0');
  return `#${part(colour[0])}${part(colour[1])}${part(colour[2])}`;
}

/** The value one stored param holds, in the form the field takes. */
function storedValue(spec: OpParamSpec, stored: ScriptParam | undefined): unknown {
  if (!stored) return spec.default;
  switch (spec.type) {
    case 'bool':
      return stored.flag ?? spec.default;
    case 'enum':
      return stored.choice ?? spec.default;
    case 'color':
      return stored.colour ? colourToHex(stored.colour) : spec.default;
    default:
      return stored.number ?? spec.default;
  }
}

/** A field's value as the stored param of that name. */
function storedParam(spec: OpParamSpec, value: unknown): ScriptParam {
  switch (spec.type) {
    case 'bool':
      return { name: spec.name, flag: Boolean(value) };
    case 'enum':
      return { name: spec.name, choice: String(value) };
    case 'color':
      return { name: spec.name, colour: hexToColour(String(value)) };
    default:
      return { name: spec.name, number: Number(value) };
  }
}

/** The palette of a script layer, a gradient and its stops (`ScriptSprites.tsx`). */
export type ScriptPaletteFieldDef = {
  kind: 'script-palette';
  id: string;
  label: string;
  path: string;
  description?: string;
};

/** The sprite list of a script layer (`ScriptSprites.tsx`). It reads the node and the log from the
 * stores, so it carries the layer. */
export type ScriptSpritesFieldDef = {
  kind: 'script-sprites';
  id: string;
  label: string;
  path: string;
  description?: string;
  layerId: string;
};

const CONTROL_TYPES: readonly ScriptParamSpec['type'][] = [
  'seed',
  'units',
  'ink',
  'line_width',
  'palette',
  'sprites',
];

function isControl(spec: ScriptParamSpec): spec is ScriptControlSpec {
  return CONTROL_TYPES.includes(spec.type);
}

/** The field of one declared control; its label, description and greying come from the script. */
function controlToField(spec: ScriptControlSpec, layerId: string): FieldDef {
  const base = {
    id: spec.name,
    path: spec.name,
    label: spec.label ?? spec.name,
    ...(spec.disabledWhen ? { disabledWhen: spec.disabledWhen } : {}),
    ...(spec.description ? { description: spec.description } : {}),
  };
  switch (spec.type) {
    case 'seed':
      return {
        ...base,
        kind: 'number',
        min: 0,
        max: 0xffffffff,
        step: 1,
        integerStep: true,
      } satisfies ModifierNumberFieldDef;
    case 'units':
      return {
        ...base,
        kind: 'select',
        options: [
          { value: 'mm', label: 'mm' },
          { value: 'px', label: 'px' },
          { value: 'unit', label: 'Page width' },
        ],
      } satisfies ModifierSelectFieldDef;
    case 'ink':
      return { ...base, kind: 'color' } satisfies ModifierColorFieldDef;
    case 'line_width':
      return { ...base, kind: 'number', min: 0, step: 0.1 } satisfies ModifierNumberFieldDef;
    case 'palette':
      return { ...base, kind: 'script-palette' } satisfies ScriptPaletteFieldDef;
    case 'sprites':
      return { ...base, kind: 'script-sprites', layerId } satisfies ScriptSpritesFieldDef;
  }
}

/** A control's value as the node has it, else the script's declared default. */
function controlValue(spec: ScriptControlSpec, g: ScriptGenerator | undefined): unknown {
  switch (spec.type) {
    case 'seed':
      return g?.seed ?? spec.default;
    case 'units':
      return g?.units ?? spec.default;
    case 'ink':
      return g?.colour ? colourToHex(g.colour) : spec.default;
    case 'line_width':
      return g?.lineWidth ?? spec.default;
    case 'palette':
      return g?.palette ?? spec.default;
    case 'sprites':
      return g?.sprites ?? [];
  }
}

/**
 * The scope for one script layer (sketchbook story 1): what the file declares, in the order it
 * declares it, and nothing else (the schema is the file's, from `script.describe`). A param is
 * built by the same `paramToField` as an op's; a control (seed, units, ink, line width, palette)
 * reads and writes the script node's own value, showing the declared default while nothing is
 * stored. The sprite list changes by its own commands, so nothing is written for it here. A write
 * of a param stores the whole `params` list, so a drag is one undo step.
 */
export function buildScriptScope(
  specs: readonly ScriptParamSpec[],
  layerId = '',
): Scope<ModifierSelection, Record<string, unknown>> {
  const params = specs.filter((spec): spec is OpParamSpec => !isControl(spec));
  const schema: PropertySchema = {
    version: 1,
    groups: [
      {
        id: 'params',
        rows: specs.map((spec) =>
          isControl(spec) ? controlToField(spec, layerId) : paramToField(spec, params),
        ),
      },
    ],
  };
  const generator = (selection: ModifierSelection) => {
    const node = useSceneStore.getState().scene.nodes.find((n) => n.id === selection.nodeId);
    return node && isScriptNode(node) && node.generator.id === selection.modId
      ? node.generator
      : undefined;
  };
  return {
    schema,
    read: (selection) => {
      const g = generator(selection);
      const values: Record<string, unknown> = {};
      for (const spec of specs) {
        values[spec.name] = isControl(spec)
          ? controlValue(spec, g)
          : storedValue(
              spec,
              g?.params.find((p) => p.name === spec.name),
            );
      }
      return values;
    },
    write: (path, value, selection) => {
      const g = generator(selection);
      const spec = specs.find((p) => p.name === path);
      if (!g || !spec) return;
      const set = useSceneStore.getState().setScriptValue;
      if (isControl(spec)) {
        switch (spec.type) {
          case 'seed':
            return set(selection.nodeId, 'seed', Math.round(Number(value)));
          case 'units':
            return set(selection.nodeId, 'units', value as ScriptGenerator['units']);
          case 'ink':
            return set(selection.nodeId, 'colour', hexToColour(String(value), g.colour?.[3]));
          case 'line_width':
            return set(selection.nodeId, 'lineWidth', Number(value));
          case 'palette':
            return set(selection.nodeId, 'palette', value as ScriptGenerator['palette']);
          case 'sprites':
            return;
        }
      }
      const next = storedParam(spec, value);
      const rest = g.params.filter((p) => p.name !== path);
      // keep the order the file declares them in
      const order = params.map((p) => p.name);
      const list = [...rest, next].sort((a, b) => order.indexOf(a.name) - order.indexOf(b.name));
      set(selection.nodeId, 'params', list);
    },
  };
}

/** Registers a script layer's scope from what `script.describe` reported, so the panel finds it. */
export function registerScriptScope(layerId: string, specs: readonly ScriptParamSpec[]): void {
  registerScope(scriptScopeKey(layerId), buildScriptScope(specs, layerId));
}
