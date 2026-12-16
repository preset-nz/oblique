//! `just export-parity`: what the app's File > Export makes of a parity document through the Rust
//! path (`export_document`: cook, composite, encode, write), beside what the webview export made (pinned, never regenerated)
//! of it, in PNGs to judge by eye (Epic 29 story 7). For each document: the plain export, and Export
//! Proof… with four sets of options, each as the pinned one, the Rust one and their brightened difference
//! side by side, plus a close-up of the top-left registration mark, where the two painters differ.
//! `cargo run -p oblique-render --example export_sheet -- <folder> [name...]`.

#[path = "../../oblique-cook/tests/common/dump.rs"]
mod dump;
#[path = "../../oblique-cook/tests/common/handoff.rs"]
mod handoff;

use std::path::Path;

use oblique_cook::sidecar::Launch;
use oblique_cook::{Cooker, Override};
use oblique_render::proof::mark_bounds;
use oblique_render::{export_document, proof_layout, ExportOutput, ProofOptions, Renderer, Rgba8};

const GAP: u32 = 12;
/// How much the difference is brightened by, so what is off by a few levels still shows.
const AMPLIFY: u32 = 4;
/// A panel is at most this wide.
const PANEL: u32 = 640;
/// The proof sets shown; the others recorded are in `crates/oblique-cook/tests/parity/`.
const SETS: [&str; 4] = ["defaults", "transparent", "edge-bars-right", "tight"];
const DOCUMENTS: [&str; 3] = ["levels-curve", "text-overflow", "render-parity"];
/// The close-up is at least this many pixels across, by whole-pixel enlargement.
const CLOSE_UP: u32 = 420;

/// A transparency checkerboard under straight-alpha pixels, so empty areas read as empty.
fn over_checker(img: &Rgba8) -> Vec<[u8; 3]> {
    let mut out = Vec::with_capacity((img.width * img.height) as usize);
    for y in 0..img.height {
        for x in 0..img.width {
            let i = ((y * img.width + x) * 4) as usize;
            let a = img.data[i + 3] as f64 / 255.0;
            let check = if ((x / 8) + (y / 8)) % 2 == 0 {
                70.0
            } else {
                52.0
            };
            let c = |k: usize| (img.data[i + k] as f64 * a + check * (1.0 - a)).round() as u8;
            out.push([c(0), c(1), c(2)]);
        }
    }
    out
}

/// |a - b| per premultiplied channel, times `AMPLIFY`, on black.
fn difference(a: &Rgba8, b: &Rgba8) -> Vec<[u8; 3]> {
    let pre = |p: &[u8]| {
        let k = p[3] as u32;
        [0, 1, 2].map(|c| ((p[c] as u32 * k + 127) / 255) as u8)
    };
    a.data
        .chunks_exact(4)
        .zip(b.data.chunks_exact(4))
        .map(|(p, q)| {
            let (pp, qq) = (pre(p), pre(q));
            let alpha = (p[3].abs_diff(q[3]) as u32 * AMPLIFY).min(255) as u8;
            let d = |k: usize| (pp[k].abs_diff(qq[k]) as u32 * AMPLIFY).min(255) as u8;
            [d(0).max(alpha), d(1).max(alpha), d(2).max(alpha)]
        })
        .collect()
}

/// A panel's pixels shrunk by whole pixels (area average) to at most `max_w` wide, or kept.
fn shrink(px: &[[u8; 3]], w: u32, h: u32, max_w: u32) -> (Vec<[u8; 3]>, u32, u32) {
    let k = w.div_ceil(max_w).max(1);
    if k == 1 {
        return (px.to_vec(), w, h);
    }
    let (nw, nh) = (w / k, h / k);
    let mut out = Vec::with_capacity((nw * nh) as usize);
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0u32; 3];
            for dy in 0..k {
                for dx in 0..k {
                    let p = px[((y * k + dy) * w + x * k + dx) as usize];
                    for c in 0..3 {
                        sum[c] += p[c] as u32;
                    }
                }
            }
            out.push(sum.map(|s| (s / (k * k)) as u8));
        }
    }
    (out, nw, nh)
}

/// Panels side by side on dark grey, each at most `max_w` wide.
fn sheet(panels: &[Vec<[u8; 3]>], w: u32, h: u32, max_w: u32) -> Rgba8 {
    let shrunk: Vec<_> = panels.iter().map(|p| shrink(p, w, h, max_w)).collect();
    let (pw, ph) = (shrunk[0].1, shrunk[0].2);
    let total_w = pw * panels.len() as u32 + GAP * (panels.len() as u32 - 1);
    let mut data = vec![24u8; (total_w * ph * 4) as usize];
    for px in data.chunks_exact_mut(4) {
        px[3] = 255;
    }
    for (p, (panel, ..)) in shrunk.iter().enumerate() {
        let x0 = p as u32 * (pw + GAP);
        for y in 0..ph {
            for x in 0..pw {
                let to = (((y * total_w) + x0 + x) * 4) as usize;
                data[to..to + 3].copy_from_slice(&panel[(y * pw + x) as usize]);
            }
        }
    }
    Rgba8 {
        width: total_w,
        height: ph,
        data,
    }
}

