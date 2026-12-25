"""`vhs` (Epic 28), shown as Worn Tape: wobbling rows, creases, head-switching
noise, colour bleed and a rolling beat, moved on by a seeded `phase`."""

from __future__ import annotations

import numpy as np
import pytest
from ops import OPS
from signal_kit import SMALL_SIZES, cut_out, draft_gap, picture, run

NAME = "vhs"
STILL = {"wobble": 0.0, "creases": 0, "head_switch": 0.0, "bleed": 0.0, "beat": 0.0}
EVERYTHING = {
    "wobble": 1.0,
    "creases": 6,
    "tear": 1.0,
    "head_switch": 1.0,
    "bleed": 1.0,
    "beat": 1.0,
}


def _difference(a: np.ndarray, b: np.ndarray) -> float:
    return float(np.abs(a.astype(np.float32) - b.astype(np.float32)).mean())


def _flat(h: int, w: int, colour: tuple[int, int, int]) -> np.ndarray:
    img = np.full((h, w, 4), 255, dtype=np.uint8)
    img[..., :3] = colour
    return img


@pytest.mark.parametrize("off", [{"amount": 0.0}, STILL])
def test_zero_is_the_input(off):
    img = np.random.default_rng(1).integers(0, 256, (20, 33, 4), dtype=np.uint8)
    np.testing.assert_array_equal(run(NAME, img, **off), img)


def test_the_same_seed_gives_the_same_picture_and_another_does_not():
    img = picture()
    np.testing.assert_array_equal(run(NAME, img, seed=4), run(NAME, img, seed=4))
    assert not np.array_equal(run(NAME, img, seed=4), run(NAME, img, seed=5))


def test_the_thread_count_does_not_change_the_picture(monkeypatch):
    img = picture(300, 90)
    monkeypatch.setenv("OBLIQUE_SIDECAR_THREADS", "1")
    one = run(NAME, img, **EVERYTHING)
    monkeypatch.setenv("OBLIQUE_SIDECAR_THREADS", "4")
    np.testing.assert_array_equal(run(NAME, img, **EVERYTHING), one)


def test_neighbouring_phases_are_neighbouring_moments():
    img = picture(192, 256)
    at = {p: run(NAME, img, phase=p) for p in (5.0, 5.1, 6.0, 40.0)}
    near = _difference(at[5.0], at[5.1])
    next_step = _difference(at[5.0], at[6.0])
    far = _difference(at[5.0], at[40.0])
    assert 0.0 < near < next_step <= far * 1.1
    assert near < 0.35 * far


def test_phase_has_no_jump_where_one_noise_node_hands_to_the_next():
    img = picture(192, 256)
    before = run(NAME, img, phase=23.999)
    after = run(NAME, img, phase=24.0)
    assert _difference(before, after) < 0.5


def test_what_a_slid_row_uncovers_is_grey_not_the_stretched_edge():
    img = _flat(96, 200, (200, 0, 0))
    img[:, [0, -1], :3] = (0, 255, 0)
    out = run(NAME, img, **{**STILL, "wobble": 1.0}, seed=2)
    grey = (out[..., :3] == 128).all(axis=-1)
    assert grey.sum() > 96
    # The one-pixel green edge never widens into a smear.
    green = (out[..., 1] > 200) & (out[..., 0] < 60)
    assert green.sum(axis=1).max() <= 2
    assert (out[..., 3] == 255).all()


def test_the_channel_split_paints_no_stripe_down_the_sides():
    """Bleed lifts the colour a little, but the same in every column."""
    img = _flat(40, 200, (90, 160, 210))
    out = run(NAME, img, **{**STILL, "bleed": 1.0})
    assert np.ptp(out.astype(int), axis=(0, 1)).max() <= 1


def test_an_opaque_picture_stays_opaque():
    out = run(NAME, picture(), **EVERYTHING)
    assert (out[..., 3] == 255).all()


def test_a_cut_out_grows_no_grey_rectangle():
    """Rows the shape never had stay empty, the foot of the frame included, and
    the corners stay clear."""
    img = cut_out(120, 160)
    out = run(NAME, img, **EVERYTHING)
    had = (img[..., 3] > 0).any(axis=1)
    assert (out[..., 3][~had] == 0).all()
    assert (out[..., 3][:, :8] == 0).all() and (out[..., 3][:, -8:] == 0).all()
    assert (out[..., 3] > 0).sum() < 1.6 * (img[..., 3] > 0).sum()


def test_colour_hidden_under_transparency_never_shows():
    plain = run(NAME, cut_out(), **EVERYTHING)
    dirty = run(NAME, cut_out(hidden=(0, 255, 0)), **EVERYTHING)
    np.testing.assert_array_equal(plain[..., 3], dirty[..., 3])
    seen = plain[..., 3] > 0
    np.testing.assert_array_equal(plain[seen], dirty[seen])


def test_tear_needs_a_crease():
    img = picture()
    np.testing.assert_array_equal(
        run(NAME, img, creases=0, tear=1.0), run(NAME, img, creases=0, tear=0.0)
    )


def test_bottom_noise_stays_at_the_foot():
    img = picture(200, 160)
    out = run(NAME, img, **{**STILL, "head_switch": 1.0})
    np.testing.assert_array_equal(out[:170], img[:170])
    assert _difference(out[180:], img[180:]) > 20


@pytest.mark.parametrize("size", SMALL_SIZES)
def test_small_and_odd_sizes(size):
    img = np.random.default_rng(2).integers(0, 256, (*size, 4), dtype=np.uint8)
    out = run(NAME, img, **EVERYTHING)
    assert out.shape == img.shape and out.dtype == np.uint8


@pytest.mark.parametrize("settings", [{}, EVERYTHING])
def test_a_draft_looks_like_the_full_cook(settings):
    gap, effect = draft_gap(NAME, **settings)
    assert gap < 0.35 * effect


# param -> another value
VISIBLE = {
    "amount": 0.4,
    "wobble": 1.0,
    "creases": 6,
    "tear": 1.0,
    "head_switch": 1.0,
    "bleed": 1.0,
    "beat": 1.0,
    "phase": 3.0,
    "seed": 9,
}


def test_every_param_is_covered():
    assert set(VISIBLE) == {p.name for p in OPS[NAME].params}


@pytest.mark.parametrize("param", sorted(VISIBLE))
def test_each_param_does_something(param):
    before = run(NAME, picture())
    after = run(NAME, picture(), **{param: VISIBLE[param]})
    assert not np.array_equal(before, after)
