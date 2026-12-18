"""Story 2 of the sketchbook: links, chains and the line tools, Shapes.distance, vector helpers."""

import numpy as np
import pytest
from oblique_sketch import Lines, Points, ScriptError, Shapes, Stroke, falloff, vec
from oblique_sketch.vec import Vec


def close(a, b, tol=1e-9):
    a, b = np.asarray(a, dtype=float), np.asarray(b, dtype=float)
    return a.shape == b.shape and np.allclose(a, b, atol=tol, rtol=0)


# ---------------------------------------------------------------------- links and chains


def tree():
    """0 is the seed; 1 and 2 grow along the x axis; 2 forks into 3 (up) and 4 (on)."""
    p = Points([[0, 0], [1, 0], [2, 0], [2, 1], [3, 0]])
    p["parent"] = [-1, 0, 1, 2, 2]
    p["w"] = [10, 11, 12, 13, 14]
    return p


def test_links_draws_each_point_to_its_parent_and_carries_the_point_columns():
    ln = tree().links()
    assert len(ln) == 4  # the seed has no parent
    assert ln.line(0).tolist() == [[1, 0], [0, 0]]
    assert ln.line(2).tolist() == [[2, 1], [2, 0]]
    assert ln["w"].tolist() == [11, 12, 13, 14]
    assert "parent" not in ln.attrs and "id" not in ln.attrs


def test_links_reads_any_id_column_and_ids_survive_a_selection():
    p = tree()
    sel = p[[0, 2, 4]]  # ids 0, 2, 4 are kept; point 2's parent (id 1) is gone
    sel["friend"] = [4, 0, 2]
    ln = sel.links("friend")
    assert ln.line(0).tolist() == [[0, 0], [3, 0]]
    assert ln.line(2).tolist() == [[3, 0], [2, 0]]
    with pytest.raises(ScriptError, match="aren't ids in this set"):
        sel.links()  # parent holds 1, which was dropped


def test_links_errors_name_what_the_set_has():
    p = tree()
    with pytest.raises(
        ScriptError, match=r"links: no column 'parnet'; this set has id, parent, w\."
    ):
        p.links("parnet")
    p["f"] = np.linspace(0, 1, 5)
    with pytest.raises(ScriptError, match="chains: column 'f' doesn't hold ids"):
        p.chains("f")
    p["loop"] = [1, 2, 0, -1, -1]
    with pytest.raises(ScriptError, match="chains: column 'loop' runs in a loop"):
        p.chains("loop")
    p["self"] = [-1, 1, -1, -1, -1]
    with pytest.raises(ScriptError, match="runs in a loop"):
        p.chains("self")


def test_links_and_chains_of_nothing_are_empty():
    p = Points(np.zeros((0, 2)))
    p["parent"] = np.zeros(0, int)
    assert len(p.links()) == 0 and len(p.chains()) == 0
    seeds = Points([[0, 0], [1, 1]])
    seeds["parent"] = [-1, -1]
    assert len(seeds.links()) == 0 and len(seeds.chains()) == 0


def test_chains_split_at_every_fork_and_take_the_first_point_out_columns():
    c = tree().chains()
    assert len(c) == 3
    assert c.line(0).tolist() == [[0, 0], [1, 0], [2, 0]]  # seed to the fork
    assert c.line(1).tolist() == [[2, 0], [2, 1]]
    assert c.line(2).tolist() == [[2, 0], [3, 0]]
    assert c["w"].tolist() == [
        11,
        13,
        14,
    ]  # the first point out, as links would take them


def test_chains_from_a_seed_with_two_children_and_a_forest():
    p = Points([[0, 0], [1, 0], [0, 1], [5, 5], [6, 5]])
    p["parent"] = [-1, 0, 0, -1, 3]
    c = p.chains()
    assert [c.line(i).tolist() for i in range(len(c))] == [
        [[0, 0], [1, 0]],
        [[0, 0], [0, 1]],
        [[5, 5], [6, 5]],
    ]


def test_chains_join_where_links_would_overlap():
    p = Points(np.arange(12).reshape(6, 2))
    p["parent"] = [-1, 0, 1, 2, 3, 4]
    assert len(p.links()) == 5
    c = p.chains()
    assert len(c) == 1 and len(c.line(0)) == 6


