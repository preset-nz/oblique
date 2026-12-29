"""`glitch_blocks` — the cyberpunk break-up: seeded rectangles, mostly wide and
thin, each one a patch of damaged signal (Epic 28,
`features/28-signal-and-glass/README.md`).

**Each block** slides its content sideways, splits its colour (red and blue
sampled either side of green), and some also swap or invert their channels, or
are crushed: coarse square pixels in eight levels a channel. Blocks are applied
one after another, each reading what the ones before it left, so overlaps
compound.

**Everything is a share of the picture** (block positions and sizes, shift,
split, the crushed pixel), so there is no spatial param and a DRAFT preview lays out the same
blocks as the full cook, to within a draft pixel. Shifts are whole pixels, so
the picture stays crisp. A block that reads past one side of the canvas wraps
to the other.

**Scrubbing is stable.** All of a block's numbers come from one row of
`default_rng(seed).random((count, _DRAWS))`, so a higher `count` adds blocks on
top without moving the ones below, and no other param re-rolls anything.

**Alpha moves with the content.** A block over a cut-out slides a slab of the
shape and leaves transparency behind; there is no rectangle where there was
nothing. The split is sampled per channel, weighted by alpha, and the output
alpha is the largest of the three, as in `chromatic_aberration`. That's why the
op declares `writes_alpha`. Swap and invert change colour only; crush's
coarse pixels take their alpha with them.
"""

from __future__ import annotations

from typing import Any

import numpy as np

from ops import P, op

# Numbers drawn per block: across, down, size, shape, shift, split, whether to
# recolour, how, whether to crush.
_DRAWS = 9
_MAX_COUNT = 1000
# At `horizontal` 1 or 0 a block's long side is about 2**3.5 times its short one.
_STRETCH = 3.5
# At strength 1, the furthest a block slides and the widest its split, as
# shares of the picture's width.
_SHIFT_SHARE = 0.2
_SPLIT_SHARE = 0.035
# A crushed block's pixel, as a share of the picture's longer side.
_CRUSH_CELL = 0.012
# Channel orders a swap picks from; `None` is an invert.
_SWAPS: tuple[tuple[int, int, int] | None, ...] = (
    None,
    (1, 2, 0),
    (2, 0, 1),
    (2, 1, 0),
)


def _signed(u: float) -> float:
    """A uniform draw as a signed share that is never near nothing: a quarter to
    all of the way, either side."""
    t = 2.0 * u - 1.0
    return (1.0 if t >= 0 else -1.0) * (0.25 + 0.75 * abs(t))


def _slide(rows: np.ndarray, x0: int, x1: int, shift: int, split: int) -> np.ndarray:
    """Columns `x0:x1` of `rows` after sliding `shift` px to the right, red a
    further `split` px and blue `split` px less, wrapping at the sides."""
    w = rows.shape[1]
    columns = np.arange(x0, x1) - shift
    green = rows.take(columns % w, axis=1)
    if split == 0:
        return green
    red = rows.take((columns - split) % w, axis=1)
    blue = rows.take((columns + split) % w, axis=1)
    if min(red[..., 3].min(), green[..., 3].min(), blue[..., 3].min()) == 255:
        green[..., 0] = red[..., 0]
        green[..., 2] = blue[..., 2]
        return green

    alpha = np.maximum(np.maximum(red[..., 3], green[..., 3]), blue[..., 3])
    out = np.empty_like(green)
    out[..., 3] = alpha
    cover = np.maximum(alpha, 1).astype(np.float32)
    for c, source in enumerate((red, green, blue)):
        weighted = source[..., c].astype(np.float32) * source[..., 3] / cover
        out[..., c] = np.rint(weighted).astype(np.uint8)
    return out


