//! `just render-cli-parity`: the render command run as the built binary on each window fixture,
//! written as today's export, the command's PNG and their amplified difference side by side; then
//! a strip of five frames from a loop over `--set` on `blur-radius`'s radius, the Hill's GIF loop by
//! hand; and a README saying what to look at.
//! `cargo run -p oblique-cli --example cli_sheet -- <folder> [name...]` (the binary built beside it).

#[path = "../../oblique-cook/tests/common/dump.rs"]
mod dump;
#[path = "../../oblique-cook/tests/common/handoff.rs"]
mod handoff;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use oblique_cook::Rgba8;

const GAP: u32 = 12;
/// How much the difference is brightened by, so what is off by a few levels still shows.
const AMPLIFY: u32 = 8;
/// A panel is at most this wide.
const PANEL: u32 = 640;
/// A frame of the strip is at most this wide.
const FRAME: u32 = 360;
/// The window fixtures, which is what the sheets are for.
const FIXTURES: [&str; 6] = [
    "blur-radius",
    "depth-map",
    "layer-as-driver",
    "layers-left",
    "levels-curve",
    "text-overflow",
];
/// The strip: a blur's radius, stepped evenly. `blur-masked` and `blur-driven` are the two blurs of
/// `blur-radius`: through a depth mask, and with a radius that follows depth.
const RADII: [u32; 5] = [0, 6, 12, 18, 24];
const BLURS: [&str; 2] = [
    "/layers/photo-masked/blur-masked",
    "/layers/photo-driven/blur-driven",
];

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

/// The binary built beside this example (`just render-cli-parity` builds it first).
fn binary() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bin = exe
        .parent()
        .and_then(Path::parent)
        .ok_or("no target folder")?
        .join("oblique-cli");
    bin.is_file()
        .then_some(bin.clone())
        .ok_or_else(|| format!("{} isn't built: cargo build -p oblique-cli", bin.display()))
}

fn render(bin: &Path, doc: &Path, out: &Path, sets: &[String]) -> Result<f64, String> {
    let started = Instant::now();
    let mut command = Command::new(bin);
    command.args([
        "render".as_ref(),
        doc.as_os_str(),
        "-o".as_ref(),
        out.as_os_str(),
    ]);
    for s in sets {
        command.args(["--set", s]);
    }
    let run = command.output().map_err(|e| e.to_string())?;
    if !run.status.success() {
        return Err(format!(
            "{}: exit {:?}: {}",
            doc.display(),
            run.status.code(),
            String::from_utf8_lossy(&run.stderr)
        ));
    }
    Ok(started.elapsed().as_secs_f64())
}

