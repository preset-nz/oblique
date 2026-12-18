"""Cutting and combining in a sketch: which shape each piece came from, the columns it carries,
its sides, and the sentences a wrong call gets. The polygon maths is tested in preset-geometry."""

import numpy as np
import pytest
from oblique_sketch import Lines, ScriptError, Shapes, Stroke


def line(*pts):
    return Lines.polylines([pts])


def test_split_numbers_its_pieces_and_names_their_parent_and_depth():
    s = Shapes.rects([[0, 0], [20, 0]], [10, 10])
    s["fill"] = np.array([[1.0, 0, 0], [0, 1.0, 0]])
    s["tag"] = np.array([7, 8])
    p = s.split(line([24, -1], [24, 11]))
    assert p["id"].tolist() == [0, 1, 2]
    assert p["parent"].tolist() == [-1, 1, 1]
    assert p["depth"].tolist() == [0, 1, 1]
    assert p["tag"].tolist() == [7, 8, 8]
    assert p["fill"].tolist() == [[1, 0, 0], [0, 1, 0], [0, 1, 0]]
    assert p.area() == pytest.approx([100, 40, 60])
    # a second cut counts on from the first
    q = p.split(line([-1, 5], [31, 5]))
    assert q["depth"].tolist() == [1, 1, 2, 2, 2, 2]
    assert q["parent"].tolist() == [0, 0, 1, 1, 2, 2]


def test_cuts_from_edge_points_cut_only_their_own_shape():
    s = Shapes.rects([[0, 0], [5, 5]], [10, 10])  # overlapping
    cuts = Lines.segments(s.edge_point(0, 0.5), s.edge_point(2, 0.5))
    assert "shape" in cuts.attrs
    assert s.split(cuts[np.array([True, False])])["parent"].tolist() == [0, 0, -1]
    p = s.split(cuts)
    assert p["parent"].tolist() == [0, 0, 1, 1]
    assert p.area() == pytest.approx([50] * 4)
    none = s.split(cuts[np.zeros(2, bool)])
    assert len(none) == 2 and np.array_equal(none.xy, s.xy)


def test_a_cut_rectangle_still_has_its_sides_top_right_bottom_left():
    p = Shapes.rect(0, 0, 10, 20).split(line([4, -1], [4, 21]))
    assert p.sides().tolist() == [4, 4]
    assert p.edge_point(0, 0.5).xy == pytest.approx(np.array([[2, 0], [7, 0]]))
    assert p.edge_point(1, 0.5).xy == pytest.approx(np.array([[4, 10], [10, 10]]))


def test_curves_stay_one_side_and_a_cut_through_one_makes_corners():
    c = Shapes.circles([[50, 50]], 20)
    assert c.inset(5).sides().tolist() == [1]
    assert c.offset(5).sides().tolist() == [1]
    half = c.split(line([20, 51.234], [80, 51.234]))
    assert half.sides().tolist() == [2, 2]  # the chord and the arc
    # a round bite out of a square: its four corners and the two ends of the bite
    r = Shapes.rect(0, 0, 50, 50)
    assert (r - Shapes.circles([[50.0, 25.3]], 10)).sides().tolist() == [6]
    # a quarter wedge keeps its three corners when it grows or shrinks
    w = Shapes.wedges([[0, 0]], 30, 0, 90)
    for d in (-2, 2):
        assert w.offset(d).sides().tolist() == w.sides().tolist() == [3]
    # a part ring has four, whichever way its outline runs
    ring = Shapes.rings([[500, 300]], 20, 40, 10, 100)
    assert ring.inset(3).sides().tolist() == ring.offset(3).sides().tolist() == [4]
    # a square with a round hole keeps the hole one side
    holed = Shapes.rect(0, 0, 50, 50) - Shapes.circles([[25, 25]], 10)
    assert holed.sides().tolist() == holed.inset(2).sides().tolist() == [5]


def test_inset_drops_what_vanishes_and_keeps_columns_and_styles():
    s = Shapes.rects([[0, 0], [100, 0]], [[4, 4], [40, 40]])
    s["tag"] = np.array([1, 2])
    s["stroke"] = 0
    s.strokes = [Stroke(width=0.3)]
    p = s.inset(3)
    assert len(p) == 1 and p["tag"].tolist() == [2] and p["stroke"].tolist() == [0]
    assert p.strokes[0].width == 0.3
    assert p.bounds() == pytest.approx(np.array([[103, 3, 137, 37]]))
    assert s.offset(1).area() == pytest.approx([36, 42 * 42])
    assert s.inset(50).area().tolist() == []
    assert len(s.inset(50).inset(1).split(line([0, 0], [1, 1])).union()) == 0


