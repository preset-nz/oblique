"""Points, Lines, Stroke and Geometry: columns of numpy, as the core API doc describes them."""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np

from .errors import ScriptError


@dataclass
class Stroke:
    """How an outline is drawn. `width` None means the layer's line width."""

    width: float | None = None
    dash: tuple | None = None
    offset: float = 0.0
    cap: str = "butt"
    join: str = "miter"


class Points:
    """Positions plus attribute columns. A scalar fills a column; a mask or slice selects.

    The columns Oblique draws: `size` (a diameter), `angle` (degrees), `colour` (N x 3, 0 to 1),
    `opacity`, `value` (0 to 1, read through the layer's palette when there is no `colour`) and
    `sprite` (whole numbers: 0 to 3 are Dot, Streak, Ring and Puff, the layer's own sprites follow
    from 4). Any other column stays with the script."""

    def __init__(self, xy, **cols):
        xy = np.array(xy, dtype=float).reshape(-1, 2)
        self._xy = xy
        self.cols: dict[str, np.ndarray] = {"id": np.arange(len(xy))}
        for k, v in cols.items():
            self[k] = v

    @property
    def xy(self):
        return self._xy

    @xy.setter
    def xy(self, v):
        self._xy[:] = v

    def __len__(self):
        return len(self._xy)

    def _select(self, sel):
        p = Points.__new__(Points)
        p._xy = self._xy[sel]
        p.cols = {k: v[sel] for k, v in self.cols.items()}
        return p

    def __getitem__(self, k):
        if isinstance(k, str):
            if k == "xy":
                return self._xy
            if k not in self.cols:
                raise ScriptError(
                    f"no column {k!r}; this set has {', '.join(['xy', *self.cols])}."
                )
            return self.cols[k]
        return self._select(k)

    def __setitem__(self, k, v):
        v = np.asarray(v)
        if v.ndim == 0:
            v = np.full(len(self), v)
        if len(v) != len(self):
            raise ScriptError(
                f"column {k!r} has {len(v)} values for {len(self)} points."
            )
        if k == "xy":
            self._xy = v.astype(float).reshape(-1, 2)
        else:
            self.cols[k] = v

    def __contains__(self, k):
        return k in self.cols

    @staticmethod
    def concat(sets):
        sets = list(sets)
        if not sets:
            return Points(np.zeros((0, 2)))
        p = Points(np.concatenate([s._xy for s in sets]))
        for k in set.intersection(*[set(s.cols) for s in sets]) - {"id"}:
            p.cols[k] = np.concatenate([s.cols[k] for s in sets])
        return p