fn look_for(name: &str) -> &'static str {
    match name {
        "text-overflow" => "Text weight: the yellow line running off the right and the blue one coming in from the left. The command's letters should be as heavy as today's; a thin stem that came out lighter shows as a faint outline in the difference panel.",
        "layer-as-driver" => "The driven areas: the photo blurred through a depth mask, sky and far ground soft, the red box and sphere sharp. The difference should show nothing at the box's edge.",
        "blur-radius" => "The driven areas, twice: blurred through a depth mask, and with a radius that follows depth. Compare where the blur starts at the red box's edge.",
        "levels-curve" => "The curve's midtones: the photo through an invert and a Levels gamma of 1.6. Tone only; both panels should look the same and the difference should be black.",
        "depth-map" => "A plain photo: the three panels should be the photo, the photo, and black.",
        "layers-left" => "Thirty layers, white boxes and yellow text on dark grey. The difference should be black but for a few letter edges.",
        _ => "",
    }
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let out = args.next().ok_or("usage: cli_sheet <folder> [name...]")?;
    let out = Path::new(&out);
    let mut names: Vec<String> = args.collect();
    if names.is_empty() {
        names = FIXTURES.iter().map(|s| s.to_string()).collect();
    }
    let bin = binary()?;
    let scratch = out.join(".frames");
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let mut readme = String::from(
        "# `oblique render`, against today's export\n\n\
Each picture is three panels: **today's export** (what File > Export wrote for the document, \
decoded from the PNG the window made), **`oblique render`'s PNG**, and **their difference**, \
brightened eight times so a few levels still show. Black in the third panel means the same pixels. \
The command ran as the built binary, `oblique-cli render <fixture> -o <png>`, on the window \
fixtures; the numbers are on premultiplied channels, as the tests count them.\n\n",
    );
    for name in &names {
        let path = dump::document(name).ok_or_else(|| format!("no document {name}"))?;
        let missing = handoff::missing_fonts(&path);
        if !missing.is_empty() {
            println!("{name}: skipped, needs {}", missing.join(", "));
            readme += &format!(
                "**{name}** is not here: it needs {}, which this Mac lacks.\n\n",
                missing.join(", ")
            );
            continue;
        }
        let baked = dump::load_baked(name)?;
        let sets: Vec<String> = baked
            .hidden_for_missing_picture
            .iter()
            .map(|id| format!("/layers/{id}/visible=false"))
            .collect();
        let png = scratch.join(format!("{name}.png"));
        let secs = render(&bin, &path, &png, &sets)?;
        let got = dump::read_png(&png)?;
        let export = dump::decode_png(&baked.export)?;
        let stats = dump::diff(&got, &export).ok_or("the sizes differ")?;
        let panels = [
            over_checker(&export),
            over_checker(&got),
            difference(&got, &export),
        ];
        dump::write_png(
            &out.join(format!("{name}.png")),
            &sheet(&panels, got.width, got.height, PANEL),
        )?;
        println!(
            "{name}: {secs:.1} s, mean {:.3}, {:.3}% over 16, max {}",
            stats.mean,
            stats.over16 * 100.0,
            stats.max
        );
        readme += &format!(
            "## {name}\n\nMean difference {:.3} of 255, {:.3}% of pixels off by more than 16, \
largest {}; {:.1} s from the command line, the sidecar starting included.\n\n{}\n\n",
            stats.mean,
            stats.over16 * 100.0,
            stats.max,
            secs,
            look_for(name)
        );
    }

    // the Hill's loop by hand: one render per radius, every other thing the same
    if names.iter().any(|n| n == "blur-radius") {
        let path = dump::document("blur-radius").ok_or("no blur-radius")?;
        let baked = dump::load_baked("blur-radius")?;
        let hide: Vec<String> = baked
            .hidden_for_missing_picture
            .iter()
            .map(|id| format!("/layers/{id}/visible=false"))
            .collect();
        let mut frames = vec![];
        let mut total = 0.0;
        for (i, r) in RADII.iter().enumerate() {
            let png = scratch.join(format!("frame-{}.png", i + 1));
            let mut sets = hide.clone();
            sets.extend(BLURS.iter().map(|b| format!("{b}/params.radius={r}")));
            total += render(&bin, &path, &png, &sets)?;
            frames.push(dump::read_png(&png)?);
        }
        let (w, h) = (frames[0].width, frames[0].height);
        let panels: Vec<_> = frames.iter().map(over_checker).collect();
        dump::write_png(
            &out.join("strip-blur-radius.png"),
            &sheet(&panels, w, h, FRAME),
        )?;
        println!("strip: {} frames, {total:.1} s", RADII.len());
        readme += &format!(
            "## The strip: `strip-blur-radius.png`\n\nFive renders of `blur-radius`, one command each, \
`--set <blur>/params.radius=N` on both blurs for N = {}: the loop a GIF is made from, by hand ({total:.1} s \
in all, a sidecar start each). **The frames should step evenly**: the blur widening by the same \
amount each time, with no jump and nothing else moving. The first is the sharpest the picture gets.\n\n",
            RADII.map(|r| r.to_string()).join(", ")
        );
    }
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::write(out.join("README.md"), readme).map_err(|e| e.to_string())?;
    Ok(())
}
