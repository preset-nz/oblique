//! Cutting and combining shapes for sketch scripts: the PyO3 boundary over
//! `preset-geometry`'s polygon operations. `sidecar/oblique_sketch/_cut.py` is
//! the only caller; columns, ids and corners are its work.
//!
//! A set of shapes crosses as `(xy, contours, starts)`: float32 `(N, 2)`
//! vertices and uint32 offsets that both carry their end, as on the script
//! wire. Lines cross as `(xy, starts)`, the end carried too. Vertices come back
//! flat, and every result ends with the row each piece came from.

use numpy::{IntoPyArray, PyArray1, PyReadonlyArray1, PyReadonlyArray2};
use preset_geometry::{self as geometry, LineSet, Pieces, ShapeSet};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

type ShapesIn<'py> = (
    PyReadonlyArray2<'py, f32>,
    PyReadonlyArray1<'py, u32>,
    PyReadonlyArray1<'py, u32>,
);
type LinesIn<'py> = (PyReadonlyArray2<'py, f32>, PyReadonlyArray1<'py, u32>);

type Floats<'py> = Bound<'py, PyArray1<f32>>;
type Rows<'py> = Bound<'py, PyArray1<u32>>;
/// `(xy, contours, starts, source)`
type ShapesOut<'py> = (Floats<'py>, Rows<'py>, Rows<'py>, Rows<'py>);
/// `(xy, starts, source)`
type LinesOut<'py> = (Floats<'py>, Rows<'py>, Rows<'py>);

fn bad(e: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(e.to_string())
}

fn vertices(xy: &PyReadonlyArray2<'_, f32>) -> PyResult<Vec<[f32; 2]>> {
    if xy.as_array().ncols() != 2 {
        return Err(bad("vertices must be an (N, 2) array"));
    }
    Ok(xy.as_slice()?.as_chunks::<2>().0.to_vec())
}

fn read_shapes(s: &ShapesIn<'_>) -> PyResult<ShapeSet> {
    let set = ShapeSet {
        xy: vertices(&s.0)?,
        contours: s.1.as_slice()?.to_vec(),
        starts: s.2.as_slice()?.to_vec(),
        ..Default::default()
    };
    set.validate().map_err(bad)?;
    Ok(set)
}

fn read_lines(l: &LinesIn<'_>) -> PyResult<LineSet> {
    let mut starts = l.1.as_slice()?.to_vec();
    starts.pop(); // the crate's `starts` has no end
    let set = LineSet {
        xy: vertices(&l.0)?,
        starts,
        ..Default::default()
    };
    set.validate().map_err(bad)?;
    Ok(set)
}

fn flat<'py>(py: Python<'py>, xy: Vec<[f32; 2]>) -> Floats<'py> {
    xy.into_flattened().into_pyarray(py)
}

/// An empty set still carries its ends, as Python's does.
fn ends(v: Vec<u32>) -> Vec<u32> {
    if v.is_empty() { vec![0] } else { v }
}

