"""Shapes: closed paths with columns, as the shapes API doc describes them: makers, measures,
sides, and cutting and combining (in Rust, through `_cut`). Curves are flattened when they are
made, so every contour is a polygon; which vertices are real corners is remembered here (not on
the wire) so `sides` and `edges` can tell a circle's one side from a hexagon's six."""

from __future__ import annotations

import numpy as np

from . import _cut
from .data import Lines, Points, Stroke, as_xy, closest_on_segments
from .errors import ScriptError

# A curve is flattened until no edge is further than this from the true curve, in px.
FLATTEN_PX = 0.1
MAX_SEGMENTS = 720  # for a whole circle; an arc gets its share
# Px per page unit, set by `Sketch` from its page; 300 dpi in mm when no sketch is running.
_px_per_unit = 300 / 25.4


def set_px_per_unit(v):
    global _px_per_unit
    _px_per_unit = float(v) if v and v > 0 else 1.0


def _dir(deg):
    """Anticlockwise as you see it: 0 right, 90 up the page (y runs down)."""
    a = np.radians(np.asarray(deg, dtype=float))
    return np.stack([np.cos(a), -np.sin(a)], -1)


def _segments(r_px, sweep=360.0):
    """How many straight pieces a curve of radius `r_px` (array) and `sweep` degrees (array) needs."""
    r = np.maximum(np.asarray(r_px, dtype=float), 1e-6)
    step = 2.0 * np.arccos(np.clip(1.0 - FLATTEN_PX / r, 0.0, 1.0))
    n = np.ceil(np.radians(np.abs(sweep)) / np.maximum(step, 1e-3))
    cap = np.ceil(MAX_SEGMENTS * np.abs(sweep) / 360.0)
    return (
        np.clip(n, 4 * np.abs(sweep) / 360.0, np.maximum(cap, 1))
        .clip(min=1)
        .astype(int)
    )


def _turns(xy, contours):
    """How far the outline turns at each vertex, in radians, 0 to pi."""
    at = np.arange(len(xy))
    full = np.diff(contours) > 0
    first, last = contours[:-1][full], contours[1:][full] - 1
    before, after = at - 1, at + 1
    before[first], after[last] = last, first
    u, v = xy - xy[before], xy[after] - xy
    return np.abs(np.arctan2(u[:, 0] * v[:, 1] - u[:, 1] * v[:, 0], (u * v).sum(1)))


def _ragged(starts, sel):
    """Offsets and flat indices for taking items `sel` of a set whose item i is
    `starts[i]:starts[i + 1]`."""
    lens = np.diff(starts)[sel]
    new = np.concatenate([[0], np.cumsum(lens)]).astype(int)
    idx = np.repeat(starts[sel] - new[:-1], lens) + np.arange(new[-1])
    return new, idx.astype(int)


