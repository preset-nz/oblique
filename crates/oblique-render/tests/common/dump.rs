//! A parity dump (`tests/parity/<name>/`) and what to do with it: load it into a plan and layers,
//! compare a composite with today's. Included by the parity test and the two examples.
//!
//! A dump is what `just render-parity-dump` made of a document: `doc.oblique` (the document
//! itself, so the plan is built from the object model), `meta.json` (the scene's view of each
//! node, the cooked layer each drew and the buffer's size), the layers as `layer_<id>.png`,
//! `background.png` for an image background, and `expected.png`, today's composited WORKING
//! buffer. All straight-alpha RGBA8. (`meta.json` still names the app's raw `.rgba` files; the
//! packed copies are the `.png` beside them.)
#![allow(dead_code)]

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use oblique_render::{
    plan_from_file, Bitmap, Blend, Layers, Level, NodeKind, Output, Plan, Rect, Rgba8,
};
use serde_json::Value;

pub struct Dump {
    pub name: String,
    pub plan: Plan,
    pub layers: Layers,
    pub expected: Rgba8,
}

pub fn parity_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parity")
}

/// The dumps there are, by name.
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

pub fn read_png(path: &Path) -> Result<Rgba8, String> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut data = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut data)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err(format!("{} isn't 8-bit RGBA", path.display()));
    }
    data.truncate(info.buffer_size());
    Ok(Rgba8 {
        width: info.width,
        height: info.height,
        data,
    })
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

fn size2(v: &Value) -> Option<[f64; 2]> {
    let a = v.as_array()?;
    Some([num(a.first()?)?, num(a.get(1)?)?])
}

/// The plan, built from the object model, must say what the scene said when it was dumped.
fn check_plan(plan: &Plan, meta: &Value) -> Result<(), String> {
    let nodes = meta["nodes"].as_array().ok_or("meta has no nodes")?;
    if nodes.len() != plan.nodes.len() {
        return Err(format!(
            "the scene had {} layers, the plan {}",
            nodes.len(),
            plan.nodes.len()
        ));
    }
    if size2(&meta["documentSize"]) != Some(plan.document_size) {
        return Err(format!(
            "document size: scene {}, plan {:?}",
            meta["documentSize"], plan.document_size
        ));
    }
    // the scene lists the top first; the plan is bottom-up
    for (n, p) in nodes.iter().rev().zip(&plan.nodes) {
        let id = n["id"].as_str().unwrap_or("?");
        let bad = |what: &str| Err(format!("layer {id}: {what} differs between scene and plan"));
        if id != p.id {
            return bad("id");
        }
        let kind = match n["type"].as_str() {
            Some("pixel") => NodeKind::Pixel,
            Some("vector") => NodeKind::Vector,
            _ => NodeKind::Text,
        };
        if kind != p.kind || n["visible"].as_bool() != Some(p.visible) {
            return bad("kind or visibility");
        }
        let output = match n["output"].as_str() {
            Some("mask") => Output::Mask,
            Some("transform") => Output::Transform,
            Some("data") => Output::Data,
            _ => Output::Image,
        };
        if output != p.output || (n["state"].as_str() == Some("locked")) != p.locked {
            return bad("output or lock");
        }
        if Blend::parse(n["blendMode"].as_str().unwrap_or("")) != Some(p.blend)
            || num(&n["opacity"]) != Some(p.opacity)
        {
            return bad("blend or opacity");
        }
        let scene_t = &n["transform2d"];
        match (p.transform, scene_t.is_null()) {
            (None, true) => {}
            (None, false) => {
                let t = |k: &str, d: f64| num(&scene_t[k]).unwrap_or(d);
                let identity = t("x", 0.0) == 0.0
                    && t("y", 0.0) == 0.0
                    && t("scaleX", 1.0) == 1.0
                    && t("scaleY", 1.0) == 1.0
                    && t("rotation", 0.0) == 0.0;
                if !identity {
                    return bad("transform");
                }
            }
            (Some(t), true) => {
                if (t.x, t.y, t.scale_x, t.scale_y, t.rotation) != (0.0, 0.0, 1.0, 1.0, 0.0) {
                    return bad("transform");
                }
            }
            (Some(t), false) => {
                let same = |k: &str, v: f64| num(&scene_t[k]) == Some(v);
                if !(same("x", t.x)
                    && same("y", t.y)
                    && same("scaleX", t.scale_x)
                    && same("scaleY", t.scale_y)
                    && same("rotation", t.rotation))
                {
                    return bad("transform");
                }
            }
        }
        if kind == NodeKind::Pixel && size2(&n["sourceSize"]) != p.source_size {
            return bad("source size");
        }
    }
    Ok(())
}

