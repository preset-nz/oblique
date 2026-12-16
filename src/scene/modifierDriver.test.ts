/**
 * A modifier's driver (Epic 27, blur-radius.md): the store's side. A pixel layer sets one of an
 * op's values per pixel; the consumer is dirty whenever the layer is, never the reverse; cycles
 * (through masks and drivers alike) are refused; deleting the layer drops the driver.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import { rowsFromScene, sceneFromRows } from '@/rhizome/adapter';
import { dependsOnLayer, followRefusal, pixelDriversOf } from './maskInputs';
import { useSceneStore } from './store';
import type { Modifier, ModifierDriver, PixelNode, Scene, SceneNode } from './types';

function pixel(id: string, overrides: Partial<PixelNode> = {}): PixelNode {
  return {
    id,
    label: id,
    type: 'pixel',
    state: 'active',
    output: 'image',
    cameraId: null,
    modifiers: [],
    visible: true,
    blendMode: 'normal',
    opacity: 1,
    sourcePath: `/tmp/${id}.png`,
    sourceSize: [100, 80],
    ...overrides,
  };
}

function follows(nodeId: string, overrides: Partial<ModifierDriver> = {}): ModifierDriver {
  return {
    kind: 'radius',
    nodeId,
    channel: 'luminance',
    low: 0,
    high: 1,
    invert: true,
    ...overrides,
  };
}

function blur(id: string, driver?: ModifierDriver): Modifier {
  return {
    id,
    type: 'gaussian_blur',
    enabled: true,
    params: { radius: 4 },
    ...(driver ? { driver } : {}),
  };
}

function scene(nodes: SceneNode[]): Scene {
  return {
    id: 'scene-1',
    nodes,
    cameras: [],
    defaultCameraId: null,
    resolution: 'working',
    documentSize: [100, 80],
    maskRefs: {},
  };
}

/** Photo's blur `m1` follows `depth`, which has a blur `dm` of its own. */
function drivenScene(): Scene {
  return scene([
    pixel('depth', { modifiers: [blur('dm')] }),
    pixel('photo', { modifiers: [blur('m1', follows('depth'))] }),
  ]);
}

const state = () => useSceneStore.getState();
const node = (id: string) => state().scene.nodes.find((n) => n.id === id);
const lookups = (s: Scene) => ({
  getNode: (id: string) => s.nodes.find((n) => n.id === id),
  getRef: (id: string) => s.maskRefs?.[id],
});

describe('the driver graph', () => {
  it('a followed layer is a driver of the consumer, once, in modifier order', () => {
    const s = scene([
      pixel('a'),
      pixel('b'),
      pixel('photo', {
        modifiers: [blur('m1', follows('b')), blur('m2', follows('a')), blur('m3', follows('b'))],
      }),
    ]);
    const { getRef } = lookups(s);
    expect(pixelDriversOf(s.nodes[2], getRef)).toEqual(['b', 'a']);
    expect(pixelDriversOf(s.nodes[0], getRef)).toEqual([]);
  });

  it('a layer depends on what it follows, through chains', () => {
    const s = scene([
      pixel('c'),
      pixel('b', { modifiers: [blur('bm', follows('c'))] }),
      pixel('a', { modifiers: [blur('am', follows('b'))] }),
    ]);
    const { getNode, getRef } = lookups(s);
    expect(dependsOnLayer('a', 'c', getNode, getRef)).toBe(true);
    expect(dependsOnLayer('c', 'a', getNode, getRef)).toBe(false);
  });

  it('followRefusal gives the reason for itself, a cycle and a non-pixel layer, and null otherwise', () => {
    const s = drivenScene();
    const { getNode, getRef } = lookups(s);
    expect(followRefusal('photo', 'depth', getNode, getRef)).toBeNull();
    expect(followRefusal('photo', 'photo', getNode, getRef)).toMatch(/its own modifiers/);
    expect(followRefusal('depth', 'photo', getNode, getRef)).toBe(
      "“photo” already takes its look from “depth”, so “depth” can't follow it.",
    );
    expect(followRefusal('photo', 'nope', getNode, getRef)).toMatch(/pixel layer/);
  });
});

