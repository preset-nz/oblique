import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react', async (importActual) =>
  (await import('@/scene/gestureTestKit')).harnessReact(
    await importActual<typeof import('react')>(),
  ),
);
vi.mock('@/scene/store', () => ({
  useSceneStore: <T,>(select: (s: { setNodeTransform: () => void }) => T) =>
    select({ setNodeTransform: () => {} }),
}));

import { expectBalanced, fakeBackend, mount } from '@/scene/gestureTestKit';
import { setTransactionBackend } from '@/scene/transaction';
import type { SceneNode } from '@/scene/types';
import { TransformBox } from './TransformBox';

type El = {
  props?: { children?: unknown; onPointerDown?: (e: unknown) => void } & Record<string, unknown>;
};

/** The first element in a rendered tree whose props match. */
function find(node: unknown, match: (el: El) => boolean): El | undefined {
  if (Array.isArray(node)) {
    for (const child of node) {
      const found = find(child, match);
      if (found) return found;
    }
    return undefined;
  }
  if (typeof node !== 'object' || node === null) return undefined;
  const el = node as El;
  if (el.props && match(el)) return el;
  return find(el.props?.children, match);
}

const press = (el: El) =>
  el.props?.onPointerDown?.({ stopPropagation() {}, preventDefault() {}, clientX: 0, clientY: 0 });
const fire = (type: string) => window.dispatchEvent(new Event(type));

function mountBox() {
  return mount(() =>
    TransformBox({
      node: { id: 'n1' } as SceneNode,
      extent: { w: 100, h: 50 },
      viewScale: 1,
      toDoc: (x, y) => ({ x, y }),
    }),
  );
}

beforeEach(() => vi.stubGlobal('window', new EventTarget()));
afterEach(() => {
  vi.unstubAllGlobals();
  setTransactionBackend(null);
});

describe('TransformBox drag gesture', () => {
  const handle = (tree: unknown, id: string) =>
    find(tree, (el) => el.props?.['data-handle'] === id);

  it('ends on pointerup', () => {
    const backend = fakeBackend();
    const { result, unmount } = mountBox();
    press(handle(result, 'se') as El);
    expect(backend.open).toBe(true);
    fire('pointerup');
    unmount();
    expectBalanced(backend);
    expect(backend.strayEnds).toBe(0);
  });

  it('ends on pointercancel', () => {
    const backend = fakeBackend();
    const { result, unmount } = mountBox();
    press(handle(result, 'rotate') as El);
    expect(backend.open).toBe(true);
    fire('pointercancel');
    expect(backend.open).toBe(false);
    unmount();
    expectBalanced(backend);
    expect(backend.strayEnds).toBe(0);
  });

  it('ends when the box unmounts mid-drag', () => {
    const backend = fakeBackend();
    const { result, unmount } = mountBox();
    press(handle(result, 'n') as El);
    expect(backend.open).toBe(true);
    unmount();
    expectBalanced(backend);
    fire('pointerup');
    expect(backend.strayEnds).toBe(0);
  });
});
