"""The geometry frame: columns, offsets, dtypes, starts and strokes."""

import numpy as np
import pytest
from oblique_sketch import Geometry, Lines, Points, ScriptError, Stroke
from script import wire


def column(sets, payload, set_index, name):
    s = sets[set_index]
    c = next(c for c in s["columns"] if c["name"] == name)
    return c, np.frombuffer(
        payload[c["offset"] : c["offset"] + c["bytes"]], dtype=wire._DTYPES[c["dtype"]]
    )


def test_points_encode_back_to_back_with_dtype_offset_and_shape():
    p = Points([[1.0, 2.0], [3.0, 4.0]], size=[0.5, 1.5], angle=[0, 180])
    p["colour"] = np.array(
        [[1, 0, 0], [0, 1, 0]], dtype=float
    )  # float64 comes out as f32
    sets, payload = wire.encode(Geometry(points={"specks": p}))
    assert (
        sets[0]["kind"] == "points"
        and sets[0]["name"] == "specks"
        and sets[0]["count"] == 2
    )
    offsets = [c["offset"] for c in sets[0]["columns"]]
    assert offsets == sorted(offsets) and offsets[0] == 0
    c, xy = column(sets, payload, 0, "xy")
    assert (c["dtype"], c["shape"], c["bytes"]) == ("f32", [2, 2], 16)
    assert xy.tolist() == [1, 2, 3, 4]
    assert column(sets, payload, 0, "id")[0]["dtype"] == "u32"
    assert column(sets, payload, 0, "colour")[0]["shape"] == [2, 3]
    assert column(sets, payload, 0, "angle")[1][1] == pytest.approx(
        np.pi
    )  # degrees in, radians out
    assert len(payload) == sum(c["bytes"] for c in sets[0]["columns"])


def test_lines_carry_starts_per_line_columns_and_the_strokes_list():
    ln = Lines.polylines([[[0, 0], [1, 1]], [[2, 2], [3, 3], [4, 4]]])
    ln["width"] = [0.1, 0.2]
    ln.strokes = [Stroke(), Stroke(dash=(0, 1), cap="round", offset=0.5)]
    ln["stroke"] = [0, 1]
    sets, payload = wire.encode(Geometry(lines={"trails": ln}))
    assert column(sets, payload, 0, "starts")[1].tolist() == [0, 2, 5]
    assert column(sets, payload, 0, "stroke")[0]["dtype"] == "i32"
    assert column(sets, payload, 0, "width")[1].tolist() == pytest.approx([0.1, 0.2])
    assert sets[0]["strokes"][1] == {
        "width": None,
        "dash": [0.0, 1.0],
        "offset": 0.5,
        "cap": "round",
        "join": "miter",
    }


def test_a_second_set_offsets_into_the_one_payload():
    a = Points([[0, 0]])
    b = Lines.polylines([[[0, 0], [1, 1]]])
    sets, payload = wire.encode(Geometry(points={"a": a}, lines={"b": b}))
    assert [s["name"] for s in sets] == ["a", "b"]
    assert sets[1]["columns"][0]["offset"] == sum(
        c["bytes"] for c in sets[0]["columns"]
    )
    assert column(sets, payload, 1, "xy")[1].tolist() == [0, 0, 1, 1]


def test_a_column_of_the_wrong_length_is_refused_naming_it():
    p = Points([[0, 0], [1, 1]])
    p.cols["size"] = np.array([1.0])
    with pytest.raises(ScriptError, match="'size'"):
        wire.encode(Geometry(points={"p": p}))
