"""`glitch_blocks` (Epic 28): seeded rectangles that slide, split their colour
and sometimes recolour or crush, overlapping."""

from __future__ import annotations

import numpy as np
import pytest
from ops import OPS
from signal_kit import SMALL_SIZES, cut_out, draft_gap, picture, run

NAME = "glitch_blocks"
PLAIN = {"colour": 0.0, "crush": 0.0}


def _changed(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    return (a != b).any(axis=-1)


@pytest.mark.parametrize("off", [{"count": 0}, {"strength": 0.0}])
def test_zero_is_the_input(off):
    img = np.random.default_rng(1).integers(0, 256, (20, 33, 4), dtype=np.uint8)
    np.testing.assert_array_equal(run(NAME, img, colour=1.0, crush=1.0, **off), img)


def test_the_same_seed_gives_the_same_picture_and_another_does_not():
    img = picture()
    np.testing.assert_array_equal(run(NAME, img, seed=4), run(NAME, img, seed=4))
    assert not np.array_equal(run(NAME, img, seed=4), run(NAME, img, seed=5))


def test_a_block_lands_on_top_without_moving_the_ones_below():
    """Block 2 alone may differ from block 1 alone only inside one rectangle."""
    img = picture(120, 160)
    one = run(NAME, img, count=1, seed=3, **PLAIN)
    two = run(NAME, img, count=2, seed=3, **PLAIN)
    rows, columns = np.nonzero(_changed(one, two))
    assert rows.size
    assert np.ptp(rows) < 120 - 1 or np.ptp(columns) < 160 - 1
    first = _changed(img, one)
    box = np.zeros_like(first)
    box[rows.min() : rows.max() + 1, columns.min() : columns.max() + 1] = True
    np.testing.assert_array_equal(two[first & ~box], one[first & ~box])


def test_blocks_are_wide_at_horizontal_1_and_tall_at_0():
    img = picture(200, 200)
    for horizontal, wide in ((1.0, True), (0.0, False)):
        out = run(
            NAME, img, count=1, seed=1, horizontal=horizontal, min_size=0.4,
            max_size=0.4, **PLAIN,
        )  # fmt: skip
        rows, columns = np.nonzero(_changed(img, out))
        assert bool(np.ptp(columns) > 3 * np.ptp(rows)) is wide
        assert bool(np.ptp(rows) > 3 * np.ptp(columns)) is not wide


def test_an_opaque_picture_stays_opaque():
    out = run(NAME, picture(), count=60, strength=1.0, colour=0.5, crush=0.5)
    assert (out[..., 3] == 255).all()


def test_a_cut_out_slides_its_shape_and_grows_no_rectangle():
    """A disc in the middle of an empty canvas: whatever the blocks do, only
    what came from the disc is visible. Its pixels are white, so without colour
    effects every visible pixel is white or one split channel of white, and rows
    the disc never had stay empty."""
    img = cut_out(120, 160)
    out = run(NAME, img, count=60, strength=1.0, **PLAIN)
    had = (img[..., 3] > 0).any(axis=1)
    assert (out[..., 3][~had] == 0).all()
    assert (out[..., 3] != img[..., 3]).any()
    seen = out[..., 3] > 0
    assert set(np.unique(out[..., :3][seen]).tolist()) <= {0, 255}
    assert seen.sum() < 2 * (img[..., 3] > 0).sum()


def test_colour_hidden_under_transparency_never_shows():
    settings = {"count": 60, "strength": 1.0, "colour": 0.0, "crush": 0.0}
    plain = run(NAME, cut_out(), **settings)
    dirty = run(NAME, cut_out(hidden=(0, 255, 0)), **settings)
    np.testing.assert_array_equal(plain[..., 3], dirty[..., 3])
    seen = plain[..., 3] > 0
    np.testing.assert_array_equal(plain[seen], dirty[seen])


@pytest.mark.parametrize("size", SMALL_SIZES)
def test_small_and_odd_sizes(size):
    img = np.random.default_rng(2).integers(0, 256, (*size, 4), dtype=np.uint8)
    out = run(NAME, img, count=50, strength=1.0, colour=1.0, crush=1.0)
    assert out.shape == img.shape and out.dtype == np.uint8


def test_a_draft_looks_like_the_full_cook():
    gap, effect = draft_gap(NAME, strength=1.0, seed=2)
    assert gap < 0.25 * effect


# param -> another value
VISIBLE = {
    "count": 60,
    "min_size": 0.4,
    "max_size": 0.9,
    "horizontal": 0.2,
    "strength": 1.0,
    "colour": 1.0,
    "crush": 1.0,
    "seed": 9,
}


def test_every_param_is_covered():
    assert set(VISIBLE) == {p.name for p in OPS[NAME].params}


@pytest.mark.parametrize("param", sorted(VISIBLE))
def test_each_param_does_something(param):
    before = run(NAME, picture())
    after = run(NAME, picture(), **{param: VISIBLE[param]})
    assert not np.array_equal(before, after)
