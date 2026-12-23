//! A parity dump and what to do with it: read it, compare bitmaps. Included by the parity test and
//! the pack and sheet examples (`#[path]`), so nothing here may use `super`.
//!
//! The cook is held to today's at two levels, from two dumps:
//!
//! - **WORKING**: story 2's compositor dumps, `oblique-render/tests/parity/<name>/` (`meta.json`
//!   with each visible layer's cooked bitmap and rect, and `expected.png`, today's composite).
//! - **BAKED**: this crate's, `tests/parity/<name>/` (written by `just cook-parity-dump`):
//!   `meta.json` with each layer's full-size bitmap and rect from `renderFullRes`, the full-size
//!   composite, the decoded background, and every sidecar `cook` request it sent with SHA-256s of
//!   the payload and the answer; the layers and the composite as `.png` beside it.
//!
//! All bitmaps are straight-alpha RGBA8.
#![allow(dead_code)]

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use oblique_cook::{RasterRect, Rgba8};
use serde_json::Value;

/// `oblique-cook`'s folder, wherever the test including this file lives (`oblique-cli`'s too).
pub fn cook_root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    if here.ends_with("oblique-cook") {
        here.to_path_buf()
    } else {
        here.join("../oblique-cook")
    }
}

pub fn parity_dir() -> PathBuf {
    cook_root().join("tests/parity")
}

/// Story 2's compositor dumps, which hold today's WORKING layers.
pub fn working_dir() -> PathBuf {
    cook_root().join("../oblique-render/tests/parity")
}

/// The BAKED dumps there are, by name.
pub fn names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(parity_dir())
        .map(|d| {
            d.filter_map(|e| e.ok())
                .filter(|e| e.path().join("meta.json").is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// The original document a dump was made of, not the dump's copy: sources resolve beside it.
pub fn document(name: &str) -> Option<PathBuf> {
    let root = cook_root();
    [
        "../../tests/window/fixtures",
        "../oblique-render/tests/docs",
        "../oblique-raster/tests/docs",
        "../oblique-image/tests/docs",
        "tests/docs",
    ]
    .iter()
    .map(|d| root.join(d).join(format!("{name}.oblique")))
    .find(|p| p.is_file())
}

pub fn read_png(path: &Path) -> Result<Rgba8, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    decode_png(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// 8-bit RGBA PNG bytes as a bitmap.
pub fn decode_png(bytes: &[u8]) -> Result<Rgba8, String> {
    let mut reader = png::Decoder::new(bytes)
        .read_info()
        .map_err(|e| e.to_string())?;
    let mut data = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut data).map_err(|e| e.to_string())?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err("isn't 8-bit RGBA".into());
    }
    data.truncate(info.buffer_size());
    Ok(Rgba8 {
        width: info.width,
        height: info.height,
        data,
    })
}

/// The colour chunks of a PNG, in file order: `sRGB`, `iCCP`, `gAMA` and `cHRM`, each as its type
/// and bytes. What decides how a viewer reads the pixels, and so what a render has to carry over
/// from the export it stands in for.
pub fn colour_chunks(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut chunks = vec![];
    let mut at = 8;
    while at + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let kind = String::from_utf8_lossy(&bytes[at + 4..at + 8]).into_owned();
        if ["sRGB", "iCCP", "gAMA", "cHRM"].contains(&kind.as_str()) {
            chunks.push((kind, bytes[at + 8..at + 8 + len].to_vec()));
        }
        at += 12 + len;
    }
    chunks
}

pub fn write_png(path: &Path, img: &Rgba8) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let file = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(BufWriter::new(file), img.width, img.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(&img.data))
        .map_err(|e| e.to_string())
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn rect_of(v: &Value) -> Option<RasterRect> {
    if v.is_null() {
        return None;
    }
    Some(RasterRect {
        x: num(&v["x"])?,
        y: num(&v["y"])?,
        w: num(&v["w"])?,
        h: num(&v["h"])?,
    })
}

/// A layer today's cook made.
pub struct DumpLayer {
    pub id: String,
    /// Was it cooked, or read from its bake?
    pub baked: bool,
    pub bitmap: Rgba8,
    pub rect: Option<RasterRect>,
}

/// One sidecar request the export made, header less its `id`.
pub struct Request {
    pub header: Value,
    pub payload_bytes: u64,
    pub payload_sha256: String,
    pub response_sha256: String,
}

/// What the app made at BAKED.
pub struct Baked {
    pub name: String,
    pub document_sha256: String,
    pub layers: Vec<DumpLayer>,
    /// Layers the dump hid because their picture is missing: export refuses such a document.
    pub hidden_for_missing_picture: Vec<String>,
    pub composite: Rgba8,
    /// The file today's export wrote for the document, as it is (`export.png`, story 8).
    pub export: Vec<u8>,
    pub background: Option<Rgba8>,
    pub requests: Vec<Request>,
}

pub fn load_baked(name: &str) -> Result<Baked, String> {
    let dir = parity_dir().join(name);
    let meta: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("meta.json")).map_err(|e| format!("meta.json: {e}"))?,
    )
    .map_err(|e| format!("meta.json: {e}"))?;
    let mut layers = vec![];
    for l in meta["layers"].as_array().ok_or("meta has no layers")? {
        let file = l["file"].as_str().ok_or("a layer without a file")?;
        layers.push(DumpLayer {
            id: l["id"].as_str().ok_or("a layer without an id")?.to_string(),
            baked: l["from"].as_str() == Some("baked"),
            bitmap: read_png(&dir.join(file))?,
            rect: rect_of(&l["rect"]),
        });
    }
    let composite = read_png(&dir.join(meta["composite"]["file"].as_str().ok_or("no composite")?))?;
    let export = std::fs::read(dir.join(meta["export"].as_str().ok_or("no export.png")?))
        .map_err(|e| format!("export.png: {e}"))?;
    let background = match meta["background"]["file"].as_str() {
        Some(f) => Some(read_png(&dir.join(f))?),
        None => None,
    };
    let requests = meta["requests"]
        .as_array()
        .ok_or("meta has no requests")?
        .iter()
        .map(|r| Request {
            header: r["header"].clone(),
            payload_bytes: r["payloadBytes"].as_u64().unwrap_or(0),
            payload_sha256: r["payloadSha256"].as_str().unwrap_or("").to_string(),
            response_sha256: r["responseSha256"].as_str().unwrap_or("").to_string(),
        })
        .collect();
    Ok(Baked {
        name: name.to_string(),
        document_sha256: meta["documentSha256"].as_str().unwrap_or("").to_string(),
        layers,
        hidden_for_missing_picture: meta["hiddenForMissingPicture"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        composite,
        export,
        background,
        requests,
    })
}

