"""The script API's slice for sketchbook story 1: params, Points, Lines, Geometry."""

import numpy as np
import pytest
from oblique_sketch import Geometry, Lines, Points, ScriptError, Sketch, Stroke, param
from oblique_sketch.data import as_geometry
from oblique_sketch.sketch import Page


class Demo(Sketch):
    """A demo."""

    count = param.int(100, min=1, max=500, label="Count")
    gust = param.float(0.5, min=0, max=2, step=0.1, description="How hard.")
    reach = param.length(60, min=5, max=300, label="Reach")
    on = param.bool(True)
    mode = param.choice("a", ["a", "b"], label="Mode")
    ink = param.colour((1.0, 0.0, 0.5))
    other = param.float(1.0, disabled_when=on.equals(False))


def test_params_come_in_class_body_order():
    assert list(Demo.declared()) == [
        "count",
        "gust",
        "reach",
        "on",
        "mode",
        "ink",
        "other",
    ]


def test_each_kind_maps_onto_a_param_spec_dict():
    specs = {p.name: p.spec("mm") for p in Demo.declared().values()}
    assert specs["count"]["type"] == "int" and specs["count"]["min"] == 1
    assert specs["gust"]["type"] == "float" and specs["gust"]["step"] == 0.1
    assert specs["gust"]["description"] == "How hard."
    # a length is a float with the unit in the label and no scale
    assert specs["reach"]["type"] == "float"
    assert specs["reach"]["label"] == "Reach (mm)"
    assert specs["reach"]["scale"] == "none"
    assert specs["on"]["type"] == "bool"
    assert specs["mode"]["type"] == "enum" and specs["mode"]["choices"] == ["a", "b"]
    assert specs["ink"]["type"] == "color" and specs["ink"]["default"] == "#ff0080"


def test_disabled_when_is_data_from_the_other_params_name():
    spec = Demo.declared()["other"].spec("mm")
    assert spec["disabledWhen"] == {"path": "on", "equals": False}
    assert Demo.on.not_in([1, 2]).to_wire() == {"path": "on", "notIn": [1, 2]}


def test_point_and_layer_params_are_refused_with_a_sentence():
    with pytest.raises(
        ScriptError, match="param.point comes with handles, in a later version"
    ):
        param.point((0.5, 0.5))
    with pytest.raises(ScriptError, match="param.layer"):
        param.layer()


def test_values_are_read_by_name_and_a_wrong_type_takes_the_default():
    s = Demo(
        Page(10, 10),
        0,
        {"count": 7.4, "gust": "lots", "on": False, "mode": "zzz", "ink": "#00ff00"},
    )
    assert s.count == 7
    assert s.gust == 0.5
    assert s.on is False
    assert s.mode == "a"
    assert s.ink == (0.0, 1.0, 0.0)
    assert s.reach == 60
    s2 = Demo(
        Page(10, 10), 0, {"unknown": 1}
    )  # a name the script doesn't declare is ignored
    assert s2.count == 100


def test_points_columns_scalars_masks_and_concat():
    p = Points([[0, 0], [1, 1], [2, 2]])
    assert len(p) == 3 and list(p["id"]) == [0, 1, 2]
    p["size"] = 0.5  # a scalar fills
    assert list(p["size"]) == [0.5] * 3
    p["age"] = [1, 2, 3]
    near = p[p.xy[:, 0] > 0.5]
    assert len(near) == 2 and list(near["age"]) == [2, 3] and list(near["id"]) == [1, 2]
    assert len(p[:1]) == 1
    p.xy += 1  # writable in place
    assert p.xy[0].tolist() == [1, 1]
    both = Points.concat([near, p[:1]])
    assert len(both) == 3 and list(both["age"]) == [2, 3, 1]
    with pytest.raises(ScriptError, match="3 points"):
        p["bad"] = [1, 2]


def test_polylines_have_one_more_start_than_lines_and_a_mask_selects():
    lines = Lines.polylines(
        [[[0, 0], [1, 0]], [[0, 1], [1, 1], [2, 1]], [[5, 5], [6, 6]]]
    )
    assert lines.starts.tolist() == [0, 2, 5, 7] and len(lines) == 3
    lines["width"] = [0.1, 0.2, 0.3]
    picked = lines[np.array([True, False, True])]
    assert picked.starts.tolist() == [0, 2, 4]
    assert picked.xy.tolist() == [[0, 0], [1, 0], [5, 5], [6, 6]]
    assert picked["width"].tolist() == [0.1, 0.3]


def test_segments_from_points_carry_their_columns_and_lines_concat():
    a = Points([[0, 0], [1, 1]], size=[1.0, 2.0])
    seg = Lines.segments(a, [[5, 5], [6, 6]])
    assert seg.starts.tolist() == [0, 2, 4] and seg["size"].tolist() == [1.0, 2.0]
    both = Lines.concat([seg, Lines.polylines([[[0, 0], [1, 1], [2, 2]]])])
    assert len(both) == 3 and both.starts.tolist() == [0, 2, 4, 7]


def test_dashed_gives_the_set_one_dashed_style():
    d = Lines.polylines([[[0, 0], [1, 1]]]).dashed(2, 1)
    assert d.strokes == [Stroke(dash=(2, 1))]


def test_generate_returning_something_else_is_a_sentence():
    with pytest.raises(
        ScriptError,
        match="generate returned a dict; return Points, Lines, Shapes or Geometry.",
    ):
        as_geometry({})
    g = as_geometry(Points([[0, 0]]))
    assert isinstance(g, Geometry) and list(g.points) == ["points"]


