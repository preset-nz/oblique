//! A parity dump (`tests/parity/<name>/`) and what to do with it: decode every recorded source
//! and resize it to every recorded cook size through this crate, and compare with the bytes
//! today's webview gave. Included by the parity test and the two examples.
//!
//! A dump is what `just image-parity-dump` made of a document while it cooked: `index.json`,
//! `sources/` (the bytes of each picture file, as the webview read them), and a lossless PNG for
//! each output: `sNNNN.png`, the source drawn at the size the decoder reported (what `getImageData`
//! gives), and `rNNNN.png`, a `downscale` call's output at its cook size.
#![allow(dead_code)]

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use oblique_image::Rgba8;
use serde_json::Value;

/// One source file the document held, as the webview decoded it.
pub struct Source {
    pub path: String,
    pub file: PathBuf,
    /// The size the bitmap had: what `createImageBitmap` reported.
    pub width: u32,
    pub height: u32,
    /// What the document stored as `sourceSize` for it (the same unless the file is read
    /// differently now), when it stored one.
    pub document_size: Option<(u32, u32)>,
    /// The natural-size draw, `getImageData`.
    pub natural: Rgba8,
}

/// One `downscale` call: a source drawn at a cook size.
pub struct Resize {
    pub source: usize,
    pub width: u32,
    pub height: u32,
    pub expected: Rgba8,
}

pub struct Dump {
    pub name: String,
    pub sources: Vec<Source>,
    pub resizes: Vec<Resize>,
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

pub fn read_rgba(path: &Path) -> Result<Rgba8, String> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut data = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut data)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if info.bit_depth != png::BitDepth::Eight || info.color_type != png::ColorType::Rgba {
        return Err(format!("{} isn't 8-bit RGBA", path.display()));
    }
    data.truncate(info.buffer_size());
    Ok(Rgba8 {
        width: info.width,
        height: info.height,
        data,
    })
}

pub fn write_rgba(path: &Path, img: &Rgba8) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let file = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(BufWriter::new(file), img.width, img.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Best);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(&img.data))
        .map_err(|e| e.to_string())
}

pub fn load(name: &str) -> Result<Dump, String> {
    let dir = parity_dir().join(name);
    let text = std::fs::read_to_string(dir.join("index.json"))
        .map_err(|e| format!("{name}/index.json: {e}"))?;
    let j: Value = serde_json::from_str(&text).map_err(|e| format!("{name}/index.json: {e}"))?;
    let num = |v: &Value, k: &str| -> Result<u32, String> {
        v[k].as_u64()
            .map(|n| n as u32)
            .ok_or(format!("{name}: no {k}"))
    };
    let mut sources = vec![];
    for s in j["sources"].as_array().ok_or("no sources")? {
        let document_size = s["documentSourceSize"].as_array().and_then(|a| {
            Some((
                a.first()?.as_f64()?.round() as u32,
                a.get(1)?.as_f64()?.round() as u32,
            ))
        });
        sources.push(Source {
            path: s["path"].as_str().ok_or("no path")?.to_string(),
            file: dir.join(s["file"].as_str().ok_or("no file")?),
            width: num(s, "w")?,
            height: num(s, "h")?,
            document_size,
            natural: read_rgba(&dir.join(s["expected"].as_str().ok_or("no expected")?))?,
        });
    }
    let mut resizes = vec![];
    for r in j["resizes"].as_array().ok_or("no resizes")? {
        resizes.push(Resize {
            source: r["source"].as_u64().ok_or("no source")? as usize,
            width: num(r, "w")?,
            height: num(r, "h")?,
            expected: read_rgba(&dir.join(r["expected"].as_str().ok_or("no expected")?))?,
        });
    }
    Ok(Dump {
        name: name.into(),
        sources,
        resizes,
    })
}

/// How far a result is from today's, pooled over any number of pictures.
#[derive(Clone, Copy, Debug, Default)]
pub struct Diff {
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

pub fn diff(got: &Rgba8, expected: &Rgba8) -> Result<Diff, String> {
    if (got.width, got.height) != (expected.width, expected.height) {
        return Err(format!(
            "this is {} x {}, today's {} x {}",
            got.width, got.height, expected.width, expected.height
        ));
    }
    let mut d = Diff::default();
    for (p, q) in got.data.chunks_exact(4).zip(expected.data.chunks_exact(4)) {
        let mut over = false;
        for (x, y) in p.iter().zip(q) {
            let e = x.abs_diff(*y);
            d.sum += e as u64;
            d.max = d.max.max(e);
            over |= e > 16;
        }
        d.samples += 4;
        d.pixels += 1;
        d.over16_pixels += over as u64;
    }
    Ok(d)
}
