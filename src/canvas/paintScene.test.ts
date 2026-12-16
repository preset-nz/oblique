import { describe, expect, it, vi } from 'vitest';
import * as compositor from '@/compositor/composite';
import { blitScene, computeBufferSize, ensureBuffer, viewChangeNeedsPaint } from './paintScene';

describe('pan and zoom never ask for a composite (Rust composites; the viewport only blits)', () => {
  const view = { x: 0, y: 0, scale: 1 };
  const base = { view, docW: 100, docH: 80 };

  it('a pan or zoom repaints; the cursor moving does not; a document resize does', () => {
    expect(viewChangeNeedsPaint({ ...base, view: { ...view, x: 5 } }, base)).toBe(true);
    expect(viewChangeNeedsPaint({ ...base, view: { ...view, scale: 2 } }, base)).toBe(true);
    expect(viewChangeNeedsPaint({ ...base }, base)).toBe(false);
    expect(viewChangeNeedsPaint({ ...base, docW: 200 }, base)).toBe(true);
  });

  it('a repaint is a blit: the compositor is not called', () => {
    const composite = vi.spyOn(compositor, 'compositeScene');
    const drawImage = vi.fn();
    const ctx = new Proxy(
      { drawImage },
      { get: (t, k) => (k in t ? t[k as 'drawImage'] : () => {}) },
    );
    blitScene(ctx as unknown as CanvasRenderingContext2D, {} as OffscreenCanvas, 100, 80);
    expect(drawImage).toHaveBeenCalledWith(expect.anything(), 0, 0, 100, 80);
    expect(composite).not.toHaveBeenCalled();
    composite.mockRestore();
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