describe('setModifierDriver', () => {
  beforeEach(() =>
    useSceneStore.setState({
      scene: scene([pixel('depth'), pixel('photo', { modifiers: [blur('m1')] })]),
    }),
  );

  it('binds the layer with its numbers', () => {
    expect(
      state().setModifierDriver('photo', 'm1', 'depth', {
        kind: 'radius',
        channel: 'alpha',
        low: 0.2,
        high: 0.8,
        invert: false,
      }),
    ).toBe(true);
    expect(node('photo')?.modifiers[0].driver).toEqual(
      follows('depth', { channel: 'alpha', low: 0.2, high: 0.8, invert: false }),
    );
    expect(node('photo')?.modifiers[0].maskId).toBeUndefined();
  });

  it('refuses a cycle, itself, a missing layer and a locked consumer, changing nothing', () => {
    useSceneStore.setState({ scene: drivenScene() });
    const before = state().scene;
    const numbers = {
      kind: 'radius',
      channel: 'luminance' as const,
      low: 0,
      high: 1,
      invert: false,
    };
    expect(state().setModifierDriver('depth', 'dm', 'photo', numbers)).toBe(false);
    expect(state().setModifierDriver('photo', 'm1', 'photo', numbers)).toBe(false);
    expect(state().setModifierDriver('photo', 'm1', 'nope', numbers)).toBe(false);
    expect(state().scene).toBe(before);
    useSceneStore.setState({
      scene: scene([pixel('depth'), pixel('photo', { modifiers: [blur('m1')], state: 'locked' })]),
    });
    const locked = state().scene;
    expect(state().setModifierDriver('photo', 'm1', 'depth', numbers)).toBe(false);
    expect(state().scene).toBe(locked);
  });

  it('removeModifierDriver takes it off, and does nothing when there is none', () => {
    const plain = state().scene;
    state().removeModifierDriver('photo', 'm1');
    expect(state().scene).toBe(plain);
    useSceneStore.setState({ scene: drivenScene() });
    state().removeModifierDriver('photo', 'm1');
    expect('driver' in (node('photo')?.modifiers[0] ?? {})).toBe(false);
    expect(node('depth')?.modifiers).toHaveLength(1);
  });
});

describe('a followed layer in the store', () => {
  beforeEach(() => useSceneStore.setState({ scene: drivenScene() }));

  it('hiding the layer keeps the driver', () => {
    state().setNodeProp('depth', { visible: false });
    expect(node('photo')?.modifiers[0].driver).toEqual(follows('depth'));
  });

  it('deleting the layer drops the driver, so the consumer is undriven', () => {
    state().removeNode('depth');
    expect('driver' in (node('photo')?.modifiers[0] ?? {})).toBe(false);
  });

  it('a duplicate of the consumer follows the same layer with its own copy of the numbers', () => {
    const copy = state().duplicateNode('photo') as string;
    const d = node(copy)?.modifiers[0].driver;
    expect(d).toEqual(follows('depth'));
    expect(d).not.toBe(node('photo')?.modifiers[0].driver);
  });
});

describe('the driver in the tree', () => {
  it('survives scene to rows and back, beside a mask', () => {
    const s = drivenScene();
    s.nodes[1].modifiers[0].maskId = 'm1';
    s.maskRefs = {
      m1: {
        id: 'm1',
        kind: 'pixel',
        nodeId: 'depth',
        channel: 'alpha',
        low: 0.1,
        high: 0.9,
        invert: false,
      },
    };
    const back = sceneFromRows(rowsFromScene(s));
    expect(back?.nodes[1].modifiers[0].driver).toEqual(follows('depth'));
    expect(back?.nodes[1].modifiers[0].maskId).toBe('m1');
    expect(back?.maskRefs?.m1).toMatchObject({ nodeId: 'depth', channel: 'alpha' });
    expect(back?.nodes[0].modifiers[0].driver).toBeUndefined();
  });

  it('a driver binding\'s `refId: ""` (Rust declares it on the slot) is not read into the driver', () => {
    const rows = rowsFromScene(drivenScene());
    const mod = [...rows.values()].find((r) => r.name === 'm1');
    const binding = mod?.bindings?.[0];
    if (binding?.values) binding.values.refId = '';
    expect(sceneFromRows(rows)?.nodes[1].modifiers[0].driver).toEqual(follows('depth'));
  });
});
