import { beforeEach, describe, expect, it } from 'vitest';
import { useSceneStore } from '@/scene/store';
import { isScriptNode } from '@/scene/types';
import { badgeOf, firstLine } from '@/scripts/scriptStatus';
import type { OpParamSpec, ScriptParamSpec } from '@/sidecar/opsCache';
import { buildScriptScope, colourToHex, hexToColour } from './modifierScope';

const specs: OpParamSpec[] = [
  { name: 'count', type: 'int', default: 100, min: 1, max: 500, scale: 'none', label: 'Count' },
  { name: 'on', type: 'bool', default: true, scale: 'none' },
  { name: 'mode', type: 'enum', default: 'a', choices: ['a', 'b'], scale: 'none' },
  { name: 'ink', type: 'color', default: '#ff0080', scale: 'none' },
];

/** The four controls as `script.describe` reports them, under attribute names of the script's. */
const controls: ScriptParamSpec[] = [
  { name: 'pen', type: 'ink', default: '#102030', scale: 'none', label: 'Colour' },
  { name: 'count', type: 'int', default: 100, min: 1, max: 500, scale: 'none', label: 'Count' },
  { name: 'seed', type: 'seed', default: 7, scale: 'none', label: 'Seed' },
  { name: 'units', type: 'units', default: 'px', scale: 'none', label: 'Units' },
  { name: 'width', type: 'line_width', default: 1.5, scale: 'none', label: 'Line width (px)' },
];

function scripted() {
  useSceneStore.getState().resetScene();
  const id = useSceneStore.getState().addScriptLayer('scripts/sketch.py', 'sketch');
  const node = useSceneStore.getState().scene.nodes.find((n) => n.id === id);
  if (!node || !isScriptNode(node)) throw new Error('not a script layer');
  return { id, modId: node.generator.id };
}

const generatorOf = (id: string) => {
  const node = useSceneStore.getState().scene.nodes.find((n) => n.id === id);
  if (!node || !isScriptNode(node)) throw new Error('not a script layer');
  return node.generator;
};

describe('a script layer in the scene', () => {
  beforeEach(() => useSceneStore.getState().resetScene());

  it('starts with no control value stored and the file as given', () => {
    const { id } = scripted();
    const generator = generatorOf(id);
    expect(generator).toMatchObject({ kind: 'script', file: 'scripts/sketch.py', params: [] });
    for (const key of ['seed', 'units', 'colour', 'lineWidth', 'palette']) {
      expect(generator).not.toHaveProperty(key);
    }
  });
});

describe('relinking a script layer (setScriptFile)', () => {
  beforeEach(() => useSceneStore.getState().resetScene());

  it('sets the file as typed and leaves the rest of the generator alone', () => {
    const { id } = scripted();
    useSceneStore.getState().setScriptValue(id, 'seed', 4);
    useSceneStore.getState().setScriptFile(id, '../other/My Sketch.py');
    expect(generatorOf(id)).toMatchObject({ file: '../other/My Sketch.py', seed: 4 });
  });

  it('does nothing for the file it has, a layer that is not a script or one that is locked', () => {
    const { id } = scripted();
    const before = useSceneStore.getState().scene;
    useSceneStore.getState().setScriptFile(id, 'scripts/sketch.py');
    expect(useSceneStore.getState().scene).toBe(before);
    useSceneStore.getState().setScriptFile('nobody', 'x.py');
    expect(useSceneStore.getState().scene).toBe(before);
    useSceneStore.setState((s) => ({
      scene: { ...s.scene, nodes: s.scene.nodes.map((n) => ({ ...n, state: 'locked' as const })) },
    }));
    const locked = useSceneStore.getState().scene;
    expect(locked.nodes[0].state).toBe('locked');
    useSceneStore.getState().setScriptFile(id, 'x.py');
    expect(useSceneStore.getState().scene).toBe(locked);
  });
});

