"""`contour`: a pen line where the value of a picture jumps."""

from __future__ import annotations

import numpy as np
import pytest
from handlers.cook import handle_cook
from ops import OPS
from ops.contour import contour
from ops.hatch import hatch
from PIL import Image, ImageDraw


def a_shape(w=96, h=96, over=4, draw=None) -> np.ndarray:
    """A grey cut-out with an anti-aliased edge: a disc of radius 30, or `draw`."""
    mask = Image.new("L", (w * over, h * over), 0)
    pen = ImageDraw.Draw(mask)
    if draw is None:
        pen.ellipse((18 * over, 18 * over, 78 * over, 78 * over), fill=255)
    else:
        draw(pen, over)
    img = np.full((h, w, 4), 160, dtype=np.uint8)
    img[..., 3] = np.asarray(mask.resize((w, h), Image.Resampling.BOX))
    return img


def line(img, plane=None, **params) -> np.ndarray:
    """The line alone, as coverage in 0..1."""
    drivers = None if plane is None else {"source": plane.astype(np.float32)}
    out = contour(img, {"paper_is_alpha": True, **params}, drivers)
    return out[..., 3] / 255.0


def a_plane(w=96, h=96, level=0.5) -> np.ndarray:
    return np.full((h, w), level, dtype=np.float32)


def test_the_outline_goes_round_the_figure_and_nowhere_else():
    cov = line(a_shape(), width=4.0)

    y, x = np.mgrid[0:96, 0:96] + 0.5
    r = np.hypot(x - 48, y - 48)
    assert cov[np.abs(r - 30) < 1.0].min() > 0.95
    assert cov[np.abs(r - 30) > 3.5].max() == 0.0


@pytest.mark.parametrize("width", [0.5, 1.0, 3.0, 6.0, 7.5, 24.0])
def test_the_line_is_as_wide_as_asked(width):
    # ink over length, on both sides of where a wide line is grown from a thin one
    img = a_shape(
        96, 96, draw=lambda d, k: d.rectangle((0, 48 * k, 96 * k, 96 * k), 255)
    )
    across = line(img, width=width)[:, 20:76].sum(axis=0)

    assert across == pytest.approx(np.full(56, width), abs=max(0.05, width * 0.04))


def test_a_shallow_hard_edge_gives_a_straight_line_not_a_staircase():
    y, x = np.mgrid[0:64, 0:160]
    img = np.zeros((64, 160, 4), dtype=np.uint8)
    img[y >= 20 + x * 0.13, 3] = 255  # no anti-aliasing: steps of 1 px every 8
    cov = line(img, width=4.0)[:, 10:150]

    centre = (cov * np.arange(64)[:, None]).sum(axis=0) / cov.sum(axis=0)
    wander = centre - np.polyval(np.polyfit(np.arange(140), centre, 1), np.arange(140))
    assert np.abs(wander).max() < 0.35


def test_a_figure_cut_off_by_the_page_gets_no_line_along_the_cut():
    img = np.zeros((64, 64, 4), dtype=np.uint8)
    img[20:, :40, 3] = 255  # touches the left and bottom borders
    cov = line(img, width=6.0)

    assert cov[40:, :30].max() == 0.0
    assert cov[63, 39] > 0.9  # the real edge still reaches the border


@pytest.mark.parametrize("source", ["edge", "tone"])
def test_an_empty_picture_comes_back_as_it_was(source):
    img = np.full((40, 50, 4), 0, dtype=np.uint8)
    img[..., :3] = np.random.default_rng(0).integers(0, 256, (40, 50, 3))

    np.testing.assert_array_equal(contour(img, {"source": source}), img)


def test_hatching_stays_under_the_line():
    hatched = hatch(a_shape(), {"spacing": 6.0})
    out = contour(hatched, {"width": 3.0})

    on = line(hatched, width=3.0) > 0
    np.testing.assert_array_equal(out[~on], hatched[~on])
    assert (out[on] != hatched[on]).any()


def test_the_line_is_ink_over_the_picture_and_reaches_past_its_edge():
    img = a_shape()
    out = contour(img, {"ink": "#ff0000", "width": 6.0})

    assert tuple(out[48, 77]) == (255, 0, 0, 255)  # just inside the disc
    assert tuple(out[48, 79]) == (255, 0, 0, 255)  # just outside it
    assert tuple(out[48, 48]) == tuple(img[48, 48])


def test_paper_is_transparent_leaves_only_ink():
    out = contour(a_shape(), {"ink": "#123456", "paper_is_alpha": True})

    assert (out[out[..., 3] > 0][:, :3] == (0x12, 0x34, 0x56)).all()
    assert out[48, 48, 3] == 0


def test_pieces_smaller_than_asked_are_left_out():
    def draw(d, k):
        d.rectangle((10 * k, 10 * k, 50 * k, 50 * k), 255)
        d.rectangle((70 * k, 70 * k, 74 * k, 74 * k), 255)  # a speck, 4 px

    img = a_shape(draw=draw)
    assert line(img, min_piece=0.0)[66:80, 66:80].max() > 0.9
    cov = line(img, min_piece=8.0)
    assert cov[66:80, 66:80].max() == 0.0
    assert cov[10, 30] > 0.9


def test_a_followed_layer_draws_where_it_steps_and_not_along_a_slope():
    plane = a_plane()
    plane[:] = np.linspace(0.2, 0.6, 96)[None, :]  # a surface turning away
    plane[30:70, 30:70] += 0.2  # something in front of it
    opaque = np.full((96, 96, 4), 255, dtype=np.uint8)
    cov = line(opaque, plane, width=3.0)

    assert cov[30:70, 29:31].max(axis=1).min() > 0.9
    assert cov[35:65, 35:65].max() == 0.0
    assert cov[:, :20].max() == 0.0


