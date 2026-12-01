//! `just render-parity-dump` packs what the app wrote of the rasterisers' calls: `cargo run -p
//! oblique-raster --example parity_pack -- <raw folder> <tests/parity/<name>>`. Each raw output
//! becomes a lossless PNG (RGBA, or an 8-bit grey plane) beside the call's JSON. A document whose
//! cook called no rasteriser leaves no folder.

#[path = "../tests/common/mod.rs"]
mod common;

use std::path::Path;

use oblique_raster::{Plane, Rgba8};
use serde_json::Value;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [raw, dest] = args.as_slice() else {
        return Err("usage: parity_pack <raw folder> <destination>".into());
    };
    let (raw, dest) = (Path::new(raw).join("raster"), Path::new(dest));
    let mut ids: Vec<String> = std::fs::read_dir(&raw)
        .map(|d| {
            d.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let f = e.file_name().to_string_lossy().into_owned();
                    f.strip_suffix(".json").map(String::from)
                })
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    // last time's calls must not linger
    if dest.is_dir() {
        std::fs::remove_dir_all(dest).map_err(|e| e.to_string())?;
    }
    if ids.is_empty() {
        println!("no rasteriser calls");
        return Ok(());
    }
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;

    let read = |file: &str| std::fs::read(raw.join(file)).map_err(|e| format!("{file}: {e}"));
    let mut bytes_total = 0usize;
    for id in &ids {
        let text =
            std::fs::read_to_string(raw.join(format!("{id}.json"))).map_err(|e| e.to_string())?;
        let j: Value = serde_json::from_str(&text).map_err(|e| format!("{id}.json: {e}"))?;
        let dim = |v: &Value, k: &str| v[k].as_u64().ok_or(format!("{id}: no {k}"));
        let (w, h) = (
            dim(&j["output"], "w")? as u32,
            dim(&j["output"], "h")? as u32,
        );
        let out = read(j["output"]["file"].as_str().ok_or("no output file")?)?;
        let target = dest.join(format!("{id}.png"));
        match j["output"]["type"].as_str() {
            Some("rgba") => {
                if out.len() != (w * h * 4) as usize {
                    return Err(format!("{id}: {} bytes for {w} x {h} RGBA", out.len()));
                }
                common::write_rgba(
                    &target,
                    &Rgba8 {
                        width: w,
                        height: h,
                        data: out,
                    },
                )?;
            }
            Some("plane") => {
                if out.len() != (w * h) as usize {
                    return Err(format!("{id}: {} bytes for a {w} x {h} plane", out.len()));
                }
                common::write_plane(
                    &target,
                    &Plane {
                        width: w,
                        height: h,
                        data: out,
                    },
                )?;
            }
            other => return Err(format!("{id}: output type {other:?}")),
        }
        let mut packed = j.clone();
        if let Some(r) = j["raster"].as_object() {
            let file = r["file"].as_str().ok_or("no raster file")?;
            let png = dest.join(Path::new(file).with_extension("png"));
            if !png.exists() {
                let (rw, rh) = (
                    dim(&j["raster"], "w")? as u32,
                    dim(&j["raster"], "h")? as u32,
                );
                let data = read(file)?;
                if data.len() != (rw * rh * 4) as usize {
                    return Err(format!(
                        "{id}: driver raster {} bytes for {rw} x {rh}",
                        data.len()
                    ));
                }
                common::write_rgba(
                    &png,
                    &Rgba8 {
                        width: rw,
                        height: rh,
                        data,
                    },
                )?;
            }
        }
        packed["output"]["file"] = Value::String(format!("{id}.png"));
        std::fs::write(
            dest.join(format!("{id}.json")),
            serde_json::to_string(&packed).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    }
    for e in std::fs::read_dir(dest)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        bytes_total += e.metadata().map(|m| m.len() as usize).unwrap_or(0);
    }
    println!("{} calls, {} KB", ids.len(), bytes_total / 1024);
    Ok(())
}