describe('the script scope', () => {
  beforeEach(() => useSceneStore.getState().resetScene());

  it('reads the declared defaults, then the stored values', () => {
    const { id, modId } = scripted();
    const scope = buildScriptScope(specs);
    const first = scope.read({ nodeId: id, modId }, {});
    expect(first).toEqual({ count: 100, on: true, mode: 'a', ink: '#ff0080' });
    useSceneStore.getState().setScriptValue(id, 'params', [{ name: 'count', number: 7 }]);
    expect(scope.read({ nodeId: id, modId }, {}).count).toBe(7);
  });

  it('builds rows from the declarations alone, in order', () => {
    const rows = buildScriptScope(controls).schema.groups.flatMap((g) => g.rows);
    expect(rows.map((r) => ('path' in r ? [r.path, r.kind, r.label] : r))).toEqual([
      ['pen', 'color', 'Colour'],
      ['count', 'number', 'Count'],
      ['seed', 'number', 'Seed'],
      ['units', 'select', 'Units'],
      ['width', 'number', 'Line width (px)'],
    ]);
    expect(buildScriptScope([]).schema.groups.flatMap((g) => g.rows)).toEqual([]);
  });

  it('a palette and sprites sit where they are declared', () => {
    const dusk = [
      { at: 0, colour: [0, 0, 1, 1] },
      { at: 1, colour: [1, 0.5, 0, 1] },
    ];
    const declared: ScriptParamSpec[] = [
      { name: 'marks', type: 'sprites', default: null, scale: 'none', label: 'Marks' },
      specs[0],
      {
        name: 'tones',
        type: 'palette',
        default: dusk,
        scale: 'none',
        label: 'Tones',
        description: 'Cold to warm',
      },
    ];
    const { id, modId } = scripted();
    const scope = buildScriptScope(declared, id);
    const rows = scope.schema.groups.flatMap((g) => g.rows);
    expect(rows).toMatchObject([
      { path: 'marks', kind: 'script-sprites', label: 'Marks', layerId: id },
      { path: 'count', label: 'Count' },
      { path: 'tones', kind: 'script-palette', label: 'Tones', description: 'Cold to warm' },
    ]);
    // the declared default shows while nothing is stored, and nothing is stored by reading it
    expect(scope.read({ nodeId: id, modId }, {})).toEqual({ marks: [], count: 100, tones: dusk });
    expect(generatorOf(id)).not.toHaveProperty('palette');
    const red = [dusk[0], { at: 1, colour: [1, 0, 0, 1] }];
    scope.write?.('tones', red, { nodeId: id, modId }, {});
    expect(generatorOf(id).palette).toEqual(red);
    expect(scope.read({ nodeId: id, modId }, {}).tones).toEqual(red);
    // the sprite list changes by its own commands: the scope writes nothing for it
    const before = generatorOf(id);
    scope.write?.('marks', [], { nodeId: id, modId }, {});
    expect(generatorOf(id)).toBe(before);
  });

  it('writes ink to the node colour', () => {
    const { id, modId } = scripted();
    const scope = buildScriptScope(controls);
    scope.write?.('pen', '#ff0000', { nodeId: id, modId }, {});
    expect(generatorOf(id).colour).toEqual([1, 0, 0, 1]);
    expect(generatorOf(id).params).toEqual([]);
    expect(scope.read({ nodeId: id, modId }, {}).pen).toBe('#ff0000');
  });

  it('shows the declared default while nothing is stored', () => {
    const { id, modId } = scripted();
    const scope = buildScriptScope(controls);
    expect(scope.read({ nodeId: id, modId }, {})).toEqual({
      pen: '#102030',
      count: 100,
      seed: 7,
      units: 'px',
      width: 1.5,
    });
    // a stored value wins, and only what was written is stored
    scope.write?.('seed', 4.4, { nodeId: id, modId }, {});
    expect(scope.read({ nodeId: id, modId }, {})).toMatchObject({ seed: 4, units: 'px' });
    expect(generatorOf(id)).not.toHaveProperty('units');
  });

  it('writes the whole params list in the order the file declares them', () => {
    const { id, modId } = scripted();
    const scope = buildScriptScope(specs);
    scope.write?.('mode', 'b', { nodeId: id, modId }, {});
    scope.write?.('count', 12, { nodeId: id, modId }, {});
    scope.write?.('ink', '#00ff00', { nodeId: id, modId }, {});
    scope.write?.('on', false, { nodeId: id, modId }, {});
    expect(generatorOf(id).params).toEqual([
      { name: 'count', number: 12 },
      { name: 'on', flag: false },
      { name: 'mode', choice: 'b' },
      { name: 'ink', colour: [0, 1, 0, 1] },
    ]);
  });

  it("writes the node's own values and keeps the colour's alpha", () => {
    const { id, modId } = scripted();
    const scope = buildScriptScope(controls);
    useSceneStore.getState().setScriptValue(id, 'colour', [0, 0, 0, 0.5]);
    scope.write?.('pen', '#ff0000', { nodeId: id, modId }, {});
    scope.write?.('seed', 4.4, { nodeId: id, modId }, {});
    scope.write?.('units', 'px', { nodeId: id, modId }, {});
    scope.write?.('width', 1.5, { nodeId: id, modId }, {});
    expect(generatorOf(id)).toMatchObject({
      colour: [1, 0, 0, 0.5],
      seed: 4,
      units: 'px',
      lineWidth: 1.5,
    });
  });

  it('does nothing on a locked layer', () => {
    const { id } = scripted();
    useSceneStore.setState((st) => ({
      scene: {
        ...st.scene,
        nodes: st.scene.nodes.map((n) => (n.id === id ? { ...n, state: 'locked' as const } : n)),
      },
    }));
    useSceneStore.getState().setScriptValue(id, 'seed', 9);
    expect(generatorOf(id).seed).toBeUndefined();
  });
});

describe('colours and the badge', () => {
  it('converts between #rrggbb and the stored colour', () => {
    expect(hexToColour('#ff8000')).toEqual([1, 128 / 255, 0, 1]);
    expect(colourToHex([1, 128 / 255, 0, 1])).toBe('#ff8000');
    expect(hexToColour('nonsense', 0.25)).toEqual([0, 0, 0, 0.25]);
  });

  it('is red for an error or an untrusted script, amber for warnings, and nothing otherwise', () => {
    const base = { layerId: 'a', warnings: 0, log: [] as [string, string][], running: false };
    expect(badgeOf(undefined)).toBeNull();
    expect(badgeOf(base)).toBeNull();
    expect(badgeOf({ ...base, warnings: 2 })).toBe('warning');
    expect(badgeOf({ ...base, warnings: 2, error: { message: 'x' } })).toBe('error');
    expect(badgeOf({ ...base, error: { code: 'untrusted', message: 'Run this script?' } })).toBe(
      'error',
    );
    expect(firstLine('NameError\nTraceback')).toBe('NameError');
  });
});