def test_booleans():
    a = Shapes.rects([[0, 0], [100, 0]], [10, 10])
    a["tag"] = np.array([1, 2])
    b = Shapes.rects([[5, 0], [8, 0]], [10, 10])
    b["tag"] = np.array([3, 4])
    assert (a & b).area() == pytest.approx([50])
    assert (a & b)["tag"].tolist() == [1]
    assert np.array_equal(a.clip(b).xy, (a & b).xy)
    assert (a - b).area() == pytest.approx([50, 100])
    assert (a - b)["tag"].tolist() == [1, 2]
    assert (a | b).area() == pytest.approx([180, 100])
    assert (a | b)["tag"].tolist() == [1, 2]
    assert b.union().area() == pytest.approx([130])
    hole = Shapes.rect(0, 0, 10, 10) - Shapes.rect(4, 4, 2, 2)
    assert hole.area() == pytest.approx([96]) and hole.sides().tolist() == [8]


def test_hatch_lines_carry_their_shape_and_line_up():
    s = Shapes.rects([[0, 0], [20, 0]], [10, 10])
    s["tag"] = np.array([1, 2])
    h = s.hatch(2, angle=0, width=0.12)
    assert (h["width"] == 0.12).all()
    assert np.array_equal(h["tag"], h["shape"] + 1)
    ys = [
        sorted({h.line(i)[0, 1] for i in np.flatnonzero(h["shape"] == k)})
        for k in (0, 1)
    ]
    assert ys[0] == ys[1] == [0, 2, 4, 6, 8, 10]
    assert "width" not in s.hatch(2).attrs


def test_lines_clip_to_shapes_with_their_columns():
    ln = Lines.polylines([[[-5, 5], [15, 5]], [[-5, 50], [15, 50]], [[5, -5], [5, 15]]])
    ln["width"] = np.array([1.0, 2.0, 3.0])
    ring = Shapes.rect(0, 0, 10, 10) - Shapes.rect(4, 4, 2, 2)
    c = ln.clip(ring)
    assert c["width"].tolist() == [1, 1, 3, 3]
    assert c.line(0) == pytest.approx(np.array([[0, 5], [4, 5]]))


@pytest.mark.parametrize(
    "call, says",
    [
        (lambda r: r.split(r), "split: expected Lines, got Shapes"),
        (lambda r: r.split(None), "split: expected Lines, got NoneType"),
        (lambda r: r.clip(line([0, 0], [1, 1])), "clip: expected Shapes, got Lines"),
        (lambda r: r.inset([1, 2]), "inset: the distance must be one number"),
        (lambda r: r.offset(float("nan")), "offset: the distance must be one number"),
        (lambda r: r.hatch(0), "hatch: spacing must be more than 0"),
        (lambda r: r.hatch(1e-6), "needs too many lines"),
        (lambda r: r.hatch(1, width="x"), "hatch: width must be one number"),
    ],
)
def test_a_wrong_call_says_what_it_wanted(call, says):
    with pytest.raises(ScriptError, match=says):
        call(Shapes.rect(0, 0, 10, 10))


def test_the_cuts_sketch_fills_its_page_and_repeats():
    def cuts(seed):
        rng = np.random.default_rng(seed)
        p = Shapes.rect(15, 15, 170, 170)
        for _ in range(6):
            x0, y0, x1, y1 = p.bounds().T
            side = np.where(x1 - x0 > y1 - y0, 0, 1)
            go = np.minimum(x1 - x0, y1 - y0) > 16
            a = p.edge_point(side, rng.uniform(0.3, 0.7, len(p)))
            b = p.edge_point(side + 2, rng.uniform(0.3, 0.7, len(p)))
            p = p.split(Lines.segments(a, b)[go])
        return p

    p = cuts(1)
    assert len(p) > 30 and p["depth"].max() <= 6
    assert p.area().sum() == pytest.approx(170 * 170, rel=1e-5)
    assert np.array_equal(p.xy, cuts(1).xy)
    assert 0 < p.inset(0.4).area().sum() < p.area().sum()
