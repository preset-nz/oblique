"""Cutting and combining, in Rust: hands a set's arrays to `oblique_kernels` (which calls
`preset-geometry`) and turns the answer back into arrays. Columns are the caller's to carry,
by the `source` row that comes with every piece."""

from __future__ import annotations

import math

import numpy as np

from .errors import ScriptError

MAX_HATCH_LINES = 100_000  # per shape; the crate draws none past it


def _kernels():
    # imported on first use, so a script that never cuts doesn't load it
    import oblique_kernels

    return oblique_kernels


def number(v, who, what):
    """`v` as one finite number, or a sentence saying what it was."""
    a = np.asarray(v)
    if a.ndim == 0 and a.dtype.kind in "iuf" and math.isfinite(a):
        return float(a)
    raise ScriptError(f"{who}: {what} must be one number.")


def _xy(xy):
    return np.ascontiguousarray(xy, dtype=np.float32)


def _shapes(s, who):
    if not hasattr(s, "contours"):
        raise ScriptError(f"{who}: expected Shapes, got {type(s).__name__}.")
    return _xy(s.xy), s.contours.astype(np.uint32), s.starts.astype(np.uint32)


def _lines(ln, who):
    if hasattr(ln, "contours") or not hasattr(ln, "starts"):
        raise ScriptError(f"{who}: expected Lines, got {type(ln).__name__}.")
    return _xy(ln.xy), ln.starts.astype(np.uint32)


def _back(out):
    xy, *offsets = out
    return (xy.reshape(-1, 2).astype(float), *(o.astype(int) for o in offsets))


def split(shapes, cuts):
    """`(xy, contours, starts, source), cut`"""
    target = cuts.attrs.get("shape") if hasattr(cuts, "attrs") else None
    if target is not None:
        target = np.ascontiguousarray(target, dtype=np.int64)
    out, cut = _kernels().shapes_split(
        _shapes(shapes, "split"), _lines(cuts, "split"), target
    )
    return _back(out), cut


def offset(shapes, d, who):
    return _back(
        _kernels().shapes_offset(_shapes(shapes, who), number(d, who, "the distance"))
    )


def union(shapes):
    return _back(_kernels().shapes_union(_shapes(shapes, "union")))


def intersection(a, b, who):
    return _back(_kernels().shapes_intersection(_shapes(a, who), _shapes(b, who)))


def difference(a, b, who):
    return _back(_kernels().shapes_difference(_shapes(a, who), _shapes(b, who)))


def clip_lines(lines, shapes):
    """`xy, starts, source`"""
    return _back(_kernels().lines_clip(_lines(lines, "clip"), _shapes(shapes, "clip")))


def hatch(shapes, spacing, angle):
    """`xy, starts, source`"""
    spacing = number(spacing, "hatch", "spacing")
    angle = number(angle, "hatch", "angle")
    if spacing <= 0:
        raise ScriptError("hatch: spacing must be more than 0.")
    if len(shapes):
        b = shapes.bounds()
        widest = np.hypot(b[:, 2] - b[:, 0], b[:, 3] - b[:, 1]).max()
        if widest / spacing >= MAX_HATCH_LINES:
            raise ScriptError(
                f"hatch: a spacing of {spacing:g} needs too many lines for a shape this size."
            )
    return _back(_kernels().shapes_hatch(_shapes(shapes, "hatch"), spacing, angle))


def near_any(q, p, tol):
    """For each vertex of `q`, whether one of `p` lies within about `tol`."""
    if len(q) == 0 or len(p) == 0:
        return np.zeros(len(q), bool)
    lo = np.minimum(q.min(axis=0), p.min(axis=0))

    def cell(v):
        return np.floor((v - lo) / tol).astype(np.int64)

    def key(c):
        return (c[:, 0] + 1) * (1 << 31) + c[:, 1] + 1

    have, at = np.unique(key(cell(p))), cell(q)
    out = np.zeros(len(q), bool)
    for dx in (-1, 0, 1):
        for dy in (-1, 0, 1):
            out |= np.isin(key(at + (dx, dy)), have)
    return out
