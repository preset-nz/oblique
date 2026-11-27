//! `hatch_coverage`: the PyO3 boundary over the shared `preset-modifiers`
//! crate (`packages/modifiers`, module `hatch`).
//!
//! The kernel, the spec builder (`_build_spec`, `_cross_geometry`,
//! `_bar_offsets`, now `Hatch::resolve`) and the float32/float64 precision
//! rules live in the crate; its module doc has the dtype account. This file
//! only turns the params dict into a `Hatch`, calls the crate with the identity
//! frame (the raster is the paper) and hands back a NumPy array. The NumPy
//! reference in `sidecar/ops/hatch.py` (`_coverage_numpy`, with its own
//! `_cross_geometry` and `_bar_offsets`) is the oracle: the two must produce
//! byte-identical coverage (`np.array_equal`), architecture decision 11a.
//!
//! The Python-visible return type is a `float32` array, or `float64` for
//! `crosses` at `layers >= 2` (`coverage_precision`).

use numpy::ndarray::Array2;
use numpy::{IntoPyArray, PyReadonlyArray2};
use preset_modifiers::hatch::{self as core, Coverage, Frame, Hatch, Pattern, Precision};
use pyo3::exceptions::PyKeyError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

fn dict_get<'py>(d: &Bound<'py, PyDict>, key: &str) -> PyResult<Bound<'py, PyAny>> {
    d.get_item(key)?
        .ok_or_else(|| PyKeyError::new_err(key.to_string()))
}

/// The params dict (`pattern`, `layers`, `spacing`, `angle`, `weight`, `pen`,
/// `cross_size`, `cross_aspect`, `jitter`, `seed`, already clamped by `hatch()`).
fn parse(d: &Bound<'_, PyDict>) -> PyResult<Hatch> {
    let pattern_str: String = dict_get(d, "pattern")?.extract()?;
    let pattern = match pattern_str.as_str() {
        "lines" => Pattern::Lines,
        "dashes" => Pattern::Dashes,
        "crosses" => Pattern::Crosses,
        "stipple" => Pattern::Stipple,
        other => {
            return Err(PyKeyError::new_err(format!(
                "unknown hatch pattern: {other}"
            )));
        }
    };
    Ok(Hatch {
        pattern,
        layers: dict_get(d, "layers")?.extract()?,
        spacing: dict_get(d, "spacing")?.extract()?,
        angle: dict_get(d, "angle")?.extract()?,
        weight: dict_get(d, "weight")?.extract()?,
        pen: dict_get(d, "pen")?.extract()?,
        cross_size: dict_get(d, "cross_size")?.extract()?,
        cross_aspect: dict_get(d, "cross_aspect")?.extract()?,
        jitter: dict_get(d, "jitter")?.extract()?,
        seed: dict_get(d, "seed")?.extract()?,
    })
}

/// `hatch_coverage(t, params) -> np.ndarray[(h, w)]`, `float32` or `float64`
/// depending on config (see module docs). Rayon over rows, GIL released.
#[pyfunction]
fn hatch_coverage<'py>(
    py: Python<'py>,
    t: PyReadonlyArray2<'py, f32>,
    params: &Bound<'py, PyDict>,
) -> PyResult<Py<PyAny>> {
    let spec = parse(params)?.resolve();
    let t_view = t.as_array();
    let h = t_view.shape()[0];
    let w = t_view.shape()[1];
    // A contiguous `&[f32]` (row-major `t[y*w+x]`) is what the crate takes.
    // `_tone` always hands back a C-contiguous array (`.as_slice()` then
    // succeeds without copying); the `to_owned` fallback only pays for a
    // copy in the case that never happens in practice, never for values.
    let t_owned;
    let t_slice: &[f32] = match t_view.as_slice() {
        Some(s) => s,
        None => {
            t_owned = t_view.to_owned();
            t_owned.as_slice().expect("to_owned() is always contiguous")
        }
    };

    match core::coverage_precision(&spec) {
        Precision::F64 => {
            let mut out = vec![0f64; h * w];
            py.detach(|| {
                core::hatch(
                    t_slice,
                    w,
                    h,
                    &spec,
                    &Frame::IDENTITY,
                    Coverage::F64(&mut out),
                    None,
                )
            });
            let arr =
                Array2::from_shape_vec((h, w), out).expect("row-major shape matches out.len()");
            Ok(arr.into_pyarray(py).into_any().unbind())
        }
        Precision::F32 => {
            let mut out = vec![0f32; h * w];
            py.detach(|| {
                core::hatch(
                    t_slice,
                    w,
                    h,
                    &spec,
                    &Frame::IDENTITY,
                    Coverage::F32(&mut out),
                    None,
                )
            });
            let arr =
                Array2::from_shape_vec((h, w), out).expect("row-major shape matches out.len()");
            Ok(arr.into_pyarray(py).into_any().unbind())
        }
    }
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(hatch_coverage, m)?)
}
