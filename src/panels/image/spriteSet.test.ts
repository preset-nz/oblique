import { describe, expect, it } from 'vitest';
import type { PaletteStop, PixelNode, SceneNode, ScriptGenerator } from '@/scene/types';
import {
  addStopAfter,
  gradientCss,
  spriteCandidates,
  spriteRows,
  withoutStop,
  withStop,
} from './spriteSet';

const gen = (sprites: ScriptGenerator['sprites']): ScriptGenerator => ({
  kind: 'script',
  id: 'g',
  file: 'a.py',
  params: [],
  seed: 0,
  units: 'px',
  colour: [0, 0, 0, 1],
  lineWidth: 1,
  palette: [
    { at: 0, colour: [0, 0, 0, 1] },
    { at: 1, colour: [1, 1, 1, 1] },
  ],
  sprites,
});

const pixel = (
  id: string,
  generator?: ScriptGenerator,
  extra: Partial<PixelNode> = {},
): PixelNode =>
  ({
    id,
    label: id,
    type: 'pixel',
    state: 'active',
    output: 'image',
    modifiers: [],
    visible: true,
    blendMode: 'normal',
    opacity: 1,
    sourcePath: '',
    sourceSize: [10, 10],
    ...(generator ? { generator } : {}),
    ...extra,
  }) as PixelNode;

describe('the sprite rows', () => {
  it("lists the built-in four at 0 to 3 and the layer's own from 4", () => {
    const rows = spriteRows(
      gen([
        { id: 's1', name: 'Mark', layer: 'm' },
        { id: 's2', name: 'gone.png', file: 'gone.png' },
      ]),
      [['warn', "sprite 'gone.png' is missing"]],
    );
    expect(rows.map((r) => [r.index, r.name, r.builtin, r.missing])).toEqual([
      [0, 'Dot', true, false],
      [1, 'Streak', true, false],
      [2, 'Ring', true, false],
      [3, 'Puff', true, false],
      [4, 'Mark', false, false],
      [5, 'gone.png', false, true],
    ]);
    expect(rows[4].own).toBe(0);
    expect(rows[5].own).toBe(1);
  });
});

describe('the layers Add sprite offers', () => {
  it('leaves out the script itself, ones already in the set and ones that read it', () => {
    const script = pixel('art', gen([{ id: 's', name: 'in', layer: 'in' }]));
    const follower = pixel('follower', undefined, {
      modifiers: [
        {
          id: 'm',
          type: 'blur',
          enabled: true,
          params: {},
          driver: {
            kind: 'x',
            nodeId: 'art',
            channel: 'luminance',
            low: 0,
            high: 1,
            invert: false,
          },
        },
      ],
    } as Partial<PixelNode>);
    const nodes: SceneNode[] = [script, pixel('in'), pixel('free'), follower];
    expect(spriteCandidates(nodes, script).map((n) => n.id)).toEqual(['free']);
  });
});

describe('the palette edits', () => {
  const stops = gen([]).palette as PaletteStop[];

  it('a position change keeps the stops in order and inside 0 to 1', () => {
    expect(withStop(stops, 0, { at: 2 }).map((s) => s.at)).toEqual([1, 1]);
    const three = addStopAfter(stops, 0);
    expect(three.map((s) => s.at)).toEqual([0, 0.5, 1]);
    expect(three[1].colour).toEqual([0.5, 0.5, 0.5, 1]);
    expect(withStop(three, 1, { at: -3 }).map((s) => s.at)).toEqual([0, 0, 1]);
  });

  it('never goes under two stops', () => {
    expect(withoutStop(stops, 0)).toBe(stops);
    expect(withoutStop(addStopAfter(stops, 0), 1)).toHaveLength(2);
  });

  it('draws the gradient from the stops in order', () => {
    expect(gradientCss(stops)).toBe(
      'linear-gradient(to right, rgb(0 0 0) 0%, rgb(255 255 255) 100%)',
    );
  });
});