pub fn load(name: &str) -> Result<Dump, String> {
    let dir = parity_dir().join(name);
    let meta: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("meta.json")).map_err(|e| format!("meta.json: {e}"))?,
    )
    .map_err(|e| format!("meta.json: {e}"))?;
    let plan = plan_from_file(dir.join("doc.oblique")).map_err(|e| e.to_string())?;
    check_plan(&plan, &meta).map_err(|e| format!("{name}: {e}"))?;

    let mut layers = Layers::new();
    for n in meta["nodes"].as_array().ok_or("meta has no nodes")? {
        let id = n["id"].as_str().ok_or("a node without an id")?;
        if n["missing"].as_bool() == Some(true) {
            layers.set_source_missing(id, true);
        }
        let best = &n["best"];
        if best.is_null() {
            continue;
        }
        let file = best["file"].as_str().ok_or("no layer file")?;
        let png = read_png(&dir.join(Path::new(file).with_extension("png")))?;
        let level = Level::parse(best["level"].as_str().unwrap_or(""))
            .ok_or_else(|| format!("layer {id}: unknown level {}", best["level"]))?;
        let rect = (!best["rect"].is_null()).then(|| Rect {
            x: num(&best["rect"]["x"]).unwrap_or(0.0),
            y: num(&best["rect"]["y"]).unwrap_or(0.0),
            w: num(&best["rect"]["w"]).unwrap_or(0.0),
            h: num(&best["rect"]["h"]).unwrap_or(0.0),
        });
        let bitmap = Bitmap::new(png.width, png.height, png.data).map_err(|e| e.to_string())?;
        layers.put(id, level, bitmap, rect);
    }
    if let Some(file) = meta["backgroundImage"]["file"].as_str() {
        let png = read_png(&dir.join(Path::new(file).with_extension("png")))?;
        layers.set_background(Some(
            Bitmap::new(png.width, png.height, png.data).map_err(|e| e.to_string())?,
        ));
    }
    let expected = read_png(&dir.join("expected.png"))?;
    Ok(Dump {
        name: name.into(),
        plan,
        layers,
        expected,
    })
}

/// How far a composite is from today's.
#[derive(Clone, Copy, Debug)]
pub struct Diff {
    /// Mean absolute difference over every channel of every pixel, out of 255.
    pub mean: f64,
    /// The share of pixels where any channel is off by more than 16.
    pub over16: f64,
    /// The same on premultiplied channels: low-alpha pixels carry little colour, so a straight
    /// colour error there is mostly invisible.
    pub over16_premultiplied: f64,
    pub max: u8,
}

pub fn diff(a: &Rgba8, b: &Rgba8) -> Diff {
    diff_outside(a, b, &[])
}

/// [`diff`] over the pixels `excluded` leaves in (`excluded[i]` is pixel `i`, row by row; empty
/// leaves out nothing). The shares are of every pixel, so a limit means the same
/// number of pixels as with nothing left out.
pub fn diff_outside(a: &Rgba8, b: &Rgba8, excluded: &[bool]) -> Diff {
    assert_eq!((a.width, a.height), (b.width, b.height), "sizes differ");
    let premul = |c: &[u8]| {
        let k = c[3] as u32;
        [
            (c[0] as u32 * k + 127) / 255,
            (c[1] as u32 * k + 127) / 255,
            (c[2] as u32 * k + 127) / 255,
            k,
        ]
    };
    let (mut sum, mut over, mut over_p, mut max) = (0u64, 0u64, 0u64, 0u8);
    for (i, (p, q)) in a
        .data
        .chunks_exact(4)
        .zip(b.data.chunks_exact(4))
        .enumerate()
    {
        if excluded.get(i).copied().unwrap_or(false) {
            continue;
        }
        let ds: Vec<u8> = p.iter().zip(q).map(|(x, y)| x.abs_diff(*y)).collect();
        sum += ds.iter().map(|&d| d as u64).sum::<u64>();
        max = max.max(*ds.iter().max().unwrap());
        if ds.iter().any(|&d| d > 16) {
            over += 1;
        }
        let (pp, qp) = (premul(p), premul(q));
        if pp.iter().zip(qp).any(|(x, y)| x.abs_diff(y) > 16) {
            over_p += 1;
        }
    }
    let pixels = (a.width as u64 * a.height as u64).max(1);
    Diff {
        mean: sum as f64 / (pixels * 4) as f64,
        over16: over as f64 / pixels as f64,
        over16_premultiplied: over_p as f64 / pixels as f64,
        max,
    }
}
