//! What the cook's tests share: scratch folders, PNG files, small documents built through the
//! object model's commands (as the window fixtures are), and a cooker on the real sidecar.
#![allow(dead_code)]

pub mod dump;
pub mod handoff;

#[allow(unused_imports)]
pub use handoff::{missing_fonts, renderer};

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use oblique_cook::scene::{Layer, Scene};
use oblique_cook::sidecar::Launch;
use oblique_cook::Cooker;
use oblique_model::{Catalogue, Oblique, Rgba8};
use rhizome_core::IdSource;
use rhizome_pom::{Document, MemoryStore};
use serde_json::{json, Value};

/// A fresh, empty folder for one test.
pub fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("cook")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A scene of these layers, bottom first, on a 64 x 32 page with no background.
pub fn scene(layers: Vec<Layer>) -> Scene {
    Scene {
        document_size: [64.0, 32.0],
        background: None,
        layers,
    }
}

pub fn cooker() -> Cooker {
    let launch = Launch::locate().expect("a debug build finds the repo's sidecar folder");
    Cooker::start(&launch).expect("the sidecar starts")
}

pub fn write_png(path: &Path, img: &Rgba8) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap();
    }
    let mut enc = png::Encoder::new(
        BufWriter::new(File::create(path).unwrap()),
        img.width,
        img.height,
    );
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(&img.data)
        .unwrap();
}

/// A smooth, opaque, non-repeating picture: every pixel differs, so a blur changes it.
pub fn picture(w: u32, h: u32) -> Rgba8 {
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            data.extend([
                ((x * 255) / w.max(1)) as u8,
                ((y * 255) / h.max(1)) as u8,
                (((x * 7 + y * 13) % 256) as u8),
                255,
            ]);
        }
    }
    Rgba8 {
        width: w,
        height: h,
        data,
    }
}

pub fn pixel_layer(id: &str, source: &str, size: [f64; 2]) -> Value {
    json!({
        "id": id, "type": "pixel", "label": id, "state": "active", "output": "image",
        "visible": true, "blendMode": "normal", "opacity": 1.0, "modifiers": [],
        "sourcePath": source, "sourceSize": size,
    })
}

pub fn modifier(id: &str, op: &str, enabled: bool, params: Value) -> Value {
    json!({"id": id, "type": op, "enabled": enabled, "params": params})
}

pub fn with(mut node: Value, key: &str, value: Value) -> Value {
    node[key] = value;
    node
}

/// The serialised document: the page, the layers (bottom first, each lands on top) and then the
/// commands (`mask.attach_layer` and the like).
pub fn document(
    catalogue: Catalogue,
    page: [f64; 2],
    layers: &[Value],
    commands: &[(&str, Value)],
) -> String {
    let mut d = Document::<Oblique>::new_in(
        Arc::new(catalogue),
        MemoryStore::default(),
        IdSource::sequential(),
    )
    .unwrap();
    d.run("document.set_size", &json!({ "size": page }))
        .unwrap();
    for node in layers {
        d.run("layer.add", &json!({ "node": node })).unwrap();
    }
    for (command, args) in commands {
        d.run(command, args).unwrap();
    }
    d.tree().serialise()
}