# ---------------------------------------------------------------------- points()


def test_points_gives_every_vertex_with_line_step_and_the_line_columns():
    ln = Lines.polylines([[[0, 0], [1, 0]], [[5, 5], [6, 5], [7, 5]]])
    ln["w"] = [1.0, 2.0]
    ln.strokes = [Stroke(), Stroke(width=2)]
    ln["stroke"] = [0, 1]
    p = ln.points()
    assert p.xy.tolist() == [[0, 0], [1, 0], [5, 5], [6, 5], [7, 5]]
    assert p["line"].tolist() == [0, 0, 1, 1, 1]
    assert p["step"].tolist() == [0, 1, 0, 1, 2]
    assert p["w"].tolist() == [1, 1, 2, 2, 2]
    assert "stroke" not in p  # the stroke style stays with the line
    assert len(Lines.polylines([]).points()) == 0


# ---------------------------------------------------------------------- extend, trim, part


def lines3():
    """A flat line, a line on one spot, and a bent line."""
    ln = Lines.polylines(
        [[[0, 0], [10, 0]], [[0, 5], [0, 5]], [[1, 1], [1, 2], [1, 4]]]
    )
    ln["w"] = [1, 2, 3]
    return ln


def test_extend_goes_straight_on_at_each_end_and_carries_columns():
    out = lines3().extend(1, 2)
    assert out.line(0).tolist() == [[-1, 0], [12, 0]]
    assert out.line(1).tolist() == [[0, 5], [0, 5]]  # no direction, so it stays
    assert out.line(2).tolist() == [[1, 0], [1, 2], [1, 6]]  # along the end segments
    assert out["w"].tolist() == [1, 2, 3]


def test_extend_takes_one_amount_per_line_and_leaves_the_original_alone():
    ln = lines3()
    out = ln.extend(end=[1, 0, 2])
    assert out.line(0).tolist() == [[0, 0], [11, 0]]
    assert out.line(2).tolist() == [[1, 1], [1, 2], [1, 6]]
    assert ln.line(0).tolist() == [[0, 0], [10, 0]]


def test_extend_runs_on_from_a_repeated_end_vertex():
    ln = Lines.polylines([[[0, 0], [3, 0], [3, 0]]])
    assert ln.extend(end=2).line(0).tolist() == [[0, 0], [3, 0], [5, 0]]


def test_extend_refuses_negatives_wrong_counts_and_both_kinds():
    ln = lines3()
    with pytest.raises(ScriptError, match="can't be negative; trim"):
        ln.extend(-1)
    with pytest.raises(ScriptError, match="one number or one per line"):
        ln.extend(end=[1, 2])
    with pytest.raises(ScriptError, match="aren't numbers"):
        ln.extend(end=np.nan)
    with pytest.raises(ScriptError, match="start and end, or to="):
        ln.extend(1, to=Shapes.rect(0, 0, 1, 1))
    with pytest.raises(ScriptError, match="to= takes Shapes"):
        ln.extend(to=[1, 2])


def test_extend_to_runs_each_end_on_until_it_meets_an_outline():
    box = Shapes.rect(2, -3, 6, 6)
    out = Lines.polylines([[[4, 0], [5, 0]], [[4, 1], [4, 2]]]).extend(to=box)
    assert out.line(0).tolist() == [[2, 0], [8, 0]]  # both ends
    assert out.line(1).tolist() == [[4, -3], [4, 3]]
    # idempotent: an end on the outline stays there
    again = out.extend(to=box)
    assert again.line(0).tolist() == [[2, 0], [8, 0]]


def test_extend_to_misses_everything_and_changes_nothing():
    box = Shapes.rect(2, -3, 6, 6)
    ln = Lines.polylines(
        [[[0, 10], [1, 10]], [[0, 0], [0, 0]]]
    )  # points away; no direction
    ln["w"] = [1, 2]
    out = ln.extend(to=box)
    assert out.xy.tolist() == ln.xy.tolist() and out["w"].tolist() == [1, 2]
    assert len(Lines.polylines([]).extend(to=box)) == 0
    assert len(ln.extend(to=Shapes.concat([]))) == 2  # no shapes at all


