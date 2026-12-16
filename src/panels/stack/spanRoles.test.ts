import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import type { PixelNode, SceneNode } from '@/scene/types';
import { spanRoles } from './spanRoles';

function makeNode(id: string, overrides: Partial<PixelNode> = {}): PixelNode {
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
    dirty: { draft: false, working: false },
    sourcePath: `/pics/${id}.png`,
    sourceSize: [200, 100],
    ...overrides,
  };
}

describe('spanRoles', () => {
  const img = (id: string) => makeNode(id);
  const mask = (id: string) => makeNode(id, { output: 'mask' });

  it("Georg's layout: members indent under the mask above them", () => {
    const nodes = [mask('m1'), img('a'), img('b'), mask('m2'), img('c')];
    expect(spanRoles(nodes)).toEqual(['head', 'member', 'member', 'head', 'member']);
  });

  it('nodes above every mask are unspanned', () => {
    const nodes = [img('top'), mask('m'), img('under')];
    expect(spanRoles(nodes)).toEqual(['none', 'head', 'member']);
  });

  it('a mask at the stack bottom has no members', () => {
    expect(spanRoles([img('a'), mask('m')])).toEqual(['none', 'head']);
    expect(spanRoles([mask('m')])).toEqual(['head']);
  });

  it('a stack with no masks is all unspanned; empty stack is empty', () => {
    expect(spanRoles([img('a'), img('b')])).toEqual(['none', 'none']);
    expect(spanRoles([])).toEqual([]);
  });

  it('adjacent masks are each a head with no members between them', () => {
    expect(spanRoles([mask('m1'), mask('m2'), img('a')])).toEqual(['head', 'head', 'member']);
  });

  it('re-derives on output toggle, reorder and delete', () => {
    const a = img('a');
    const b = img('b');
    const c = img('c');
    expect(spanRoles([a, b, c])).toEqual(['none', 'none', 'none']);
    // toggle b to mask: c becomes its member
    const b2 = { ...b, output: 'mask' as const };
    expect(spanRoles([a, b2, c])).toEqual(['none', 'head', 'member']);
    // reorder: mask to the top
    expect(spanRoles([b2, a, c])).toEqual(['head', 'member', 'member']);
    // delete the mask: back to none
    expect(spanRoles([a, c])).toEqual(['none', 'none']);
  });

  it('ignores visibility: a hidden mask still heads its span', () => {
    const hidden = makeNode('m', { output: 'mask', visible: false });
    expect(spanRoles([hidden, img('a')])).toEqual(['head', 'member']);
  });
});

// Held equal to Rust's `Plan::spans` (`oblique-render`, `plan.rs`): both read the render-parity
// document and both must give the roles in this one file. Delete-webview-cook, guess 2.
describe('spanRoles against the compositor (Plan::spans) on the render-parity document', () => {
  const docs = '../../../crates/oblique-render/tests/docs/';
  const read = (name: string): unknown =>
    JSON.parse(readFileSync(new URL(docs + name, import.meta.url), 'utf8'));

  it('gives the roles Rust derives from the same document', () => {
    const doc = read('render-parity.oblique') as {
      nodes: {
        id: string;
        path: string;
        values?: { output?: string; visible?: boolean };
        orders?: { stack?: string[] };
      }[];
    };
    const byId = new Map(doc.nodes.map((n) => [n.id, n]));
    const stack = doc.nodes.find((n) => n.path === '/layers')?.orders?.stack ?? [];
    const nodes = stack.map((id) => {
      const v = byId.get(id)?.values ?? {};
      return makeNode(id, {
        output: v.output === 'mask' ? 'mask' : 'image',
        visible: v.visible ?? true,
      });
    }) as SceneNode[];
    expect(nodes.length).toBeGreaterThan(0);
    expect(spanRoles(nodes)).toEqual(read('render-parity.span-roles.json'));
  });
});
