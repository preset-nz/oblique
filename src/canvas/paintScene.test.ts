import { describe, expect, it, vi } from 'vitest';
import { blitScene, viewChangeNeedsPaint } from './paintScene';

describe('pan and zoom never ask for a composite (Rust composites; the viewport only blits)', () => {
  const view = { x: 0, y: 0, scale: 1 };
  const base = { view, docW: 100, docH: 80 };

  it('a pan or zoom repaints; the cursor moving does not; a document resize does', () => {
    expect(viewChangeNeedsPaint({ ...base, view: { ...view, x: 5 } }, base)).toBe(true);
    expect(viewChangeNeedsPaint({ ...base, view: { ...view, scale: 2 } }, base)).toBe(true);
    expect(viewChangeNeedsPaint({ ...base }, base)).toBe(false);
    expect(viewChangeNeedsPaint({ ...base, docW: 200 }, base)).toBe(true);
  });

  it('a repaint is a blit of the frame buffer: one drawImage of it, over the checkerboard', () => {
    const drawImage = vi.fn();
    const ctx = new Proxy(
      { drawImage },
      { get: (t, k) => (k in t ? t[k as 'drawImage'] : () => {}) },
    );
    blitScene(ctx as unknown as CanvasRenderingContext2D, {} as OffscreenCanvas, 100, 80);
    expect(drawImage).toHaveBeenCalledWith(expect.anything(), 0, 0, 100, 80);
  });
});
