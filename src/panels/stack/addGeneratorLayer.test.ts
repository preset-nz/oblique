import { beforeEach, describe, expect, it } from 'vitest';
import { useSelectionStore } from '@/scene/selection';
import { useSceneStore } from '@/scene/store';
import type { PixelNode } from '@/scene/types';
import { type OpDescriptor, useOpsCacheStore } from '@/sidecar/opsCache';
import { addGeneratorLayer, generatorOps } from './addGeneratorLayer';

const SOLID: OpDescriptor = {
  name: 'solid',
  label: 'Solid Colour',
  backend: 'python',
  category: 'generate',
  params: [
    { name: 'colour', type: 'color', default: '#000000', scale: 'none' },
    { name: 'opacity', type: 'float', default: 1, min: 0, max: 1, scale: 'none' },
  ],
};
const INVERT: OpDescriptor = { name: 'invert', backend: 'python', category: 'colour', params: [] };

beforeEach(() => {
  useSceneStore.getState().resetScene();
  useSceneStore.getState().setDocumentSize([640, 480]);
  useOpsCacheStore.getState().setOps([SOLID, INVERT]);
  useSelectionStore.getState().clear();
});

describe('Layer > Add > Solid Colour (addGeneratorLayer)', () => {
  it("lists only the backend's generate ops", () => {
    expect(generatorOps([SOLID, INVERT]).map((o) => o.name)).toEqual(['solid']);
  });

  it('adds a page-sized black layer on top of the stack, selected, named for the op', () => {
    useSceneStore.getState().addPixelNode({ sourcePath: '/a.png', sourceSize: [10, 10] });
    const id = addGeneratorLayer('solid') as string;
    const { nodes } = useSceneStore.getState().scene;
    expect(nodes[0].id).toBe(id);
    const layer = nodes[0] as PixelNode;
    expect(layer).toMatchObject({
      label: 'Solid Colour',
      sourcePath: '',
      sourceSize: [640, 480],
      dirty: { draft: true, working: true },
    });
    expect(layer.generator).toMatchObject({
      op: 'solid',
      params: { colour: '#000000', opacity: 1 },
    });
    expect(useSelectionStore.getState().selection).toEqual({ kind: 'node', nodeId: id });
  });

  it('adds nothing for an op the sidecar has not reported, or one that is not a generator', () => {
    expect(addGeneratorLayer('nope')).toBeNull();
    expect(addGeneratorLayer('invert')).toBeNull();
    expect(useSceneStore.getState().scene.nodes).toHaveLength(0);
    useOpsCacheStore.getState().setOps([]);
    expect(addGeneratorLayer('solid')).toBeNull();
  });
});
