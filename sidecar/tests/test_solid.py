"""`solid` (Epic 30 story 1): the generator layer's first op. One colour at one opacity over the
whole input's size, the input's pixels ignored and never mutated."""

from __future__ import annotations

import numpy as np
import pytest
from handlers.cook import handle_cook
from ops import OPS
from ops.solid import solid


def _noise(h: int, w: int, seed: int = 0) -> np.ndarray:
    return np.random.default_rng(seed).integers(0, 256, size=(h, w, 4), dtype=np.uint8)


def test_registration_is_a_generate_op_that_writes_alpha():
    entry = OPS["solid"]
    assert entry.category == "generate"
    assert entry.label == "Solid Colour"
    assert entry.writes_alpha is True
    assert [(p.name, p.type, p.default) for p in entry.params] == [
        ("colour", "color", "#000000"),
        ("opacity", "float", 1.0),
    ]
    opacity = entry.params[1]
    assert (opacity.min, opacity.max) == (0.0, 1.0)


def test_opacity_is_hard_capped_and_the_flag_is_on_the_wire_only_where_declared():
    # the op clamps opacity at 1, so the document must refuse more (not treat 1 as a slider end)
    wire = {p["name"]: p for p in OPS["solid"].to_dict()["params"]}
    assert wire["opacity"]["hard_max"] is True
    assert "hard_max" not in wire["colour"]
    # every other op's params are unchanged on the wire, bar Contour's width
    assert {
        (name, p["name"])
        for name, entry in OPS.items()
        for p in entry.to_dict()["params"]
        if "hard_max" in p
    } == {("solid", "opacity"), ("contour", "width")}


def test_defaults_fill_the_page_with_opaque_black_at_the_input_size():
    out = solid(_noise(7, 11), {})
    assert out.shape == (7, 11, 4) and out.dtype == np.uint8
    assert (out == np.array([0, 0, 0, 255], dtype=np.uint8)).all()


def test_colour_and_opacity_set_the_pixel_and_the_input_is_ignored():
    a = solid(_noise(5, 6, seed=1), {"colour": "#ff8000", "opacity": 0.5})
    b = solid(
        np.zeros((5, 6, 4), dtype=np.uint8), {"colour": "#ff8000", "opacity": 0.5}
    )
    assert (a == np.array([255, 128, 0, 128], dtype=np.uint8)).all()
    assert np.array_equal(a, b)


def test_opacity_zero_is_fully_transparent_and_one_fully_opaque():
    assert solid(_noise(3, 3), {"colour": "#ffffff", "opacity": 0.0})[..., 3].max() == 0
    assert (
        solid(_noise(3, 3), {"colour": "#ffffff", "opacity": 1.0})[..., 3].min() == 255
    )


def test_input_is_never_mutated():
    img = _noise(4, 4, seed=2)
    before = img.copy()
    solid(img, {"colour": "#123456", "opacity": 0.3})
    assert np.array_equal(img, before)


def test_deterministic():
    img = _noise(4, 4)
    params = {"colour": "#abcdef", "opacity": 0.7}
    assert np.array_equal(solid(img, params), solid(img, params))


@pytest.mark.parametrize(
    "params",
    [
        {"colour": "puce"},
        {"colour": "#00ffffff"},
        {"colour": None},
        {"opacity": "lots"},
        {"opacity": float("nan")},
        {"opacity": 7},
        {"opacity": -3},
    ],
)
def test_garbage_params_never_raise_and_stay_in_range(params):
    out = solid(_noise(2, 2), params)
    assert out.shape == (2, 2, 4) and out.dtype == np.uint8


def test_out_of_range_opacity_clamps():
    assert solid(_noise(2, 2), {"opacity": 7})[0, 0, 3] == 255
    assert solid(_noise(2, 2), {"opacity": -3})[0, 0, 3] == 0


def test_the_stack_acts_on_the_generated_pixels():
    """A generator then Invert through the cook handler: the modifier sees the solid, not the
    transparent page the generator was handed."""
    h, w = 4, 5
    header = {
        "id": "solid-1",
        "op": "cook",
        "width": w,
        "height": h,
        "modifiers": [
            {"type": "solid", "params": {"colour": "#ff0000", "opacity": 1.0}},
            {"type": "invert", "params": {}},
        ],
    }
    response, payload = handle_cook(header, np.zeros((h, w, 4), np.uint8).tobytes())
    assert response["ok"] is True
    out = np.frombuffer(payload, dtype=np.uint8).reshape(h, w, 4)
    assert (out == np.array([0, 255, 255, 255], dtype=np.uint8)).all()
