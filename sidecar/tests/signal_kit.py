"""Pictures and rules shared by the Epic 28 signal ops' tests
(`test_chromatic_aberration.py`, `test_glitch_blocks.py`, `test_vhs.py`)."""

from __future__ import annotations

from typing import Any

import numpy as np
from ops import OPS

# (height, width): single pixels and lines, then odd and uneven.
SMALL_SIZES = [(1, 1), (1, 7), (7, 1), (2, 2), (3, 5), (17, 31), (64, 41)]


def picture(h: int = 96, w: int = 128) -> np.ndarray:
    """An opaque picture with large shapes and hard edges, so that a shift shows
    and an area average at a quarter of the size keeps its structure."""
    yy, xx = np.mgrid[0:h, 0:w]
    img = np.empty((h, w, 4), dtype=np.uint8)
    img[..., 0] = (xx * 255) // max(w - 1, 1)
    img[..., 1] = (yy * 255) // max(h - 1, 1)
    img[..., 2] = np.where(((xx * 5) // max(w, 1) + (yy * 3) // max(h, 1)) % 2, 220, 30)
    img[..., 3] = 255
    return img


def cut_out(h: int = 96, w: int = 128, hidden: tuple[int, int, int] = (0, 0, 0)):
    """A white disc on transparency, `hidden` being the RGB under the
    transparent pixels, which no op may show."""
    yy, xx = np.mgrid[0:h, 0:w]
    inside = np.hypot(xx - (w - 1) / 2, yy - (h - 1) / 2) <= min(h, w) / 4
    img = np.zeros((h, w, 4), dtype=np.uint8)
    img[..., :3] = hidden
    img[inside] = 255
    return img


def run(name: str, img: np.ndarray, **params: Any) -> np.ndarray:
    """The op through the registry, at its defaults plus `params`."""
    entry = OPS[name]
    return entry.fn(img, {p.name: p.default for p in entry.params} | params)


def shrink(img: np.ndarray, factor: int) -> np.ndarray:
    """Area average by a whole factor, as a DRAFT cook shrinks its source."""
    h, w = img.shape[0] // factor, img.shape[1] // factor
    blocks = img[: h * factor, : w * factor].reshape(h, factor, w, factor, -1)
    return np.rint(blocks.mean(axis=(1, 3))).astype(np.uint8)


def draft_gap(name: str, factor: int = 4, **params: Any) -> tuple[float, float]:
    """Cooks `name` at full size and as a DRAFT would (source and every spatial
    param shrunk by `factor`). Returns how far the draft is from the shrunk full
    cook, and how far the shrunk full cook is from the shrunk source (the size
    of the effect). Mean absolute differences in 0..255."""
    entry = OPS[name]
    img = picture(384, 512)
    full = run(name, img, **params)
    values = {p.name: p.default for p in entry.params} | params
    for p in entry.params:
        if p.scale == "spatial":
            values[p.name] = values[p.name] / factor
    draft = entry.fn(shrink(img, factor), values)
    reference = shrink(full, factor).astype(np.float64)
    gap = float(np.abs(draft - reference).mean())
    effect = float(np.abs(reference - shrink(img, factor)).mean())
    return gap, effect
