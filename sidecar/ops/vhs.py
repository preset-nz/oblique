"""`vhs` — a worn video tape (Epic 28, `features/28-signal-and-glass/README.md`
and the `vhs` entry in `features/ops-backlog.md`). Shown as **Worn Tape**: the
tape format's name is a trademark, so it stays out of the label.

Six faults, each with its own control and all scaled by `amount`:

- **wobble**: rows slide sideways by value noise at three rates (a slow sway, a
  faster shake and a line-to-line tremble);
- **creases**: thin bands that drift down the frame, tearing their rows
  sideways and leaving white dropout streaks;
- **head switching**: the bottom few rows skew hard to one side and fill with
  static, the colour gone;
- **colour bleed**: red and blue leave green sideways, colour smears and lags to
  the right of the detail it belongs to, detail softens a little;
- **beat**: soft bands of brightness rolling down the frame.

**Time is `phase`.** A still has no clock, so every noise field is a grid over
(place, phase), cross-faded between phase nodes with cos/sin weights that keep
its spread. A small step in `phase` is a small change everywhere; a step of 1
reads as the next moment of the same tape: the sway and creases have moved on a
little, the finest static is new.

**Sized by the frame, not by pixels.** The faults are measured against a tape of
`_LINES` lines over the frame's height, and shifts are shares of its width, so
there is no spatial param and a DRAFT preview shows the same faults as the full
cook. Every fault is made row by row, so rows cook in parallel bands.

**Off the tape is flat grey.** Where a row has slid, what it uncovers is one
grey, not the edge pixel stretched. The channel split alone repeats the edge
pixel, so it paints no stripe down the sides. The grey takes the alpha of the
edge it stands against: an opaque photo gets an opaque grey wedge, a cut-out that stops
short of the canvas edge gets none, and so no grey rectangle. Static, streaks,
beat and bleed only colour what's already there, except that the channel split
spills past a cut-out's outline, as in `chromatic_aberration`. That is why the
op declares `writes_alpha`.
"""

from __future__ import annotations

from typing import Any

import numpy as np

from ops import LUMA_B709, LUMA_G709, LUMA_R709, P, op
from ops._bands import map_rows
from ops._blur import box_blur_1d

# Lines of tape over the frame's height.
_LINES = 240
# Phase nodes before a noise field comes round again.
_TIMES = 512
_GREY = 128.0

# Shifts and widths below are shares of the frame's width, at full strength.
_SWAY = 0.036
_SHAKE = 0.013
_TREMBLE = 0.0035
_TEAR = 0.09
_SPLIT = 0.007
_SMEAR = 0.012
_LAG = 0.009
_SOFTEN = 0.0016

# Noise cells across the width: static at the head switch, dropouts in a crease.
_STATIC_CELLS = 96
_DASH_CELLS = 28

# One random stream per noise field, so no control re-rolls another's.
_SWAY_SALT, _SHAKE_SALT, _TREMBLE_SALT, _CREASE_SALT = 1, 2, 3, 4
_SWITCH_SALT, _STATIC_SALT, _DASH_SALT, _BEAT_SALT = 5, 6, 7, 8


def _lattice(seed: int, salt: int, places: int) -> np.ndarray:
    """`(places, _TIMES)` values in -1..1: one noise field."""
    rng = np.random.default_rng([seed, salt])
    return (rng.random((places, _TIMES), dtype=np.float32) * 2.0) - 1.0


def _at_phase(field: np.ndarray, t: float) -> np.ndarray:
    """The field's column at time `t` (in nodes): the two nodes either side,
    cross-faded so that the spread stays what it is at a node."""
    node = int(np.floor(t))
    angle = (t - node) * np.pi / 2.0
    now = field[:, node % _TIMES]
    after = field[:, (node + 1) % _TIMES]
    return now * np.float32(np.cos(angle)) + after * np.float32(np.sin(angle))


def _smooth(column: np.ndarray, at: np.ndarray) -> np.ndarray:
    """`column` read at fractional places, eased between neighbours."""
    at = np.clip(at, 0.0, len(column) - 1.0)
    low = np.floor(at).astype(np.intp)
    high = np.minimum(low + 1, len(column) - 1)
    f = (at - low).astype(np.float32)
    f = f * f * (3.0 - 2.0 * f)
    return column[low] * (1.0 - f) + column[high] * f