fn shapes_out(py: Python<'_>, p: Pieces) -> ShapesOut<'_> {
    (
        flat(py, p.shapes.xy),
        ends(p.shapes.contours).into_pyarray(py),
        ends(p.shapes.starts).into_pyarray(py),
        p.source.into_pyarray(py),
    )
}

fn lines_out(py: Python<'_>, p: geometry::LinePieces) -> LinesOut<'_> {
    let mut starts = p.lines.starts;
    starts.push(p.lines.xy.len() as u32);
    (
        flat(py, p.lines.xy),
        starts.into_pyarray(py),
        p.source.into_pyarray(py),
    )
}

/// Cuts shapes along lines. `target` names the one row each line cuts (a row
/// that isn't there cuts nothing); without it a line cuts every shape it
/// crosses. The last array says which pieces were cut from a larger shape.
#[pyfunction]
#[pyo3(signature = (shapes, cuts, target=None))]
fn shapes_split<'py>(
    py: Python<'py>,
    shapes: ShapesIn<'py>,
    cuts: LinesIn<'py>,
    target: Option<PyReadonlyArray1<'py, i64>>,
) -> PyResult<(ShapesOut<'py>, Bound<'py, PyArray1<bool>>)> {
    let (shapes, cuts) = (read_shapes(&shapes)?, read_lines(&cuts)?);
    let target: Vec<Option<u32>> = match &target {
        Some(t) => t
            .as_slice()?
            .iter()
            .map(|&row| Some(u32::try_from(row).unwrap_or(u32::MAX)))
            .collect(),
        None => Vec::new(),
    };
    let r = py.detach(|| geometry::split(&shapes, &cuts, &target));
    Ok((shapes_out(py, r.pieces), r.cut.into_pyarray(py)))
}

/// Grows every shape by `d`, or shrinks it for a negative `d`.
#[pyfunction]
fn shapes_offset<'py>(py: Python<'py>, shapes: ShapesIn<'py>, d: f32) -> PyResult<ShapesOut<'py>> {
    let shapes = read_shapes(&shapes)?;
    let r = py.detach(|| geometry::offset(&shapes, d));
    Ok(shapes_out(py, r))
}

/// Melts the overlapping shapes of one set together.
#[pyfunction]
fn shapes_union<'py>(py: Python<'py>, shapes: ShapesIn<'py>) -> PyResult<ShapesOut<'py>> {
    let shapes = read_shapes(&shapes)?;
    let r = py.detach(|| geometry::union(&shapes));
    Ok(shapes_out(py, r))
}

/// Each shape of `a` cut to inside all of `b`.
#[pyfunction]
fn shapes_intersection<'py>(
    py: Python<'py>,
    a: ShapesIn<'py>,
    b: ShapesIn<'py>,
) -> PyResult<ShapesOut<'py>> {
    let (a, b) = (read_shapes(&a)?, read_shapes(&b)?);
    let r = py.detach(|| geometry::intersection(&a, &b));
    Ok(shapes_out(py, r))
}

/// Each shape of `a` cut to outside all of `b`.
#[pyfunction]
fn shapes_difference<'py>(
    py: Python<'py>,
    a: ShapesIn<'py>,
    b: ShapesIn<'py>,
) -> PyResult<ShapesOut<'py>> {
    let (a, b) = (read_shapes(&a)?, read_shapes(&b)?);
    let r = py.detach(|| geometry::difference(&a, &b));
    Ok(shapes_out(py, r))
}

/// The parts of each line inside the shapes.
#[pyfunction]
fn lines_clip<'py>(
    py: Python<'py>,
    lines: LinesIn<'py>,
    shapes: ShapesIn<'py>,
) -> PyResult<LinesOut<'py>> {
    let (lines, shapes) = (read_lines(&lines)?, read_shapes(&shapes)?);
    let r = py.detach(|| geometry::clip_lines(&lines, &shapes));
    Ok(lines_out(py, r))
}

/// Parallel lines filling each shape, `angle` in degrees.
#[pyfunction]
fn shapes_hatch<'py>(
    py: Python<'py>,
    shapes: ShapesIn<'py>,
    spacing: f32,
    angle: f32,
) -> PyResult<LinesOut<'py>> {
    let shapes = read_shapes(&shapes)?;
    let r = py.detach(|| geometry::hatch(&shapes, spacing, angle));
    Ok(lines_out(py, r))
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(shapes_split, m)?)?;
    m.add_function(wrap_pyfunction!(shapes_offset, m)?)?;
    m.add_function(wrap_pyfunction!(shapes_union, m)?)?;
    m.add_function(wrap_pyfunction!(shapes_intersection, m)?)?;
    m.add_function(wrap_pyfunction!(shapes_difference, m)?)?;
    m.add_function(wrap_pyfunction!(lines_clip, m)?)?;
    m.add_function(wrap_pyfunction!(shapes_hatch, m)?)?;
    Ok(())
}
