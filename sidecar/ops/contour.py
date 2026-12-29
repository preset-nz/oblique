"""`contour`: a pen line where the value of a picture jumps (guidance:
`features/contour.md`).

Three fields can carry the jump. `edge` is the picture's own alpha, and the line
runs where it crosses `threshold`: the outline of a figure. `tone` is its
lightness over white paper. A followed layer (the `source` driver) replaces
either with that layer's plane, so a depth layer gives the line where one part
passes in front of another. Tone and layer planes are searched for steps of at
least `_JUMP * threshold ** 2`, so one slider serves both: its default, 0.5, is
the figure's edge for the outline and a jump of 0.1 elsewhere.

**Lines are geometry, not thresholded pixels.** The jump is located between
pixels (`_outline`, `_steps`) as points joined into pieces, the pieces are
relaxed to take out stair steps, small ones are dropped, and each pixel's
coverage comes from its distance to what is left. So `width` and `min_piece`
are the only spatial params.

**The line is added to the picture.** It is centred on the jump and composited
over the input, so it reaches half its width past a figure's edge. With
`paper_is_alpha` the output is the line alone. Nothing is found at the picture's
border: a figure cut off by the page gets no line along the cut.

Pure and deterministic: no randomness, no threads.
"""

from __future__ import annotations

from typing import Any

import numpy as np

from ops import LUMA_B709, LUMA_G709, LUMA_R709, D, P, hex_to_rgb01, op
from ops._morphology import _filter_disc

_MAX_WIDTH = 64.0

# Widest line measured pixel by pixel; a wider one is this, grown by a disc.
_SPLAT_WIDTH = 6.0

# Passes of the relaxation that takes the stair steps out of a piece.
_RELAX_PASSES = 3

# The step a tone or layer plane needs at a `threshold` of 1.
_JUMP = 0.4

# Peak central difference of a unit step after the [1, 2, 1] / 4 smoothing, so
# the gradient reads as the height of the step.
_STEP_RESPONSE = 0.375

# A step piece may fade to this share of the jump without breaking.
_FADE = 0.5

# The longest break closed between a step piece's end and what lies ahead of it.
_GAP = 4

Points = tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray]


def _outline(field: np.ndarray, level: float) -> Points:
    """Where `field` crosses `level` (marching squares). Returns `x, y` of the
    crossings between neighbouring pixels and `a, b`, the pairs of them that
    are joined inside a 2x2 cell."""
    h, w = field.shape
    inside = field >= level
    xs: list[np.ndarray] = []
    ys: list[np.ndarray] = []
    ids = []
    count = 0
    for dy, dx in ((0, 1), (1, 0)):
        crosses = inside[: h - dy, : w - dx] != inside[dy:, dx:]
        y, x = np.nonzero(crosses)
        v0 = field[y, x]
        at = (level - v0) / (field[y + dy, x + dx] - v0)
        xs.append(x + at * dx)
        ys.append(y + at * dy)
        index = np.full(crosses.shape, -1, dtype=np.int32)
        index[y, x] = np.arange(count, count + y.size)
        count += y.size
        ids.append(index)
    across, down = ids

    # The four sides of every cell, as point ids (-1 where nothing crosses).
    top, bottom = across[:-1, :], across[1:, :]
    left, right = down[:, :-1], down[:, 1:]
    crossed = sum((s >= 0).astype(np.uint8) for s in (top, bottom, left, right))

    cy, cx = np.nonzero(crossed == 2)
    sides = np.stack([s[cy, cx] for s in (top, right, bottom, left)], axis=1)
    sides = np.sort(sides, axis=1)
    a, b = [sides[:, 2]], [sides[:, 3]]

    # A saddle: the cell's mean says which two corners are joined.
    sy, sx = np.nonzero(crossed == 4)
    mean = (
        field[sy, sx] + field[sy, sx + 1] + field[sy + 1, sx] + field[sy + 1, sx + 1]
    ) / 4.0
    joined = (mean >= level) == inside[sy, sx]
    t, r = top[sy, sx], right[sy, sx]
    bot, lef = bottom[sy, sx], left[sy, sx]
    a += [t, np.where(joined, lef, r)]
    b += [np.where(joined, r, lef), bot]

    return (
        np.concatenate(xs).astype(np.float32),
        np.concatenate(ys).astype(np.float32),
        np.concatenate(a),
        np.concatenate(b),
    )


