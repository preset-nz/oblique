import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import * as cache from './cache';
import { deleteNode } from './deleteNode';
import * as sources from './sources';
import { useSceneStore } from './store';
import type { PixelNode } from './types';

function pixelNode(id: string, overrides: Partial<PixelNode> = {}): PixelNode {
  return {
    id,
    label: 'Layer',
    type: 'pixel',
    state: 'active',
    output: 'image',
    cameraId: null,
    modifiers: [],
    visible: true,
    blendMode: 'normal',
    opacity: 1,
    sourcePath: '/tmp/a.png',
    sourceSize: [100, 100],
    ...overrides,
  };
}

function fakeBitmap(): ImageBitmap {
  return { width: 100, height: 100, close: vi.fn() } as unknown as ImageBitmap;
}

beforeEach(() => {
  cache.clearAll();
  sources.clearAll();
  useSceneStore.setState({
    scene: {
      ...useSceneStore.getState().scene,
      nodes: [pixelNode('a'), pixelNode('b')],
    },
  });
});

describe('deleteNode', () => {
  it('removes the node from the scene and leaves the others', () => {
    deleteNode('a');

    const ids = useSceneStore.getState().scene.nodes.map((n) => n.id);
    expect(ids).toEqual(['b']);
  });

  it('evicts and closes the thumbnail of the deleted node only', () => {
    const thumbA = fakeBitmap();
    const thumbB = fakeBitmap();
    cache.setThumb('a', thumbA);
    cache.setThumb('b', thumbB);

    deleteNode('a');

    expect(cache.getThumb('a')).toBeUndefined();
    expect(thumbA.close).toHaveBeenCalled();
    expect(cache.getThumb('b')).toBe(thumbB);
    expect(thumbB.close).not.toHaveBeenCalled();
  });

  it('drops the decoded source bitmap', () => {
    const source = fakeBitmap();
    sources.set('a', source);

    deleteNode('a');

    expect(sources.get('a')).toBeUndefined();
  });

  describe('when the store drops the layer later (a command that has to come back first)', () => {
    const { removeNode } = useSceneStore.getState();
    afterEach(() => useSceneStore.setState({ removeNode }));

    it('evicts only once the layer is gone from the scene', () => {
      useSceneStore.setState({ removeNode: vi.fn() }); // sent, not yet answered
      const bitmap = fakeBitmap();
      cache.setThumb('a', bitmap);
      sources.set('a', bitmap);

      deleteNode('a');
      expect(cache.getThumb('a')).toBe(bitmap);
      expect(sources.get('a')).toBe(bitmap);
      expect(bitmap.close).not.toHaveBeenCalled();

      // the update lands: the layer goes
      removeNode('a');
      expect(cache.getThumb('a')).toBeUndefined();
      expect(sources.get('a')).toBeUndefined();
      expect(bitmap.close).toHaveBeenCalled();
    });

    it('a refused remove (the layer stays) evicts nothing', () => {
      useSceneStore.setState({ removeNode: vi.fn() });
      const bitmap = fakeBitmap();
      cache.setThumb('a', bitmap);
      deleteNode('a');
      useSceneStore.setState({ bakingNodeIds: new Set(['b']) }); // other store changes
      expect(cache.getThumb('a')).toBe(bitmap);
      expect(bitmap.close).not.toHaveBeenCalled();
      removeNode('a'); // leave nothing waiting for later tests
    });
  });
});
