import { describe, expect, it } from 'vitest';
import type { PixelNode } from '@/scene/types';
import {
  computeBufferSize,
  destSizeFor,
  ensureBuffer,
  resolutionFactorFor,
} from './bufferGeometry';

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

describe('resolutionFactorFor', () => {
  it('baked is full resolution, working is half, draft is an eighth', () => {
    expect(resolutionFactorFor('baked')).toBe(1);
    expect(resolutionFactorFor('working')).toBe(1 / 2);
    expect(resolutionFactorFor('draft')).toBe(1 / 8);
  });
});

describe('destSizeFor — the multi-aspect-import fix', () => {
  it('scales a pixel node by its own sourceSize, not documentSize', () => {
    const node = makeNode('n1', { sourceSize: [300, 100] });
    const documentSize: [number, number] = [200, 200]; // different aspect ratio than the node
    expect(destSizeFor(node, 'working', documentSize)).toEqual([150, 50]);
  });
});

describe('computeBufferSize', () => {
  it('scales the document down by the level factor, rounding, minimum 1px', () => {
    expect(computeBufferSize(200, 100, 'working')).toEqual([100, 50]);
    expect(computeBufferSize(200, 100, 'draft')).toEqual([25, 13]);
    expect(computeBufferSize(200, 100, 'baked')).toEqual([200, 100]);
    expect(computeBufferSize(1, 1, 'draft')).toEqual([1, 1]);
  });
});

describe('ensureBuffer', () => {
  it('allocates a new buffer when none exists', () => {
    if (typeof OffscreenCanvas === 'undefined') return; // non-browser test environment
    const buffer = ensureBuffer(null, 100, 50);
    expect(buffer.width).toBe(100);
    expect(buffer.height).toBe(50);
  });

  it('reuses the existing buffer when the size is unchanged', () => {
    if (typeof OffscreenCanvas === 'undefined') return;
    const first = ensureBuffer(null, 100, 50);
    const second = ensureBuffer(first, 100, 50);
    expect(second).toBe(first);
  });

  it('allocates a fresh buffer when the size changed', () => {
    if (typeof OffscreenCanvas === 'undefined') return;
    const first = ensureBuffer(null, 100, 50);
    const second = ensureBuffer(first, 200, 100);
    expect(second).not.toBe(first);
    expect(second.width).toBe(200);
  });
});
