//! `just render-parity`: for each parity dump, the pinned TypeScript compositor's, this one and the difference
//! side by side in one PNG, and a README saying what to look at. `cargo run -p oblique-render
//! --example parity_sheet -- <folder> [name...]`.

#[path = "../tests/common/dump.rs"]
mod dump;

use std::path::Path;

use oblique_render::{Level, Renderer, Rgba8};

const GAP: u32 = 12;
/// How much the difference is brightened by, so what is off by a few levels still shows.
const AMPLIFY: u32 = 8;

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

/// |a - b| per channel, alpha folded in, times `AMPLIFY`, on black.
fn difference(a: &Rgba8, b: &Rgba8) -> Vec<[u8; 3]> {
    a.data
        .chunks_exact(4)
        .zip(b.data.chunks_exact(4))
        .map(|(p, q)| {
            let d = |k: usize| (p[k].abs_diff(q[k]) as u32 * AMPLIFY).min(255) as u8;
            let alpha = d(3);
            [d(0).max(alpha), d(1).max(alpha), d(2).max(alpha)]
        })
        .collect()
}

/// The panels side by side, each blown up by whole pixels so a small page is big enough to judge.
fn sheet(panels: &[Vec<[u8; 3]>], w: u32, h: u32) -> Rgba8 {
    let k = (480 / w).clamp(1, 4);
    let total_w = (w * panels.len() as u32 + GAP * (panels.len() as u32 - 1)) * k;
    let total_h = h * k;
    let mut data = vec![0u8; (total_w * total_h * 4) as usize];
    for px in data.chunks_exact_mut(4) {
        px.copy_from_slice(&[24, 24, 24, 255]);
    }
    for (p, panel) in panels.iter().enumerate() {
        let x0 = p as u32 * (w + GAP) * k;
        for y in 0..total_h {
            for x in 0..w * k {
                let to = (((y * total_w) + x0 + x) * 4) as usize;
                let c = panel[((y / k) * w + x / k) as usize];
                data[to..to + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
    }
    Rgba8 {
        width: total_w,
        height: total_h,
        data,
    }
}

/// What to look at in each fixture's sheet, by name.
fn look_for(name: &str) -> &'static str {
    match name {
        "blur-radius" => "Inside each panel the photo appears twice side by side: on its left half a blurred copy faded in through a depth mask, on its right half a blur whose radius follows depth. Compare the middle panel with the left one; look at the hills behind the sphere and at the red box's edge.",
        "depth-map" => "A plain photo (the cut-out and the depth layers are hidden). The simplest case: the three panels should be the photo, the photo, and black.",
        "layer-as-driver" => "The photo blurred through a depth-driven mask: sky and far ground soft, the red box and the sphere sharp. Look at the box's edge.",
        "layers-left" => "Thirty layers, white boxes and yellow text on dark grey. Look at the letter edges in the middle panel against the left one; the difference should be black.",
        "levels-curve" => "The photo with a Levels gamma applied: tone only, no geometry. Both panels should look the same.",
        "text-overflow" => "Text running off the right of the page and in from the left, a shape dropped below the page edge, and a white square turned about 30 degrees. Look at the turned square's edges in the middle panel: they should be as smooth as the left one's, and the difference panel should show nothing along them.",
        "render-parity" => "The generated page that exercises everything at once. Top two rows of small striped tiles: every blend mode (normal, multiply, screen, overlay, darken, lighten, difference), the upper row solid, the lower row at half opacity, over a soft colour ground. The big red-and-teal stripes at lower left are a layer squashed and turned. A ring-shaped soft mask clips two layers in the middle; a hard-edged diamond mask clips two more at upper right; a hidden mask leaves its layer unclipped at bottom left. The orange-and-dark striped bar at lower right is the placeholder for a layer whose picture is missing. The only bright thing in the difference panel should be that bar's stripe edges (Canvas softens them a little more than this does) and a faint line along the turned edges.",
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
    let mut renderer = Renderer::new().map_err(|e| e.to_string())?;
    println!("renderer: {}", renderer.adapter());
    let mut rows = vec![];
    for name in &names {
        let d = dump::load(name)?;
        let got = renderer
            .composite(&d.plan, &d.layers, Level::Working)
            .map_err(|e| format!("{name}: {e}"))?;
        let stats = dump::diff(&got, &d.expected);
        let (w, h) = (got.width, got.height);
        let panels = [
            over_checker(&d.expected),
            over_checker(&got),
            difference(&got, &d.expected),
        ];
        dump::write_png(&out.join(format!("{name}.png")), &sheet(&panels, w, h))?;
        println!(
            "{name}: mean {:.3}, {:.3}% over 16, max {}",
            stats.mean,
            stats.over16 * 100.0,
            stats.max
        );
        rows.push((name.clone(), got.width, got.height, stats));
    }
    let mut readme = String::from(
        "# Oblique render parity\n\n\
         Each PNG here is one document, composited at the working size (half the page) three ways, left to right:\n\n\
         1. **pinned**: what the TypeScript Canvas 2D compositor made of it, kept as the baseline and never regenerated;\n\
         2. **new**: the same layers composited by the new render crate on the GPU;\n\
         3. **difference**: the two subtracted and brightened eight times, so a difference of 2 levels out of 255 is faintly visible. Black means identical.\n\n\
         Transparent areas show as a grey checkerboard in the first two panels. What matters is whether panels 1 and 2 look the same to you; the third only shows where they don't.\n\n\
         | document | size | mean difference (of 255) | pixels off by more than 16 |\n|---|---|---|---|\n",
    );
    for (name, w, h, d) in &rows {
        readme += &format!(
            "| {name} | {w} x {h} | {:.3} | {:.3}% |\n",
            d.mean,
            d.over16 * 100.0
        );
    }
    readme += "\n## What to look for\n\n";
    for (name, ..) in &rows {
        readme += &format!("**{name}.png** {}\n\n", look_for(name));
    }
    std::fs::write(out.join("README.md"), readme).map_err(|e| e.to_string())?;
    Ok(())
}
