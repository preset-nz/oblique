"""`chromatic_aberration` (Epic 28): the three channels sampled at different
offsets, in one direction each (shift) or growing from a centre (radial)."""

from __future__ import annotations

import numpy as np
import pytest
from ops import OPS
from ops._warp import bilinear_sample, bilinear_sample_grid
from signal_kit import SMALL_SIZES, cut_out, draft_gap, picture, run

NAME = "chromatic_aberration"
STILL = {"red_distance": 0.0, "green_distance": 0.0, "blue_distance": 0.0}


def _bar() -> np.ndarray:
    """A white bar on black, columns 30..33."""
    img = np.zeros((40, 64, 4), dtype=np.uint8)
    img[..., 3] = 255
    img[:, 30:34, :3] = 255
    return img


def _lit(channel: np.ndarray) -> list[int]:
    return np.flatnonzero(channel[0]).tolist()


def test_each_channel_moves_its_own_way():
    out = run(
        NAME,
        _bar(),
        red_distance=5.0,
        red_angle=0.0,
        green_distance=0.0,
        blue_distance=7.0,
        blue_angle=180.0,
    )
    assert _lit(out[..., 0]) == [35, 36, 37, 38]
    assert _lit(out[..., 1]) == [30, 31, 32, 33]
    assert _lit(out[..., 2]) == [23, 24, 25, 26]


def test_angle_90_is_down():
    img = np.zeros((32, 16, 4), dtype=np.uint8)
    img[..., 3] = 255
    img[10, :, :3] = 255
    out = run(NAME, img, red_distance=4.0, red_angle=90.0, blue_distance=0.0)
    assert np.flatnonzero(out[:, 0, 0]).tolist() == [14]


def test_radial_splits_nothing_at_the_centre_and_most_at_the_corners():
    img = picture(97, 129)
    out = run(NAME, img, mode="radial", spread=12.0)
    change = np.abs(out.astype(int) - img)[..., :3]
    np.testing.assert_array_equal(out[48, 64], img[48, 64])
    assert change[:12, :16].mean() > 5 * change[42:54, 56:72].mean()


def test_radial_pushes_red_out_and_pulls_blue_in():
    img = np.zeros((65, 65, 4), dtype=np.uint8)
    img[..., 3] = 255
    img[32, 48, :3] = 255  # a dot 16 px right of the centre
    out = run(NAME, img, mode="radial", spread=12.0)
    assert int(out[32, :, 0].argmax()) > 48
    assert int(out[32, :, 1].argmax()) == 48
    assert int(out[32, :, 2].argmax()) < 48


def test_ghosts_echo_further_out_and_fainter():
    out = run(NAME, _bar(), red_distance=8.0, ghosts=2, blue_distance=0.0)
    first, second, third = (int(out[0, x, 0]) for x in (39, 47, 55))
    assert first > second > third > 0


@pytest.mark.parametrize("params", [STILL, {"mode": "radial", "spread": 0.0}])
def test_no_split_is_the_input(params):
    img = np.random.default_rng(1).integers(0, 256, (20, 33, 4), dtype=np.uint8)
    np.testing.assert_array_equal(run(NAME, img, ghosts=3, **params), img)


def test_the_same_settings_give_the_same_picture():
    img = cut_out()
    np.testing.assert_array_equal(run(NAME, img, ghosts=2), run(NAME, img, ghosts=2))


def test_an_opaque_picture_stays_opaque():
    for mode in ("shift", "radial"):
        out = run(NAME, picture(), mode=mode, ghosts=2)
        assert (out[..., 3] == 255).all()


def test_a_cut_out_gets_fringes_outside_its_outline_and_no_rectangle():
    img = cut_out()
    out = run(NAME, img, red_distance=6.0, blue_distance=6.0)
    seen = out[..., 3] > 0
    assert (seen & (img[..., 3] == 0)).any()
    columns = np.flatnonzero(seen.any(axis=0))
    was = np.flatnonzero((img[..., 3] > 0).any(axis=0))
    assert columns[0] == was[0] - 6 and columns[-1] == was[-1] + 6
    np.testing.assert_array_equal(
        np.flatnonzero(seen.any(axis=1)),
        np.flatnonzero((img[..., 3] > 0).any(axis=1)),
    )


def test_colour_hidden_under_transparency_never_shows():
    plain = run(NAME, cut_out(), ghosts=2, red_angle=30.0)
    dirty = run(NAME, cut_out(hidden=(0, 255, 0)), ghosts=2, red_angle=30.0)
    seen = plain[..., 3] > 0
    np.testing.assert_array_equal(plain[..., 3], dirty[..., 3])
    np.testing.assert_array_equal(plain[seen], dirty[seen])


@pytest.mark.parametrize("size", SMALL_SIZES)
@pytest.mark.parametrize("mode", ["shift", "radial"])
def test_small_and_odd_sizes(size, mode):
    img = np.random.default_rng(2).integers(0, 256, (*size, 4), dtype=np.uint8)
    out = run(NAME, img, mode=mode, ghosts=2)
    assert out.shape == img.shape and out.dtype == np.uint8


@pytest.mark.parametrize(
    "params",
    [
        {"red_distance": 16.0, "blue_distance": 16.0},
        {"mode": "radial", "spread": 24.0},
        {"ghosts": 3, "red_distance": 20.0},
    ],
)
def test_a_draft_looks_like_the_full_cook(params):
    gap, effect = draft_gap(NAME, **params)
    assert gap < 0.25 * effect


# param -> (settings it shows under, another value)
VISIBLE = {
    "mode": ({}, "radial"),
    "red_distance": ({}, 14.0),
    "red_angle": ({}, 90.0),
    "green_distance": ({}, 8.0),
    "green_angle": ({"green_distance": 8.0}, 0.0),
    "blue_distance": ({}, 14.0),
    "blue_angle": ({}, 90.0),
    "spread": ({"mode": "radial"}, 30.0),
    "centre_x": ({"mode": "radial"}, 0.1),
    "centre_y": ({"mode": "radial"}, 0.1),
    "ghosts": ({}, 2),
    "ghost_fade": ({"ghosts": 2}, 0.9),
}


def test_every_param_is_covered():
    assert set(VISIBLE) == {p.name for p in OPS[NAME].params}


@pytest.mark.parametrize("param", sorted(VISIBLE))
def test_each_param_does_something(param):
    base, value = VISIBLE[param]
    before = run(NAME, picture(), **base)
    after = run(NAME, picture(), **{**base, param: value})
    assert not np.array_equal(before, after)


def test_the_grid_sampler_agrees_with_the_shared_one():
    plane = np.random.default_rng(3).random((13, 17)).astype(np.float64)
    ys = np.linspace(-2.0, 15.0, 13)
    xs = np.linspace(-1.5, 19.0, 17)
    grid_y, grid_x = np.meshgrid(ys, xs, indexing="ij")
    np.testing.assert_allclose(
        bilinear_sample_grid(plane, ys, xs), bilinear_sample(plane, grid_y, grid_x)
    )
