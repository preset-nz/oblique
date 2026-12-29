"""`chromatic_aberration` — the red, green and blue channels are sampled at
different offsets (Epic 28, `features/28-signal-and-glass/README.md`).

**Two modes.** `shift` moves each channel by its own distance in its own
direction. `radial` is a cheap lens: red is magnified and blue shrunk about a
centre, so the split is nothing there and grows in a straight line outward,
reaching `spread` px each way at the farthest corner. Green stays put. Both
move whole rows and columns, so `_warp.bilinear_sample_grid` does them.

Distances and `spread` are document pixels (`scale="spatial"`), the centre is
a share of the picture, so a DRAFT preview matches the full cook. Past the
canvas edge the edge pixel repeats.

**Ghosting** adds `ghosts` further copies of each channel's split, at 2, 3 …
times its offset, the k-th weighted `ghost_fade ** k`. The weights are
normalised, so flat areas keep their colour and only edges echo.

**Alpha: the split spills past the outline.** Each channel is sampled
premultiplied, with its own alpha, and the output alpha is the largest of the
three. So a cut-out gets coloured fringes outside its shape, an opaque picture
stays opaque, and no channel drags in the RGB hiding under transparent
pixels. That's why the op declares `writes_alpha`. A pixel no channel covers
keeps its RGB.
"""

from __future__ import annotations

import math
from typing import Any

import numpy as np

from ops import P, op
from ops._bands import map_rows
from ops._warp import bilinear_sample_grid

_CHANNELS = ("red", "green", "blue")
# Defaults per channel: (distance px, angle degrees).
_DEFAULTS = {"red": (6.0, 0.0), "green": (0.0, 90.0), "blue": (6.0, 180.0)}
# Which way radial mode moves each channel: out, not at all, in.
_RADIAL_SIGN = (1.0, 0.0, -1.0)
_MAX_GHOSTS = 4

_NOT_RADIAL = {"path": "mode", "equals": "radial"}
_NOT_SHIFT = {"path": "mode", "equals": "shift"}


def _channel_params(channel: str) -> list[Any]:
    distance, angle = _DEFAULTS[channel]
    name = channel.capitalize()
    return [
        P(
            f"{channel}_distance",
            "float",
            min=0.0,
            max=64.0,
            default=distance,
            step=0.5,
            scale="spatial",
            widget="slider",
            label=f"{name} distance",
            description=f"How far the {channel} channel moves, in document pixels. 0 leaves it in place.",
            disabled_when=_NOT_RADIAL,
        ),
        P(
            f"{channel}_angle",
            "float",
            min=0.0,
            max=360.0,
            default=angle,
            step=1.0,
            widget="slider",
            label=f"{name} angle",
            description=f"Which way the {channel} channel moves, in degrees: 0 is right, 90 is down.",
            disabled_when=_NOT_RADIAL,
        ),
    ]


