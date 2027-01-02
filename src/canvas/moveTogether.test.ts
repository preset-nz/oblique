import { describe, expect, it } from 'vitest';
import type { SceneNode, Transform2D } from '@/scene/types';
import { movedTogether, movers } from './moveTogether';

const at = (x: number, y: number): Transform2D => ({ x, y, scaleX: 1, scaleY: 1, rotation: 0 });

const layer = (id: string, over: Partial<SceneNode> = {}) =>
  ({ id, state: 'active', ...over }) as SceneNode;

describe('movers', () => {
  it('takes the picked layers in the order picked, each from where it is', () => {
    const nodes = [layer('a', { transform2d: at(1, 2) }), layer('b'), layer('c')];
    expect(movers(nodes, ['c', 'a', 'gone'])).toEqual([
      { id: 'c', start: at(0, 0) },
      { id: 'a', start: at(1, 2) },
    ]);
  });

  it('refuses the lot when one of them is locked', () => {
    const nodes = [layer('a'), layer('b', { state: 'locked' }), layer('c')];
    expect(movers(nodes, ['a', 'b'])).toBeNull();
    expect(movers(nodes, ['a', 'c'])).toHaveLength(2);
  });
});

describe('movedTogether', () => {
  it('moves the others by the offset the lead ended up with, keeping their own size and angle', () => {
    const lead = { id: 'a', start: at(10, 10) };
    const other = { id: 'b', start: { x: -5, y: 100, scaleX: 2, scaleY: 3, rotation: 1 } };
    // 13, 4 is where the lead landed, a snap included
    expect(movedTogether(lead, at(13, 4), [other])).toEqual([
      { id: 'a', transform2d: at(13, 4) },
      { id: 'b', transform2d: { x: -2, y: 94, scaleX: 2, scaleY: 3, rotation: 1 } },
    ]);
  });
});