def _wave(seed: int, salt: int, v: np.ndarray, lines: float, t: float) -> np.ndarray:
    """Noise down the frame: one swing per `lines` tape lines, at time `t`."""
    places = int(_LINES / lines) + 2
    return _smooth(_at_phase(_lattice(seed, salt, places), t), v / lines)


def _creases(
    seed: int, count: int, phase: float, down: np.ndarray
) -> tuple[np.ndarray, np.ndarray]:
    """For each row (`down` is its place, 0..1): how far inside a crease it is
    (0..1), and which way that crease pulls (-1..1). Each crease has its own
    row of draws, so adding one leaves the others where they were."""
    inside = np.zeros_like(down)
    pull = np.zeros_like(down)
    draws = np.random.default_rng([seed, _CREASE_SALT]).random((count, 4))
    for place, thick, speed, way in draws:
        centre = (0.08 + 0.8 * place + phase * (0.012 + 0.018 * speed)) % 1.0
        half = 0.008 + 0.02 * thick
        here = np.clip(1.0 - np.abs(down - centre) / half, 0.0, 1.0)
        wins = here > inside
        sign = 1.0 if way >= 0.5 else -1.0
        pull[wins] = sign * (0.55 + 0.45 * abs(2.0 * way - 1.0))
        inside[wins] = here[wins]
    return inside, pull


def _across(field: np.ndarray, lines: np.ndarray, width: int) -> np.ndarray:
    """`(rows, width)` noise in -1..1: each row reads its tape line's row of
    `field` (`(_LINES, cells)`), eased between cells."""
    cells = field.shape[1]
    at = (np.arange(width) + 0.5) / width * cells - 0.5
    at = np.clip(at, 0.0, cells - 1.0)
    low = np.floor(at).astype(np.intp)
    high = np.minimum(low + 1, cells - 1)
    f = (at - low).astype(np.float32)
    rows = field[lines]
    return rows[:, low] * (1.0 - f) + rows[:, high] * f


def _cell_field(seed: int, salt: int, cells: int, t: float) -> np.ndarray:
    """A `(_LINES, cells)` noise field at time `t`."""
    node = int(np.floor(t))
    angle = (t - node) * np.pi / 2.0
    now = np.random.default_rng([seed, salt, node % _TIMES])
    after = np.random.default_rng([seed, salt, (node + 1) % _TIMES])
    shape = (_LINES, cells)
    return (now.random(shape, dtype=np.float32) * 2.0 - 1.0) * np.float32(
        np.cos(angle)
    ) + (after.random(shape, dtype=np.float32) * 2.0 - 1.0) * np.float32(np.sin(angle))


def _streaks(field: np.ndarray, lines: np.ndarray, width: int) -> np.ndarray:
    """`(rows, width)`, 0..1: dropout streaks. A cell of `field` that reads high
    starts white and tails off to the right; each tape line's cells are offset
    from its neighbours'."""
    stagger = ((lines * 0.618) % 1.0)[:, None]
    at = (np.arange(width) + 0.5)[None, :] / width * field.shape[1] + stagger
    cell = at.astype(np.intp)
    lit = field[lines[:, None], np.minimum(cell, field.shape[1] - 1)] > 0.5
    return (lit * (1.0 - (at - cell))).astype(np.float32)


def _slid(rows: np.ndarray, shift: np.ndarray, channels: tuple[int, int]) -> np.ndarray:
    """`(n, width, len(channels))`: each row of `rows` slid right by its own
    `shift` px, linear between pixels, the edge pixel repeating past the end."""
    n, width, _ = rows.shape
    whole = np.floor(-shift).astype(np.intp)
    f = (-shift - whole).astype(np.float32)[:, None]
    # Column of the left-hand pixel each output reads.
    left = np.arange(width)[None, :] + whole[:, None]
    right = np.clip(left + 1, 0, width - 1)
    left = np.clip(left, 0, width - 1)
    start = (np.arange(n) * width)[:, None]
    out = np.empty((n, width, len(channels)), dtype=np.float32)
    for i, c in enumerate(channels):
        flat = rows[..., c].reshape(-1)
        low = flat.take(start + left)
        out[..., i] = low + (flat.take(start + right) - low) * f
    return out


