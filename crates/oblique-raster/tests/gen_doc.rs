//! The generated parity document, `tests/docs/raster-parity.oblique`: one page that exercises the
//! four rasterisers on what the window fixtures don't reach. Dumped by `just render-parity-dump
//! raster-parity` and held against by `tests/parity.rs`.
//!
//! - vector layers: a pentagram under nonzero and under evenodd, an open curve, a smooth shape
//!   with corners that runs off the left of the page (a raster rect that starts left of it);
//! - text: fill only, stroke only, and both;
//! - vector masks, on a turned and scaled pixel layer: a moved and scaled shape with feather and
//!   a positive expand; a nested ring (evenodd) with a negative expand, inverted, bound to the
//!   node (`space: 'node'`); a text layer as the shape, with feather and expand;
//! - pixel masks from a moved and scaled driver: luminance through a `low`/`high` ramp, and alpha
//!   inverted.
//!
//! Built through the object model's commands, like the window fixtures; the pictures are
//! synthetic. `RASTER_PARITY_DOC=write cargo test -p oblique-raster --test gen_doc` writes it
//! (`just raster-parity-doc`); without that the test fails when the committed file is stale or a
//! picture is missing.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use oblique_model::{Catalogue, Oblique, Op};
use rhizome_core::IdSource;
use rhizome_pom::{Document, MemoryStore};
use serde_json::{json, Value};

const PAGE: [f64; 2] = [480.0, 320.0];
const NAME: &str = "raster-parity";

fn docs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/docs")
}