@op(
    "chromatic_aberration",
    category="distort",
    label="Chromatic Aberration",
    description="Split the red, green and blue apart: one shift each, or a cheap lens that splits more towards the edges.",
    writes_alpha=True,
    params=[
        P(
            "mode",
            "enum",
            default="shift",
            choices=("shift", "radial"),
            choice_labels={"shift": "Shift", "radial": "Radial"},
            label="Mode",
            description="Shift moves each channel one way. Radial grows the split outward from a centre.",
        ),
        *_channel_params("red"),
        *_channel_params("green"),
        *_channel_params("blue"),
        P(
            "spread",
            "float",
            min=0.0,
            max=128.0,
            default=12.0,
            step=0.5,
            scale="spatial",
            widget="slider",
            label="Spread",
            description="How far red moves out and blue moves in at the farthest corner, in document pixels.",
            disabled_when=_NOT_SHIFT,
        ),
        P(
            "centre_x",
            "float",
            min=0.0,
            max=1.0,
            default=0.5,
            step=0.01,
            widget="slider",
            label="Centre across",
            description="Where the split is nothing, from 0 (left) to 1 (right).",
            disabled_when=_NOT_SHIFT,
        ),
        P(
            "centre_y",
            "float",
            min=0.0,
            max=1.0,
            default=0.5,
            step=0.01,
            widget="slider",
            label="Centre down",
            description="Where the split is nothing, from 0 (top) to 1 (bottom).",
            disabled_when=_NOT_SHIFT,
        ),
        P(
            "ghosts",
            "int",
            min=0,
            max=_MAX_GHOSTS,
            default=0,
            step=1,
            widget="slider",
            label="Ghosts",
            description="Extra faint copies of the split, each further out. 0 is none.",
        ),
        P(
            "ghost_fade",
            "float",
            min=0.0,
            max=1.0,
            default=0.5,
            step=0.05,
            widget="slider",
            label="Ghost strength",
            description="How strong each copy is next to the one before. Higher keeps the far copies visible.",
            disabled_when={"path": "ghosts", "equals": 0},
        ),
    ],
)
def chromatic_aberration(img: np.ndarray, params: dict[str, Any]) -> np.ndarray:
    mode = str(params.get("mode", "shift"))
    ghosts = max(0, min(_MAX_GHOSTS, int(params.get("ghosts", 0))))
    fade = max(0.0, min(1.0, float(params.get("ghost_fade", 0.5))))
    h, w = img.shape[:2]

    ys = np.arange(h, dtype=np.float64)
    xs = np.arange(w, dtype=np.float64)

    # Per channel, a function of the copy number k >= 1: the source rows and
    # columns that copy reads.
    if mode == "radial":
        spread = max(0.0, float(params.get("spread", 12.0)))
        if spread == 0.0:
            return img.copy()
        cx = max(0.0, min(1.0, float(params.get("centre_x", 0.5)))) * (w - 1)
        cy = max(0.0, min(1.0, float(params.get("centre_y", 0.5)))) * (h - 1)
        reach = max(math.hypot(max(cx, w - 1 - cx), max(cy, h - 1 - cy)), 1.0)

        def source(channel: int, k: int) -> tuple[np.ndarray, np.ndarray]:
            # Never to 0 or past it, where the picture would turn inside out.
            zoom = max(0.05, 1.0 - _RADIAL_SIGN[channel] * k * spread / reach)
            return cy + (ys - cy) * zoom, cx + (xs - cx) * zoom

    else:
        offsets = []
        for channel in _CHANNELS:
            distance, angle = _DEFAULTS[channel]
            distance = max(0.0, float(params.get(f"{channel}_distance", distance)))
            angle = math.radians(float(params.get(f"{channel}_angle", angle)))
            offsets.append((distance * math.cos(angle), distance * math.sin(angle)))
        if not any(dx or dy for dx, dy in offsets):
            return img.copy()

        def source(channel: int, k: int) -> tuple[np.ndarray, np.ndarray]:
            dx, dy = offsets[channel]
            return ys - k * dy, xs - k * dx

    weights = np.array([fade**k for k in range(ghosts + 1)])
    weights /= weights.sum()
    taps = [
        [
            (*source(channel, k + 1), np.float32(weight))
            for k, weight in enumerate(weights)
        ]
        for channel in range(3)
    ]

    alpha = img[..., 3].astype(np.float32)
    opaque = bool((img[..., 3] == 255).all())
    # Premultiplied by alpha in 0..1; an opaque picture is its own.
    planes = [img[..., c].astype(np.float32) for c in range(3)]
    if not opaque:
        planes = [plane * (alpha / 255.0) for plane in planes]

    def band(y0: int, y1: int) -> np.ndarray:
        colour = np.empty((y1 - y0, w, 3), dtype=np.float32)
        cover = None if opaque else np.empty((y1 - y0, w, 3), dtype=np.float32)
        for c in range(3):
            colour[..., c] = 0.0
            if cover is not None:
                cover[..., c] = 0.0
            for rows, cols, weight in taps[c]:
                colour[..., c] += weight * bilinear_sample_grid(
                    planes[c], rows[y0:y1], cols
                )
                if cover is not None:
                    cover[..., c] += weight * bilinear_sample_grid(
                        alpha, rows[y0:y1], cols
                    )

        out = img[y0:y1].copy()
        if cover is None:
            out[..., :3] = np.rint(np.clip(colour, 0.0, 255.0)).astype(np.uint8)
            return out
        a = cover.max(axis=-1)
        out[..., 3] = np.rint(np.clip(a, 0.0, 255.0)).astype(np.uint8)
        seen = out[..., 3] > 0
        straight = colour[seen] * (255.0 / a[seen])[:, None]
        out[..., :3][seen] = np.rint(np.clip(straight, 0.0, 255.0)).astype(np.uint8)
        return out

    return map_rows(h, band)
