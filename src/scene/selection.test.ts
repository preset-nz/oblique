import { beforeEach, describe, expect, it } from 'vitest';
import { type PickHow, pickedIds, useSelectionStore } from './selection';
import { useSceneStore } from './store';
import type { Scene } from './types';

function emptyScene(): Scene {
  return {
    id: 'scene-1',
    nodes: [],
    cameras: [],
    defaultCameraId: null,
    resolution: 'working',
    documentSize: [0, 0],
  };
}

beforeEach(() => {
  useSceneStore.setState({ scene: emptyScene() });
  useSelectionStore.setState({ selection: { kind: 'none' }, also: [] });
});

describe('selection store', () => {
  it('defaults to no selection', () => {
    expect(useSelectionStore.getState().selection).toEqual({ kind: 'none' });
  });

  it('selectNode / clear round-trip', () => {
    useSelectionStore.getState().selectNode('node-1');
    expect(useSelectionStore.getState().selection).toEqual({ kind: 'node', nodeId: 'node-1' });
    useSelectionStore.getState().clear();
    expect(useSelectionStore.getState().selection).toEqual({ kind: 'none' });
  });
});

describe('de-select never touches the scene store (tool-state.md acceptance)', () => {
  it('selecting and clearing a node does not change the scene reference', () => {
    const sceneBefore = useSceneStore.getState().scene;

    useSelectionStore.getState().selectNode('node-1');
    useSelectionStore.getState().clear();

    expect(useSceneStore.getState().scene).toBe(sceneBefore);
  });
});

describe('picking several layers', () => {
  const rows = ['a', 'b', 'c', 'd', 'e'];
  const pick = (id: string, how: PickHow = 'one', shown: readonly string[] = rows) =>
    useSelectionStore.getState().pick(id, how, shown);
  /** The single pick first, then the ones beside it. */
  const picked = () => {
    const { selection, also } = useSelectionStore.getState();
    return pickedIds(selection, also);
  };

  it('Cmd-click adds one beside the single pick, and takes it off again', () => {
    pick('b');
    pick('d', 'toggle');
    pick('a', 'toggle');
    expect(picked()).toEqual(['b', 'd', 'a']);
    pick('d', 'toggle');
    expect(picked()).toEqual(['b', 'a']);
  });

  it('Cmd-click on the single pick hands its place to the topmost of the others', () => {
    pick('b');
    pick('e', 'toggle');
    pick('c', 'toggle');
    pick('b', 'toggle');
    expect(picked()).toEqual(['c', 'e']);
  });

  it('Cmd-click on the only picked layer picks nothing, and on nothing picks one', () => {
    pick('b');
    pick('b', 'toggle');
    expect(useSelectionStore.getState().selection).toEqual({ kind: 'none' });
    pick('c', 'toggle');
    expect(picked()).toEqual(['c']);
  });

  it('Shift-click takes the run from the single pick, downwards and upwards', () => {
    pick('c');
    pick('e', 'run');
    expect(picked()).toEqual(['c', 'd', 'e']);
    pick('a', 'run'); // the new run replaces the old one
    expect(picked()).toEqual(['c', 'a', 'b']);
    pick('c', 'run');
    expect(picked()).toEqual(['c']);
  });

  it('Shift-click takes the rows the list shows, no others', () => {
    pick('a', 'one', ['a', 'c', 'e']);
    pick('e', 'run', ['a', 'c', 'e']);
    expect(picked()).toEqual(['a', 'c', 'e']);
  });

  it('a Cmd or Shift-click after a saved selection, which the list does not show, picks one', () => {
    for (const how of ['toggle', 'run'] as const) {
      useSelectionStore.getState().selectNode('saved');
      pick('c', how);
      expect(picked()).toEqual(['c']);
    }
  });

  it('a plain click, picking a layer from elsewhere and deselecting go back to one', () => {
    for (const back of [
      () => pick('b'),
      () => pick('d'),
      () => useSelectionStore.getState().selectNode('b'),
    ]) {
      pick('b');
      pick('d', 'toggle');
      back();
      expect(useSelectionStore.getState().also).toEqual([]);
    }
    pick('d', 'toggle');
    useSelectionStore.getState().clear();
    expect(picked()).toEqual([]);
  });

  it('a removed layer drops out, and the single pick passes on when it is the one removed', () => {
    pick('b');
    pick('e', 'toggle');
    pick('d', 'toggle');
    useSelectionStore.getState().prune(['a', 'b', 'c', 'e']);
    expect(picked()).toEqual(['b', 'e']);
    pick('a', 'toggle');
    useSelectionStore.getState().prune(['a', 'c', 'e']);
    expect(picked()).toEqual(['a', 'e']);
    useSelectionStore.getState().prune([]);
    expect(useSelectionStore.getState().selection).toEqual({ kind: 'none' });
    expect(picked()).toEqual([]);
  });

  it('leaves a lone pick to the panel repair', () => {
    pick('b');
    useSelectionStore.getState().prune(['a']);
    expect(picked()).toEqual(['b']);
  });
});