def _smooth(field: np.ndarray) -> np.ndarray:
    """One [1, 2, 1] / 4 pass each way, edges repeated."""
    p = np.pad(field, 1, mode="edge")
    rows = (p[:-2] + 2.0 * p[1:-1] + p[2:]) * np.float32(0.25)
    return (rows[:, :-2] + 2.0 * rows[:, 1:-1] + rows[:, 2:]) * np.float32(0.25)


def _steps(field: np.ndarray, jump: float) -> tuple[Points, np.ndarray]:
    """Where `field` steps: the ridge of its gradient (non-maximum suppression),
    placed between pixels by a parabola through the three samples across it.
    Returns the points and joins, and which points reach `jump`; the rest
    reach `_FADE` of it and only count as part of a piece that does."""
    h, w = field.shape
    p = np.pad(_smooth(field), 1, mode="edge")
    gx = (p[1:-1, 2:] - p[1:-1, :-2]) * np.float32(0.5 / _STEP_RESPONSE)
    gy = (p[2:, 1:-1] - p[:-2, 1:-1]) * np.float32(0.5 / _STEP_RESPONSE)
    size = np.hypot(gx, gy)

    y, x = np.nonzero(size >= np.float32(jump * _FADE))
    mid = size[y, x]
    # The gradient's direction, to the nearest of 0, 45, 90 and 135 degrees.
    turn = np.round(np.arctan2(gy[y, x], gx[y, x]) / (np.pi / 4.0)).astype(np.int64) % 4
    dx = np.array([1, 1, 0, -1])[turn]
    dy = np.array([0, 1, 1, 1])[turn]
    before = size[np.clip(y - dy, 0, h - 1), np.clip(x - dx, 0, w - 1)]
    after = size[np.clip(y + dy, 0, h - 1), np.clip(x + dx, 0, w - 1)]
    ridge = (mid > before) & (mid >= after)
    y, x, mid, dx, dy, before, after = (
        v[ridge] for v in (y, x, mid, dx, dy, before, after)
    )

    bend = before - 2.0 * mid + after
    off = np.divide(
        0.5 * (before - after), bend, out=np.zeros_like(mid), where=bend < 0
    )
    off = np.clip(off, -0.5, 0.5)

    index = np.full((h, w), -1, dtype=np.int32)
    index[y, x] = np.arange(y.size)
    a, b = [], []
    for oy, ox in ((0, 1), (1, -1), (1, 0), (1, 1)):
        ny, nx = y + oy, x + ox
        here = np.nonzero((ny < h) & (nx >= 0) & (nx < w))[0]
        there = index[ny[here], nx[here]]
        a.append(here[there >= 0])
        b.append(there[there >= 0])

    points = (
        (x + off * dx).astype(np.float32),
        (y + off * dy).astype(np.float32),
        np.concatenate(a),
        np.concatenate(b),
    )
    return points, mid >= np.float32(jump)