def test_steps_meeting_at_a_junction_leave_no_break():
    # three parts: two side by side and one across the top of both
    plane = a_plane(level=0.2)
    plane[:, 48:] = 0.55
    y, x = np.mgrid[0:96, 0:96]
    plane[y < 30 + x * 0.3] = 0.95
    cov = line(np.zeros((96, 96, 4), dtype=np.uint8), plane, width=2.0)

    seam = np.arange(6, 90)
    along_top = [cov[int(30 + i * 0.3) - 2 : int(30 + i * 0.3) + 3, i] for i in seam]
    assert min(column.max() for column in along_top) > 0.7
    assert cov[47:91, 45:51].max(axis=1).min() > 0.7


def test_a_faint_step_counts_only_where_it_joins_a_strong_one():
    plane = a_plane(level=0.5)
    plane[:, 48:] = np.linspace(0.72, 0.56, 96)[:, None]  # a step fading under 0.1
    plane[10:40, 10:20] = 0.57  # faint all round, on its own
    cov = line(np.zeros((96, 96, 4), dtype=np.uint8), plane, width=2.0)

    assert cov[84, 45:51].max() > 0.9
    assert cov[12:38, 7:23].max() == 0.0


def test_the_outline_threshold_says_how_solid_the_figure_is():
    img = np.zeros((32, 96, 4), dtype=np.uint8)
    img[..., 3] = np.linspace(0, 255, 96).round()  # solid towards the right

    for threshold in (0.25, 0.5, 0.75):
        cov = line(img, width=2.0, threshold=threshold)[16]
        assert (cov * np.arange(96)).sum() / cov.sum() == pytest.approx(
            threshold * 95, abs=0.5
        )


def test_a_lower_threshold_finds_a_smaller_jump():
    plane = a_plane(level=0.5)
    plane[:, 48:] = 0.55
    blank = np.zeros((96, 96, 4), dtype=np.uint8)

    assert line(blank, plane).max() == 0.0
    assert line(blank, plane, threshold=0.3).max() > 0.9


def test_tone_finds_the_edge_between_light_and_dark():
    img = np.full((64, 64, 4), 255, dtype=np.uint8)
    img[:, 32:, :3] = 30

    assert line(img, source="edge").max() == 0.0
    assert line(img, source="tone")[10:54, 30:34].max(axis=1).min() > 0.9


@pytest.mark.parametrize("source", ["edge", "tone"])
def test_the_preview_draws_the_same_line_as_full_size(source):
    def draw(d, k):
        d.ellipse((40 * k, 56 * k, 216 * k, 200 * k), 255)
        d.rectangle((100 * k, 20 * k, 150 * k, 90 * k), 255)

    full = a_shape(256, 256, draw=draw)
    full[..., :3] = 40
    half = np.asarray(Image.fromarray(full).resize((128, 128), Image.Resampling.BOX))
    params = {"source": source, "width": 8.0, "min_piece": 8.0}

    big = Image.fromarray(np.uint8(line(full, **params) * 255))
    shrunk = np.asarray(big.resize((128, 128), Image.Resampling.BOX)) / 255.0
    small = line(half, **{**params, "width": 4.0, "min_piece": 4.0})

    assert np.abs(shrunk - small).sum() < 0.08 * shrunk.sum()


def test_the_same_inputs_give_the_same_bytes():
    img = np.random.default_rng(3).integers(0, 256, (50, 70, 4), dtype=np.uint8)
    for source in ("edge", "tone"):
        np.testing.assert_array_equal(
            contour(img, {"source": source}), contour(img, {"source": source})
        )


@pytest.mark.parametrize("h,w", [(1, 1), (1, 40), (40, 1), (2, 2), (5, 7)])
@pytest.mark.parametrize("source", ["edge", "tone", "layer"])
def test_tiny_pictures_and_the_widest_line(h, w, source):
    img = np.random.default_rng(h * w).integers(0, 256, (h, w, 4), dtype=np.uint8)
    drivers = None
    if source == "layer":
        drivers = {"source": (img[..., 0] / 255.0).astype(np.float32)}
    params = {"source": source, "width": 64.0, "min_piece": 0.0, "threshold": 0.1}

    out = contour(img, params, drivers)

    assert out.shape == img.shape and out.dtype == np.uint8


def test_no_width_draws_nothing():
    img = a_shape()
    np.testing.assert_array_equal(contour(img, {"width": 0.0}), img)


def test_a_cook_hands_the_followed_layer_to_the_op():
    assert [d.kind for d in OPS["contour"].drivers] == ["source"]

    img = np.full((32, 32, 4), 255, dtype=np.uint8)
    plane = np.zeros((32, 32), dtype=np.uint8)
    plane[:, 16:] = 255
    header = {
        "id": "t",
        "op": "cook",
        "width": 32,
        "height": 32,
        "modifiers": [{"type": "contour", "params": {}}],
        "drivers": [{"modifierIndex": 0, "kind": "source", "driver_bytes": 32 * 32}],
    }

    response, payload = handle_cook(header, img.tobytes() + plane.tobytes())

    assert response["ok"], response
    out = np.frombuffer(payload, dtype=np.uint8).reshape(32, 32, 4)
    assert tuple(out[16, 16]) == (0, 0, 0, 255)
    assert tuple(out[16, 4]) == (255, 255, 255, 255)
