//! `just image-parity-dump` packs what the app wrote of the decoded images: `cargo run -p
//! oblique-image --example parity_pack -- <raw folder> <the document's folder> <tests/parity/<name>>`.
//! Each raw output becomes a lossless PNG, and each source file is copied beside them (the bytes the
//! webview read, so a test decodes exactly those). A document with no picture layer and no image
//! background leaves no folder.

#[path = "../tests/common/mod.rs"]
mod common;

use std::path::Path;

use oblique_image::Rgba8;
use serde_json::{json, Value};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [raw, doc, dest] = args.as_slice() else {
        return Err("usage: parity_pack <raw folder> <document folder> <destination>".into());
    };
    let (raw, doc, dest) = (
        Path::new(raw).join("image"),
        Path::new(doc),
        Path::new(dest),
    );
    if dest.is_dir() {
        std::fs::remove_dir_all(dest).map_err(|e| e.to_string())?;
    }
    let Ok(text) = std::fs::read_to_string(raw.join("index.json")) else {
        println!("no images");
        return Ok(());
    };
    let index: Value = serde_json::from_str(&text).map_err(|e| format!("index.json: {e}"))?;
    let empty = vec![];
    let sources = index["sources"].as_array().unwrap_or(&empty);
    let resizes = index["resizes"].as_array().unwrap_or(&empty);
    if sources.is_empty() {
        println!("no images");
        return Ok(());
    }
    std::fs::create_dir_all(dest.join("sources")).map_err(|e| e.to_string())?;

    let rgba = |file: &str, w: u64, h: u64| -> Result<Rgba8, String> {
        let data = std::fs::read(raw.join(file)).map_err(|e| format!("{file}: {e}"))?;
        if data.len() as u64 != w * h * 4 {
            return Err(format!("{file}: {} bytes for {w} x {h} RGBA", data.len()));
        }
        Ok(Rgba8 {
            width: w as u32,
            height: h as u32,
            data,
        })
    };
    let mut out_sources = vec![];
    let mut mismatches = vec![];
    for (i, s) in sources.iter().enumerate() {
        let path = s["path"].as_str().ok_or("no path")?;
        let (w, h) = (
            s["w"].as_u64().ok_or("no w")?,
            s["h"].as_u64().ok_or("no h")?,
        );
        let name = format!("s{:04}", i + 1);
        common::write_rgba(
            &dest.join(format!("{name}.png")),
            &rgba(s["file"].as_str().ok_or("no file")?, w, h)?,
        )?;
        let from = if Path::new(path).is_absolute() {
            Path::new(path).to_path_buf()
        } else {
            doc.join(path)
        };
        let base = from
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let copy = format!("sources/{name}_{base}");
        std::fs::copy(&from, dest.join(&copy)).map_err(|e| format!("{}: {e}", from.display()))?;
        if let Some(ds) = s["documentSourceSize"].as_array() {
            let (dw, dh) = (ds[0].as_f64().unwrap_or(0.0), ds[1].as_f64().unwrap_or(0.0));
            if dw as u64 != w || dh as u64 != h {
                mismatches.push(format!(
                    "{path}: the document says {dw} x {dh}, the bitmap is {w} x {h}"
                ));
            }
        }
        out_sources.push(json!({
            "path": path, "file": copy, "w": w, "h": h,
            "documentSourceSize": s["documentSourceSize"], "expected": format!("{name}.png"),
        }));
    }
    let mut out_resizes = vec![];
    for (i, r) in resizes.iter().enumerate() {
        let path = r["path"].as_str().ok_or("no path")?;
        let source = sources
            .iter()
            .position(|s| s["path"].as_str() == Some(path))
            .ok_or(format!("a resize of {path}, which isn't a source"))?;
        let (w, h) = (
            r["w"].as_u64().ok_or("no w")?,
            r["h"].as_u64().ok_or("no h")?,
        );
        let name = format!("r{:04}", i + 1);
        common::write_rgba(
            &dest.join(format!("{name}.png")),
            &rgba(r["file"].as_str().ok_or("no file")?, w, h)?,
        )?;
        out_resizes
            .push(json!({"source": source, "w": w, "h": h, "expected": format!("{name}.png")}));
    }
    std::fs::write(
        dest.join("index.json"),
        serde_json::to_string(&json!({"sources": out_sources, "resizes": out_resizes})).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    let mut bytes_total = 0u64;
    let mut stack = vec![dest.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| e.to_string())?.flatten() {
            let m = e.metadata().map_err(|e| e.to_string())?;
            if m.is_dir() {
                stack.push(e.path());
            } else {
                bytes_total += m.len();
            }
        }
    }
    println!(
        "{} sources, {} resizes, {} KB",
        sources.len(),
        resizes.len(),
        bytes_total / 1024
    );
    for m in mismatches {
        println!("  warning: {m}");
    }
    Ok(())
}
