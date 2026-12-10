//! The generated parity document, `tests/docs/render-parity.oblique`: one page that exercises
//! what the window fixtures don't. Every blend mode, at full and half opacity; partial-alpha
//! pictures; a rotated and a non-uniformly scaled layer; an image background that doesn't cover
//! the page; three masked spans (one full-page, one feathered, one hard-edged, blends inside the
//! last two); a hidden mask;
//! a mask with its own blend and opacity set (both ignored); a layer whose picture is missing
//! (the striped placeholder). Built through the object model's commands, like the window fixtures,
//! and the pictures are synthetic.
//!
//! `RENDER_PARITY_DOC=write cargo test -p oblique-render --test gen_doc` writes it (`just
//! render-parity-doc`); without that the test fails when the committed file is stale or a picture
//! is missing.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use oblique_model::{Catalogue, Oblique};
use rhizome_core::IdSource;
use rhizome_pom::{Document, MemoryStore};
use serde_json::{json, Value};

const PAGE: [f64; 2] = [480.0, 320.0];
const NAME: &str = "render-parity";

fn docs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/docs")
}

fn writing() -> bool {
    std::env::var("RENDER_PARITY_DOC").is_ok_and(|v| v == "write")
}

// ---- pictures: smooth maths only, so the files are the same on every machine ----

