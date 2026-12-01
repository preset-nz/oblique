//! A parity dump (`tests/parity/<name>/`) and what to do with it: replay every recorded call
//! through this crate's rasteriser and compare with the bytes today's Canvas 2D rasteriser gave.
//! Included by the parity test and the two examples.
//!
//! A dump is what `just render-parity-dump` made of a document while it cooked: for each distinct
//! call of the four injected rasterisers, `NNNN.json` (the kind, the arguments as the scene's
//! JSON, and what the output is), `NNNN.png` (the bytes it gave: RGBA, or one byte per pixel
//! as an 8-bit grey PNG) and, for a pixel mask, the driver raster it drew as
//! `driver_<hash>.png` (straight RGBA8). Planes are lossless in PNG, so nothing is approximated.
#![allow(dead_code)]

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use oblique_raster::{
    rasterize_pixel_mask, rasterize_text, rasterize_vector, rasterize_vector_mask, PixelMask,
    Plane, Rgba8, TextRaster, VectorMask, VectorRaster,
};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Vector,
    Text,
    VectorMask,
    PixelMask,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "vector" => Kind::Vector,
            "text" => Kind::Text,
            "vectorMask" => Kind::VectorMask,
            "pixelMask" => Kind::PixelMask,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Vector => "vector",
            Kind::Text => "text",
            Kind::VectorMask => "vector mask",
            Kind::PixelMask => "pixel mask",
        }
    }
}

/// One output: what a rasteriser gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    Rgba(Rgba8),
    Plane(Plane),
}

impl Output {
    pub fn size(&self) -> (u32, u32) {
        match self {
            Output::Rgba(i) => (i.width, i.height),
            Output::Plane(p) => (p.width, p.height),
        }
    }
}

pub struct Call {
    pub dump: String,
    pub id: String,
    pub kind: Kind,
    pub args: Value,
    pub expected: Output,
    pub raster: Option<Rgba8>,
}

impl Call {
    pub fn factor(&self) -> f64 {
        self.args["factor"].as_f64().unwrap_or(1.0)
    }

    /// `working` (half size), `draft` (an eighth), `baked`, as the cook's factor says.
    pub fn level(&self) -> &'static str {
        match self.factor() {
            f if f == 0.5 => "working",
            f if f == 0.125 => "draft",
            f if f == 1.0 => "full",
            _ => "other",
        }
    }

    /// This crate's rasteriser on the recorded arguments.
    pub fn run(&self) -> Result<Output, String> {
        let bad = |e: serde_json::Error| format!("{}/{}: arguments: {e}", self.dump, self.id);
        let fail = |e: oblique_raster::RasterError| format!("{}/{}: {e}", self.dump, self.id);
        Ok(match self.kind {
            Kind::Vector => {
                let a: VectorRaster = serde_json::from_value(self.args.clone()).map_err(bad)?;
                Output::Rgba(rasterize_vector(&a).map_err(fail)?)
            }
            Kind::Text => {
                let a: TextRaster = serde_json::from_value(self.args.clone()).map_err(bad)?;
                Output::Rgba(rasterize_text(&a).map_err(fail)?)
            }
            Kind::VectorMask => {
                let a: VectorMask = serde_json::from_value(self.args.clone()).map_err(bad)?;
                Output::Plane(rasterize_vector_mask(&a).map_err(fail)?)
            }
            Kind::PixelMask => {
                let a: PixelMask = serde_json::from_value(self.args.clone()).map_err(bad)?;
                Output::Plane(rasterize_pixel_mask(self.raster.as_ref(), &a).map_err(fail)?)
            }
        })
    }
}

pub fn parity_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parity")
}

/// The dumps there are, by name.
pub fn names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(parity_dir())
        .map(|d| {
            d.filter_map(|e| e.ok())
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn decode(path: &Path) -> Result<(u32, u32, png::ColorType, Vec<u8>), String> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut data = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut data)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if info.bit_depth != png::BitDepth::Eight {
        return Err(format!("{} isn't 8-bit", path.display()));
    }
    data.truncate(info.buffer_size());
    Ok((info.width, info.height, info.color_type, data))
}

pub fn read_rgba(path: &Path) -> Result<Rgba8, String> {
    let (width, height, color, data) = decode(path)?;
    if color != png::ColorType::Rgba {
        return Err(format!("{} isn't RGBA", path.display()));
    }
    Ok(Rgba8 {
        width,
        height,
        data,
    })
}