def test_extend_to_meets_the_nearest_outline_of_a_shape_with_a_hole():
    ring = Shapes.rings([[0, 0]], 2, 4)  # a ring is a polygon: the hole is met first
    out = Lines.polylines([[[0, 0], [0.5, 0]]]).extend(to=ring)
    assert out.line(0)[1, 0] == pytest.approx(2, abs=0.01)
    assert abs(out.line(0)[0, 0]) == pytest.approx(2, abs=0.01)


def test_extend_to_passes_through_a_corner():
    box = Shapes.rect(0, 0, 4, 4)
    out = Lines.polylines([[[1, 1], [2, 2]]]).extend(
        to=box
    )  # the diagonal hits corners exactly
    assert out.line(0).tolist() == [[0, 0], [4, 4]]


def test_trim_shortens_and_drops_what_is_gone():
    out = lines3().trim(1, 1)
    assert len(out) == 2  # the line on one spot is trimmed to nothing
    assert out.line(0).tolist() == [[1, 0], [9, 0]]
    assert out.line(1).tolist() == [[1, 2], [1, 3]]  # 3 long, 2 trimmed
    assert out["w"].tolist() == [1, 3]
    assert len(lines3().trim(1, 2)) == 1  # 3 trimmed off a 3-long line: gone
    assert len(lines3().trim(5, 5)) == 0  # 10 trimmed off a 10-long line: gone too
    left = lines3().trim(4, 4)
    assert len(left) == 1 and left["w"].tolist() == [1]  # only the 10-long line is left


def test_trim_by_nothing_keeps_every_line_and_a_zero_length_line_survives():
    out = lines3().trim(0, 0)
    assert len(out) == 3 and out.line(2).tolist() == [[1, 1], [1, 2], [1, 4]]


def test_trim_keeps_inner_vertices_and_takes_one_amount_per_line():
    ln = Lines.polylines([[[0, 0], [2, 0], [2, 4]], [[0, 0], [8, 0]]])
    out = ln.trim([1, 2], [1, 2])
    assert out.line(0).tolist() == [[1, 0], [2, 0], [2, 3]]
    assert out.line(1).tolist() == [[2, 0], [6, 0]]
    assert out.starts.tolist() == [0, 3, 5]


def test_trim_errors():
    with pytest.raises(ScriptError, match="can't be negative; extend"):
        lines3().trim(-1)
    assert len(Lines.polylines([]).trim(1, 1)) == 0


def test_part_keeps_the_stretch_between_two_fractions():
    out = lines3().part(0.25, 0.75)
    assert out.line(0).tolist() == [[2.5, 0], [7.5, 0]]
    assert out.line(2).tolist() == [[1, 1.75], [1, 2], [1, 3.25]]  # the bend stays
    assert out["w"].tolist() == [1, 2, 3]


def test_part_whole_empty_and_backwards():
    ln = lines3()
    assert ln.part(0, 1).line(2).tolist() == [[1, 1], [1, 2], [1, 4]]
    assert len(ln.part(0.5, 0.5)) == 0  # nothing between
    out = ln.part([0, 0, 0.5], [0.5, 1, 1])
    assert out.line(0).tolist() == [[0, 0], [5, 0]]
    assert out.line(2).tolist() == [[1, 2.5], [1, 4]]
    with pytest.raises(ScriptError, match="t0 can't be past t1"):
        ln.part(0.75, 0.25)
    assert len(Lines.polylines([]).part(0, 1)) == 0


def test_part_keeps_strokes():
    ln = Lines.polylines([[[0, 0], [4, 0]]]).dashed(1, 1)
    assert ln.part(0, 0.5).strokes[0].dash == (1, 1)


# ---------------------------------------------------------------------- nearest and distance


def test_nearest_finds_the_closest_place_on_any_line():
    ln = Lines.polylines([[[0, 0], [10, 0]], [[0, 5], [10, 5]]])
    out = ln.nearest([[2, 1], [7, 4], [-3, 0], [20, 5]])
    assert out.xy.tolist() == [[2, 0], [7, 5], [0, 0], [10, 5]]
    assert out["line"].tolist() == [0, 1, 0, 1]
    assert out["t"].tolist() == pytest.approx([0.2, 0.7, 0.0, 1.0])
    assert out["distance"].tolist() == pytest.approx([1, 1, 3, 10])


