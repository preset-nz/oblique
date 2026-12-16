//! `just cook-parity`: for each parity dump, the pinned TypeScript's export, the crate's (cooked from the original
//! document, then composited by the render crate) and their difference side by side in one PNG; for
//! the layers that differ, a contact sheet of the pinned TypeScript's, the crate's and the difference; and a README
//! saying what to look at. `cargo run -p oblique-cook --example parity_sheet -- <folder> [name...]`.

#[path = "../tests/common/dump.rs"]
mod dump;
#[path = "../tests/common/handoff.rs"]
mod handoff;

use std::path::Path;

use oblique_cook::sidecar::Launch;
use oblique_cook::{Cooker, Level, Override, Rgba8};
use oblique_render::Renderer;

const GAP: u32 = 12;
/// How much the difference is brightened by, so what is off by a few levels still shows.
const AMPLIFY: u32 = 8;
/// A panel is at most this wide.
const PANEL: u32 = 640;
/// The layers that differ show at most this many rows, the most different first.
const ROWS: usize = 14;
/// A layer is on the contact sheet when some channel of some pixel is off by this much.
const VISIBLE: u8 = 6;
const ROW_HEIGHT: u32 = 150;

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

/// A panel's pixels shrunk by whole pixels (area average) to at most `max_w` wide and `max_h`
/// tall, or kept as they are.
fn shrink(px: &[[u8; 3]], w: u32, h: u32, max_w: u32, max_h: u32) -> (Vec<[u8; 3]>, u32, u32) {
    let k = w.div_ceil(max_w).max(h.div_ceil(max_h)).max(1);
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

/// Panels side by side on dark grey, each at most `max_w` wide and `max_h` tall.
fn sheet(panels: &[Vec<[u8; 3]>], w: u32, h: u32, max_w: u32, max_h: u32) -> Rgba8 {
    let shrunk: Vec<_> = panels
        .iter()
        .map(|p| shrink(p, w, h, max_w, max_h))
        .collect();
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
                let c = panel[(y * pw + x) as usize];
                data[to..to + 3].copy_from_slice(&c);
            }
        }
    }
    Rgba8 {
        width: total_w,
        height: ph,
        data,
    }
}

