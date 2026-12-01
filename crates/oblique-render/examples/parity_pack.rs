//! `just render-parity-dump` packs what the app wrote: `cargo run -p oblique-render --example
//! parity_pack -- <raw folder> <document.oblique> <tests/parity/<name>>`. Raw RGBA becomes PNG
//! (lossless, straight alpha) beside `meta.json` and a copy of the document.

#[path = "../tests/common/dump.rs"]
mod dump;

use std::path::Path;

use oblique_render::Rgba8;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [raw, document, dest] = args.as_slice() else {
        return Err("usage: parity_pack <raw folder> <document.oblique> <destination>".into());
    };
    let (raw, dest) = (Path::new(raw), Path::new(dest));
    let meta_text = std::fs::read_to_string(raw.join("meta.json")).map_err(|e| e.to_string())?;
    let meta: serde_json::Value = serde_json::from_str(&meta_text).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    // clear last time's layers: ids that are gone must not linger
    for e in std::fs::read_dir(dest)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".png") {
            std::fs::remove_file(e.path()).map_err(|e| e.to_string())?;
        }
    }

    let pack = |file: &str, w: u64, h: u64| -> Result<(), String> {
        let data = std::fs::read(raw.join(file)).map_err(|e| format!("{file}: {e}"))?;
        let img = Rgba8 {
            width: w as u32,
            height: h as u32,
            data,
        };
        if img.data.len() != (w * h * 4) as usize {
            return Err(format!("{file}: {} bytes for {w} x {h}", img.data.len()));
        }
        dump::write_png(&dest.join(Path::new(file).with_extension("png")), &img)
    };
    for n in meta["nodes"].as_array().ok_or("no nodes")? {
        let best = &n["best"];
        if !best.is_null() {
            pack(
                best["file"].as_str().ok_or("no file")?,
                best["w"].as_u64().ok_or("no w")?,
                best["h"].as_u64().ok_or("no h")?,
            )?;
        }
    }
    let bg = &meta["backgroundImage"];
    if !bg.is_null() {
        pack(
            bg["file"].as_str().ok_or("no file")?,
            bg["w"].as_u64().ok_or("no w")?,
            bg["h"].as_u64().ok_or("no h")?,
        )?;
    }
    let e = &meta["expected"];
    pack(
        e["file"].as_str().ok_or("no file")?,
        e["w"].as_u64().ok_or("no w")?,
        e["h"].as_u64().ok_or("no h")?,
    )?;
    std::fs::write(dest.join("meta.json"), meta_text).map_err(|e| e.to_string())?;
    std::fs::copy(document, dest.join("doc.oblique")).map_err(|e| e.to_string())?;
    Ok(())
}