def _bridge(points: Points, h: int, w: int) -> Points:
    """Joins each end to the nearest point ahead of it, up to `_GAP` px away:
    suppression leaves short breaks where steps meet."""
    x, y, a, b = points
    ends = np.concatenate([a, b])
    other = np.concatenate([b, a])
    vx, vy = x[other] - x[ends], y[other] - y[ends]
    length = np.maximum(np.hypot(vx, vy), 1e-6)
    degree = np.maximum(np.bincount(ends, minlength=x.size), 1)
    # The mean way to the neighbours: near unit length when all lie one side.
    mx = np.bincount(ends, weights=vx / length, minlength=x.size) / degree
    my = np.bincount(ends, weights=vy / length, minlength=x.size) / degree
    pull = np.hypot(mx, my)
    end = np.nonzero(pull > 0.7)[0]
    if end.size == 0:
        return points

    px = np.clip(np.round(x).astype(np.int64), 0, w - 1)
    py = np.clip(np.round(y).astype(np.int64), 0, h - 1)
    index = np.full((h, w), -1, dtype=np.int32)
    index[py, px] = np.arange(x.size)

    best = np.full(end.size, np.inf)
    to = np.full(end.size, -1, dtype=np.int64)
    for oy in range(-_GAP, _GAP + 1):
        for ox in range(-_GAP, _GAP + 1):
            qx, qy = px[end] + ox, py[end] + oy
            here = np.nonzero((qx >= 0) & (qx < w) & (qy >= 0) & (qy < h))[0]
            q = index[qy[here], qx[here]]
            here, q = here[q >= 0], q[q >= 0]
            e = end[here]
            rx, ry = x[q] - x[e], y[q] - y[e]
            far = np.hypot(rx, ry)
            # within 60 degrees of straight on, and not a neighbour already
            ahead = -(rx * mx[e] + ry * my[e]) > 0.5 * pull[e] * far
            better = ahead & (far > 1.5) & (far <= _GAP) & (far < best[here])
            best[here[better]] = far[better]
            to[here[better]] = q[better]
    found = to >= 0
    return x, y, np.concatenate([a, end[found]]), np.concatenate([b, to[found]])


def _relax(x: np.ndarray, y: np.ndarray, a: np.ndarray, b: np.ndarray) -> Points:
    """Moves each point halfway to the mean of its neighbours, `_RELAX_PASSES`
    times. Ends (fewer than two neighbours) stay, so no piece gets shorter."""
    ends = np.concatenate([a, b])
    other = np.concatenate([b, a])
    degree = np.bincount(ends, minlength=x.size)
    inner = degree >= 2
    for _ in range(_RELAX_PASSES):
        for v in (x, y):
            total = np.bincount(ends, weights=v[other], minlength=x.size)
            v[inner] = 0.5 * v[inner] + 0.5 * total[inner] / degree[inner]
    return x, y, a, b


def _pieces(count: int, a: np.ndarray, b: np.ndarray) -> np.ndarray:
    """Connected pieces: for each point, the lowest point index it is joined to."""
    label = np.arange(count)
    while True:
        la, lb = label[a], label[b]
        if np.array_equal(la, lb):
            return label
        low = np.minimum(la, lb)
        np.minimum.at(label, la, low)
        np.minimum.at(label, lb, low)
        while True:
            jumped = label[label]
            if np.array_equal(jumped, label):
                break
            label = jumped


def _keep(points: Points, strong: np.ndarray | None, min_piece: float) -> Points:
    """Drops the pieces smaller than `min_piece` across (the longer side of the
    box round them) and, for steps, the ones with no strong point."""
    x, y, a, b = points
    label = _pieces(x.size, a, b)
    big = np.ones(x.size, dtype=bool)
    if min_piece > 0:
        span = np.zeros(x.size, dtype=np.float32)
        for v in (x, y):
            low = np.full(x.size, np.inf, dtype=np.float32)
            high = np.full(x.size, -np.inf, dtype=np.float32)
            np.minimum.at(low, label, v)
            np.maximum.at(high, label, v)
            span = np.maximum(span, high - low)
        big = span[label] >= min_piece
    if strong is not None:
        anchored = np.zeros(x.size, dtype=bool)
        anchored[label[strong]] = True
        big &= anchored[label]

    index = np.cumsum(big) - 1
    joined = big[a]
    return x[big], y[big], index[a[joined]], index[b[joined]]


