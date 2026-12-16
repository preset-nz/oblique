//! `just raster-parity`: for each parity dump, one contact sheet with a row per recorded call,
//! left to right the pinned TypeScript's output, this crate's, and the difference brightened; and a README that
//! says which row is which call and what to look at. `cargo run -p oblique-raster --example
//! parity_sheet -- <folder> [name...]`.

#[path = "../tests/common/mod.rs"]
mod common;

use std::path::Path;

use common::{diff, Call, Diff, Output};
use oblique_raster::Rgba8;

const GAP: u32 = 12;
/// How much the difference is brightened by, so what is off by a few levels still shows.
const AMPLIFY: u32 = 8;

type Panel = Vec<[u8; 3]>;

/// What a person sees of an output: an image over a transparency checkerboard, a plane as grey.
fn show(o: &Output) -> Panel {
    match o {
        Output::Rgba(img) => {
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
                    let c =
                        |k: usize| (img.data[i + k] as f64 * a + check * (1.0 - a)).round() as u8;
                    out.push([c(0), c(1), c(2)]);
                }
            }
            out
        }
        Output::Plane(p) => p.data.iter().map(|&v| [v, v, v]).collect(),
    }
}

/// |a - b| per channel times `AMPLIFY`, on black; for an image the alpha difference counts too.
fn difference(a: &Output, b: &Output) -> Panel {
    match (a, b) {
        (Output::Rgba(a), Output::Rgba(b)) => a
            .data
            .chunks_exact(4)
            .zip(b.data.chunks_exact(4))
            .map(|(p, q)| {
                let d = |k: usize| (p[k].abs_diff(q[k]) as u32 * AMPLIFY).min(255) as u8;
                let alpha = d(3);
                [d(0).max(alpha), d(1).max(alpha), d(2).max(alpha)]
            })
            .collect(),
        (Output::Plane(a), Output::Plane(b)) => a
            .data
            .iter()
            .zip(&b.data)
            .map(|(p, q)| {
                let d = (p.abs_diff(*q) as u32 * AMPLIFY).min(255) as u8;
                [d, d, d]
            })
            .collect(),
        _ => unreachable!("diff() refused these already"),
    }
}

struct Row {
    w: u32,
    h: u32,
    k: u32,
    panels: [Panel; 3],
}

impl Row {
    fn width(&self) -> u32 {
        (self.w * 3 + GAP * 2) * self.k
    }
}

