import type { Transform2D } from './types';

/**
 * A node's placement as matrices: document space to the node's own local pixels, and back. The
 * sidecar selection tools map document <-> cooked buffer with them. A cook's masks are
 * rasterised by Rust (`oblique_raster::rasterize_vector_mask`), which does the same arithmetic
 * in its own `matrix.rs`.
 *
 * The mapping is the inverse of `canvas/transform2d.ts`'s `localToWorld`, reimplemented here as a
 * flat 2D matrix because `scene/` must not import `canvas/` (depcruise).
 * `canvas/transform2d.test.ts` cross-checks the two stay inverses of each other.
 */

/** Column-major 2D affine matrix, `[a, b, c, d, e, f]` as `ctx.setTransform` takes it. */
export type Matrix2D = [number, number, number, number, number, number];

/**
 * Document-space → node-local matrix for a node with transform `t` and
 * source extent `w`×`h` — the inverse of localToWorld's
 * `world = centre + R(rotation)·S(scale)·(local - localCentre)`:
 * `local = S⁻¹·R⁻¹·(world - centre) + localCentre`.
 */
export function docToLocalMatrix(t: Transform2D, w: number, h: number): Matrix2D {
  const cos = Math.cos(t.rotation);
  const sin = Math.sin(t.rotation);
  const sx = t.scaleX === 0 ? 0 : 1 / t.scaleX;
  const sy = t.scaleY === 0 ? 0 : 1 / t.scaleY;
  const cx = t.x + w / 2;
  const cy = t.y + h / 2;

  // Row 1 of S⁻¹·R⁻¹ is (cos, sin)/scaleX; row 2 is (-sin, cos)/scaleY.
  const a = cos * sx;
  const c = sin * sx;
  const b = -sin * sy;
  const d = cos * sy;
  const e = w / 2 - (a * cx + c * cy);
  const f = h / 2 - (b * cx + d * cy);
  return [a, b, c, d, e, f];
}

/**
 * Forward companion of `docToLocalMatrix`: a node's placement matrix —
 * authored/local space -> composited document space (scale/rotate about the
 * raster centre `(t.x + w/2, t.y + h/2)`, matching the compositor's
 * `withNodeTransform` convention). Exact algebraic inverse of
 * `docToLocalMatrix` for the same `(t, w, h)`.
 */
export function localToDocMatrix(t: Transform2D, w: number, h: number): Matrix2D {
  const cos = Math.cos(t.rotation);
  const sin = Math.sin(t.rotation);
  const cx = t.x + w / 2;
  const cy = t.y + h / 2;

  const a = cos * t.scaleX;
  const b = sin * t.scaleX;
  const c = -sin * t.scaleY;
  const d = cos * t.scaleY;
  const e = cx - (a * (w / 2) + c * (h / 2));
  const f = cy - (b * (w / 2) + d * (h / 2));
  return [a, b, c, d, e, f];
}

/** Apply a `Matrix2D` to a point. */
export function applyMatrix(m: Matrix2D, x: number, y: number): { x: number; y: number } {
  return { x: m[0] * x + m[2] * y + m[4], y: m[1] * x + m[3] * y + m[5] };
}
