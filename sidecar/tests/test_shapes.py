"""Shapes: makers, measures, sides, columns, and the wire."""

import numpy as np
import pytest
from oblique_sketch import Geometry, Lines, Points, ScriptError, Shapes, Stroke
from oblique_sketch.data import as_geometry
from script import wire


def test_rect_corners_bounds_area_and_sides_run_top_right_bottom_left():
    r = Shapes.rect(10, 20, 30, 40)
    assert r.xy.tolist() == [[10, 20], [40, 20], [40, 60], [10, 60]]
    assert r.bounds().tolist() == [[10, 20, 40, 60]]
    assert r.area().tolist() == [1200.0]
    assert r.centroid().tolist() == [[25.0, 40.0]]
    assert r.sides().tolist() == [4]
    e = r.edges()
    assert e["side"].tolist() == [0, 1, 2, 3]
    assert e.line(0).tolist() == [[10, 20], [40, 20]]  # 0 is the top
    assert e.line(1).tolist() == [[40, 20], [40, 60]]  # 1 the right
    assert e.line(3).tolist() == [[10, 60], [10, 20]]  # 3 the left


def test_edge_point_wraps_and_two_further_is_across():
    r = Shapes.rect(0, 0, 10, 10)
    assert r.edge_point(0, 0.5).xy.tolist() == [[5, 0]]
    assert r.edge_point(2, 0.5).xy.tolist() == [[5, 10]]
    assert r.edge_point(6, 0.5).xy.tolist() == [[5, 10]]  # 6 wraps to 2
    p = r.edge_point(1, 0.25)
    assert p.xy.tolist() == [[10, 2.5]] and p["shape"].tolist() == [0]


def test_rects_circles_polygon_regular_wedge_areas_and_bounds():
    rs = Shapes.rects([[0, 0], [5, 5]], [[2, 3], [1, 1]])
    assert rs.area().tolist() == [6.0, 1.0] and len(rs) == 2
    c = Shapes.circles([[10, 10]], [5])
    assert c.area()[0] == pytest.approx(np.pi * 25, rel=1e-2)
    assert c.bounds()[0] == pytest.approx([5, 5, 15, 15], abs=0.02)
    assert c.sides().tolist() == [1]
    tri = Shapes.polygon([[0, 0], [4, 0], [0, 3]])
    assert tri.area().tolist() == [6.0] and tri.sides().tolist() == [3]
    hexa = Shapes.regular([[0, 0]], 10, 6)
    assert hexa.sides().tolist() == [6]
    assert hexa.xy[0] == pytest.approx([10, 0])  # angle 0 points right
    assert hexa.xy[1] == pytest.approx([5, -8.660254])  # then anticlockwise as seen: up
    w = Shapes.wedges([[0, 0]], 10, 0, 90)
    assert w.area()[0] == pytest.approx(np.pi * 25, rel=1e-2)
    assert w.sides().tolist() == [3]
    assert w.xy[0].tolist() == [0, 0]


def test_a_ring_has_two_contours_and_a_half_ring_one():
    ring = Shapes.rings([[0, 0]], 5, 10)
    assert np.diff(ring.starts).tolist() == [2]
    assert ring.area()[0] == pytest.approx(np.pi * 75, rel=1e-2)
    assert len(ring.outline()) == 2 and ring.sides().tolist() == [2]
    half = Shapes.rings([[0, 0]], 5, 10, 0, 180)
    assert np.diff(half.starts).tolist() == [1]
    assert half.area()[0] == pytest.approx(np.pi * 75 / 2, rel=1e-2)
    assert half.sides().tolist() == [4] and len(half.edges()) == 4
    assert len(half.outline()) == 1


def test_contains_gives_the_row_or_minus_one_and_a_hole_is_outside():
    s = Shapes.concat([Shapes.rect(0, 0, 10, 10), Shapes.rings([[30, 5]], 2, 5)])
    got = s.contains([[5, 5], [30, 5], [34, 5], [100, 100]])
    assert got.tolist() == [0, -1, 1, -1]


def test_curves_are_flattened_finer_for_a_bigger_circle_and_capped():
    small = Shapes.circles([[0, 0]], [1.0])
    big = Shapes.circles([[0, 0]], [200.0])
    assert len(big.xy) > len(small.xy) >= 8
    assert len(Shapes.circles([[0, 0]], [1e6]).xy) <= 720


def test_columns_masks_and_slices_select_whole_shapes_and_renumber_id():
    s = Shapes.rects(np.arange(8).reshape(4, 2), [[1, 1]])
    s["fill"] = np.tile([[1.0, 0, 0]], (4, 1))
    s["w"] = np.array([0.0, 1.0, 2.0, 3.0])
    assert s["stroke"].tolist() == [-1] * 4
    sub = s[s["w"] > 0.5]
    assert len(sub) == 3 and sub["id"].tolist() == [0, 1, 2]
    assert sub["w"].tolist() == [1.0, 2.0, 3.0] and sub.bounds()[0].tolist() == [
        2,
        3,
        3,
        4,
    ]
    assert len(s[:2]) == 2 and len(s[[3, 1]]) == 2
    with pytest.raises(ScriptError, match="no column 'nope'"):
        s["nope"]
    with pytest.raises(ScriptError, match="3 values for 4 shapes"):
        s["x"] = [1, 2, 3]


def test_circles_from_points_carry_their_columns_and_read_r_by_name():
    pts = Points([[0, 0], [10, 0]], size=[1.0, 2.0], r=[3.0, 4.0])
    c = Shapes.circles(pts, "r")
    assert c["size"].tolist() == [1.0, 2.0] and c["id"].tolist() == [0, 1]
    assert c.bounds()[1] == pytest.approx([6, -4, 14, 4], abs=0.02)


