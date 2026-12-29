//! Spatial params are document pixels (Epic 32 story 1), on the page: the same picture placed at
//! scale 1 and, half the size, at scale 2 draws hatch marks the same distance apart in the
//! export. Skips with the reason printed when there is no GPU (CI on Ubuntu), unless
//! `OBLIQUE_REQUIRE_GPU=1`. The sidecar needs uv, which CI has.
#![allow(dead_code)]

mod common;

use std::path::Path;

use oblique_cook::sidecar::Launch;
use oblique_cook::{Cooker, Level};
use oblique_model::Oblique;
use oblique_render::{render_tree, Rgba8};
use rhizome_core::IdSource;
use rhizome_pom::{Document, MemoryStore};
use serde_json::json;

const PAGE: u32 = 128;

fn write_grey(path: &Path, side: u32) {
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), side, side);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = [128u8, 128, 128, 255].repeat((side * side) as usize);
    enc.write_header().unwrap().write_image_data(&data).unwrap();
}

/// A page with one flat grey picture of `side` px a side, placed over the whole page at `scale`
/// and hatched with `spacing`.
fn page(
    cooker: &Cooker,
    dir: &Path,
    name: &str,
    side: u32,
    scale: f64,
    spacing: f64,
) -> Document<Oblique> {
    let png = format!("{name}.png");
    write_grey(&dir.join(&png), side);
    let offset = (PAGE as f64 - side as f64) / 2.0;
    let layer = json!({
        "id": "pic", "type": "pixel", "label": "pic", "state": "active", "output": "image",
        "visible": true, "blendMode": "normal", "opacity": 1.0,
        "sourcePath": png, "sourceSize": [side, side],
        "transform2d": {"x": offset, "y": offset, "scaleX": scale, "scaleY": scale, "rotation": 0.0},
        "modifiers": [{"id": "h", "type": "hatch", "enabled": true,
                       "params": {"pattern": "lines", "layers": 1, "spacing": spacing, "angle": 0.0}}],
    });
    let mut d = Document::<Oblique>::new_in(
        cooker.catalogue(),
        MemoryStore::default(),
        IdSource::sequential(),
    )
    .unwrap();
    d.run("document.set_size", &json!({"size": [PAGE, PAGE]}))
        .unwrap();
    d.run("layer.add", &json!({"node": layer})).unwrap();
    d
}

/// The red channel of the middle of the export along its row or its column, whichever the marks
/// vary along: the mean-free signal.
fn signal(img: &Rgba8) -> Vec<f64> {
    let at = |x: u32, y: u32| img.data[((y * img.width + x) * 4) as usize] as f64;
    let (lo, hi) = (PAGE / 4, PAGE * 3 / 4);
    let row: Vec<f64> = (lo..hi).map(|x| at(x, PAGE / 2)).collect();
    let col: Vec<f64> = (lo..hi).map(|y| at(PAGE / 2, y)).collect();
    let spread = |s: &[f64]| {
        let mean = s.iter().sum::<f64>() / s.len() as f64;
        s.iter().map(|v| (v - mean).powi(2)).sum::<f64>()
    };
    let mut s = if spread(&row) >= spread(&col) {
        row
    } else {
        col
    };
    let mean = s.iter().sum::<f64>() / s.len() as f64;
    s.iter_mut().for_each(|v| *v -= mean);
    s
}

/// The first lag, 3 to 24 px, the signal repeats at: a multiple of the period correlates as well
/// as the period does, so it is the smallest lag within 5 % of the best.
fn period(s: &[f64]) -> usize {
    let corr = |lag: usize| -> f64 {
        let n = s.len() - lag;
        (0..n).map(|i| s[i] * s[i + lag]).sum::<f64>() / n as f64
    };
    let best = (3..=24).map(corr).fold(f64::MIN, f64::max);
    (3..=24).find(|lag| corr(*lag) >= best * 0.95).unwrap()
}

#[test]
fn hatch_marks_are_the_same_distance_apart_on_the_page_at_any_layer_scale() {
    let Some(mut renderer) = common::renderer() else {
        return;
    };
    let mut cooker = Cooker::start(&Launch::locate().unwrap()).expect("the sidecar starts");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("document-pixels");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut periods = vec![];
    // the page-sized picture at scale 1, and the half-size one enlarged twice
    for (name, side, scale) in [("full", PAGE, 1.0), ("half", PAGE / 2, 2.0)] {
        let doc = page(&cooker, &dir, name, side, scale, 8.0);
        let img = render_tree(
            &mut cooker,
            &mut renderer,
            doc.tree(),
            Some(&dir.join("d.oblique")),
            Level::Baked,
        )
        .expect("the render works");
        assert_eq!((img.width, img.height), (PAGE, PAGE));
        periods.push(period(&signal(&img)));
    }
    eprintln!(
        "hatch period on the page: scale 1 {}, scale 2 {}",
        periods[0], periods[1]
    );
    assert!(
        (periods[0] as i64 - 8).abs() <= 1,
        "scale 1 draws spacing 8: {periods:?}"
    );
    assert!(
        (periods[1] as i64 - periods[0] as i64).abs() <= 1,
        "scale 2 draws the same spacing on the page: {periods:?}"
    );
}
