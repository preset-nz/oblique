"""Points, Lines, Stroke and Geometry: columns of numpy, as the core API doc describes them."""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np

from . import _cut
from .errors import ScriptError
from .vec import Vec

RAY_EPS = 1e-9  # a crossing closer than this along a ray is where the ray starts, not ahead of it
CHUNK = 2_000_000  # most pair distances held at once


def as_xy(v, who):
    """`v` (an (N, 2) array, a single (x, y), or Points) as float (N, 2)."""
    if isinstance(v, Points):
        v = v.xy
    try:
        a = np.asarray(v, dtype=float)
    except (TypeError, ValueError) as e:
        raise ScriptError(f"{who}: expected points as an (N, 2) array.") from e
    if a.size and a.shape[-1] != 2:
        raise ScriptError(
            f"{who}: expected points as an (N, 2) array, got shape {a.shape}."
        )
    return a.reshape(-1, 2)


def closest_on_segments(q, a, b):
    """For each point of `q`, the nearest of the segments `a[i]`-`b[i]`: its index, how far
    along it (0 to 1) and the distance. A zero-length segment is a point. Ties go to the
    lower index."""
    n = len(q)
    idx, u, dist = np.zeros(n, int), np.zeros(n), np.zeros(n)
    e = b - a
    ll = (e * e).sum(1)
    safe = np.where(ll > 0, ll, 1.0)
    step = max(1, CHUNK // max(len(a), 1))
    for i in range(0, n, step):
        qq = q[i : i + step, None, :]
        uu = np.clip(((qq - a[None]) * e[None]).sum(-1) / safe, 0.0, 1.0)
        uu = np.where(ll > 0, uu, 0.0)
        d = qq - (a[None] + uu[..., None] * e[None])
        d2 = (d * d).sum(-1)
        k = d2.argmin(1)
        r = np.arange(len(k))
        idx[i : i + step], u[i : i + step] = k, uu[r, k]
        dist[i : i + step] = np.sqrt(d2[r, k])
    return idx, u, dist


def ray_hits(p, d, a, b):
    """For each ray `p + t * d` (t > 0), the smallest `t` at which it crosses a segment
    `a[i]`-`b[i]`, or inf where it crosses none."""
    out = np.full(len(p), np.inf)
    if len(a) == 0:
        return out
    e = b - a
    step = max(1, CHUNK // len(a))
    for i in range(0, len(p), step):
        pp, dd = p[i : i + step, None, :], d[i : i + step, None, :]
        ap = a[None] - pp
        den = dd[..., 0] * e[None, :, 1] - dd[..., 1] * e[None, :, 0]
        tn = ap[..., 0] * e[None, :, 1] - ap[..., 1] * e[None, :, 0]
        sn = ap[..., 0] * dd[..., 1] - ap[..., 1] * dd[..., 0]
        with np.errstate(divide="ignore", invalid="ignore"):
            t, s = tn / den, sn / den
        hit = (den != 0) & (t > RAY_EPS) & (s >= -1e-9) & (s <= 1 + 1e-9)
        out[i : i + step] = np.where(hit, t, np.inf).min(axis=1)
    return out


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
        """The positions, (N, 2). An ordinary array that also has the vector helpers."""
        return self._xy.view(Vec)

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

    # ------------------------------------------------------------------ links between points
    def _listing(self):
        return ", ".join(self.cols)

    def _parents(self, who, name):
        """The row of the point each point's `name` column names, or -1 for none (a negative id)."""
        if name not in self.cols:
            raise ScriptError(
                f"{who}: no column {name!r}; this set has {self._listing()}."
            )
        par = self.cols[name]
        if par.ndim != 1 or not np.issubdtype(par.dtype, np.integer):
            raise ScriptError(
                f"{who}: column {name!r} doesn't hold ids; this set has {self._listing()}."
            )
        ids = self.cols["id"]
        if len(ids) == 0:
            return np.zeros(0, int)
        order = np.argsort(ids, kind="stable")
        srt = ids[order]
        if (srt[1:] == srt[:-1]).any():
            raise ScriptError(
                f"{who}: this set's ids repeat, so column {name!r} can't say which point it means."
            )
        pos = np.minimum(np.searchsorted(srt, par), len(srt) - 1)
        found = (par >= 0) & (srt[pos] == par)
        if ((par >= 0) & ~found).any():
            raise ScriptError(
                f"{who}: column {name!r} holds values that aren't ids in this set; "
                f"this set has {self._listing()}."
            )
        return np.where(found, order[pos], -1)

    def _depths(self, who, name, pi):
        """Steps from each point up to its seed (a point with no parent), 0 for a seed."""
        n = len(pi)
        r = np.where(pi < 0, np.arange(n), pi)
        d = (pi >= 0).astype(int)
        for _ in range(max(n, 1).bit_length() + 1):
            d = d + d[r]
            r = r[r]
        if (pi[r] >= 0).any():
            raise ScriptError(
                f"{who}: column {name!r} runs in a loop; this set has {self._listing()}."
            )
        return d

    def links(self, col="parent"):
        """One segment from each point to the point its `col` column names (the default,
        `parent`, is what `aggregate` writes). Points with no parent (-1) make none. Each
        segment carries its point's columns."""
        pi = self._parents("links", col)
        has = pi >= 0
        out = Lines.segments(self._xy[has], self._xy[pi[has]])
        out.attrs = {k: v[has] for k, v in self.cols.items() if k not in ("id", col)}
        return out

    def chains(self, col="parent"):
        """The `col` links joined into polylines, split at every fork: each line runs from a
        fork (or a seed) out to the next fork or a tip, and takes its columns from its first
        point out from the fork, the point `links` would take them from. Needs a tree."""
        pi = self._parents("chains", col)
        depth = self._depths("chains", col, pi)
        n = len(pi)
        idx = np.arange(n)
        has = pi >= 0
        up = np.maximum(pi, 0)
        nchild = np.bincount(pi[has], minlength=n)
        # a point starts a line when its parent is a seed or a fork
        start = has & ((pi[up] < 0) | (nchild[up] != 1))
        anc = np.where(start | ~has, idx, pi)
        for _ in range(max(n, 1).bit_length() + 1):
            anc = anc[anc]
        k = int(start.sum())
        rank = np.full(n, -1)
        rank[start] = np.arange(k)
        members = np.flatnonzero(has)
        cid_of = rank[anc[members]]
        order = members[np.lexsort((depth[members], cid_of))]
        cid = rank[anc[order]]
        counts = np.bincount(cid, minlength=k)
        firsts = np.concatenate([[0], np.cumsum(counts)[:-1]]).astype(int)[:k]
        offs = np.concatenate([[0], np.cumsum(counts + 1)]).astype(int)
        verts = np.zeros((offs[-1], 2))
        first = order[firsts]
        if k:
            verts[offs[:-1]] = self._xy[pi[first]]
            pos = np.arange(len(order)) - firsts[cid] + 1 + offs[:-1][cid]
            verts[pos] = self._xy[order]
        out = Lines(verts, offs)
        out.attrs = {
            k_: v[first] for k_, v in self.cols.items() if k_ not in ("id", col)
        }
        return out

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

    # ------------------------------------------------------------------ vertices as points
    def points(self):
        """Every vertex as a point, with columns `line` (which line), `step` (its number along
        that line, from 0) and the line's own columns, but not its stroke style."""
        lens = np.diff(self.starts)
        line = np.repeat(np.arange(len(self)), lens)
        p = Points(self.xy.copy())
        for k, v in self.attrs.items():
            if k != "stroke":
                p[k] = v[line]
        p["line"] = line
        p["step"] = np.arange(len(self.xy)) - self.starts[:-1][line]
        return p

    # ------------------------------------------------------------------ lengthening, shortening, measuring
    def _per_line(self, v, who, what):
        try:
            a = np.broadcast_to(np.asarray(v, dtype=float), (len(self),)).copy()
        except (TypeError, ValueError) as e:
            raise ScriptError(
                f"{who}: {what} takes one number or one per line ({len(self)}); that isn't either."
            ) from e
        if not np.isfinite(a).all():
            raise ScriptError(f"{who}: {what} has values that aren't numbers.")
        return a

    def _cum(self):
        """Distance along its own line at every vertex (each line starts at 0 and runs on,
        so this is one running total with no step between lines)."""
        seg = np.zeros(len(self.xy))
        if len(self.xy) > 1:
            seg[1:] = np.hypot(*np.diff(self.xy, axis=0).T)
        lens = np.diff(self.starts)
        seg[self.starts[:-1][lens > 0]] = 0.0
        return np.cumsum(seg)

    def _lengths(self, cum=None):
        cum = self._cum() if cum is None else cum
        lens = np.diff(self.starts)
        out = np.zeros(len(self))
        ok = lens > 0
        out[ok] = cum[self.starts[1:][ok] - 1] - cum[self.starts[:-1][ok]]
        return out

    def _end_directions(self):
        """Where each line's two ends point (unit vectors, straight on from the line), and
        whether they do: a line with one vertex, or all vertices on one spot, points nowhere."""
        L, st, xy = len(self), self.starts, self.xy
        lens = np.diff(st)
        d = np.zeros((2, L, 2))
        ok = np.zeros((2, L), bool)
        a, b = st[:-1], st[1:] - 1
        two = np.flatnonzero(lens >= 2)
        for end, here, nxt in ((0, a, a + 1), (1, b, b - 1)):
            v = xy[here[two]] - xy[nxt[two]]
            n = np.hypot(v[:, 0], v[:, 1])
            good = n > 0
            d[end, two[good]] = v[good] / n[good, None]
            ok[end, two[good]] = True
            for i in two[
                ~good
            ]:  # a repeated end vertex: look for the first one that differs
                vs = xy[a[i] : b[i] + 1]
                vs = vs if end == 0 else vs[::-1]
                w = vs[0] - vs[1:]
                nz = np.flatnonzero(np.hypot(w[:, 0], w[:, 1]) > 0)
                if len(nz):
                    d[end, i] = w[nz[0]] / np.hypot(*w[nz[0]])
                    ok[end, i] = True
        return d, ok

    def extend(self, start=0, end=0, to=None):
        """Lengthen each end straight on, by `start` and `end` page units (a number, or one per
        line). `to=shapes` instead runs each end on until it meets an outline; an end that
        meets none stays where it is."""
        L = len(self)
        if to is not None:
            from .shapes import Shapes

            if not isinstance(to, Shapes):
                raise ScriptError(f"extend: to= takes Shapes, got {type(to).__name__}.")
            if np.any(np.asarray(start) != 0) or np.any(np.asarray(end) != 0):
                raise ScriptError("extend: give start and end, or to=, not both.")
        else:
            amount = [
                self._per_line(v, "extend", n)
                for v, n in ((start, "start"), (end, "end"))
            ]
            if any((a < 0).any() for a in amount):
                raise ScriptError(
                    "extend: lengths can't be negative; trim shortens a line."
                )
        d, ok = self._end_directions()
        here = np.stack([self.starts[:-1], self.starts[1:] - 1])
        xy = self.xy.copy()
        if to is not None:
            sa, sb = to._segments()
            amount = []
            for end_ in (0, 1):
                at = np.flatnonzero(ok[end_])
                t = np.zeros(L)
                if len(at):
                    h = ray_hits(self.xy[here[end_][at]], d[end_][at], sa, sb)
                    t[at] = np.where(np.isfinite(h), h, 0.0)
                amount.append(t)
        for end_ in (0, 1):
            at = np.flatnonzero(ok[end_] & (amount[end_] > 0))
            xy[here[end_][at]] += d[end_][at] * amount[end_][at, None]
        return Lines(
            xy,
            self.starts.copy(),
            {k: v.copy() for k, v in self.attrs.items()},
            self.strokes,
        )

    def _xy_at(self, line, s, cum):
        """The point `s` along each line in `line` (clamped to its length)."""
        st = self.starts
        a, b = st[:-1][line], st[1:][line] - 1
        s = np.clip(s, 0.0, cum[b] - cum[a]) + cum[a]
        j = np.clip(np.searchsorted(cum, s, side="right") - 1, a, np.maximum(b - 1, a))
        j2 = np.minimum(j + 1, b)
        run = cum[j2] - cum[j]
        f = np.divide(s - cum[j], run, out=np.zeros_like(s), where=run > 0)
        f = np.clip(f, 0.0, 1.0)
        return self.xy[j] + f[:, None] * (self.xy[j2] - self.xy[j])

    def _stretch(self, keep, s0, s1, cum):
        """The lines in `keep` (a mask), each cut to run from `s0` to `s1` along itself."""
        L, st = len(self), self.starts
        lens = np.diff(st)
        kl = np.flatnonzero(keep)
        line_of = np.repeat(np.arange(L), lens)
        base = cum[np.minimum(st[:-1], len(cum) - 1)] if len(cum) else np.zeros(L)
        rel = cum - base[line_of]
        inner = keep[line_of] & (rel > s0[line_of]) & (rel < s1[line_of])
        counts = np.bincount(line_of[inner], minlength=L)
        new = np.concatenate([[0], np.cumsum(counts[kl] + 2)]).astype(int)
        out = np.zeros((new[-1], 2))
        out[new[:-1]] = self._xy_at(kl, s0[kl], cum)
        out[new[1:] - 1] = self._xy_at(kl, s1[kl], cum)
        v = np.flatnonzero(inner)
        ml = line_of[v]
        rank = np.arange(len(v)) - (np.cumsum(counts) - counts)[ml]
        out[new[(np.cumsum(keep) - 1)[ml]] + 1 + rank] = self.xy[v]
        return Lines(out, new, {k: a[kl] for k, a in self.attrs.items()}, self.strokes)

    def trim(self, start=0, end=0):
        """Shorten each end by a length in page units (a number, or one per line). A line
        trimmed to nothing is dropped."""
        a = self._per_line(start, "trim", "start")
        b = self._per_line(end, "trim", "end")
        if (a < 0).any() or (b < 0).any():
            raise ScriptError(
                "trim: lengths can't be negative; extend lengthens a line."
            )
        cum = self._cum()
        length = self._lengths(cum)
        gone = a + b
        keep = (np.diff(self.starts) >= 1) & ~((gone > 0) & (gone >= length))
        return self._stretch(keep, a, length - b, cum)

    def part(self, t0, t1):
        """The stretch of each line between fractions `t0` and `t1` of its length:
        `part(0.25, 0.75)` is the middle half. An empty stretch (`t0 == t1`) is dropped."""
        a = np.clip(self._per_line(t0, "part", "t0"), 0.0, 1.0)
        b = np.clip(self._per_line(t1, "part", "t1"), 0.0, 1.0)
        if (a > b).any():
            raise ScriptError("part: t0 can't be past t1.")
        cum = self._cum()
        length = self._lengths(cum)
        keep = (np.diff(self.starts) >= 1) & (a < b)
        return self._stretch(keep, a * length, b * length, cum)

    def clip(self, shapes):
        """The parts of each line inside `shapes`, with the line's columns. A line that leaves
        and comes back gives several; one wholly outside is dropped."""
        xy, starts, src = _cut.clip_lines(self, shapes)
        return Lines(
            xy, starts, {k: v[src] for k, v in self.attrs.items()}, self.strokes
        )

    def _pieces(self, who):
        """Every straight piece of every line as `a`, `b` ends, with the line it is on, how far
        along that line it starts and how long it is. A one-vertex line is a piece of no length."""
        st, xy = self.starts, self.xy
        lens = np.diff(st)
        line_of = np.repeat(np.arange(len(self)), lens)
        i = (
            np.flatnonzero(line_of[:-1] == line_of[1:])
            if len(xy) > 1
            else np.zeros(0, int)
        )
        dot = st[:-1][lens == 1]
        if len(i) + len(dot) == 0:
            raise ScriptError(f"{who}: there are no lines to measure to.")
        cum = self._cum()
        a = np.concatenate([xy[i], xy[dot]])
        b = np.concatenate([xy[i + 1], xy[dot]])
        line = np.concatenate([line_of[i], line_of[dot]])
        along = np.concatenate([cum[i] - cum[st[:-1][line_of[i]]], np.zeros(len(dot))])
        return a, b, line, along

    def nearest(self, xy):
        """For each point of `xy`, the closest place on any line of the set: `Points` there,
        with columns `line` (which line), `t` (how far along it, 0 to 1) and `distance`."""
        q = as_xy(xy, "nearest")
        a, b, line, along = self._pieces("nearest")
        k, u, dist = closest_on_segments(q, a, b)
        ln = line[k]
        length = self._lengths()[ln]
        s = along[k] + u * np.hypot(*(b[k] - a[k]).T)
        t = np.divide(s, length, out=np.zeros_like(s), where=length > 0)
        out = Points(a[k] + u[:, None] * (b[k] - a[k]))
        out["line"], out["t"], out["distance"] = ln, np.clip(t, 0.0, 1.0), dist
        return out

    def distance(self, xy):
        """How far each point of `xy` is from the nearest line of the set."""
        q = as_xy(xy, "distance")
        a, b, _, _ = self._pieces("distance")
        return closest_on_segments(q, a, b)[2]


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