def test_concat_joins_and_shifts_stroke_indices():
    a, b = Shapes.rect(0, 0, 1, 1), Shapes.rect(5, 5, 1, 1)
    a.strokes, a["stroke"] = [Stroke(width=1)], 0
    b.strokes, b["stroke"] = [Stroke(width=2), Stroke(width=3)], 1
    c = Shapes.concat([a, b, Shapes.rect(9, 9, 1, 1)])
    assert len(c) == 3 and c["stroke"].tolist() == [0, 2, -1]
    assert [s.width for s in c.strokes] == [1, 2, 3, None]


def test_columns_carry_to_edges_and_outline_but_the_outline_style_doesnt():
    s = Shapes.rects([[0, 0], [5, 5]], [[2, 2]])
    s["fill"] = np.array([[1.0, 0, 0], [0, 1.0, 0]])
    s["opacity"] = [0.5, 1.0]
    s["stroke"], s["stroke_colour"] = 0, np.zeros((2, 3))
    for lines in (s.edges(), s.outline()):
        assert isinstance(lines, Lines)
        assert "fill" in lines.attrs and "opacity" in lines.attrs
        assert "stroke" not in lines.attrs and "stroke_colour" not in lines.attrs
        assert len(lines.strokes) == 1
    assert s.edges()["shape"].tolist() == [0] * 4 + [1] * 4
    o = s.outline()
    assert o.line(0).tolist()[0] == o.line(0).tolist()[-1] and len(o.line(0)) == 5
    assert o["shape"].tolist() == [0, 1]


def test_lines_at_along_and_scatter():
    ln = Lines.polylines([[[0, 0], [10, 0]], [[0, 0], [0, 4], [3, 4]]])
    p = ln.at(0.5)
    assert p.xy.tolist() == [[5, 0], [0, 3.5]] and p["line"].tolist() == [0, 1]
    q = ln.along([0, 1])
    assert q.xy.tolist() == [[0, 0], [10, 0], [0, 0], [3, 4]]
    assert q["line"].tolist() == [0, 0, 1, 1] and q["t"].tolist() == [0, 1, 0, 1]
    ln["colour"] = np.array([[1.0, 0, 0], [0, 1, 0]])
    assert ln.at(0).cols["colour"].tolist() == [[1, 0, 0], [0, 1, 0]]
    rng = np.random.default_rng(3)
    s = ln.scatter(50, rng)
    assert (
        len(s) == 50
        and (s["line"] == 1).sum() > (s["line"] == 0).sum() * 0
        and s.xy.min() >= 0
    )
    again = ln.scatter(50, np.random.default_rng(3))
    assert np.array_equal(s.xy, again.xy)


def test_geometry_holds_shapes_and_a_bare_shapes_is_accepted():
    r = Shapes.rect(0, 0, 1, 1)
    assert list(Geometry(shapes=r).shapes) == ["shapes"]
    assert as_geometry(r).shapes["shapes"] is r


def column(sets, payload, name, i=0):
    c = next(c for c in sets[i]["columns"] if c["name"] == name)
    return c, np.frombuffer(
        payload[c["offset"] : c["offset"] + c["bytes"]], dtype=wire._DTYPES[c["dtype"]]
    )


def test_shapes_encode_with_contours_starts_columns_and_strokes_before_lines():
    s = Shapes.concat([Shapes.rect(0, 0, 4, 4), Shapes.rings([[0, 0]], 1, 2)])
    s["fill"] = np.array([[1.0, 0, 0], [0, 0, 1.0]])
    s["stroke"] = [0, -1]
    s.strokes = [Stroke(width=0.5, dash=(1, 1))]
    geo = Geometry(shapes=s, lines=Lines.polylines([[[0, 0], [1, 1]]]))
    sets, payload = wire.encode(geo)
    assert [x["kind"] for x in sets] == ["shapes", "lines"]
    assert sets[0]["count"] == 2 and sets[0]["strokes"][0]["dash"] == [1.0, 1.0]
    _, contours = column(sets, payload, "contours")
    _, starts = column(sets, payload, "starts")
    assert starts.tolist() == [0, 1, 3] and len(contours) == 4
    assert contours[0] == 0 and contours[-1] == len(s.xy)
    _, xy = column(sets, payload, "xy")
    assert len(xy) == 2 * len(s.xy)
    assert column(sets, payload, "stroke")[1].tolist() == [0, -1]
    assert column(sets, payload, "fill")[0]["shape"] == [2, 3]
    names = [c["name"] for c in sets[0]["columns"]]
    assert "corner" not in names and "id" not in names
    # offsets are into the one payload, the lines' after the shapes'
    assert sets[1]["columns"][0]["offset"] == sum(
        c["bytes"] for c in sets[0]["columns"]
    )


def test_a_shapes_column_of_the_wrong_shape_is_refused_naming_it():
    s = Shapes.rect(0, 0, 1, 1)
    s["fill"] = [1.0]
    with pytest.raises(ScriptError, match="column 'fill'"):
        wire.encode(Geometry(shapes=s))


def test_one_colour_fills_every_shape_whatever_their_number():
    for n in (0, 3, 5):
        s = Shapes.circles(np.zeros((n, 2)), 1)
        s["fill"] = (0.1, 0.2, 0.3)
        s["stroke_colour"] = np.array([1, 0, 0])
        assert s["fill"].tolist() == [[0.1, 0.2, 0.3]] * n
        assert s["stroke_colour"].shape == (n, 3)
