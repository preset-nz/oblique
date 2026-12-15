//! The generated parity document, `tests/docs/cook-parity.oblique`: what the window fixtures and
//! the other generated documents don't reach in the cook (Epic 29 story 5a).
//!
//! - `photo`: a disabled modifier between two enabled ones, and spatial params (a blur's radius,
//!   a pixelate's cell size);
//! - `chain`: a layer whose blur follows `mid`, whose own modifier is masked by `deep`: a chain
//!   of two drivers, the bottom one hidden;
//! - `driven`: a radius driver (Epic 27) and a pixel mask on the same modifier;
//! - `stamped`: a hidden text layer, `words`, as a mask target;
//! - `frozen` and `thawed`: locked layers, the first with its bake beside the file
//!   (`cook-parity.oblique.baked/frozen.png`), the second with none (it is cooked at full size).
//!
//! Every modifier has an id of its own: a mask's `refId` is its modifier's id, and the app keeps
//! one table of them for the whole document.
//!
//! Built through the object model's commands, like the window fixtures, with a stand-in for the
//! op catalogue so the stored params are exactly the ones named here. `just cook-parity-doc`
//! writes it again; without that this test fails when the committed file is stale or a picture is
//! missing. Dumped by `just cook-parity-dump cook-parity` and held against by `tests/parity.rs`.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use std::sync::Arc;

use oblique_model::{Catalogue, Oblique, Op, OpDriver, OpParam};
use rhizome_core::IdSource;
use rhizome_pom::{Document, MemoryStore};
use serde_json::{json, Value};

const PAGE: [f64; 2] = [400.0, 420.0];
const NAME: &str = "cook-parity";
const NOTES: &str = "Cook parity document (Epic 29 story 5a). `just cook-parity-doc` writes this file again. Not a window check: it is dumped by `just cook-parity-dump cook-parity` and held against by oblique-cook's parity test. Photo has a blur, a disabled desaturate and a pixelate (spatial params). Chain's blur follows Mid, whose invert is masked by Deep (hidden). Driven's blur follows Depth (hidden) and is also masked by Matte (hidden). Stamped is masked by the text Words (hidden). Frozen and Thawed are locked: Frozen reads its bake beside the file, Thawed's was deleted.";

fn docs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/docs")
}