type Picture = (&'static str, u32, u32, Vec<u8>);

fn rgba(w: u32, h: u32, f: impl Fn(f64, f64) -> [f64; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let c = f((x as f64 + 0.5) / w as f64, (y as f64 + 0.5) / h as f64);
            out.extend(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
        }
    }
    out
}

fn smooth(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn pictures() -> Vec<Picture> {
    vec![
        // the image background: a grid on a gradient, smaller than the page
        (
            "bg.png",
            360,
            240,
            rgba(360, 240, |u, v| {
                let grid = ((u * 18.0).fract() < 0.06 || (v * 12.0).fract() < 0.08) as u8 as f64;
                [
                    0.15 + 0.5 * u + 0.3 * grid,
                    0.25 + 0.3 * v + 0.3 * grid,
                    0.55 - 0.3 * u + 0.3 * grid,
                    1.0,
                ]
            }),
        ),
        // the ground: colour blocks, transparent at the left rising to opaque at the right
        (
            "ground.png",
            480,
            320,
            rgba(480, 320, |u, v| {
                let block = (((u * 6.0) as u32 + (v * 4.0) as u32) % 2) as f64;
                [
                    0.85 - 0.5 * block * v,
                    0.35 + 0.4 * u * (1.0 - block),
                    0.2 + 0.6 * block,
                    smooth(0.15, 0.7, u),
                ]
            }),
        ),
        // soft orbs: partial alpha everywhere inside, falling off to nothing
        (
            "orbs.png",
            300,
            300,
            rgba(300, 300, |u, v| {
                let orb = |cx: f64, cy: f64, r: f64| {
                    1.0 - smooth(r * 0.35, r, ((u - cx).powi(2) + (v - cy).powi(2)).sqrt())
                };
                let a = orb(0.3, 0.32, 0.3)
                    .max(orb(0.68, 0.6, 0.34))
                    .max(orb(0.4, 0.78, 0.2));
                [0.95 * a + 0.05, 0.55 + 0.3 * u, 0.2 + 0.7 * v, 0.9 * a]
            }),
        ),
        // opaque stripes, hard edges
        (
            "stripes.png",
            200,
            200,
            rgba(200, 200, |u, v| {
                let s = (((u + v) * 7.0) as u32 % 2) as f64;
                [
                    0.9 * s + 0.1,
                    0.35 + 0.5 * (1.0 - s) * u,
                    0.15 + 0.7 * (1.0 - s) * v,
                    1.0,
                ]
            }),
        ),
        // a feathered mask: a soft-edged ring (alpha is what clips)
        (
            "ring-mask.png",
            240,
            240,
            rgba(240, 240, |u, v| {
                let d = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
                let a = smooth(0.12, 0.2, d) * (1.0 - smooth(0.34, 0.49, d));
                [0.0, 0.0, 0.0, a]
            }),
        ),
        // a hard-edged mask at 70% alpha: a diamond
        (
            "diamond-mask.png",
            200,
            200,
            rgba(200, 200, |u, v| {
                let inside = (u - 0.5).abs() + (v - 0.5).abs() < 0.45;
                [0.0, 0.0, 0.0, if inside { 0.7 } else { 0.0 }]
            }),
        ),
        // a plain wide mask for the hidden one
        (
            "bar-mask.png",
            240,
            80,
            rgba(240, 80, |_, _| [0.0, 0.0, 0.0, 1.0]),
        ),
    ]
}

fn write_png(path: &Path, w: u32, h: u32, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut enc = png::Encoder::new(BufWriter::new(File::create(path).unwrap()), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(data).unwrap();
}

// ---- the document ----

const NOTES: &str = "Render parity document (Epic 29 story 2). `just render-parity-doc` writes this file again. Not a window check: it is dumped by `just render-parity-dump render-parity` and held against by oblique-render's parity test.";

fn size_of(file: &str) -> [f64; 2] {
    let (_, w, h, _) = pictures().into_iter().find(|p| p.0 == file).unwrap();
    [w as f64, h as f64]
}

/// A pixel layer of `file`, its centre at (`cx`, `cy`) on the page, turned by `rot` radians and
/// scaled by (`sx`, `sy`) about that centre.
#[allow(clippy::too_many_arguments)]
fn layer(id: &str, file: &str, cx: f64, cy: f64, sx: f64, sy: f64, rot: f64) -> Value {
    let [w, h] = size_of(file);
    json!({
        "id": id, "type": "pixel", "label": id, "state": "active", "output": "image",
        "visible": true, "blendMode": "normal", "opacity": 1.0, "modifiers": [],
        "sourcePath": format!("{NAME}.assets/{file}"),
        "sourceSize": [w, h],
        "transform2d": {"x": cx - w / 2.0, "y": cy - h / 2.0, "scaleX": sx, "scaleY": sy, "rotation": rot},
    })
}

fn with(mut n: Value, key: &str, value: Value) -> Value {
    n[key] = value;
    n
}

#[allow(clippy::vec_init_then_push)] // the stack reads bottom to top, with a comment per span
fn project() -> String {
    let mut d = Document::<Oblique>::new_in(
        Arc::new(Catalogue(vec![])),
        MemoryStore::default(),
        IdSource::sequential(),
    )
    .unwrap();
    d.run("document.set_size", &json!({"size": PAGE})).unwrap();
    d.run("document.set_note", &json!({"note": NOTES})).unwrap();
    d.run(
        "document.set_background",
        &json!({"background": {
            "type": "image", "sourcePath": format!("{NAME}.assets/bg.png"),
            "sourceSize": size_of("bg.png"),
        }}),
    )
    .unwrap();

    let blends = [
        "normal",
        "multiply",
        "screen",
        "overlay",
        "darken",
        "lighten",
        "difference",
    ];
    let mut stack: Vec<Value> = vec![];
    // A mask clips every layer since the previous mask, so the unmasked demos sit above the
    // masks and the ground gets a mask of its own: a full-page opaque one, which changes nothing.
    // span 0: the ground and the orbs, partial alpha over the image background
    stack.push(layer("ground", "ground.png", 240.0, 160.0, 1.0, 1.0, 0.0));
    stack.push(with(
        layer("orbs", "orbs.png", 150.0, 150.0, 1.2, 1.2, 0.0),
        "opacity",
        json!(0.85),
    ));
    stack.push(with(
        layer("page-mask", "bar-mask.png", 240.0, 160.0, 2.0, 4.0, 0.0),
        "output",
        json!("mask"),
    ));
    // span 1: a feathered ring, turned and scaled; blends inside
    stack.push(with(
        layer("in-ring-a", "stripes.png", 240.0, 160.0, 1.9, 1.5, 0.0),
        "blendMode",
        json!("multiply"),
    ));
    stack.push(with(
        with(
            layer("in-ring-b", "orbs.png", 260.0, 170.0, 1.1, 1.1, 0.0),
            "blendMode",
            json!("screen"),
        ),
        "opacity",
        json!(0.8),
    ));
    // the mask's own blend and opacity are ignored: only its alpha clips
    stack.push(with(
        with(
            with(
                layer("ring", "ring-mask.png", 250.0, 165.0, 1.8, 1.4, 0.35),
                "output",
                json!("mask"),
            ),
            "opacity",
            json!(0.4),
        ),
        "blendMode",
        json!("multiply"),
    ));
    // span 2: a hard-edged, part-transparent diamond over an overlay and a difference
    stack.push(with(
        layer("in-diamond-a", "stripes.png", 380.0, 90.0, 1.3, 1.3, 0.0),
        "blendMode",
        json!("overlay"),
    ));
    stack.push(with(
        layer("in-diamond-b", "ground.png", 380.0, 90.0, 0.5, 0.5, 0.0),
        "blendMode",
        json!("difference"),
    ));
    stack.push(with(
        layer("diamond", "diamond-mask.png", 392.0, 100.0, 1.2, 1.0, 0.0),
        "output",
        json!("mask"),
    ));
    // span 3: a hidden mask, so its span draws unclipped
    stack.push(with(
        layer("in-hidden", "orbs.png", 80.0, 285.0, 0.5, 0.5, 0.0),
        "blendMode",
        json!("lighten"),
    ));
    stack.push(with(
        with(
            layer("hidden-bar", "bar-mask.png", 80.0, 285.0, 0.5, 0.5, 0.0),
            "output",
            json!("mask"),
        ),
        "visible",
        json!(false),
    ));
    // above every mask: every blend over that backdrop, a row at full opacity and a row at half
    for (row, (cy, opacity)) in [(40.0, 1.0), (110.0, 0.5)].into_iter().enumerate() {
        for (i, b) in blends.iter().enumerate() {
            let cx = 38.0 + i as f64 * 67.0;
            let id = format!("{b}-{}", if row == 0 { "full" } else { "half" });
            let n = layer(&id, "stripes.png", cx, cy, 0.3, 0.3, 0.0);
            stack.push(with(
                with(n, "blendMode", json!(b)),
                "opacity",
                json!(opacity),
            ));
        }
    }
    // a turned layer and a non-uniformly scaled one
    stack.push(with(
        layer(
            "turned",
            "orbs.png",
            330.0,
            235.0,
            0.8,
            0.8,
            std::f64::consts::FRAC_PI_6,
        ),
        "opacity",
        json!(0.9),
    ));
    stack.push(layer(
        "squashed",
        "stripes.png",
        90.0,
        245.0,
        1.5,
        0.45,
        -0.3,
    ));
    // a layer whose picture can't be found, and a translucent normal one
    let mut gone = layer("gone", "stripes.png", 420.0, 280.0, 0.5, 0.3, 0.0);
    gone["sourcePath"] = json!(format!("{NAME}.assets/not-there.png"));
    gone["sourceSize"] = json!([200.0, 120.0]);
    stack.push(gone);
    stack.push(with(
        layer("veil", "orbs.png", 240.0, 160.0, 1.6, 1.0, 0.0),
        "opacity",
        json!(0.25),
    ));

    // each new layer lands on top, so the bottom one is added first
    for n in stack {
        d.run("layer.add", &json!({ "node": n })).unwrap();
    }
    d.tree().serialise_for(oblique_model::EXTENSION)
}

#[test]
fn the_render_parity_document_is_current() {
    let text = project();
    let path = docs_dir().join(format!("{NAME}.oblique"));
    let assets = docs_dir().join(format!("{NAME}.assets"));
    if writing() {
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::write(&path, &text).unwrap();
        for (file, w, h, data) in pictures() {
            write_png(&assets.join(file), w, h, &data);
        }
        return;
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk == text,
        "crates/oblique-render/tests/docs/{NAME}.oblique is stale: write it again with `just render-parity-doc`"
    );
    for (file, ..) in pictures() {
        assert!(
            assets.join(file).is_file(),
            "tests/docs/{NAME}.assets/{file} is missing: write it with `just render-parity-doc`"
        );
    }
}