class Lines:
    """Polylines: `xy` holds every vertex, `starts` has L + 1 entries (line i is
    `starts[i]:starts[i + 1]`), and per-line columns ride in `attrs`."""

    def __init__(self, xy, starts, attrs=None, strokes=None):
        self.xy = np.array(xy, dtype=float).reshape(-1, 2)
        self.starts = np.asarray(starts, dtype=int)
        self.attrs: dict[str, np.ndarray] = dict(attrs or {})
        self.strokes: list[Stroke] = list(strokes) if strokes else [Stroke()]

    def __len__(self):
        return len(self.starts) - 1

    @staticmethod
    def polylines(arrs):
        arrs = list(arrs)
        if not arrs:
            return Lines(np.zeros((0, 2)), np.zeros(1, int))
        parts = [np.asarray(a, dtype=float).reshape(-1, 2) for a in arrs]
        lens = np.array([len(a) for a in parts])
        return Lines(np.concatenate(parts), np.concatenate([[0], np.cumsum(lens)]))

    @staticmethod
    def segments(a, b):
        """Two-point lines from `a` to `b` (arrays or Points); each carries its `a` point's columns."""
        attrs = {}
        if isinstance(a, Points):
            attrs = {k: v for k, v in a.cols.items() if k != "id"}
            a = a.xy
        if isinstance(b, Points):
            b = b.xy
        a = np.asarray(a, dtype=float).reshape(-1, 2)
        b = np.asarray(b, dtype=float).reshape(-1, 2)
        return Lines(
            np.stack([a, b], 1).reshape(-1, 2), np.arange(len(a) + 1) * 2, attrs
        )

    def line(self, i):
        return self.xy[self.starts[i] : self.starts[i + 1]]

    def __getitem__(self, k):
        if isinstance(k, str):
            if k not in self.attrs:
                raise ScriptError(
                    f"no column {k!r}; this set has {', '.join(self.attrs) or 'none'}."
                )
            return self.attrs[k]
        sel = np.arange(len(self))[k]
        sel = np.atleast_1d(sel)
        lens = np.diff(self.starts)[sel]
        new = np.concatenate([[0], np.cumsum(lens)])
        idx = np.repeat(self.starts[sel] - new[:-1], lens) + np.arange(new[-1])
        return Lines(
            self.xy[idx], new, {a: v[sel] for a, v in self.attrs.items()}, self.strokes
        )

    def __setitem__(self, k, v):
        v = np.asarray(v)
        if v.ndim == 0:
            v = np.full(len(self), v)
        if len(v) != len(self):
            raise ScriptError(
                f"column {k!r} has {len(v)} values for {len(self)} lines."
            )
        self.attrs[k] = v

    @staticmethod
    def concat(sets):
        sets = list(sets)
        if not sets:
            return Lines.polylines([])
        xy = np.concatenate([s.xy for s in sets])
        lens = np.concatenate([np.diff(s.starts) for s in sets])
        out = Lines(xy, np.concatenate([[0], np.cumsum(lens)]))
        for k in set.intersection(*[set(s.attrs) for s in sets]) - {"stroke"}:
            out.attrs[k] = np.concatenate([s.attrs[k] for s in sets])
        # strokes of later sets follow the first's; their `stroke` columns are shifted to match
        strokes, cols = [], []
        for s in sets:
            col = s.attrs.get("stroke", np.zeros(len(s), int))
            cols.append(np.where(col < 0, col, col + len(strokes)))
            strokes.extend(s.strokes)
        out.strokes = strokes
        if any("stroke" in s.attrs for s in sets) or len(sets) > 1:
            out.attrs["stroke"] = np.concatenate(cols)
        return out

    def _locate(self, line, t):
        """Where fraction `t` of the way along each line in `line` (an index array) lands: xy."""
        if np.any(np.diff(self.starts) < 1):
            raise ScriptError("a line with no vertices has no points on it.")
        xy, st = self.xy, self.starts
        seg = np.zeros(len(xy))
        seg[1:] = np.hypot(*np.diff(xy, axis=0).T)
        seg[st[:-1]] = 0.0  # a step between two lines isn't length
        cum = np.cumsum(seg)
        a, b = st[:-1][line], st[1:][line] - 1
        base = cum[a]
        s = base + np.clip(t, 0.0, 1.0) * (cum[b] - base)
        j = np.clip(np.searchsorted(cum, s, side="right") - 1, a, np.maximum(b - 1, a))
        j2 = np.minimum(j + 1, b)
        run = cum[j2] - cum[j]
        f = np.divide(s - cum[j], run, out=np.zeros_like(s), where=run > 0)
        return xy[j] + f[:, None] * (xy[j2] - xy[j])

    def _points_on(self, line, t):
        p = Points(self._locate(line, t))
        p["line"] = line
        p["t"] = t
        for k, v in self.attrs.items():
            if k != "stroke":
                p[k] = v[line]
        return p

    def at(self, t):
        """One point per line, at fraction `t` of its length (a number, or one per line).
        Columns `line` and `t`, and the line's own."""
        t = np.broadcast_to(np.asarray(t, dtype=float), (len(self),)).copy()
        return self._points_on(np.arange(len(self)), t)

    def along(self, t):
        """The same fractions on every line: `k` values of `t` give `k` points per line."""
        t = np.atleast_1d(np.asarray(t, dtype=float))
        return self._points_on(
            np.repeat(np.arange(len(self)), len(t)), np.tile(t, len(self))
        )

    def scatter(self, n, rng):
        """`n` points at random along the whole set, spread by length."""
        n = int(n)
        if len(self) == 0 or n <= 0:
            return self._points_on(np.zeros(0, int), np.zeros(0))
        xy, st = self.xy, self.starts
        step = np.hypot(*np.diff(xy, axis=0).T) if len(xy) > 1 else np.zeros(0)
        step = np.concatenate([[0.0], step])
        step[st[:-1]] = 0.0
        cum = np.cumsum(step)
        length = cum[st[1:] - 1] - cum[st[:-1]]
        total = length.sum()
        if not total > 0:
            raise ScriptError("scatter: the lines have no length to put points on.")
        edge = np.concatenate([[0.0], np.cumsum(length)])
        s = rng.random(n) * total
        line = np.clip(np.searchsorted(edge, s, side="right") - 1, 0, len(self) - 1)
        line = np.where(length[line] > 0, line, np.argmax(length > 0))
        t = np.clip(
            (s - edge[line]) / np.where(length[line] > 0, length[line], 1.0), 0, 1
        )
        return self._points_on(line, t)

    def dashed(self, on, off, *more):
        """The whole set gets one dashed style."""
        attrs = {k: v for k, v in self.attrs.items() if k != "stroke"}
        return Lines(self.xy, self.starts, attrs, [Stroke(dash=(on, off, *more))])


class Geometry:
    """What `generate` returns: named sets of points, lines and shapes, kept in order."""

    def __init__(self, points=None, lines=None, shapes=None):
        def named(x, default):
            if x is None:
                return {}
            return dict(x) if isinstance(x, dict) else {default: x}

        self.points: dict[str, Points] = named(points, "points")
        self.lines: dict[str, Lines] = named(lines, "lines")
        self.shapes: dict = named(shapes, "shapes")


def as_geometry(x) -> Geometry:
    if isinstance(x, Geometry):
        return x
    if isinstance(x, Points):
        return Geometry(points=x)
    if isinstance(x, Lines):
        return Geometry(lines=x)
    from .shapes import Shapes

    if isinstance(x, Shapes):
        return Geometry(shapes=x)
    kind = type(x).__name__
    article = "an" if kind[:1].lower() in "aeiou" else "a"
    raise ScriptError(
        f"generate returned {article} {kind}; return Points, Lines, Shapes or Geometry."
    )