fn writing() -> bool {
    std::env::var("COOK_PARITY_DOC").is_ok_and(|v| v == "write")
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

/// Colour blocks over a gradient with a few hard edges for a blur and a pixelate to act on.
fn scene(w: u32, h: u32, hue: f64) -> Vec<u8> {
    rgba(w, h, |u, v| {
        let block = (((u * 5.0) as u32 + (v * 4.0) as u32) % 2) as f64;
        let ring = smooth(0.18, 0.22, ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt());
        [
            0.2 + 0.6 * u * block + 0.2 * hue * (1.0 - ring),
            0.3 + 0.5 * v * (1.0 - block) + 0.1 * ring,
            0.7 - 0.4 * u + 0.3 * block * hue,
            1.0,
        ]
    })
}

/// A depth map: bright near the bottom, dark far up, with a bright disc.
fn depth(w: u32, h: u32) -> Vec<u8> {
    rgba(w, h, |u, v| {
        let disc = 1.0 - smooth(0.16, 0.26, ((u - 0.6).powi(2) + (v - 0.4).powi(2)).sqrt());
        let g = (0.15 + 0.7 * v).max(disc);
        [g, g, g, 1.0]
    })
}

/// A matte: opaque in a soft-edged diamond, clear outside (alpha is what it reads).
fn matte(w: u32, h: u32) -> Vec<u8> {
    rgba(w, h, |u, v| {
        let d = (u - 0.5).abs() + (v - 0.5).abs();
        [0.0, 0.0, 0.0, 1.0 - smooth(0.3, 0.45, d)]
    })
}

fn pictures() -> Vec<Picture> {
    vec![
        ("photo.png", 240, 180, scene(240, 180, 0.0)),
        ("driven.png", 160, 120, scene(160, 120, 1.0)),
        ("depth.png", 160, 120, depth(160, 120)),
        ("matte.png", 160, 120, matte(160, 120)),
        ("chain.png", 140, 100, scene(140, 100, 0.5)),
        ("mid.png", 100, 100, depth(100, 100)),
        ("deep.png", 100, 100, depth(100, 100)),
        ("stamped.png", 180, 100, scene(180, 100, 0.3)),
        ("frozen.png", 100, 80, scene(100, 80, 0.8)),
        ("thawed.png", 100, 80, scene(100, 80, 0.2)),
    ]
}

/// What `frozen`'s bake holds: not what its source gives, so it is the bake that is read.
fn frozen_bake() -> Picture {
    (
        "frozen.png",
        100,
        80,
        rgba(100, 80, |u, v| {
            [1.0 - u, 0.5 * v + 0.2, 0.5 + 0.4 * u * v, 1.0]
        }),
    )
}

fn write_png(path: &Path, w: u32, h: u32, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut enc = png::Encoder::new(BufWriter::new(File::create(path).unwrap()), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(data).unwrap();
}

// ---- the op catalogue the document is built with ----

fn param(name: &str, kind: &str, default: Value, scale: &str) -> OpParam {
    OpParam {
        name: name.into(),
        label: None,
        description: None,
        kind: kind.into(),
        default,
        min: Some(0.0),
        max: Some(255.0),
        choices: vec![],
        choice_labels: Default::default(),
        scale: Some(scale.into()),
        hard_max: false,
    }
}

fn op(name: &str, params: Vec<OpParam>, drivers: &[&str]) -> Op {
    Op {
        name: name.into(),
        label: None,
        description: None,
        category: None,
        params,
        drivers: drivers
            .iter()
            .map(|k| OpDriver {
                kind: (*k).into(),
                label: None,
                description: None,
            })
            .collect(),
        backend: "python".into(),
        histogram: false,
    }
}

/// The sidecar's ops this document uses, with the params it names (defaults as the sidecar has
/// them): the stored params are then exactly the ones written below.
fn catalogue() -> Catalogue {
    Catalogue(vec![
        op(
            "gaussian_blur",
            vec![param("radius", "float", json!(4.0), "spatial")],
            &["radius"],
        ),
        op(
            "desaturate",
            vec![param("amount", "float", json!(1.0), "none")],
            &[],
        ),
        op(
            "pixelate",
            vec![param("cell_size", "int", json!(8), "spatial")],
            &[],
        ),
        op("invert", vec![], &[]),
    ])
}

// ---- the document ----

fn layer(id: &str, label: &str, x: f64, y: f64, modifiers: Value) -> Value {
    let (_, w, h, _) = pictures()
        .into_iter()
        .find(|p| p.0 == format!("{id}.png"))
        .unwrap();
    json!({
        "id": id, "type": "pixel", "label": label, "state": "active", "output": "image",
        "visible": true, "blendMode": "normal", "opacity": 1.0, "modifiers": modifiers,
        "sourcePath": format!("{NAME}.assets/{id}.png"),
        "sourceSize": [w as f64, h as f64],
        "transform2d": {"x": x, "y": y, "scaleX": 1.0, "scaleY": 1.0, "rotation": 0.0},
    })
}

fn md(id: &str, op: &str, enabled: bool, params: Value) -> Value {
    json!({"id": id, "type": op, "enabled": enabled, "params": params})
}

fn hidden(mut n: Value) -> Value {
    n["visible"] = json!(false);
    n
}

fn locked(mut n: Value) -> Value {
    n["state"] = json!("locked");
    n
}

fn words() -> Value {
    json!({
        "id": "words", "type": "text", "label": "Words", "state": "active", "output": "image",
        "visible": false, "blendMode": "normal", "opacity": 1.0, "modifiers": [],
        "content": "STAMP", "fontSize": 64.0, "tracking": 0.0, "kerning": 100.0,
        "lineHeight": 1.2, "align": "left", "fill": "#ffffff", "stroke": null,
        "font": {"family": "Helvetica", "style": "Regular", "postscriptName": "Helvetica",
                 "weight": 400.0, "italic": false, "category": "sans-serif"},
        "position": {"x": 215.0, "y": 215.0},
    })
}

fn project() -> String {
    let layers = [
        layer(
            "photo",
            "Photo",
            10.0,
            10.0,
            json!([
                md("photo-blur", "gaussian_blur", true, json!({"radius": 6.0})),
                md("photo-grey", "desaturate", false, json!({"amount": 1.0})),
                md("photo-blocks", "pixelate", true, json!({"cell_size": 6})),
            ]),
        ),
        hidden(layer("depth", "Depth", 260.0, 10.0, json!([]))),
        hidden(layer("matte", "Matte", 260.0, 10.0, json!([]))),
        layer(
            "driven",
            "Driven",
            260.0,
            10.0,
            json!([md(
                "driven-blur",
                "gaussian_blur",
                true,
                json!({"radius": 10.0})
            )]),
        ),
        hidden(layer("deep", "Deep", 160.0, 210.0, json!([]))),
        layer(
            "mid",
            "Mid",
            160.0,
            210.0,
            json!([md("mid-flip", "invert", true, json!({}))]),
        ),
        layer(
            "chain",
            "Chain",
            10.0,
            210.0,
            json!([md(
                "chain-blur",
                "gaussian_blur",
                true,
                json!({"radius": 8.0})
            )]),
        ),
        words(),
        layer(
            "stamped",
            "Stamped",
            200.0,
            140.0,
            json!([md("stamped-flip", "invert", true, json!({}))]),
        ),
        locked(layer(
            "frozen",
            "Frozen",
            270.0,
            325.0,
            json!([md("frozen-flip", "invert", true, json!({}))]),
        )),
        locked(layer(
            "thawed",
            "Thawed",
            150.0,
            325.0,
            json!([md(
                "thawed-blur",
                "gaussian_blur",
                true,
                json!({"radius": 5.0})
            )]),
        )),
    ];
    let commands = [
        (
            "driver.attach",
            json!({"at": "/layers/driven/driven-blur", "kind": "radius", "source": "/layers/depth",
                   "channel": "luminance", "low": 0.0, "high": 1.0, "invert": false}),
        ),
        (
            "mask.attach_layer",
            json!({"at": "/layers/driven/driven-blur", "source": "/layers/matte",
                   "channel": "alpha", "low": 0.0, "high": 1.0, "invert": false}),
        ),
        (
            "mask.attach_layer",
            json!({"at": "/layers/mid/mid-flip", "source": "/layers/deep",
                   "channel": "luminance", "low": 0.2, "high": 0.9, "invert": true}),
        ),
        (
            "driver.attach",
            json!({"at": "/layers/chain/chain-blur", "kind": "radius", "source": "/layers/mid",
                   "channel": "luminance", "low": 0.0, "high": 1.0, "invert": false}),
        ),
        (
            "mask.attach",
            json!({"at": "/layers/stamped/stamped-flip", "source": "/layers/words",
                   "featherPx": 2.0, "expand": 0.0, "invert": false}),
        ),
    ];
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
        &json!({"background": {"type": "color", "color": "#303642"}}),
    )
    .unwrap();
    // each new layer lands on top, so the bottom one is added first
    for node in &layers {
        d.run("layer.add", &json!({ "node": node })).unwrap();
    }
    for (command, args) in &commands {
        d.run(command, args).unwrap();
    }
    d.tree().serialise_for(oblique_model::EXTENSION)
}

#[test]
fn the_cook_parity_document_is_current() {
    let text = project();
    let path = docs_dir().join(format!("{NAME}.oblique"));
    let assets = docs_dir().join(format!("{NAME}.assets"));
    let baked = docs_dir().join(format!("{NAME}.oblique.baked"));
    if writing() {
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::write(&path, &text).unwrap();
        for (file, w, h, data) in pictures() {
            write_png(&assets.join(file), w, h, &data);
        }
        let (file, w, h, data) = frozen_bake();
        write_png(&baked.join(file), w, h, &data);
        return;
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk == text,
        "crates/oblique-cook/tests/docs/{NAME}.oblique is stale: write it again with `just cook-parity-doc`"
    );
    for (file, ..) in pictures() {
        assert!(
            assets.join(file).is_file(),
            "tests/docs/{NAME}.assets/{file} is missing: write it with `just cook-parity-doc`"
        );
    }
    assert!(
        baked.join("frozen.png").is_file(),
        "tests/docs/{NAME}.oblique.baked/frozen.png is missing: write it with `just cook-parity-doc`"
    );
    assert!(
        !baked.join("thawed.png").exists(),
        "thawed has no bake: the document tests a locked layer whose bake is gone"
    );
}