/// A rectangle of an image, cropped (clipped to the image) and enlarged by whole pixels.
fn crop(img: &Rgba8, x: u32, y: u32, w: u32, h: u32, k: u32) -> Rgba8 {
    let (w, h) = (w.min(img.width - x), h.min(img.height - y));
    let mut data = Vec::with_capacity((w * k * h * k * 4) as usize);
    for yy in 0..h * k {
        for xx in 0..w * k {
            let i = (((y + yy / k) * img.width + x + xx / k) * 4) as usize;
            data.extend_from_slice(&img.data[i..i + 4]);
        }
    }
    Rgba8 {
        width: w * k,
        height: h * k,
        data,
    }
}

fn read_png(path: &Path) -> Result<Rgba8, String> {
    dump::decode_png(&std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let out = args
        .next()
        .ok_or("usage: export_sheet <folder> [name...]")?;
    let out = Path::new(&out);
    let mut names: Vec<String> = args.collect();
    if names.is_empty() {
        names = DOCUMENTS.iter().map(|s| s.to_string()).collect();
    }
    let launch = Launch::locate().ok_or("no sidecar to start: set OBLIQUE_SIDECAR_DIR")?;
    let mut cooker = Cooker::start(&launch).map_err(|e| e.to_string())?;
    let mut renderer = Renderer::new().map_err(|e| e.to_string())?;
    println!("renderer: {}", renderer.adapter());
    let scratch = std::env::temp_dir().join(format!("oblique-export-sheet-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;

    // (file, document, what, size, mean, over16)
    let mut rows: Vec<(String, String, String, String, f64, f64)> = vec![];
    let mut skipped = vec![];
    for name in &names {
        let path = dump::document(name).ok_or_else(|| format!("no document {name}"))?;
        let missing = handoff::missing_fonts(&path);
        if !missing.is_empty() {
            println!("{name}: skipped, needs {}", missing.join(", "));
            skipped.push((name.clone(), missing.join(", ")));
            continue;
        }
        let baked = dump::load_baked(name)?;
        let hide: Vec<Override> = baked
            .hidden_for_missing_picture
            .iter()
            .map(|id| Override {
                at: format!("/layers/{id}"),
                key: "visible".into(),
                value: false.into(),
            })
            .collect();
        let dir = dump::parity_dir().join(name);
        let meta: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("meta.json")).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let today_export = read_png(&dir.join(meta["export"].as_str().ok_or("meta.export")?))?;

        let mut run = |output: &ExportOutput, file: &str| -> Result<Rgba8, String> {
            let dest = scratch.join(file);
            let doc = cooker.open(&path, &hide).map_err(|e| e.to_string())?;
            export_document(
                &mut cooker,
                &mut renderer,
                doc.tree(),
                Some(&path),
                output,
                &dest,
                &mut |_| {},
            )
            .map_err(|e| format!("{name}: {e}"))?;
            read_png(&dest)
        };

        // the plain export
        let plain = run(&ExportOutput::Png, &format!("{name}.png"))?;
        let stats = dump::diff(&plain, &today_export).ok_or("the plain exports differ in size")?;
        let (w, h) = (plain.width, plain.height);
        let file = format!("{name}-export.png");
        dump::write_png(
            &out.join(&file),
            &sheet(
                &[
                    over_checker(&today_export),
                    over_checker(&plain),
                    difference(&plain, &today_export),
                ],
                w,
                h,
                PANEL,
            ),
        )?;
        println!(
            "{name} export: mean {:.3}, {:.3}% over 16, max {}",
            stats.mean,
            stats.over16 * 100.0,
            stats.max
        );
        rows.push((
            file,
            name.clone(),
            "Export PNG".into(),
            format!("{w} x {h}"),
            stats.mean,
            stats.over16,
        ));

        // the proofs
        for recorded in meta["proofs"].as_array().ok_or("meta.proofs")? {
            let set = recorded["set"].as_str().ok_or("proof.set")?;
            if !SETS.contains(&set) {
                continue;
            }
            let opts: ProofOptions =
                serde_json::from_value(recorded["options"].clone()).map_err(|e| e.to_string())?;
            let today = read_png(&dir.join(recorded["png"].as_str().ok_or("proof.png")?))?;
            let mine = run(
                &ExportOutput::Proof(opts.clone()),
                &format!("{name}-{set}.png"),
            )?;
            let stats = dump::diff(&mine, &today)
                .ok_or_else(|| format!("{name} {set}: the sheets differ in size"))?;
            let (w, h) = (mine.width, mine.height);
            let file = format!("{name}-proof-{set}.png");
            dump::write_png(
                &out.join(&file),
                &sheet(
                    &[
                        over_checker(&today),
                        over_checker(&mine),
                        difference(&mine, &today),
                    ],
                    w,
                    h,
                    PANEL,
                ),
            )?;
            // the top-left mark, enlarged
            if let Some(mark) = proof_layout(plain.width, plain.height, &opts)
                .map_err(|e| e.to_string())?
                .marks
                .first()
            {
                let b = mark_bounds(mark);
                let (x, y) = (b.x.floor().max(0.0) as u32, b.y.floor().max(0.0) as u32);
                let (bw, bh) = (b.w.ceil() as u32 + 1, b.h.ceil() as u32 + 1);
                let k = CLOSE_UP.div_ceil(bw.max(bh)).max(1);
                let a = crop(&today, x, y, bw, bh, k);
                let b = crop(&mine, x, y, bw, bh, k);
                let diff = difference(&b, &a);
                dump::write_png(
                    &out.join(format!("{name}-proof-{set}-mark.png")),
                    &sheet(
                        &[over_checker(&a), over_checker(&b), diff],
                        a.width,
                        a.height,
                        10_000,
                    ),
                )?;
            }
            println!(
                "{name} proof {set}: {w} x {h}, mean {:.3}, {:.3}% over 16, max {}",
                stats.mean,
                stats.over16 * 100.0,
                stats.max
            );
            rows.push((
                file,
                name.clone(),
                format!("Export Proof…, {set}"),
                format!("{w} x {h}"),
                stats.mean,
                stats.over16,
            ));
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);

    let mut readme = String::from(
        "# Oblique export in Rust: what to look at\n\n\
         File > Export PNG and File > Export Proof… now run in Rust: the app's sidecar cooks every layer at full size, the GPU compositor puts them together, and the file is encoded and written without the webview. These are the documents it makes, beside what the webview's export made of the same document before it moved.\n\n\
         Every picture is three panels, left to right (a wide one is shrunk to fit):\n\n\
         1. **pinned**: the PNG the webview's export wrote, kept as the baseline;\n\
         2. **new**: the PNG the Rust path writes now (the same `export_document` the menu runs);\n\
         3. **difference**: the two subtracted and brightened four times. Black means identical.\n\n\
         Transparent areas show as a grey checkerboard. What matters is whether panels 1 and 2 look the same to you.\n\n\
         ## Files\n\n\
         **`<document>-export.png`** is the plain Export PNG. The layers and their blends are the compositor's, held to the pinned TypeScript's by tolerance (it is the compositor `oblique render` uses): expect black, with at most a few faint letter edges on `text-overflow` and, on `render-parity`, a few scattered pixels off by up to 25 of 255 (the table below has the numbers).\n\n\
         **`<document>-proof-<set>.png`** is Export Proof… with one of four sets of options: `defaults` (white paper, marks at the corners, five-step bars at the bottom), `transparent` (the margin left clear: it shows as the grey checkerboard, so open the file over a dark background in your viewer too), `edge-bars-right` (marks at the middle of each edge as well, and the bars down the right-hand side) and `tight` (a 6 px margin). Look for: the colour bars in the order cyan, magenta, yellow, black, then grey, each run lightening in even steps; the paper in the margin; and that the picture in the middle is the same as the plain export's. The work in the middle is the plain export's own pixels, so whatever little the difference panel shows there is the compositor's residue from `<document>-export.png`, not the proof's. The one place the proof itself differs from the pinned TypeScript's is the **registration marks** (a circle with a crosshair): the webview drew them with Canvas, Rust draws them with `tiny-skia`, and the two cover a curve's edge pixels differently, so the difference panel shows a faint ring around each mark.\n\n\
         **`<document>-proof-<set>-mark.png`** is the top-left mark enlarged (the pinned one, the new one, the difference). Look for: the crosshair's arms the same weight in both; the circle drawn in both and round; the one pixel where the arms cross dark grey in the new one and solid black in the pinned one (Canvas adds the two arms' coverage there, `tiny-skia` takes their union: about 191 of 255 against 255), and the circle's edge softer in some places and harder in others. Both are plainly a registration mark. On `tight` the mark is only about four pixels across, so nearly all of it is edge and the difference looks large; judge it by the two left panels.\n\n\
         | file | what | size | mean difference (of 255) | pixels off by more than 16 |\n|---|---|---|---|---|\n",
    );
    for (file, _doc, what, size, mean, over) in &rows {
        readme += &format!(
            "| {file} | {what} | {size} | {mean:.3} | {:.3}% |\n",
            over * 100.0
        );
    }
    for (name, why) in &skipped {
        readme += &format!("\n**{name}** is not here: it needs {why}, which this Mac lacks.\n");
    }
    std::fs::write(out.join("README.md"), readme).map_err(|e| e.to_string())?;
    Ok(())
}