/// The rows stacked, each panel blown up by whole pixels so a small raster is big enough to judge.
fn sheet(rows: &[Row]) -> Rgba8 {
    let width = rows.iter().map(Row::width).max().unwrap_or(1);
    let height: u32 = rows
        .iter()
        .map(|r| r.h * r.k + GAP)
        .sum::<u32>()
        .saturating_sub(GAP)
        .max(1);
    let mut data = vec![0u8; (width * height * 4) as usize];
    for px in data.chunks_exact_mut(4) {
        px.copy_from_slice(&[24, 24, 24, 255]);
    }
    let mut y0 = 0;
    for row in rows {
        for (p, panel) in row.panels.iter().enumerate() {
            let x0 = p as u32 * (row.w + GAP) * row.k;
            for y in 0..row.h * row.k {
                for x in 0..row.w * row.k {
                    let to = ((((y0 + y) * width) + x0 + x) * 4) as usize;
                    let c = panel[((y / row.k) * row.w + x / row.k) as usize];
                    data[to..to + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
        }
        y0 += row.h * row.k + GAP;
    }
    Rgba8 {
        width,
        height,
        data,
    }
}

/// What to look at in each document's sheet, by name.
fn look_for(name: &str) -> &'static str {
    match name {
        "text-overflow" => "Text and shapes that run off the page, so the rasters are larger than the page (the first rows are small draft sizes, the large ones are working size). The blue and yellow text: compare the letter edges in the middle panel with the left one. The white shapes are a triangle that runs below the page and a square (the layer is turned later, when it is composited, so its raster is the upright square). The difference panels should only show thin lines along edges.",
        "layer-as-driver" => "A photo's blur masked by a second layer's brightness. These are the pixel-mask planes (grey = how much blur): the left and middle panels should be the same smooth picture, and the difference should be nearly black.",
        "blur-radius" => "A layer that sets a blur's radius per pixel from another layer. Rows are the planes that were read: the same soft grey pictures on the left and in the middle, a near-black difference.",
        "layers-left" => "Thirty layers, white boxes and yellow text, many rows. The boxes (vector rows, white on checkerboard) should be identical to the eye and the difference all black. The text rows (yellow letters) show the difference as a few faint dots on letter edges.",
        "raster-parity" => "The generated page. Vector layers (white shapes: a pentagram filled solid, a pentagram with its middle left empty by evenodd, an open curve closed by the fill, a blob that runs off the left of the page). Text (fill only, outline only, both). Mask planes (grey): a feathered blob grown by 8; a ring with a hole, shrunk by 5, inverted, and pinned to the layer; the word Mask with a feather; and two pixel masks from a ramp, one by brightness and one by transparency, inverted. Look for any difference that isn't a thin line along an edge.",
        _ => "",
    }
}

fn kind_notes() -> &'static str {
    "## How to read a row\n\n\
     - **vector** and **text** rows are the layer's picture (white shapes, or coloured text) over a grey checkerboard where it is transparent.\n\
     - **vector mask** and **pixel mask** rows are the plane the mask makes: white lets the effect through, black holds it back.\n\
     - Left is what the pinned TypeScript made (Canvas 2D), middle is the new crate, right is the difference brightened eight times. Black is identical; a thin bright line along an edge is expected (the two round a faint edge pixel a little differently). A bright area, a shifted shape or a missing piece is not.\n\
     - `draft` rows are the same call at a eighth of the size (what you see while dragging), `working` at half size (what you see once it settles).\n\n"
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let out = args
        .next()
        .ok_or("usage: parity_sheet <folder> [name...]")?;
    let out = Path::new(&out);
    let mut names: Vec<String> = args.collect();
    if names.is_empty() {
        names = common::names();
    }
    let mut readme = String::from(
        "# Oblique raster parity\n\n\
         Each PNG here is one document: a row for every call the app's cook made of its four rasterisers (vector layers, text, vector masks, pixel masks) while the document settled, \
         drawn three ways, left to right: **pinned** (the TypeScript's Canvas 2D, kept as the baseline), **new** (the raster crate: exact-area edges from `zeno`, composited on `tiny-skia`), and the **difference** (brightened eight times; black means identical).\n\n",
    );
    readme += kind_notes();
    for name in &names {
        let calls: Vec<Call> = common::load(name)?;
        let mut rows = vec![];
        let mut table = String::new();
        let mut pooled = Diff::default();
        for (i, call) in calls.iter().enumerate() {
            let got = call.run()?;
            let d = diff(&got, &call.expected)?;
            pooled.add(&d);
            let (w, h) = got.size();
            rows.push(Row {
                w,
                h,
                k: (360 / w.max(h)).clamp(1, 6),
                panels: [
                    show(&call.expected),
                    show(&got),
                    difference(&got, &call.expected),
                ],
            });
            table += &format!(
                "| {} | {} | {} | {w} x {h} | {:.3} | {:.3}% | {} |\n",
                i + 1,
                call.kind.label(),
                call.level(),
                d.mean(),
                d.over16() * 100.0,
                d.max
            );
        }
        if rows.is_empty() {
            continue;
        }
        common::write_rgba(&out.join(format!("{name}.png")), &sheet(&rows))?;
        println!(
            "{name}: {} calls, mean {:.3}, {:.3}% over 16, max {}",
            rows.len(),
            pooled.mean(),
            pooled.over16() * 100.0,
            pooled.max
        );
        readme += &format!("## {name}.png\n\n{}\n\n", look_for(name));
        readme += "| row | kind | level | size | mean difference (of 255) | pixels off by more than 16 | worst |\n|---|---|---|---|---|---|---|\n";
        readme += &table;
        readme += "\n";
    }
    std::fs::write(out.join("README.md"), readme).map_err(|e| e.to_string())?;
    Ok(())
}