def test_nearest_t_runs_along_the_whole_bent_line():
    ln = Lines.polylines([[[0, 0], [4, 0], [4, 4]]])
    out = ln.nearest([[5, 3]])
    assert out.xy.tolist() == [[4, 3]]
    assert out["t"].tolist() == pytest.approx([7 / 8])
    assert out["distance"].tolist() == [1.0]


def test_nearest_handles_one_point_lines_zero_length_lines_and_ties():
    ln = Lines.polylines([[[5, 5]], [[0, 0], [0, 0]]])
    out = ln.nearest([[4, 5], [1, 0]])
    assert out.xy.tolist() == [[5, 5], [0, 0]]
    assert out["t"].tolist() == [0.0, 0.0]
    assert out["line"].tolist() == [0, 1]
    tie = Lines.polylines([[[0, 0], [4, 0]], [[0, 2], [4, 2]]]).nearest([[1, 1]])
    assert tie["line"].tolist() == [0]  # the lower line wins a tie


def test_nearest_of_no_points_and_of_no_lines():
    ln = Lines.polylines([[[0, 0], [1, 0]]])
    out = ln.nearest(np.zeros((0, 2)))
    assert len(out) == 0 and set(out.cols) == {"id", "line", "t", "distance"}
    assert ln.distance(np.zeros((0, 2))).shape == (0,)
    with pytest.raises(ScriptError, match="no lines to measure to"):
        Lines.polylines([]).nearest([[0, 0]])
    with pytest.raises(ScriptError, match="no lines to measure to"):
        Lines.polylines([]).distance([[0, 0]])
    with pytest.raises(ScriptError, match="as an .N, 2. array"):
        ln.nearest(np.zeros((3, 3)))


def test_nearest_draws_a_shortest_line_with_segments_and_takes_points():
    ln = Lines.polylines([[[0, 0], [10, 0]]])
    pts = Points([[2, 3], [8, -4]])
    pts["w"] = [1, 2]
    web = Lines.segments(pts, ln.nearest(pts.xy))
    assert web.line(0).tolist() == [[2, 3], [2, 0]]
    assert web.line(1).tolist() == [[8, -4], [8, 0]]
    assert web["w"].tolist() == [1, 2]
    assert ln.nearest(pts)["distance"].tolist() == [3, 4]


def test_lines_distance_is_just_the_distances():
    ln = Lines.polylines([[[0, 0], [3, 0], [3, 4]]])
    assert ln.distance([[0, -4], [3, 2], [6, 8]]).tolist() == pytest.approx([4, 0, 5])


# ---------------------------------------------------------------------- Shapes.distance


def test_shapes_distance_is_negative_inside_and_positive_outside():
    r = Shapes.rect(0, 0, 10, 4)
    d = r.distance([[5, 2], [5, -3], [13, 2], [0, 2], [15, 8]])
    assert d.tolist() == pytest.approx([-2, 3, 3, 0, np.hypot(5, 4)])
    assert not np.signbit(d[3])  # on the outline is 0, not -0


def test_shapes_distance_with_several_contours_treats_a_hole_as_outside():
    ring = Shapes.rings([[0, 0]], 3, 5)
    d = ring.distance([[0, 0], [4, 0], [0, 4], [6.5, 0], [0, 2]])
    # centre: in the hole, 3 from its edge; the band is 1 from each edge; outside is positive
    assert d[0] == pytest.approx(3, abs=0.02)
    assert d[1] == pytest.approx(-1, abs=0.02)
    assert d[2] == pytest.approx(-1, abs=0.02)
    assert d[3] == pytest.approx(1.5, abs=0.02)
    assert d[4] == pytest.approx(1, abs=0.02)  # in the hole, near the inner edge


