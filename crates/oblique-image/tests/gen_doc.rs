//! The generated parity document, `tests/docs/image-parity.oblique`: one page of pixel layers,
//! one per picture in `tests/docs/image-parity.assets/` (written by `make_pictures.py`, `just
//! image-parity-pictures`), laid out so none overlap. Dumped by `just image-parity-dump
//! image-parity` and held against by `tests/parity.rs`.
//!
//! Each layer's `sourceSize` is the oriented size the picture's `manifest.json` gives, which is
//! what `createImageBitmap` reports and what an import writes. Built through the object model's
//! commands, like the window fixtures. `just image-parity-doc` writes the document again; without
//! that this test fails when the committed file is stale or a picture is missing.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use oblique_model::{Catalogue, Oblique};
use rhizome_core::IdSource;
use rhizome_pom::{Document, MemoryStore};
use serde_json::{json, Value};

const PAGE: [f64; 2] = [700.0, 510.0];
const NAME: &str = "image-parity";
const NOTES: &str = "Image parity document (Epic 29 story 4). `just image-parity-doc` writes this file again. Not a window check: it is dumped by `just image-parity-dump image-parity` and held against by oblique-image's parity test. Each layer is one picture from image-parity.assets: JPEG orientations 1 to 8, wide-gamut and grey profiles, PNGs with a profile, a gamma and an EXIF chunk, 16-bit, grey, grey with alpha, palette, very low alpha, a progressive JPEG, a garbage profile, and a photo-like JPEG.";

/// Each picture and where its layer's top left sits on the page.
const LAYOUT: &[(&str, f64, f64)] = &[
    ("orient-1.jpg", 10.0, 10.0),
    ("orient-2.jpg", 116.0, 10.0),
    ("orient-3.jpg", 222.0, 10.0),
    ("orient-4.jpg", 328.0, 10.0),
    ("p3.jpg", 434.0, 10.0),
    ("grey-icc.jpg", 540.0, 10.0),
    ("orient-5.jpg", 10.0, 84.0),
    ("orient-6.jpg", 86.0, 84.0),
    ("orient-7.jpg", 162.0, 84.0),
    ("orient-8.jpg", 238.0, 84.0),
    ("iccp.png", 314.0, 84.0),
    ("gama.png", 420.0, 84.0),
    ("exif.png", 526.0, 84.0),
    ("rgb16.png", 10.0, 190.0),
    ("grey.png", 276.0, 190.0),
    ("grey-alpha.png", 382.0, 190.0),
    ("palette.png", 488.0, 190.0),
    ("progressive.jpg", 594.0, 190.0),
    ("low-alpha.png", 10.0, 270.0),
    ("srgb-gama.png", 382.0, 270.0),
    ("gama-chrm.png", 488.0, 270.0),
    ("bad-profile.jpg", 594.0, 270.0),
    ("texture-srgb.jpg", 10.0, 370.0),
    ("chrm.png", 214.0, 370.0),
];

fn docs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/docs")
}

fn writing() -> bool {
    std::env::var("IMAGE_PARITY_DOC").is_ok_and(|v| v == "write")
}

fn manifest() -> Value {
    let path = docs_dir().join(format!("{NAME}.assets/manifest.json"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; write the pictures with `just image-parity-pictures`",
            path.display()
        )
    });
    serde_json::from_str(&text).unwrap()
}

fn layer(file: &str, x: f64, y: f64, size: [f64; 2]) -> Value {
    let id = file.rsplit_once('.').unwrap().0;
    json!({
        "id": id, "type": "pixel", "label": id, "state": "active", "output": "image",
        "visible": true, "blendMode": "normal", "opacity": 1.0, "modifiers": [],
        "sourcePath": format!("{NAME}.assets/{file}"),
        "sourceSize": size,
        "transform2d": {"x": x, "y": y, "scaleX": 1.0, "scaleY": 1.0, "rotation": 0.0},
    })
}

fn project() -> String {
    let m = manifest();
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
        &json!({"background": {"type": "color", "color": "#808080"}}),
    )
    .unwrap();
    for (file, x, y) in LAYOUT {
        let e = &m[*file];
        let size = [e["width"].as_f64().unwrap(), e["height"].as_f64().unwrap()];
        d.run("layer.add", &json!({ "node": layer(file, *x, *y, size) }))
            .unwrap();
    }
    d.tree().serialise_for(oblique_model::EXTENSION)
}

#[test]
fn the_image_parity_document_is_current() {
    let text = project();
    let path = docs_dir().join(format!("{NAME}.oblique"));
    if writing() {
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk == text,
        "crates/oblique-image/tests/docs/{NAME}.oblique is stale: write it again with `just image-parity-doc`"
    );
    let assets = docs_dir().join(format!("{NAME}.assets"));
    for (file, ..) in LAYOUT {
        assert!(
            assets.join(file).is_file(),
            "tests/docs/{NAME}.assets/{file} is missing: write it with `just image-parity-pictures`"
        );
    }
}