/// What to look at in each document's sheet, by name.
fn look_for(name: &str) -> &'static str {
    match name {
        "text-overflow" => "The text weight: the yellow line running off the right and the blue one coming in from the left. The crate's letters should be as heavy as the pinned TypeScript's (the thin-stroke follow-up: a thin stem that comes out lighter shows as a faint outline in the difference). Then the turned square's edges.",
        "raster-parity" => "The text weight, again: the filled, stroked and both-at-once lines, the open curve and the two stars. The difference should be a hairline along some edges and nothing inside a letter.",
        "layer-as-driver" => "The driven areas: the photo blurred through a depth mask, sky and far ground soft, the red box and sphere sharp. The difference panel should show nothing at the box's edge.",
        "blur-radius" => "The driven areas: the photo twice, once blurred through a depth mask and once with a radius that follows depth. Compare where the blur starts at the red box's edge.",
        "cook-parity" => "The locked layers: Frozen (bottom right) is its bake, a different picture from its source, in both panels; Thawed (to its left) had its bake deleted and is cooked, so it shows its source blurred. Then Photo (a blur, a disabled desaturate, a pixelate), Chain and Mid (a chain of drivers), Driven (a radius driver and a pixel mask on one modifier) and Stamped, inverted through the letters of a hidden text layer.",
        "depth-map" => "A plain photo: the three panels should be the photo, the photo, and black.",
        "levels-curve" => "The photo with a Levels gamma applied: tone only, no geometry. Both panels should look the same, and the difference should be black.",
        "layers-left" => "Thirty layers, white boxes and yellow text on dark grey; two of the boxes are inverted and levelled. The difference should be black but for a few letter edges.",
        "render-parity" => "The generated page: every blend mode in two rows of small tiles, soft masks, a turned and a squashed layer. The layer with the missing picture is hidden for this run, so there is no striped bar at lower right. The difference should be black.",
        "image-parity" => "Twenty-four small pictures: JPEG orientations 1 to 8, wide-gamut and grey profiles, PNGs with profiles and gammas. The JPEGs and the wide-gamut one show a faint outline where colours meet; nothing else should.",
        _ => "",
    }
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let out = args
        .next()
        .ok_or("usage: parity_sheet <folder> [name...]")?;
    let out = Path::new(&out);
    let mut names: Vec<String> = args.collect();
    if names.is_empty() {
        names = dump::names();
    }
    let launch = Launch::locate().ok_or("no sidecar to start: set OBLIQUE_SIDECAR_DIR")?;
    let mut cooker = Cooker::start(&launch).map_err(|e| e.to_string())?;
    let mut renderer = Renderer::new().map_err(|e| e.to_string())?;
    println!("renderer: {}", renderer.adapter());
    let mut rows = vec![];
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
        let doc = cooker.open(&path, &hide).map_err(|e| e.to_string())?;
        let cooked = cooker
            .cook(doc.tree(), Some(&path), Level::Baked)
            .map_err(|e| e.to_string())?;
        let plan = oblique_render::plan_from(doc.tree()).map_err(|e| e.to_string())?;
        let got = renderer
            .composite(
                &plan,
                &oblique_render::Layers::from_cooked(&cooked),
                Level::Baked,
            )
            .map_err(|e| format!("{name}: {e}"))?;
        let stats = dump::diff(&got, &baked.composite).ok_or("the composites differ in size")?;
        let (w, h) = (got.width, got.height);
        let panels = [
            over_checker(&baked.composite),
            over_checker(&got),
            difference(&got, &baked.composite),
        ];
        dump::write_png(
            &out.join(format!("{name}.png")),
            &sheet(&panels, w, h, PANEL, 10_000),
        )?;
        println!(
            "{name}: mean {:.3}, {:.3}% over 16, max {}",
            stats.mean,
            stats.over16 * 100.0,
            stats.max
        );

        // the layers that differ
        let mut differing: Vec<(f64, &str)> = vec![];
        let mut contact = vec![];
        for l in &cooked.layers {
            let Some(today) = baked.layers.iter().find(|t| t.id == l.id) else {
                continue;
            };
            if let Some(d) = dump::diff(&l.bitmap, &today.bitmap) {
                if d.max >= VISIBLE {
                    differing.push((d.mean, &l.id));
                }
            }
        }
        differing.sort_by(|a, b| b.0.total_cmp(&a.0));
        differing.truncate(ROWS);
        for (_, id) in &differing {
            let l = cooked.layers.iter().find(|l| l.id == *id).unwrap();
            let today = baked.layers.iter().find(|t| t.id == *id).unwrap();
            let row = sheet(
                &[
                    over_checker(&today.bitmap),
                    over_checker(&l.bitmap),
                    difference(&l.bitmap, &today.bitmap),
                ],
                l.bitmap.width,
                l.bitmap.height,
                PANEL / 3,
                ROW_HEIGHT,
            );
            contact.push(row);
        }
        let layers_file = if contact.is_empty() {
            None
        } else {
            let width = contact.iter().map(|r| r.width).max().unwrap();
            let height: u32 = contact.iter().map(|r| r.height + GAP).sum();
            let mut data = vec![24u8; (width * height * 4) as usize];
            for px in data.chunks_exact_mut(4) {
                px[3] = 255;
            }
            let mut y0 = 0;
            for r in &contact {
                for y in 0..r.height {
                    let from = (y * r.width * 4) as usize;
                    let to = (((y0 + y) * width) * 4) as usize;
                    data[to..to + (r.width * 4) as usize]
                        .copy_from_slice(&r.data[from..from + (r.width * 4) as usize]);
                }
                y0 += r.height + GAP;
            }
            let file = format!("{name}-layers.png");
            dump::write_png(
                &out.join(&file),
                &Rgba8 {
                    width,
                    height,
                    data,
                },
            )?;
            Some((
                file,
                differing
                    .iter()
                    .map(|(_, id)| id.to_string())
                    .collect::<Vec<_>>(),
            ))
        };
        rows.push((name.clone(), got.width, got.height, stats, layers_file));
    }
    let mut readme = String::from(
        "# Oblique headless cook parity\n\n\
         Each `<document>.png` is one document at full size (the CLI's size), three ways, left to right (wide pages are shrunk to fit):\n\n\
         1. **pinned**: what the app's File > Export made of it, cooked by the webview and the Python sidecar, kept as the baseline;\n\
         2. **new**: the same document cooked by the Rust crate (`oblique-cook`: pictures decoded by `oblique-image`, shapes and text drawn by `oblique-raster`, the same sidecar for the ops) and composited by the render crate on the GPU;\n\
         3. **difference**: the two subtracted and brightened eight times, so a difference of 2 levels out of 255 is faintly visible. Black means identical.\n\n\
         Transparent areas show as a grey checkerboard in the first two panels. What matters is whether panels 1 and 2 look the same to you; the third only shows where they don't.\n\n\
         `<document>-layers.png` is a contact sheet of the layers whose cook differs from the pinned TypeScript's by more than a few levels, the most different first, each row the pinned one, the crate's and the difference. A document with no such sheet has none.\n\n\
         | document | size | mean difference (of 255) | pixels off by more than 16 | layers on its contact sheet (top first) |\n|---|---|---|---|---|\n",
    );
    for (name, w, h, d, layers) in &rows {
        readme += &format!(
            "| {name} | {w} x {h} | {:.3} | {:.3}% | {} |\n",
            d.mean,
            d.over16 * 100.0,
            layers
                .as_ref()
                .map_or("none".to_string(), |(_, ids)| ids.join(", "))
        );
    }
    readme += "\n## What to look for\n\n";
    for (name, ..) in &rows {
        readme += &format!("**{name}.png** {}\n\n", look_for(name));
    }
    for (name, why) in &skipped {
        readme += &format!("**{name}** is not here: it needs {why}, which this Mac lacks.\n\n");
    }
    std::fs::write(out.join("README.md"), readme).map_err(|e| e.to_string())?;
    Ok(())
}