def _distance(points: Points, h: int, w: int, reach: float) -> np.ndarray:
    """Each pixel's distance to the nearest join or point, where that is under
    `reach`; infinity elsewhere."""
    x, y, a, b = points
    # A point with no neighbour is a join to itself, so it still marks.
    alone = np.ones(x.size, dtype=bool)
    alone[a] = False
    alone[b] = False
    lone = np.nonzero(alone)[0]
    a, b = np.concatenate([a, lone]), np.concatenate([b, lone])

    out = np.full(h * w, np.inf, dtype=np.float32)
    if a.size == 0:
        return out.reshape(h, w)

    ax, ay = x[a], y[a]
    ux, uy = x[b] - ax, y[b] - ay
    long2 = ux * ux + uy * uy
    inverse = np.divide(1.0, long2, out=np.zeros_like(long2), where=long2 > 0)
    cx = np.round(ax + ux * 0.5).astype(np.int64)
    cy = np.round(ay + uy * 0.5).astype(np.int64)

    # Furthest a pixel within `reach` of a join can be from the join's own pixel.
    span = reach + float(np.sqrt(long2.max())) / 2.0 + 0.71
    side = int(np.ceil(span))
    for oy in range(-side, side + 1):
        for ox in range(-side, side + 1):
            if ox * ox + oy * oy > span * span:
                continue
            px, py = cx + ox, cy + oy
            rx, ry = px - ax, py - ay
            along = np.clip((rx * ux + ry * uy) * inverse, 0.0, 1.0)
            d = np.hypot(rx - along * ux, ry - along * uy).astype(np.float32)
            hit = (d < reach) & (px >= 0) & (px < w) & (py >= 0) & (py < h)
            np.minimum.at(out, py[hit] * w + px[hit], d[hit])
    return out.reshape(h, w)


def _coverage(points: Points, h: int, w: int, width: float) -> np.ndarray:
    """The line's coverage in 0..1: the exact overlap of a 1 px pixel with a
    stroke `width` wide, so a line under a pixel wide reads as a faint one."""
    half = min(width, _SPLAT_WIDTH) / 2.0
    d = _distance(points, h, w, half + 0.5)
    cov = np.clip(
        np.minimum(d + 0.5, half) - np.maximum(d - 0.5, -half), 0.0, 1.0
    ).astype(np.float32)

    grow = (width - min(width, _SPLAT_WIDTH)) / 2.0
    rows, cols = np.nonzero(cov.any(axis=1))[0], np.nonzero(cov.any(axis=0))[0]
    if grow <= 0.0 or rows.size == 0:
        return cov
    pad = int(np.ceil(grow))
    box = (
        slice(max(0, rows[0] - pad), rows[-1] + pad + 1),
        slice(max(0, cols[0] - pad), cols[-1] + pad + 1),
    )
    part = cov[box]
    low = int(np.floor(grow))
    frac = np.float32(grow - low)
    grown = _filter_disc(part, low, "max")
    if frac > 0:
        grown = grown * (1 - frac) + _filter_disc(part, low + 1, "max") * frac
    cov[box] = grown
    return cov


def _lightness(img: np.ndarray) -> np.ndarray:
    """Luma over white paper, so a transparent pixel reads as paper."""
    rgb = img[..., :3].astype(np.float32)
    luma = (
        rgb[..., 0] * np.float32(LUMA_R709)
        + rgb[..., 1] * np.float32(LUMA_G709)
        + rgb[..., 2] * np.float32(LUMA_B709)
    ) / np.float32(255.0)
    alpha = img[..., 3].astype(np.float32) / np.float32(255.0)
    return luma * alpha + (1 - alpha)


