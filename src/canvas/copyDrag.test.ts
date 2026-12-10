import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ImportDeps } from '@/project/import';
import { useProjectMetaStore } from '@/project/projectMeta';
import { duplicateNode } from '@/scene/duplicateNode';
import { expectBalanced, fakeBackend } from '@/scene/gestureTestKit';
import * as sources from '@/scene/sources';
import { useSceneStore } from '@/scene/store';
import { setTransactionBackend } from '@/scene/transaction';
import type { PixelNode } from '@/scene/types';
import { beginCopyDrag } from './copyDrag';
import { applyMove, type Point } from './transform2d';

const original = (): PixelNode => ({
  id: 'a',
  label: 'Eye',
  type: 'pixel',
  state: 'active',
  output: 'image',
  cameraId: null,
  modifiers: [],
  visible: true,
  blendMode: 'normal',
  opacity: 1,
  dirty: { draft: false, working: false },
  sourcePath: '/tmp/eye.png',
  sourceSize: [100, 60],
  transform2d: { x: 30, y: 40, scaleX: 1, scaleY: 1, rotation: 0 },
});

const nodes = () => useSceneStore.getState().scene.nodes;
const get = (id: string) => nodes().find((n) => n.id === id);

/** A source whose decode the test releases by hand: the copy is not ready until `release()`. */
function slowDeps() {
  let release: () => void = () => undefined;
  const gate = new Promise<void>((r) => {
    release = r;
  });
  const decode = vi.fn(async () => {
    await gate;
    return { width: 100, height: 60, close: vi.fn() } as unknown as ImageBitmap;
  });
  const deps: ImportDeps = { readFile: vi.fn(async () => new Uint8Array([1])), decode };
  return { deps, decode, release };
}

/** What the Viewport wires: select the copy, drag only the copy from the press. */
function press(deps: ImportDeps, start: Point = { x: 0, y: 0 }) {
  const selected: string[] = [];
  const moved: string[] = [];
  let startTransform = get('a')?.transform2d as NonNullable<PixelNode['transform2d']>;
  const drag = beginCopyDrag({
    sourceId: 'a',
    start,
    duplicate: (id) => duplicateNode(id, deps),
    onCopy: (id) => selected.push(id),
    onBegin: (id) => {
      startTransform = get(id)?.transform2d as typeof startTransform;
    },
    onMove: (id, to) => {
      moved.push(id);
      useSceneStore
        .getState()
        .setNodeTransform(id, applyMove(startTransform, { x: to.x - start.x, y: to.y - start.y }));
    },
  });
  return { drag, selected, moved };
}

beforeEach(() => {
  sources.clearAll();
  sources.useSourceMissingStore.setState({ missing: {} });
  useProjectMetaStore.setState({ path: null });
  useSceneStore.setState({
    scene: {
      id: 'scene-1',
      nodes: [original()],
      cameras: [],
      defaultCameraId: null,
      resolution: 'working',
      documentSize: [200, 200],
    },
    bakingNodeIds: new Set(),
  });
});

afterEach(() => setTransactionBackend(null));

describe('beginCopyDrag (Alt-drag)', () => {
  it('duplicates once, moves the copy and not the original, in one begin and one end', async () => {
    const backend = fakeBackend();
    const { deps, decode, release } = slowDeps();
    const { drag, selected, moved } = press(deps);
    expect(backend.begins).toBe(1); // the step is open before the copy exists
    release();
    await vi.waitFor(() => expect(selected).toHaveLength(1));
    const copyId = selected[0];
    drag.move({ x: 5, y: 7 }, false);
    drag.move({ x: 10, y: 20 }, false);
    drag.end();

    await vi.waitFor(() => expect(backend.ends).toBe(1));
    expect(decode).toHaveBeenCalledTimes(1);
    expect(nodes()).toHaveLength(2);
    expect(new Set(moved)).toEqual(new Set([copyId]));
    expect(get(copyId)?.transform2d).toMatchObject({ x: 40, y: 60 });
    expect(get('a')?.transform2d).toMatchObject({ x: 30, y: 40 }); // the original stays put
    expect(backend).toMatchObject({ begins: 1, ends: 1, strayEnds: 0 });
    expectBalanced(backend);
  });

  it('keeps the step open until the copy exists when the pointer is released first', async () => {
    const backend = fakeBackend();
    const { deps, release } = slowDeps();
    const { drag, selected, moved } = press(deps);
    drag.move({ x: 9, y: 9 }, false); // moved while the copy is still decoding
    drag.end(); // and released
    await Promise.resolve();
    expect(backend.ends).toBe(0);
    release();
    await vi.waitFor(() => expect(backend.ends).toBe(1));
    // the copy is the selection, and sits on the original: a released drag moves nothing
    expect(selected).toHaveLength(1);
    expect(moved).toEqual([]);
    expect(get(selected[0])?.transform2d).toEqual(get('a')?.transform2d);
    expectBalanced(backend);
  });

  it('catches the copy up with a move made before it existed', async () => {
    const backend = fakeBackend();
    const { deps, release } = slowDeps();
    const { drag, selected, moved } = press(deps);
    drag.move({ x: 3, y: 4 }, false);
    expect(moved).toEqual([]);
    release();
    await vi.waitFor(() => expect(selected).toHaveLength(1));
    expect(moved).toEqual([selected[0]]);
    expect(get(selected[0])?.transform2d).toMatchObject({ x: 33, y: 44 });
    drag.end();
    await vi.waitFor(() => expect(backend.ends).toBe(1));
  });

  it('a release without moving leaves the copy exactly in place, selected, in one step', async () => {
    const backend = fakeBackend();
    const { deps, release } = slowDeps();
    const { drag, selected, moved } = press(deps);
    release();
    await vi.waitFor(() => expect(selected).toHaveLength(1));
    drag.end();
    await vi.waitFor(() => expect(backend.ends).toBe(1));
    expect(moved).toEqual([]);
    expect(get(selected[0])?.transform2d).toEqual(get('a')?.transform2d);
    expect(nodes().map((n) => n.id)).toEqual([selected[0], 'a']); // directly above the original
    expectBalanced(backend);
  });

  it('closes the step when the original went while the copy was being made', async () => {
    const backend = fakeBackend();
    const { deps, release } = slowDeps();
    const { drag, selected } = press(deps);
    useSceneStore.setState({ scene: { ...useSceneStore.getState().scene, nodes: [] } });
    release();
    drag.end();
    await vi.waitFor(() => expect(backend.ends).toBe(1));
    expect(selected).toEqual([]);
    expect(nodes()).toEqual([]);
    expectBalanced(backend);
  });
});