def test_shapes_distance_over_several_shapes_and_on_nothing():
    two = Shapes.concat([Shapes.rect(0, 0, 4, 4), Shapes.rect(10, 0, 4, 4)])
    d = two.distance([[2, 2], [7, 2], [12, 1]])
    assert d.tolist() == pytest.approx([-2, 3, -1])
    assert two.distance(np.zeros((0, 2))).shape == (0,)
    with pytest.raises(ScriptError, match="no shapes to measure to"):
        Shapes.concat([]).distance([[0, 0]])


# ---------------------------------------------------------------------- vectors


def test_angle_reads_degrees_with_zero_right_and_ninety_up_the_page():
    v = np.array([[1, 0], [0, -1], [-1, 0], [0, 1], [1, -1]], dtype=float).view(Vec)
    assert v.angle().tolist() == pytest.approx([0, 90, 180, -90, 45])


def test_from_angle_is_the_inverse_and_scales():
    v = vec.from_angle([0, 90, 180, -90], 2)
    assert close(v, [[2, 0], [0, -2], [-2, 0], [0, 2]], 1e-12)
    assert isinstance(v, Vec)
    assert vec.from_angle(30, [1, 2]).shape == (2, 2)
    back = vec.from_angle(np.array([10.0, 100.0, -170.0])).angle()
    assert back.tolist() == pytest.approx([10, 100, -170])


def test_length_normalised_and_zero_stays_zero():
    v = np.array([[3, 4], [0, 0], [0, -2]], dtype=float).view(Vec)
    assert v.length().tolist() == [5, 0, 2]
    assert close(v.normalised(), [[0.6, 0.8], [0, 0], [0, -1]])
    assert isinstance(v.normalised(), Vec) and not isinstance(v.length(), Vec)


def test_perp_and_rotated_turn_anticlockwise_as_you_see_it():
    v = np.array([[1, 0], [0, -1]], dtype=float).view(Vec)  # right, up
    assert close(v.perp(), [[0, -1], [-1, 0]])  # up, left
    r = v.rotated(90)
    assert close(r, [[0, -1], [-1, 0]], 1e-12)
    assert close(v.rotated([90, 180]), [[0, -1], [0, 1]], 1e-12)
    assert v.rotated(30).angle().tolist() == pytest.approx([30, 120])
    assert np.asarray(v).tolist() == [[1, 0], [0, -1]]  # the original is untouched


def test_points_xy_has_the_helpers_and_stays_an_ordinary_array():
    p = Points([[0, 0], [3, 4]])
    off = p.xy - np.array([0.0, 0.0])
    assert off.length().tolist() == [0, 5]
    assert isinstance(p.xy, np.ndarray) and p.xy.shape == (2, 2)
    p.xy = [[1, 1], [2, 2]]
    assert p.xy.tolist() == [[1, 1], [2, 2]]
    assert vec.length([3, 4]) == 5  # the module takes any array-like, even one vector


def test_vector_helpers_refuse_what_isnt_2d():
    with pytest.raises(ScriptError, match="length: needs 2D vectors"):
        vec.length(np.zeros((3, 3)))
    with pytest.raises(ScriptError, match="angle: needs 2D vectors"):
        Points([[1, 1]]).xy[:, 0].view(Vec).angle()


def test_falloff_is_one_at_zero_and_fades_to_nothing_by_reach():
    d = np.array([0.0, 0.5, 1.0, 2.0])
    g = falloff(d, 1)
    assert g[0] == 1 and g[2] == pytest.approx(np.exp(-4)) and g[3] < g[2]
    assert falloff(d, 1, "linear").tolist() == pytest.approx([1, 0.5, 0, 0])
    assert falloff(d, 1, "smooth").tolist() == pytest.approx([1, 0.5, 0, 0])
    assert falloff(d, 2, "linear").tolist() == pytest.approx([1, 0.75, 0.5, 0])
    assert falloff(-1.0, 1, "linear") == 1  # inside a shape counts as distance 0
    assert falloff(np.zeros(0), 1).shape == (0,)


def test_falloff_errors():
    with pytest.raises(ScriptError, match="no shape 'cone'"):
        falloff(1.0, 1, "cone")
    with pytest.raises(ScriptError, match="reach must be more than 0"):
        falloff(1.0, 0)


def test_exported_as_the_design_says():
    import oblique_sketch as o

    assert o.vec.from_angle is vec.from_angle and o.falloff is falloff
