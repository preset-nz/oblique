import { describe, expect, it } from 'vitest';
import { applyMatrix, docToLocalMatrix, localToDocMatrix } from './maskRasterize';
import { IDENTITY_TRANSFORM_2D } from './types';

// The canvas-side inverse check (docToLocalMatrix against transform2d.ts's
// localToWorld) lives in canvas/transform2d.test.ts — scene/ tests can't
// import canvas/ (depcruise). Here: known-value checks only.

describe('docToLocalMatrix', () => {
  it('identity transform maps document coords straight through', () => {
    const m = docToLocalMatrix(IDENTITY_TRANSFORM_2D, 100, 50);
    expect(applyMatrix(m, 0, 0)).toEqual({ x: 0, y: 0 });
    expect(applyMatrix(m, 100, 50)).toEqual({ x: 100, y: 50 });
  });

  it('undoes a pure translation', () => {
    const m = docToLocalMatrix({ ...IDENTITY_TRANSFORM_2D, x: 30, y: -10 }, 100, 50);
    // The node's local origin sits at document (30, -10).
    expect(applyMatrix(m, 30, -10)).toEqual({ x: 0, y: 0 });
    expect(applyMatrix(m, 130, 40)).toEqual({ x: 100, y: 50 });
  });

  it('undoes scale about the node centre', () => {
    const m = docToLocalMatrix({ ...IDENTITY_TRANSFORM_2D, scaleX: 2, scaleY: 2 }, 100, 50);
    // Centre is invariant under scale-about-centre.
    expect(applyMatrix(m, 50, 25)).toEqual({ x: 50, y: 25 });
    // Document (150, 75) is 2x from centre -> local (100, 50).
    expect(applyMatrix(m, 150, 75)).toEqual({ x: 100, y: 50 });
  });

  it('undoes a 90° rotation about the node centre', () => {
    const m = docToLocalMatrix({ ...IDENTITY_TRANSFORM_2D, rotation: Math.PI / 2 }, 100, 50);
    // localToWorld maps local (100, 25) -> centre + R90·(50, 0) = (50, 75).
    const local = applyMatrix(m, 50, 75);
    expect(local.x).toBeCloseTo(100);
    expect(local.y).toBeCloseTo(25);
  });
});

describe('localToDocMatrix', () => {
  it('is the exact inverse of docToLocalMatrix for an arbitrary transform', () => {
    const t = { x: 37, y: -12, scaleX: 1.8, scaleY: 0.6, rotation: 0.7 };
    const fwd = localToDocMatrix(t, 100, 50);
    const inv = docToLocalMatrix(t, 100, 50);

    for (const p of [
      { x: 0, y: 0 },
      { x: 100, y: 50 },
      { x: 12.5, y: 43 },
    ]) {
      const roundTrip = applyMatrix(
        inv,
        applyMatrix(fwd, p.x, p.y).x,
        applyMatrix(fwd, p.x, p.y).y,
      );
      expect(roundTrip.x).toBeCloseTo(p.x);
      expect(roundTrip.y).toBeCloseTo(p.y);
    }
  });

  it('places a pure translation where the compositor paints it', () => {
    const m = localToDocMatrix({ ...IDENTITY_TRANSFORM_2D, x: 30, y: -10 }, 100, 50);
    expect(applyMatrix(m, 0, 0)).toEqual({ x: 30, y: -10 });
    expect(applyMatrix(m, 100, 50)).toEqual({ x: 130, y: 40 });
  });
});