def _crush(block: np.ndarray, x0: int, y0: int, cell: int) -> np.ndarray:
    """`block`, at `(x0, y0)` in the picture, as `cell` px square pixels in
    eight levels a channel. The cells sit on the picture's grid, so two crushed
    blocks line up. The levels are the middle of each eighth (16, 48 … 240), so
    neither a light backdrop nor a shadow blows out to a flat white or black.
    Coarser levels turned muted colours into grey slabs."""
    height, width = block.shape[:2]
    # One sample per cell, then each sample repeated back out over its cell.
    top, left = y0 // cell, x0 // cell
    down = (np.arange(y0, y0 + height) // cell) - top
    across = (np.arange(x0, x0 + width) // cell) - left
    rows = np.clip(
        (np.arange(down[-1] + 1) + top) * cell + cell // 2 - y0, 0, height - 1
    )
    columns = np.clip(
        (np.arange(across[-1] + 1) + left) * cell + cell // 2 - x0, 0, width - 1
    )
    cells = block.take(rows, axis=0).take(columns, axis=1)
    cells[..., :3] = (cells[..., :3] // 32) * 32 + 16
    # A pixel's four bytes as one number, so the repeat moves it in one go.
    packed = cells.view(np.uint32)[..., 0]
    spread = packed.take(across, axis=1).take(down, axis=0)
    return spread.view(np.uint8).reshape(height, width, 4)


@op(
    "glitch_blocks",
    category="distort",
    label="Glitch Blocks",
    description="Break the picture into slipped blocks: shifted sideways, colour split, some swapped, inverted or crushed.",
    writes_alpha=True,
    params=[
        P(
            "count",
            "int",
            min=0,
            max=120,
            default=32,
            step=1,
            widget="slider",
            label="Blocks",
            description="How many blocks. Each new one lands on top of the ones before. 0 leaves the picture untouched.",
        ),
        P(
            "min_size",
            "float",
            min=0.01,
            max=1.0,
            default=0.06,
            step=0.01,
            widget="slider",
            label="Smallest block",
            description="The shortest a block's long side gets, as a share of the picture's longer side.",
        ),
        P(
            "max_size",
            "float",
            min=0.01,
            max=1.0,
            default=0.5,
            step=0.01,
            widget="slider",
            label="Largest block",
            description="The longest a block's long side gets, as a share of the picture's longer side.",
        ),
        P(
            "horizontal",
            "float",
            min=0.0,
            max=1.0,
            default=0.85,
            step=0.01,
            widget="slider",
            label="Horizontal",
            description="The blocks' shape. 1 is wide thin strips, 0.5 is near square, 0 is tall slivers.",
        ),
        P(
            "strength",
            "float",
            min=0.0,
            max=1.0,
            default=0.5,
            step=0.01,
            widget="slider",
            label="Strength",
            description="How far the blocks slide and how wide their colour split is. 0 turns the effect off.",
        ),
        P(
            "colour",
            "float",
            min=0.0,
            max=1.0,
            default=0.2,
            step=0.01,
            widget="slider",
            label="Colour swaps",
            description="Share of blocks with their channels swapped or inverted.",
        ),
        P(
            "crush",
            "float",
            min=0.0,
            max=1.0,
            default=0.2,
            step=0.01,
            widget="slider",
            label="Crushed",
            description="Share of blocks crushed to coarse pixels and eight levels a channel.",
        ),
        P(
            "seed",
            "int",
            min=0,
            max=2**31 - 1,
            default=0,
            step=1,
            label="Seed",
            description="Changes where the blocks fall and what each does.",
        ),
    ],
)
def glitch_blocks(img: np.ndarray, params: dict[str, Any]) -> np.ndarray:
    count = max(0, min(_MAX_COUNT, int(params.get("count", 32))))
    smallest = max(0.001, float(params.get("min_size", 0.06)))
    largest = max(0.001, float(params.get("max_size", 0.5)))
    smallest, largest = min(smallest, largest), max(smallest, largest)
    horizontal = max(0.0, min(1.0, float(params.get("horizontal", 0.85))))
    strength = max(0.0, float(params.get("strength", 0.5)))
    colour = float(params.get("colour", 0.2))
    crush = float(params.get("crush", 0.2))
    seed = max(0, int(params.get("seed", 0)))

    out = img.copy()
    if count == 0 or strength == 0.0:
        return out

    h, w = out.shape[:2]
    draws = np.random.default_rng(seed).random((count, _DRAWS))
    for across, down, size, shape, slide, split, recolour, how, crushed in draws:
        long_side = smallest * (largest / smallest) ** size * max(h, w)
        ratio = 2.0 ** ((horizontal - 0.5) * 2.0 * _STRETCH + 2.0 * shape - 1.0)
        width = max(1, round(long_side * min(1.0, ratio)))
        height = max(1, round(long_side / max(1.0, ratio)))

        x0 = round(across * w - width / 2)
        y0 = round(down * h - height / 2)
        x1, y1 = min(w, x0 + width), min(h, y0 + height)
        x0, y0 = max(0, x0), max(0, y0)
        if x0 >= x1 or y0 >= y1:
            continue

        block = _slide(
            out[y0:y1],
            x0,
            x1,
            round(_signed(slide) * strength * _SHIFT_SHARE * w),
            round(_signed(split) * strength * _SPLIT_SHARE * w),
        )
        rgb = block[..., :3]
        if recolour < colour:
            order = _SWAPS[int(how * len(_SWAPS))]
            rgb[...] = 255 - rgb if order is None else rgb[..., list(order)]
        if crushed < crush:
            block = _crush(block, x0, y0, max(1, round(_CRUSH_CELL * max(h, w))))
        out[y0:y1, x0:x1] = block

    return out