def _line(
    img: np.ndarray,
    params: dict[str, Any],
    plane: np.ndarray | None,
) -> np.ndarray:
    """The line's coverage for one cook."""
    h, w = img.shape[:2]
    width = max(0.0, min(_MAX_WIDTH, float(params.get("width", 4.0))))
    threshold = max(0.1, min(1.0, float(params.get("threshold", 0.5))))
    min_piece = max(0.0, float(params.get("min_piece", 8.0)))
    if width <= 0.0:
        return np.zeros((h, w), dtype=np.float32)

    if plane is None and str(params.get("source", "edge")) != "tone":
        alpha = img[..., 3].astype(np.float32) / np.float32(255.0)
        # just under 1, so a threshold of 1 still finds solid pixels
        points = _outline(alpha, min(threshold, 1.0 - 0.5 / 255.0))
    else:
        field = _lightness(img) if plane is None else plane
        points, strong = _steps(field, _JUMP * threshold**2)
        # faint pieces go first, so no break is closed towards one that will not be drawn
        points = _bridge(_keep(points, strong, 0.0), h, w)

    points = _keep(_relax(*points), None, min_piece)
    return _coverage(points, h, w, width)


@op(
    "contour",
    category="print",
    label="Contour",
    description=(
        "Draw a pen line where the picture jumps: round a figure's outline, "
        "along edges in its tone, or where a layer it follows steps. Stack two "
        "for a heavy outline over fine inner lines."
    ),
    params=[
        P(
            "source",
            "enum",
            default="edge",
            choices=("edge", "tone"),
            label="Source",
            description="What the line follows: the outline of the figure (its own alpha), or edges between light and dark. Not used while the line follows a layer.",
        ),
        P(
            "threshold",
            "float",
            min=0.1,
            max=1.0,
            default=0.5,
            step=0.01,
            label="Threshold",
            description="Lower draws more. For the outline, how solid a pixel must be to count as the figure: 0.5 sits on its edge. For tone or a followed layer, how big a jump it takes.",
        ),
        P(
            "width",
            "float",
            min=0.5,
            max=_MAX_WIDTH,
            default=4.0,
            step=0.5,
            scale="spatial",
            hard_max=True,
            label="Line width",
            description="Width of the line in document pixels.",
        ),
        P(
            "min_piece",
            "float",
            min=0.0,
            max=200.0,
            default=8.0,
            step=1.0,
            scale="spatial",
            label="Smallest piece",
            description="Pieces of line smaller than this across, in document pixels, are left out. 0 keeps everything.",
        ),
        P(
            "ink",
            "color",
            default="#000000",
            label="Ink colour",
            description="Colour of the line.",
        ),
        P(
            "paper_is_alpha",
            "bool",
            default=False,
            label="Paper is transparent",
            description="Leaves only the line, with everything else transparent. Off draws the line on the picture.",
        ),
    ],
    drivers=[
        D(
            "source",
            label="Line follows a layer",
            description="Draws the line where another layer jumps: a depth layer gives where one part passes in front of another.",
        )
    ],
    writes_alpha=True,
)
def contour(
    img: np.ndarray,
    params: dict[str, Any],
    drivers: dict[str, np.ndarray] | None = None,
) -> np.ndarray:
    cov = _line(img, params, (drivers or {}).get("source"))
    ink = np.array(
        hex_to_rgb01(params.get("ink", "#000000"), (0.0, 0.0, 0.0)), dtype=np.float32
    )
    out = img.copy()

    if bool(params.get("paper_is_alpha", False)):
        out[..., :3] = np.round(ink * 255.0).astype(np.uint8)
        out[..., 3] = np.round(cov * 255.0).astype(np.uint8)
        return out

    # Ink over the picture, only where there is ink, so the rest stays as it was.
    where = np.nonzero(cov)
    c = cov[where][:, None]
    under = img[where].astype(np.float32) / np.float32(255.0)
    alpha = under[:, 3:]
    out_alpha = c + alpha * (1 - c)
    rgb = (ink * c + under[:, :3] * alpha * (1 - c)) / out_alpha
    out[where] = np.round(
        np.clip(np.concatenate([rgb, out_alpha], axis=1), 0.0, 1.0) * 255.0
    ).astype(np.uint8)
    return out