fn writing() -> bool {
    std::env::var("RASTER_PARITY_DOC").is_ok_and(|v| v == "write")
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
        // the layer the masks sit on: colour bands with a fine grid, so a blur shows
        (
            "photo.png",
            360,
            240,
            rgba(360, 240, |u, v| {
                let grid = ((u * 36.0).fract() < 0.12 || (v * 24.0).fract() < 0.12) as u8 as f64;
                [
                    0.2 + 0.7 * u + 0.25 * grid,
                    0.75 - 0.5 * v + 0.25 * grid,
                    0.35 + 0.4 * (u * 3.0).sin().abs() + 0.25 * grid,
                    1.0,
                ]
            }),
        ),
        // the driver: luminance rising left to right, alpha falling off from the middle
        (
            "ramp.png",
            300,
            200,
            rgba(300, 200, |u, v| {
                let d = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
                let l = smooth(0.05, 0.95, u);
                [l, l, l, 1.0 - smooth(0.2, 0.55, d)]
            }),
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

const NOTES: &str = "Raster parity document (Epic 29 story 3). `just raster-parity-doc` writes this file again. Not a window check: it is dumped by `just render-parity-dump raster-parity` and held against by oblique-raster's parity test.";

fn catalogue() -> Catalogue {
    let blur: Op = serde_json::from_value(json!({
        "name": "gaussian_blur", "label": "Gaussian Blur", "category": "distort",
        "params": [{"name": "radius", "label": "Radius", "type": "float",
                    "default": 4.0, "min": 0.0, "max": 100.0}],
    }))
    .unwrap();
    Catalogue(vec![blur])
}

fn size_of(file: &str) -> [f64; 2] {
    let (_, w, h, _) = pictures().into_iter().find(|p| p.0 == file).unwrap();
    [w as f64, h as f64]
}

fn base(id: &str, kind: &str) -> Value {
    json!({
        "id": id, "type": kind, "label": id, "state": "active", "output": "image",
        "visible": true, "blendMode": "normal", "opacity": 1.0, "modifiers": [],
    })
}

fn with(mut n: Value, key: &str, value: Value) -> Value {
    n[key] = value;
    n
}

fn pixel(id: &str, file: &str) -> Value {
    with(
        with(
            with(
                base(id, "pixel"),
                "sourcePath",
                json!(format!("{NAME}.assets/{file}")),
            ),
            "sourceSize",
            json!(size_of(file)),
        ),
        "transform2d",
        json!({"x": 0.0, "y": 0.0, "scaleX": 1.0, "scaleY": 1.0, "rotation": 0.0}),
    )
}

fn placed(n: Value, x: f64, y: f64, sx: f64, sy: f64, rot: f64) -> Value {
    with(
        n,
        "transform2d",
        json!({"x": x, "y": y, "scaleX": sx, "scaleY": sy, "rotation": rot}),
    )
}

fn anchor(x: f64, y: f64) -> Value {
    json!({"point": {"x": x, "y": y}})
}

/// An anchor with both handles (absolute points), for a smooth join.
fn smooth_anchor(x: f64, y: f64, hin: (f64, f64), hout: (f64, f64)) -> Value {
    json!({"point": {"x": x, "y": y},
           "handleIn": {"x": hin.0, "y": hin.1}, "handleOut": {"x": hout.0, "y": hout.1}})
}

fn vector(id: &str, paths: Value, fill_rule: &str) -> Value {
    with(
        with(base(id, "vector"), "paths", paths),
        "fillRule",
        json!(fill_rule),
    )
}

/// A five-pointed star's points, visited every second one (a pentagram: its centre has winding
/// number 2, so nonzero fills it and evenodd leaves it empty).
fn pentagram(cx: f64, cy: f64, r: f64) -> Value {
    let anchors: Vec<Value> = (0..5)
        .map(|i| {
            let a = -std::f64::consts::FRAC_PI_2 + (i * 2) as f64 * std::f64::consts::TAU / 5.0;
            anchor(cx + r * a.cos(), cy + r * a.sin())
        })
        .collect();
    json!([{"anchors": anchors, "closed": true}])
}

fn helvetica() -> Value {
    json!({"family": "Helvetica", "style": "Regular", "postscriptName": "Helvetica",
           "weight": 400.0, "italic": false, "category": "sans-serif"})
}

fn text(id: &str, content: &str, size: f64, fill: Value, stroke: Value, x: f64, y: f64) -> Value {
    let mut n = base(id, "text");
    for (k, v) in [
        ("content", json!(content)),
        ("font", helvetica()),
        ("fontSize", json!(size)),
        ("tracking", json!(0.0)),
        ("kerning", json!(100.0)),
        ("lineHeight", json!(1.2)),
        ("align", json!("left")),
        ("fill", fill),
        ("stroke", stroke),
        ("position", json!({"x": x, "y": y})),
    ] {
        n[k] = v;
    }
    n
}

fn blur(id: &str) -> Value {
    json!({"id": id, "type": "gaussian_blur", "enabled": true, "params": {"radius": 3.0}})
}

fn project() -> String {
    let mut d = Document::<Oblique>::new_in(
        Arc::new(catalogue()),
        MemoryStore::default(),
        IdSource::sequential(),
    )
    .unwrap();
    d.run("document.set_size", &json!({"size": PAGE})).unwrap();
    d.run("document.set_note", &json!({"note": NOTES})).unwrap();
    d.run(
        "document.set_background",
        &json!({"background": {"type": "color", "color": "#262a33"}}),
    )
    .unwrap();

    // the layer the masks sit on, turned and scaled
    let mut photo = placed(pixel("photo", "photo.png"), 50.0, 40.0, 1.15, 0.85, 0.28);
    photo["modifiers"] = json!([
        blur("blur-blob"),
        blur("blur-ring"),
        blur("blur-label"),
        blur("blur-luma"),
        blur("blur-alpha")
    ]);
    // hidden mask sources: the shapes, a text layer, and the driver
    let ramp = with(
        placed(pixel("ramp", "ramp.png"), 70.0, 50.0, 1.2, 0.9, 0.0),
        "visible",
        json!(false),
    );
    let blob = with(
        placed(
            vector(
                "blob",
                json!([{"anchors": [
                    smooth_anchor(150.0, 80.0, (120.0, 80.0), (180.0, 80.0)),
                    smooth_anchor(250.0, 150.0, (250.0, 110.0), (250.0, 190.0)),
                    anchor(200.0, 230.0),
                    smooth_anchor(120.0, 190.0, (150.0, 220.0), (90.0, 160.0)),
                ], "closed": true}]),
                "nonzero",
            ),
            25.0,
            -15.0,
            0.9,
            1.1,
            0.2,
        ),
        "visible",
        json!(false),
    );
    // two nested squares, wound the same way: the inner one is a hole under evenodd
    let ring = with(
        vector(
            "ring",
            json!([
                {"anchors": [anchor(220.0, 60.0), anchor(420.0, 60.0), anchor(420.0, 260.0), anchor(220.0, 260.0)], "closed": true},
                {"anchors": [anchor(280.0, 120.0), anchor(360.0, 120.0), anchor(360.0, 200.0), anchor(280.0, 200.0)], "closed": true},
            ]),
            "evenodd",
        ),
        "visible",
        json!(false),
    );
    let label = with(
        text(
            "label",
            "Mask",
            110.0,
            json!("#ffffff"),
            Value::Null,
            90.0,
            215.0,
        ),
        "visible",
        json!(false),
    );

    // visible vector layers
    let star_nonzero = vector("star-nonzero", pentagram(345.0, 70.0, 52.0), "nonzero");
    let star_evenodd = vector("star-evenodd", pentagram(435.0, 70.0, 38.0), "evenodd");
    let open_curve = vector(
        "open-curve",
        json!([{"anchors": [
            smooth_anchor(250.0, 200.0, (230.0, 200.0), (280.0, 160.0)),
            smooth_anchor(340.0, 230.0, (320.0, 190.0), (360.0, 270.0)),
            anchor(460.0, 200.0),
        ], "closed": false}]),
        "nonzero",
    );
    // smooth and corner anchors, running off the left of the page
    let offpage = vector(
        "offpage",
        json!([{"anchors": [
            smooth_anchor(-40.0, 250.0, (-40.0, 280.0), (-40.0, 220.0)),
            anchor(30.0, 215.0),
            smooth_anchor(75.0, 255.0, (75.0, 230.0), (75.0, 280.0)),
            anchor(10.0, 300.0),
        ], "closed": true}]),
        "nonzero",
    );

    // text: fill only, stroke only, both
    let t_fill = text(
        "t-fill",
        "Fill",
        56.0,
        json!("#f4d35e"),
        Value::Null,
        20.0,
        60.0,
    );
    let t_stroke = text(
        "t-stroke",
        "Line",
        56.0,
        Value::Null,
        json!({"color": "#ff3366", "width": 3.0}),
        20.0,
        130.0,
    );
    let t_both = text(
        "t-both",
        "Both",
        56.0,
        json!("#7fb7ff"),
        json!({"color": "#101820", "width": 5.0}),
        140.0,
        300.0,
    );

    // each new layer lands on top, so the bottom one is added first
    for n in [
        photo,
        ramp,
        blob,
        ring,
        label,
        star_nonzero,
        star_evenodd,
        open_curve,
        offpage,
        t_fill,
        t_stroke,
        t_both,
    ] {
        d.run("layer.add", &json!({ "node": n })).unwrap();
    }

    // blob: feather and a positive expand, document-pinned; the shape is moved and scaled
    d.run(
        "mask.attach",
        &json!({"at": "/layers/photo/blur-blob", "source": "/layers/blob",
                "featherPx": 6.0, "expand": 8.0, "invert": false}),
    )
    .unwrap();
    // ring: no feather, a negative expand, inverted, bound to the node
    d.run(
        "mask.attach",
        &json!({"at": "/layers/photo/blur-ring", "source": "/layers/ring",
                "featherPx": 0.0, "expand": -5.0, "invert": true}),
    )
    .unwrap();
    d.run(
        "mask.set_space",
        &json!({"at": "/layers/photo/blur-ring", "space": "node"}),
    )
    .unwrap();
    // a text layer as the shape, with a feather that only applies at working size and up
    d.run(
        "mask.attach",
        &json!({"at": "/layers/photo/blur-label", "source": "/layers/label",
                "featherPx": 3.0, "expand": 2.0, "invert": false}),
    )
    .unwrap();
    // the driver, read as luminance through a ramp, then as alpha inverted
    d.run(
        "mask.attach_layer",
        &json!({"at": "/layers/photo/blur-luma", "source": "/layers/ramp",
                "channel": "luminance", "low": 0.2, "high": 0.8, "invert": false}),
    )
    .unwrap();
    d.run(
        "mask.attach_layer",
        &json!({"at": "/layers/photo/blur-alpha", "source": "/layers/ramp",
                "channel": "alpha", "low": 0.1, "high": 0.9, "invert": true}),
    )
    .unwrap();
    d.tree().serialise_for(oblique_model::EXTENSION)
}

#[test]
fn the_raster_parity_document_is_current() {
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
        "crates/oblique-raster/tests/docs/{NAME}.oblique is stale: write it again with `just raster-parity-doc`"
    );
    for (file, ..) in pictures() {
        assert!(
            assets.join(file).is_file(),
            "tests/docs/{NAME}.assets/{file} is missing: write it with `just raster-parity-doc`"
        );
    }
}