pub fn read_plane(path: &Path) -> Result<Plane, String> {
    let (width, height, color, data) = decode(path)?;
    if color != png::ColorType::Grayscale {
        return Err(format!("{} isn't grey", path.display()));
    }
    Ok(Plane {
        width,
        height,
        data,
    })
}

fn write(path: &Path, w: u32, h: u32, color: png::ColorType, data: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let file = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(BufWriter::new(file), w, h);
    enc.set_color(color);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Best);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(data))
        .map_err(|e| e.to_string())
}

pub fn write_rgba(path: &Path, img: &Rgba8) -> Result<(), String> {
    write(path, img.width, img.height, png::ColorType::Rgba, &img.data)
}

pub fn write_plane(path: &Path, p: &Plane) -> Result<(), String> {
    write(path, p.width, p.height, png::ColorType::Grayscale, &p.data)
}

/// Every call recorded in one dump, in the order the cook made them.
pub fn load(name: &str) -> Result<Vec<Call>, String> {
    let dir = parity_dir().join(name);
    let mut ids: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let f = e.file_name().to_string_lossy().into_owned();
            f.strip_suffix(".json").map(String::from)
        })
        .collect();
    ids.sort();
    let mut calls = vec![];
    for id in ids {
        let text = std::fs::read_to_string(dir.join(format!("{id}.json")))
            .map_err(|e| format!("{name}/{id}.json: {e}"))?;
        let j: Value = serde_json::from_str(&text).map_err(|e| format!("{name}/{id}.json: {e}"))?;
        let kind = Kind::parse(j["kind"].as_str().unwrap_or(""))
            .ok_or_else(|| format!("{name}/{id}: unknown kind {}", j["kind"]))?;
        let out_file = j["output"]["file"].as_str().ok_or("no output file")?;
        let out_path = dir.join(Path::new(out_file).with_extension("png"));
        let expected = match j["output"]["type"].as_str() {
            Some("rgba") => Output::Rgba(read_rgba(&out_path)?),
            Some("plane") => Output::Plane(read_plane(&out_path)?),
            other => return Err(format!("{name}/{id}: output type {other:?}")),
        };
        let raster = match j["raster"].as_object() {
            Some(r) => {
                let file = r["file"].as_str().ok_or("no raster file")?;
                Some(read_rgba(&dir.join(Path::new(file).with_extension("png")))?)
            }
            None => None,
        };
        calls.push(Call {
            dump: name.into(),
            id,
            kind,
            args: j["args"].clone(),
            expected,
            raster,
        });
    }
    Ok(calls)
}

/// How far a result is from today's, pooled over any number of calls.
#[derive(Clone, Copy, Debug, Default)]
pub struct Diff {
    /// Sum of absolute channel differences, and how many channel samples that is.
    sum: u64,
    samples: u64,
    pub pixels: u64,
    /// Pixels where any channel is off by more than 16.
    pub over16_pixels: u64,
    pub max: u8,
}

impl Diff {
    /// Mean absolute difference over every channel of every pixel, out of 255.
    pub fn mean(&self) -> f64 {
        self.sum as f64 / self.samples.max(1) as f64
    }

    /// The share of pixels where any channel is off by more than 16.
    pub fn over16(&self) -> f64 {
        self.over16_pixels as f64 / self.pixels.max(1) as f64
    }

    pub fn add(&mut self, o: &Diff) {
        self.sum += o.sum;
        self.samples += o.samples;
        self.pixels += o.pixels;
        self.over16_pixels += o.over16_pixels;
        self.max = self.max.max(o.max);
    }
}

pub fn diff(got: &Output, expected: &Output) -> Result<Diff, String> {
    let (channels, a, b): (usize, &[u8], &[u8]) = match (got, expected) {
        (Output::Rgba(g), Output::Rgba(e)) => (4, &g.data, &e.data),
        (Output::Plane(g), Output::Plane(e)) => (1, &g.data, &e.data),
        _ => return Err("one is an image and the other a plane".into()),
    };
    if got.size() != expected.size() {
        return Err(format!(
            "this is {:?}, today's {:?}",
            got.size(),
            expected.size()
        ));
    }
    let mut d = Diff::default();
    for (p, q) in a.chunks_exact(channels).zip(b.chunks_exact(channels)) {
        let mut over = false;
        for (x, y) in p.iter().zip(q) {
            let e = x.abs_diff(*y);
            d.sum += e as u64;
            d.max = d.max.max(e);
            over |= e > 16;
        }
        d.samples += channels as u64;
        d.pixels += 1;
        d.over16_pixels += over as u64;
    }
    Ok(d)
}