class Shapes:
    """Closed paths. `xy` holds every vertex; contour `c` is `contours[c]:contours[c + 1]` and
    shape `i` is the contours `starts[i]:starts[i + 1]`, so a shape can have holes (drawn
    even-odd). Per-shape columns ride in `attrs`: `fill`, `fill_opacity`, `stroke` (−1 draws
    no outline), `stroke_colour`, `opacity`, and any of the script's own. `lift` is accepted
    and not drawn yet."""

    def __init__(self, xy, contours, starts, corner=None, attrs=None, strokes=None):
        self.xy = np.array(xy, dtype=float).reshape(-1, 2)
        self.contours = np.asarray(contours, dtype=int)
        self.starts = np.asarray(starts, dtype=int)
        self.corner = (
            np.ones(len(self.xy), bool) if corner is None else np.asarray(corner, bool)
        )
        n = len(self.starts) - 1
        self.attrs: dict[str, np.ndarray] = {
            "id": np.arange(n),
            "stroke": np.full(n, -1),
        }
        for k, v in (attrs or {}).items():
            if k != "id":
                self.attrs[k] = v
        self.strokes: list[Stroke] = list(strokes) if strokes else [Stroke()]

    # ------------------------------------------------------------------ columns
    def __len__(self):
        return len(self.starts) - 1

    def __getitem__(self, k):
        if isinstance(k, str):
            if k not in self.attrs:
                raise ScriptError(
                    f"no column {k!r}; this set has {', '.join(self.attrs)}."
                )
            return self.attrs[k]
        sel = np.atleast_1d(np.arange(len(self))[k])
        starts, cidx = _ragged(self.starts, sel)
        contours, vidx = _ragged(self.contours, cidx)
        out = Shapes(
            self.xy[vidx],
            contours,
            starts,
            self.corner[vidx],
            {a: v[sel] for a, v in self.attrs.items()},
            self.strokes,
        )
        return out

    def __setitem__(self, k, v):
        v = np.asarray(v)
        if v.ndim == 0:
            v = np.full(len(self), v)
        elif k in ("fill", "stroke_colour") and v.shape == (3,):
            v = np.tile(v, (len(self), 1))  # one colour for every shape
        if len(v) != len(self):
            raise ScriptError(
                f"column {k!r} has {len(v)} values for {len(self)} shapes."
            )
        self.attrs[k] = v

    def __contains__(self, k):
        return k in self.attrs

    @staticmethod
    def concat(sets):
        sets = list(sets)
        if not sets:
            return Shapes(np.zeros((0, 2)), [0], [0])
        xy = np.concatenate([s.xy for s in sets])
        contours = _join([s.contours for s in sets])
        starts = _join([s.starts for s in sets])
        out = Shapes(xy, contours, starts, np.concatenate([s.corner for s in sets]))
        for k in set.intersection(*[set(s.attrs) for s in sets]) - {"id", "stroke"}:
            out.attrs[k] = np.concatenate([s.attrs[k] for s in sets])
        # later sets' styles follow the first's; their `stroke` columns shift to match
        strokes, cols = [], []
        for s in sets:
            col = s.attrs["stroke"]
            cols.append(np.where(col < 0, col, col + len(strokes)))
            strokes.extend(s.strokes)
        out.strokes = strokes
        out.attrs["stroke"] = np.concatenate(cols)
        return out

    def _carried(self, idx, skip=("id", "stroke", "stroke_colour")):
        return {k: v[idx] for k, v in self.attrs.items() if k not in skip}

    # ------------------------------------------------------------------ making them
    @staticmethod
    def _from_shapes(shapes, carried=None):
        """From a list of shapes, each a list of `(xy, corner)` contours."""
        xy, corner, contours, starts = [], [], [0], [0]
        for contours_of in shapes:
            for c, k in contours_of:
                xy.append(c)
                corner.append(k)
                contours.append(contours[-1] + len(c))
            starts.append(len(contours) - 1)
        out = Shapes(
            np.concatenate(xy) if xy else np.zeros((0, 2)),
            contours,
            starts,
            np.concatenate(corner) if corner else np.zeros(0, bool),
        )
        for k, v in (carried or {}).items():
            out[k] = v
        return out

    @staticmethod
    def _at(at):
        if isinstance(at, Points):
            return (
                np.asarray(at.xy, dtype=float),
                {k: v for k, v in at.cols.items() if k != "id"},
                at,
            )
        return np.asarray(at, dtype=float).reshape(-1, 2), {}, None

    @staticmethod
    def _arg(v, n, pts, what):
        if isinstance(v, str):
            if pts is None or v not in pts.cols:
                raise ScriptError(f"{what}: no column {v!r} to read.")
            v = pts.cols[v]
        try:
            return np.broadcast_to(np.asarray(v, dtype=float), (n,)).copy()
        except ValueError as e:
            raise ScriptError(
                f"{what}: expected one value or {n}, got a different count."
            ) from e

    @staticmethod
    def rects(xy, wh):
        xy = np.asarray(xy, dtype=float).reshape(-1, 2)
        wh = np.broadcast_to(np.asarray(wh, dtype=float).reshape(-1, 2), xy.shape)
        x, y, w, h = xy[:, 0], xy[:, 1], wh[:, 0], wh[:, 1]
        # top left, top right, bottom right, bottom left: sides 0 top, 1 right, 2 bottom, 3 left
        c = np.stack(
            [np.stack(p, 1) for p in ((x, y), (x + w, y), (x + w, y + h), (x, y + h))],
            1,
        )
        n = len(xy)
        return Shapes(c.reshape(-1, 2), np.arange(n + 1) * 4, np.arange(n + 1))

    @staticmethod
    def rect(x, y, w, h):
        return Shapes.rects([[x, y]], [[w, h]])

    @staticmethod
    def circles(at, r):
        """`at` is an (N, 2) array or a Points (whose columns the circles carry); `r` a number,
        an array or a column name. Flattened until no edge is more than 0.1 px off, at the
        page's resolution."""
        xy, carried, pts = Shapes._at(at)
        n = len(xy)
        r = Shapes._arg(r, n, pts, "circles")
        seg = np.maximum(_segments(r * _px_per_unit), 8)
        contours = np.concatenate([[0], np.cumsum(seg)])
        owner = np.repeat(np.arange(n), seg)
        k = np.arange(contours[-1]) - contours[:-1][owner]
        th = 2 * np.pi * k / seg[owner]
        # y-down: increasing angle runs clockwise as you see it
        v = xy[owner] + r[owner, None] * np.stack([np.cos(th), np.sin(th)], -1)
        out = Shapes(v, contours, np.arange(n + 1), np.zeros(len(v), bool))
        for name, col in carried.items():
            out[name] = col
        return out

    @staticmethod
    def polygon(xy):
        return Shapes.polygons([xy])

    @staticmethod
    def polygons(arrs):
        parts = [np.asarray(a, dtype=float).reshape(-1, 2) for a in arrs]
        for a in parts:
            if len(a) < 3:
                raise ScriptError("a polygon needs at least 3 corners.")
        return Shapes._from_shapes([[(a, np.ones(len(a), bool))] for a in parts])

    @staticmethod
    def regular(at, r, sides, angle=0):
        xy, carried, pts = Shapes._at(at)
        n = len(xy)
        r, sd, ang = (Shapes._arg(v, n, pts, "regular") for v in (r, sides, angle))
        shapes = []
        for i in range(n):
            k = int(sd[i])
            if k < 3:
                raise ScriptError("regular: a shape needs at least 3 sides.")
            d = _dir(ang[i] + np.arange(k) * 360.0 / k)
            shapes.append([(xy[i] + r[i] * d, np.ones(k, bool))])
        return Shapes._from_shapes(shapes, carried)

    @staticmethod
    def _arc(c, r, start, sweep):
        m = int(_segments(r * _px_per_unit, sweep))
        return c + r * _dir(start + np.linspace(0.0, sweep, m + 1))

    @staticmethod
    def wedges(at, r, start, sweep):
        xy, carried, pts = Shapes._at(at)
        n = len(xy)
        r, st, sw = (Shapes._arg(v, n, pts, "wedges") for v in (r, start, sweep))
        shapes = []
        for i in range(n):
            arc = Shapes._arc(xy[i], r[i], st[i], sw[i])
            corner = np.zeros(len(arc) + 1, bool)
            corner[[0, 1, -1]] = True  # the centre and the arc's two ends
            shapes.append([(np.vstack([xy[i], arc]), corner)])
        return Shapes._from_shapes(shapes, carried)

    @staticmethod
    def rings(at, r_in, r_out, start=0, sweep=360):
        xy, carried, pts = Shapes._at(at)
        n = len(xy)
        ri, ro, st, sw = (
            Shapes._arg(v, n, pts, "rings") for v in (r_in, r_out, start, sweep)
        )
        shapes = []
        for i in range(n):
            if abs(sw[i]) >= 360:
                parts = []
                for rad in (ro[i], ri[i]):
                    seg = max(int(_segments(rad * _px_per_unit)), 8)
                    th = 2 * np.pi * np.arange(seg) / seg
                    v = xy[i] + rad * np.stack([np.cos(th), np.sin(th)], -1)
                    parts.append((v, np.zeros(seg, bool)))
                shapes.append(parts)
            else:
                outer = Shapes._arc(xy[i], ro[i], st[i], sw[i])
                inner = Shapes._arc(xy[i], ri[i], st[i], sw[i])[::-1]
                corner = np.zeros(len(outer) + len(inner), bool)
                corner[[0, len(outer) - 1, len(outer), -1]] = True
                shapes.append([(np.vstack([outer, inner]), corner)])
        return Shapes._from_shapes(shapes, carried)

    # ------------------------------------------------------------------ measures
    def _contour_areas(self):
        """Signed area of each contour, and its centroid sum (before dividing by 6 A)."""
        xy, c = self.xy, self.contours
        nxt = np.arange(len(xy)) + 1
        nxt[c[1:] - 1] = c[:-1]
        p, q = xy, xy[nxt]
        cross = p[:, 0] * q[:, 1] - q[:, 0] * p[:, 1]

        def per_contour(v):
            cs = np.concatenate([np.zeros((1,) + v.shape[1:]), np.cumsum(v, axis=0)])
            return cs[c[1:]] - cs[c[:-1]]

        return per_contour(cross) / 2.0, per_contour((p + q) * cross[:, None])

    def _owner(self):
        """The shape each contour belongs to, and whether it is the shape's first (the outer)."""
        owner = np.repeat(np.arange(len(self)), np.diff(self.starts))
        first = np.zeros(len(owner), bool)
        first[self.starts[:-1][np.diff(self.starts) > 0]] = True
        return owner, first

    def area(self):
        """Even-odd: the first contour's area less the other contours' (the holes)."""
        a, _ = self._contour_areas()
        owner, first = self._owner()
        return np.bincount(owner, np.where(first, np.abs(a), -np.abs(a)), len(self))

    def centroid(self):
        a, cs = self._contour_areas()
        owner, first = self._owner()
        n = len(self)
        safe = np.where(a == 0, 1.0, a)
        cen = cs / (6.0 * safe)[:, None]
        w = np.where(first, np.abs(a), -np.abs(a))
        out = np.stack([np.bincount(owner, w * cen[:, d], n) for d in (0, 1)], 1)
        area = np.bincount(owner, w, n)
        ok = area != 0
        out[ok] /= area[ok, None]
        if not ok.all():  # a flat shape: the mean of its corners
            vs = self.contours[self.starts]
            for i in np.flatnonzero(~ok):
                out[i] = self.xy[vs[i] : vs[i + 1]].mean(axis=0)
        return out

    def bounds(self):
        if len(self) == 0:
            return np.zeros((0, 4))
        vs = self.contours[self.starts[:-1]]
        lo = np.minimum.reduceat(self.xy, vs, axis=0)
        hi = np.maximum.reduceat(self.xy, vs, axis=0)
        return np.hstack([lo, hi])

    def _side_counts(self):
        """Sides per contour: a contour with no corners (a circle) has one."""
        cs = np.concatenate([[0], np.cumsum(self.corner)])
        k = cs[self.contours[1:]] - cs[self.contours[:-1]]
        return np.maximum(k, 1)

    def sides(self):
        owner, _ = self._owner()
        return np.bincount(owner, self._side_counts(), len(self)).astype(int)

    def contains(self, xy):
        """For each point, the row of the first shape it falls in (even-odd), or -1."""
        xy = np.asarray(xy, dtype=float).reshape(-1, 2)
        out = np.full(len(xy), -1)
        box = self.bounds()
        for i in range(len(self)):
            m = (
                (out < 0)
                & (xy[:, 0] >= box[i, 0])
                & (xy[:, 0] <= box[i, 2])
                & (xy[:, 1] >= box[i, 1])
                & (xy[:, 1] <= box[i, 3])
            )
            if not m.any():
                continue
            px, py = xy[m, 0][:, None], xy[m, 1][:, None]
            inside = np.zeros(m.sum(), bool)
            for c in range(self.starts[i], self.starts[i + 1]):
                v = self.xy[self.contours[c] : self.contours[c + 1]]
                x0, y0 = v[:, 0][None], v[:, 1][None]
                x1, y1 = np.roll(v[:, 0], -1)[None], np.roll(v[:, 1], -1)[None]
                with np.errstate(divide="ignore", invalid="ignore"):
                    cross = ((y0 > py) != (y1 > py)) & (
                        px < (x1 - x0) * (py - y0) / (y1 - y0) + x0
                    )
                inside ^= cross.sum(axis=1) % 2 == 1
            idx = np.flatnonzero(m)
            out[idx[inside]] = i
        return out

    # ------------------------------------------------------------------ sides and outlines
    def edges(self):
        """`Lines`, one per side, with `shape` (the shape's row) and `side`, and the shape's
        columns. A rectangle's sides are 0 top, 1 right, 2 bottom, 3 left."""
        arrs, shape, side = [], [], []
        owner, _ = self._owner()
        seen: dict[int, int] = {}
        for c in range(len(self.contours) - 1):
            a, b = self.contours[c], self.contours[c + 1]
            v, k = self.xy[a:b], np.flatnonzero(self.corner[a:b])
            i = int(owner[c])
            first = seen.get(i, 0)
            if len(k) == 0:
                arrs.append(np.vstack([v, v[:1]]))
                shape.append(i)
                side.append(first)
                seen[i] = first + 1
                continue
            ends = np.concatenate([k[1:], [k[0] + len(v)]])
            for j, (s, e) in enumerate(zip(k, ends)):
                arrs.append(v[np.arange(s, e + 1) % len(v)])
                shape.append(i)
                side.append(first + j)
            seen[i] = first + len(k)
        shape = np.array(shape, dtype=int)
        out = Lines.polylines(arrs)
        out.attrs = {
            "shape": shape,
            "side": np.array(side, dtype=int),
            **self._carried(shape),
        }
        return out

    def outline(self):
        """`Lines`, one closed line per contour (a ring gives two), each with `shape`."""
        c = self.contours
        xy = np.insert(self.xy, c[1:], self.xy[c[:-1]], axis=0)
        owner, _ = self._owner()
        out = Lines(xy, c + np.arange(len(c)))
        out.attrs = {"shape": owner, **self._carried(owner)}
        return out

    def edge_point(self, side, t):
        """One point per shape, at fraction `t` along side `side` (wrapping round its sides)."""
        n = len(self)
        side = np.broadcast_to(np.asarray(side, dtype=int), (n,))
        t = np.broadcast_to(np.asarray(t, dtype=float), (n,))
        ns = self.sides()
        first = np.concatenate([[0], np.cumsum(ns)[:-1]])
        p = self.edges()[first + side % ns].at(t)
        del p.cols["line"]
        return p

    def _segments(self):
        """Every edge of every contour, the last of each closing back to its first: `a`, `b` ends."""
        c = self.contours
        nxt = np.arange(len(self.xy)) + 1
        nxt[c[1:] - 1] = c[:-1]
        return self.xy, self.xy[nxt]

    def distance(self, xy):
        """For each point, how far to the nearest outline of any contour: negative inside a
        shape (a hole is outside), positive outside, 0 on the outline."""
        q = as_xy(xy, "distance")
        if len(self.xy) == 0:
            raise ScriptError("distance: there are no shapes to measure to.")
        a, b = self._segments()
        d = closest_on_segments(q, a, b)[2]
        return np.where(self.contains(q) >= 0, -d, d) + 0.0  # + 0.0 turns -0.0 into 0.0

    # ------------------------------------------------------------------ cutting and combining
    def _pieces(self, raw, corner):
        """The set a kernel's answer makes, each piece with all the columns of its source row."""
        xy, contours, starts, src = raw
        attrs = {k: v[src] for k, v in self.attrs.items()}
        return Shapes(xy, contours, starts, corner, attrs, self.strokes)

    def _cut_corners(self, xy, *others):
        """Which vertices of a cut or combined set are corners: all but those a flattened curve
        already had. Where a cut meets a curve is a new vertex, so a corner."""
        sets = (self, *others)
        rounds = np.concatenate([s.xy[~s.corner] for s in sets])
        if len(rounds) == 0:
            return np.ones(len(xy), bool)
        # float32 vertices come back, so "the same" is a few of its steps
        reach = max(np.abs(s.xy).max(initial=1.0) for s in sets)
        return ~_cut.near_any(xy, rounds, 1e-6 * reach)

    def _offset_corners(self, raw):
        """Which vertices of an offset set are corners. Its edges stay parallel to the old ones,
        so a flattened curve never turns more at a vertex than it did: a corner is a vertex that
        turns more than any curve vertex of the shape it came from. A shape with no corners (a
        circle) still has none."""
        xy, contours, starts, src = raw
        if self.corner.all() or len(xy) == 0:
            return np.ones(len(xy), bool)
        n = len(self)
        of = np.repeat(np.arange(n), np.diff(self.contours[self.starts]))
        most = np.full(n, -1.0)  # no curve: everything is a corner
        curve = ~self.corner
        np.maximum.at(most, of[curve], _turns(self.xy, self.contours)[curve])
        most[np.bincount(of[self.corner], minlength=n) == 0] = np.inf
        row = np.repeat(src, np.diff(contours[starts]))
        # the slack is for float32 vertices on short edges
        return _turns(xy, contours) > most[row] * 1.25 + 0.01

    def split(self, cuts):
        """Cuts the shapes along `cuts` (`Lines`). A cut with a `shape` column cuts only that
        row; one without cuts every shape it crosses. A cut that stops short inside a shape runs
        straight on to its outline. Each piece has its shape's columns, `parent` (the `id` it was
        cut from) and `depth` (one more than its parent's). A shape no cut crosses comes
        through unchanged."""
        raw, cut = _cut.split(self, cuts)
        out = self._pieces(raw, self._cut_corners(raw[0]))
        src = raw[3]
        n = len(self)
        parent = self.attrs.get("parent", np.full(n, -1))
        depth = self.attrs.get("depth", np.zeros(n, int))
        out.attrs["parent"] = np.where(cut, self.attrs["id"][src], parent[src])
        out.attrs["depth"] = depth[src] + cut
        return out

    def _offset(self, d, who):
        raw = _cut.offset(self, d, who)
        return self._pieces(raw, self._offset_corners(raw))

    def inset(self, d):
        """Every outline moved in by `d`. A shape that shrinks to nothing is dropped, and one
        that comes apart gives several."""
        return self._offset(-_cut.number(d, "inset", "the distance"), "inset")

    def offset(self, d):
        """Every outline moved out by `d`, with sharp corners; holes shrink."""
        return self._offset(d, "offset")

    def union(self):
        """Melts the overlapping (or touching) shapes together, each with the columns of the
        first shape that went into it."""
        raw = _cut.union(self)
        return self._pieces(raw, self._cut_corners(raw[0]))

    def clip(self, shapes):
        """Each shape cut to what lies inside all of `shapes`, with its columns."""
        raw = _cut.intersection(self, shapes, "clip")
        return self._pieces(raw, self._cut_corners(raw[0], shapes))

    def __or__(self, other):
        """Both sets melted together; the columns both have are kept."""
        if not isinstance(other, Shapes):
            return NotImplemented
        return Shapes.concat([self, other]).union()

    def __and__(self, other):
        """`a & b`: each shape of `a`, cut to inside all of `b`."""
        return self.clip(other) if isinstance(other, Shapes) else NotImplemented

    def __sub__(self, other):
        """`a - b`: each shape of `a`, cut to outside all of `b`."""
        if not isinstance(other, Shapes):
            return NotImplemented
        raw = _cut.difference(self, other, "-")
        return self._pieces(raw, self._cut_corners(raw[0], other))

    def hatch(self, spacing, angle=0, width=None):
        """`Lines` `spacing` apart filling each shape, with `shape` (its row) and its columns.
        They are measured from the page's corner, so neighbours at one angle line up. `width`
        sets the lines' width."""
        xy, starts, src = _cut.hatch(self, spacing, angle)
        out = Lines(xy, starts, {"shape": src, **self._carried(src)})
        if width is not None:
            out["width"] = _cut.number(width, "hatch", "width")
        return out


def _join(offsets):
    """Joins offset arrays (each starting at 0 and ending at its total) into one."""
    out, base = [np.zeros(1, dtype=int)], 0
    for o in offsets:
        o = np.asarray(o, dtype=int)
        out.append(o[1:] + base)
        base += o[-1]
    return np.concatenate(out)