def test_the_rng_streams_are_named_and_independent():
    s1, s2 = Sketch(Page(1, 1), 5), Sketch(Page(1, 1), 5)
    s1.rng.child("a").random(1000)  # drawing from one stream leaves another's alone
    assert s1.rng.child("b").random(3).tolist() == s2.rng.child("b").random(3).tolist()
    assert s1.rng.child("a").random(2).tolist() != s1.rng.child("b").random(2).tolist()
    assert (
        Sketch(Page(1, 1), 6).rng.child("b").random(1)[0]
        != s2.rng.child("b").random(1)[0]
    )


class Controls(Sketch):
    ink = param.ink((1.0, 0.0, 0.5), label="Colour")
    count = param.int(3)
    seed = param.seed(7)
    paper = param.units("px", description="What it is measured in.")
    line_width = param.line_width(disabled_when=count.equals(0))


def test_the_new_helpers_describe_in_class_body_order():
    specs = [p.spec("px") for p in Controls.declared().values()]
    assert [(p["name"], p["type"], p["default"], p["label"]) for p in specs] == [
        ("ink", "ink", "#ff0080", "Colour"),
        ("count", "int", 3, "Count"),
        ("seed", "seed", 7, "Seed"),
        ("paper", "units", "px", "Paper"),
        ("line_width", "line_width", 0.3, "Line width (px)"),
    ]
    ink, _, _, paper, width = specs
    assert ink == {
        "name": "ink",
        "type": "ink",
        "default": "#ff0080",
        "scale": "none",
        "label": "Colour",
    }
    assert paper["description"] == "What it is measured in."
    assert width["disabledWhen"] == {"path": "count", "equals": 0}
    assert param.ink("#0b1d51").wire_default() == "#0b1d51"
    for bad in (lambda: param.units("cm"), lambda: param.seed(-1)):
        with pytest.raises(ScriptError):
            bad()


@pytest.mark.parametrize(
    "name, rest",
    [("ink", " Use param.colour for a colour the script reads."), ("line_width", "")],
)
def test_reading_ink_or_line_width_is_refused_with_a_sentence(name, rest):
    sketch = Controls(Page(10, 10))
    with pytest.raises(ScriptError) as e:
        getattr(sketch, name)
    assert str(e.value) == (
        f"self.{name} is applied when Oblique draws, so generate can't read it.{rest}"
    )


def test_palette_defaults_take_colours_or_stops_and_refuse_the_rest():
    def stops(*args):
        return [(s["at"], s["colour"]) for s in param.palette(*args).wire_default()]

    red, blue = [1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]
    black, white = [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]
    assert stops() == [(0.0, black), (1.0, white)]
    # colours, spread evenly; hex or (r, g, b)
    assert stops(("#ff0000", (0, 0, 1), "#ffffff")) == [
        (0.0, red),
        (0.5, blue),
        (1.0, white),
    ]
    # two (r, g, b) tuples are colours, not stops
    assert stops([(1, 0, 0), (0, 0, 1)]) == [(0.0, red), (1.0, blue)]
    # (at, colour) pairs, which may repeat a position and needn't reach the ends
    assert stops(((0.25, "#ff0000"), (0.25, (0, 0, 1)), (0.5, "#000000"))) == [
        (0.25, red),
        (0.25, blue),
        (0.5, black),
    ]
    too_few = "param.palette needs two or more colours."
    for bad in (
        "#ff0000",
        ("#ff0000",),
        (),
        None,
        ("#ff0000", "red"),
        ("#ff0000", "#fff"),
        ("#ff0000", (1, 0)),
        ((0.0, "#ff0000"), "#0000ff"),
        ((0.0, "#ff0000"),),
    ):
        with pytest.raises(ScriptError) as e:
            param.palette(bad)
        assert str(e.value) == too_few, bad
    order = "param.palette stops have to run in order from 0 to 1."
    for bad in (
        ((1.0, "#ff0000"), (0.0, "#0000ff")),
        ((0.0, "#ff0000"), (1.5, "#0000ff")),
        ((-0.5, "#ff0000"), (1.0, "#0000ff")),
        ((0.0, "#ff0000"), (float("nan"), "#0000ff")),
    ):
        with pytest.raises(ScriptError) as e:
            param.palette(bad)
        assert str(e.value) == order, bad

    class S(Sketch):
        tones = param.palette()
        marks = param.sprites(label="Marks")

    sketch = S(Page(10, 10))
    for name in ("tones", "marks"):
        with pytest.raises(ScriptError, match=f"self.{name} is applied when Oblique"):
            getattr(sketch, name)
    assert S.declared()["marks"].spec("mm") == {
        "name": "marks",
        "type": "sprites",
        "default": None,
        "scale": "none",
        "label": "Marks",
    }


def test_seed_and_units_read_in_generate():
    class S(Sketch):
        start = param.seed(7)
        paper = param.units()

        def generate(self):
            return Points([[self.start, len(self.paper)]])

    # the seed that ran and the page's units, not the declared defaults or a stored param
    # a Sketch sets the process-wide flattening tolerance, so this one keeps the default
    sketch = S(Page(10, 10, "unit", 300 / 25.4), 12, {"start": 1, "paper": "mm"})
    assert (sketch.start, sketch.paper) == (12, "unit")
    assert sketch.paper == sketch.page.units
    assert sketch.rng.seed == sketch.start
    assert sketch.generate().xy.tolist() == [[12, 4]]
