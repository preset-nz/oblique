//! `just cook-parity-dump` packs what the app wrote: `cargo run -p oblique-cook --example
//! parity_pack -- <raw folder> <document.oblique> <tests/parity/<name>>`. Raw RGBA becomes PNG
//! (lossless, straight alpha) beside `meta.json`, which gains the SHA-256 of the document the dump
//! was made of, so a dump of a document that has since changed is caught. `export.png` is the
//! file today's export wrote for the document, copied as it is. Says what it wrote.

#[path = "../tests/common/dump.rs"]
mod dump;

use std::path::Path;

use oblique_cook::Rgba8;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [raw, document, dest] = args.as_slice() else {
        return Err("usage: parity_pack <raw folder> <document.oblique> <destination>".into());
    };
    let (raw, dest) = (Path::new(raw), Path::new(dest));
    let meta_text = std::fs::read_to_string(raw.join("cook/meta.json"))
        .map_err(|e| format!("cook/meta.json: {e} (was the dump run in cook mode?)"))?;
    let mut meta: serde_json::Value =
        serde_json::from_str(&meta_text).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    // clear last time's pictures: layers that are gone must not linger
    for e in std::fs::read_dir(dest)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        if e.file_name().to_string_lossy().ends_with(".png") {
            std::fs::remove_file(e.path()).map_err(|e| e.to_string())?;
        }
    }

    let mut total = 0u64;
    let mut pack = |file: &str, w: u64, h: u64| -> Result<String, String> {
        let data = std::fs::read(raw.join(file)).map_err(|e| format!("{file}: {e}"))?;
        if data.len() != (w * h * 4) as usize {
            return Err(format!("{file}: {} bytes for {w} x {h}", data.len()));
        }
        let img = Rgba8 {
            width: w as u32,
            height: h as u32,
            data,
        };
        let name = Path::new(file)
            .with_extension("png")
            .file_name()
            .ok_or("no file name")?
            .to_string_lossy()
            .into_owned();
        dump::write_png(&dest.join(&name), &img)?;
        total += std::fs::metadata(dest.join(&name))
            .map_err(|e| e.to_string())?
            .len();
        Ok(name)
    };
    let get = |v: &serde_json::Value| v.as_u64().ok_or("a size is not a number".to_string());
    for l in meta["layers"].as_array().cloned().ok_or("no layers")? {
        let name = pack(
            l["file"].as_str().ok_or("no file")?,
            get(&l["w"])?,
            get(&l["h"])?,
        )?;
        let id = l["id"].as_str().ok_or("no id")?.to_string();
        let entry = meta["layers"]
            .as_array_mut()
            .and_then(|a| a.iter_mut().find(|x| x["id"] == id.as_str()))
            .ok_or("layer vanished")?;
        entry["file"] = name.into();
    }
    let c = meta["composite"].clone();
    let name = pack(
        c["file"].as_str().ok_or("no file")?,
        get(&c["w"])?,
        get(&c["h"])?,
    )?;
    meta["composite"]["file"] = name.into();
    let bg = meta["background"].clone();
    if !bg.is_null() {
        let name = pack(
            bg["file"].as_str().ok_or("no file")?,
            get(&bg["w"])?,
            get(&bg["h"])?,
        )?;
        meta["background"]["file"] = name.into();
    }
    // today's export file as WebKit encoded it, kept as it is: its bytes, colour chunks included,
    // are what the CLI's PNG is held to (Epic 29 story 8)
    std::fs::copy(raw.join("cook/export.png"), dest.join("export.png"))
        .map_err(|e| format!("cook/export.png: {e} (was the dump made after story 8?)"))?;
    total += std::fs::metadata(dest.join("export.png"))
        .map_err(|e| e.to_string())?
        .len();
    meta["export"] = "export.png".into();
    meta["documentSha256"] =
        dump::sha256_hex(&std::fs::read(document).map_err(|e| e.to_string())?).into();
    let text = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
    std::fs::write(dest.join("meta.json"), &text).map_err(|e| e.to_string())?;
    let layers = meta["layers"].as_array().map_or(0, Vec::len);
    let requests = meta["requests"].as_array().map_or(0, Vec::len);
    println!(
        "{layers} layers, {requests} sidecar requests, {:.1} KB",
        (total + text.len() as u64) as f64 / 1024.0
    );
    Ok(())
}