def _off_tape(shift: np.ndarray, width: int) -> np.ndarray:
    """`(rows, width)`, 0..1: how much of each pixel is past the end of the
    tape after its row has slid."""
    source = np.arange(width, dtype=np.float32)[None, :] - shift[:, None]
    return np.clip(np.maximum(-source, source - (width - 1)), 0.0, 1.0)


@op(
    "vhs",
    category="distort",
    label="Worn Tape",
    description="A still from a worn videotape: wobbling rows, creases, head-switching noise, colour bleed and a rolling beat.",
    writes_alpha=True,
    params=[
        P(
            "amount",
            "float",
            min=0.0,
            max=1.0,
            default=1.0,
            step=0.01,
            widget="slider",
            label="Amount",
            description="Scales every fault together. 0 leaves the picture untouched.",
        ),
        P(
            "wobble",
            "float",
            min=0.0,
            max=1.0,
            default=0.4,
            step=0.01,
            widget="slider",
            label="Wobble",
            description="How far the rows drift sideways.",
        ),
        P(
            "creases",
            "int",
            min=0,
            max=6,
            default=2,
            step=1,
            widget="slider",
            label="Creases",
            description="How many creases cross the tape.",
        ),
        P(
            "tear",
            "float",
            min=0.0,
            max=1.0,
            default=0.5,
            step=0.01,
            widget="slider",
            label="Tear",
            description="How badly a crease pulls its rows sideways and drops out.",
        ),
        P(
            "head_switch",
            "float",
            min=0.0,
            max=1.0,
            default=0.5,
            step=0.01,
            widget="slider",
            label="Bottom noise",
            description="The head-switching band at the foot of the frame: skewed rows full of static.",
        ),
        P(
            "bleed",
            "float",
            min=0.0,
            max=1.0,
            default=0.5,
            step=0.01,
            widget="slider",
            label="Colour bleed",
            description="Splits red from blue sideways and smears colour to the right.",
        ),
        P(
            "beat",
            "float",
            min=0.0,
            max=1.0,
            default=0.25,
            step=0.01,
            widget="slider",
            label="Brightness beat",
            description="Soft bands of light and dark that roll down the frame.",
        ),
        P(
            "phase",
            "float",
            min=0.0,
            max=100.0,
            default=0.0,
            step=0.1,
            widget="slider",
            label="Phase",
            description="Moves the tape on. Near values are near moments, so it can be stepped to animate.",
        ),
        P(
            "seed",
            "int",
            min=0,
            max=2**31 - 1,
            default=0,
            step=1,
            label="Seed",
            description="Changes where the faults fall.",
        ),
    ],
)
def vhs(img: np.ndarray, params: dict[str, Any]) -> np.ndarray:
    def share(name: str, default: float) -> float:
        return max(0.0, min(1.0, float(params.get(name, default))))

    amount = share("amount", 1.0)
    wobble = share("wobble", 0.4) * amount
    creases = max(0, min(64, int(params.get("creases", 2))))
    tear = share("tear", 0.5) * amount if creases else 0.0
    switch = share("head_switch", 0.5) * amount
    bleed = share("bleed", 0.5) * amount
    beat = share("beat", 0.25) * amount
    phase = max(0.0, float(params.get("phase", 0.0)))
    seed = max(0, int(params.get("seed", 0)))

    if wobble == tear == switch == bleed == beat == 0.0:
        return img.copy()

    h, w = img.shape[:2]
    down = (np.arange(h, dtype=np.float32) + 0.5) / h
    v = down * _LINES
    line = np.minimum(v.astype(np.intp), _LINES - 1)

    shift = wobble * (
        _SWAY * _wave(seed, _SWAY_SALT, v, 40.0, phase / 8.0)
        + _SHAKE * _wave(seed, _SHAKE_SALT, v, 7.0, phase / 3.0)
        + _TREMBLE * _wave(seed, _TREMBLE_SALT, v, 1.5, phase / 1.5)
    )

    inside, pull = _creases(seed, creases, phase, down)
    if tear > 0.0:
        ragged = _wave(seed, _TREMBLE_SALT, v, 1.0, phase)
        shift = shift + tear * _TEAR * inside * (pull + 0.6 * ragged)

    # The head switch: a band at the foot, `foot` going 0 to 1 down it.
    band = (0.035 + 0.075 * switch) if switch > 0.0 else 0.0
    foot = np.zeros(h, dtype=np.float32)
    if band > 0.0:
        foot = np.clip((down - (1.0 - band)) / band, 0.0, 1.0)
        way = (
            1.0 if np.random.default_rng([seed, _SWITCH_SALT]).random() < 0.5 else -1.0
        )
        jitter = _wave(seed, _SWITCH_SALT, v, 2.0, phase)
        kick = np.where(foot > 0.0, 0.03 + 0.17 * foot**2 + 0.035 * jitter, 0.0)
        shift = shift + way * switch * kick.astype(np.float32)

    shift = (shift * w).astype(np.float32)
    split = np.float32(bleed * _SPLIT * w)

    offset = np.random.default_rng([seed, _BEAT_SALT]).random()
    gain = 1.0 + 0.2 * beat * np.sin(
        2.0 * np.pi * (1.6 * down - 0.096 * phase + offset)
    )
    gain = gain.astype(np.float32)

    static = _cell_field(seed, _STATIC_SALT, _STATIC_CELLS, phase) if switch else None
    dashes = _cell_field(seed, _DASH_SALT, _DASH_CELLS, phase) if tear else None

    smear = round(bleed * _SMEAR * w)
    lag = round(bleed * _LAG * w)
    soften = round(bleed * _SOFTEN * w)
    luma = np.array([LUMA_R709, LUMA_G709, LUMA_B709], dtype=np.float32)
    lagged = np.clip(np.arange(w) - lag, 0, w - 1)

    def cook_rows(y0: int, y1: int) -> np.ndarray:
        # Premultiplied by alpha.
        source = img[y0:y1].astype(np.float32)
        source[..., :3] *= source[..., 3:4] / 255.0

        here = shift[y0:y1]
        planes = [
            _slid(source, here + apart, (c, 3))
            for c, apart in enumerate((split, np.float32(0.0), -split))
        ]
        off = _off_tape(here, w)
        alpha = np.maximum(
            np.maximum(planes[0][..., 1], planes[1][..., 1]), planes[2][..., 1]
        )
        # Past the end of the tape, the edge's own alpha: no channel split.
        alpha += (planes[1][..., 1] - alpha) * off
        cover = np.maximum(alpha, 1e-3) / 255.0
        rgb = np.stack([plane[..., 0] / cover for plane in planes], axis=-1)

        if bleed > 0.0:
            # Colour is smeared and lags; brightness only softens. Both are
            # weighted by alpha, so nothing hidden leaks in.
            light = rgb @ luma
            tint = (rgb - light[..., None]) * alpha[..., None]
            weight = box_blur_1d(alpha, 1, smear)
            tint = box_blur_1d(tint, 1, smear)[:, lagged]
            weight = weight[:, lagged]
            tint /= np.maximum(weight, 1e-3)[..., None]
            if soften:
                light = box_blur_1d(light * alpha, 1, soften) / np.maximum(
                    box_blur_1d(alpha, 1, soften), 1e-3
                )
            rgb = light[..., None] + tint * np.float32(1.0 + 0.25 * bleed)

        lines = line[y0:y1]
        depth = foot[y0:y1]
        if static is not None and depth.any():
            rows = np.nonzero(depth)[0]
            noise = _across(static, lines[rows], w) * 0.5 + 0.5
            grain = np.clip((noise - 0.58) * 2.6 + 0.5, 0.0, 1.0) * 255.0
            fade = (switch**0.5 * depth[rows])[:, None, None]
            part = rgb[rows]
            part += ((part @ luma)[..., None] - part) * np.minimum(fade * 2.0, 1.0)
            part += (grain[..., None] - part) * (fade * 0.75)
            rgb[rows] = part

        creased = inside[y0:y1]
        if dashes is not None and creased.any():
            rows = np.nonzero(creased)[0]
            streak = _streaks(dashes, lines[rows], w)
            streak *= np.clip(creased[rows] * tear * 2.5, 0.0, 1.0)[:, None]
            rgb[rows] += (240.0 - rgb[rows]) * streak[..., None]

        rgb *= gain[y0:y1, None, None]
        rgb += (_GREY - rgb) * off[..., None]

        out = np.empty((y1 - y0, w, 4), dtype=np.uint8)
        out[..., :3] = np.rint(np.clip(rgb, 0.0, 255.0))
        out[..., 3] = np.rint(np.clip(alpha, 0.0, 255.0))
        return out

    return map_rows(h, cook_rows, min_rows=64)