/// A layer as the compositor dump holds it at WORKING.
pub struct WorkingLayer {
    pub id: String,
    /// `working`, or `baked` for a locked layer.
    pub level: String,
    pub bitmap: Rgba8,
    pub rect: Option<RasterRect>,
}

/// Story 2's dump of the same document at WORKING: its layers and today's composite.
pub struct Working {
    pub layers: Vec<WorkingLayer>,
    pub composite: Rgba8,
    /// The layers whose picture is missing (the striped placeholder in the composite).
    pub missing: Vec<String>,
    pub document_sha256: String,
}

pub fn load_working(name: &str) -> Result<Option<Working>, String> {
    let dir = working_dir().join(name);
    if !dir.join("meta.json").is_file() {
        return Ok(None);
    }
    let meta: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("meta.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let mut layers = vec![];
    let mut missing = vec![];
    for n in meta["nodes"].as_array().ok_or("no nodes")? {
        let id = n["id"].as_str().ok_or("a node without an id")?.to_string();
        if n["missing"].as_bool() == Some(true) {
            missing.push(id.clone());
        }
        let best = &n["best"];
        if best.is_null() {
            continue;
        }
        let file = best["file"].as_str().ok_or("no layer file")?;
        layers.push(WorkingLayer {
            id,
            level: best["level"].as_str().unwrap_or("working").to_string(),
            bitmap: read_png(&dir.join(Path::new(file).with_extension("png")))?,
            rect: rect_of(&best["rect"]),
        });
    }
    let document_sha256 =
        sha256_hex(&std::fs::read(dir.join("doc.oblique")).map_err(|e| e.to_string())?);
    Ok(Some(Working {
        layers,
        composite: read_png(&dir.join("expected.png"))?,
        missing,
        document_sha256,
    }))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// How far a bitmap is from today's.
#[derive(Clone, Copy, Debug)]
pub struct Diff {
    /// Mean absolute difference over every channel of every pixel, out of 255.
    pub mean: f64,
    /// The share of pixels where any channel is off by more than 16.
    pub over16: f64,
    pub max: u8,
}

/// Straight RGBA as premultiplied: the colour of a pixel with no alpha is nothing, and the webview's
/// canvas (premultiplied, so `getImageData` gives 0, 0, 0 there) and the sidecar (an inverted
/// transparent pixel is white) hold different nothings.
fn premultiplied(p: &[u8]) -> [u8; 4] {
    let k = p[3] as u32;
    let m = |c: u8| ((c as u32 * k + 127) / 255) as u8;
    [m(p[0]), m(p[1]), m(p[2]), p[3]]
}

/// The difference of two bitmaps, on premultiplied channels; `None` when the sizes differ.
pub fn diff(a: &Rgba8, b: &Rgba8) -> Option<Diff> {
    diff_outside(a, b, &[])
}

/// [`diff`] over the pixels `excluded` leaves in (`excluded[i]` is pixel `i`, row by row; empty
/// leaves out nothing). The shares are of every pixel, so a limit means the same
/// number of pixels as with nothing left out.
pub fn diff_outside(a: &Rgba8, b: &Rgba8, excluded: &[bool]) -> Option<Diff> {
    if (a.width, a.height) != (b.width, b.height) {
        return None;
    }
    let (mut sum, mut over, mut max) = (0u64, 0u64, 0u8);
    for (i, (p, q)) in a
        .data
        .chunks_exact(4)
        .zip(b.data.chunks_exact(4))
        .enumerate()
    {
        if excluded.get(i).copied().unwrap_or(false) {
            continue;
        }
        let mut any = false;
        for (x, y) in premultiplied(p).iter().zip(premultiplied(q)) {
            let d = x.abs_diff(y);
            sum += d as u64;
            max = max.max(d);
            any |= d > 16;
        }
        over += any as u64;
    }
    let pixels = (a.width as u64 * a.height as u64).max(1);
    Some(Diff {
        mean: sum as f64 / (pixels * 4) as f64,
        over16: over as f64 / pixels as f64,
        max,
    })
}
