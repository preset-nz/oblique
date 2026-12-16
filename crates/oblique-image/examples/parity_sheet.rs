//! `just image-parity`: for each parity dump, one contact sheet with a row per recorded picture and
//! cook size, left to right the pinned TypeScript's draw, this crate's, and the difference brightened; and a README
//! that says which row is which picture and what to look at. `cargo run -p oblique-image --example
//! parity_sheet -- <folder> [name...]`.

#[path = "../tests/common/mod.rs"]
mod common;

use std::path::Path;

use common::{diff, Diff};
use oblique_image::{decode, resize, Rgba8};

const GAP: u32 = 12;
/// How much the difference is brightened by, so what is off by a few levels still shows.
const AMPLIFY: u32 = 8;

type Panel = Vec<[u8; 3]>;

/// What a person sees of a picture: it over a transparency checkerboard.
fn show(img: &Rgba8) -> Panel {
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

/// |a - b| per channel times `AMPLIFY`, on black. A pixel that is nearly transparent in both has
/// no colour worth showing, so only its alpha difference counts there.
fn difference(a: &Rgba8, b: &Rgba8) -> Panel {
    a.data
        .chunks_exact(4)
        .zip(b.data.chunks_exact(4))
        .map(|(p, q)| {
            let d = |k: usize| (p[k].abs_diff(q[k]) as u32 * AMPLIFY).min(255) as u8;
            let alpha = d(3);
            if p[3].max(q[3]) < 16 {
                return [alpha; 3];
            }
            [d(0).max(alpha), d(1).max(alpha), d(2).max(alpha)]
        })
        .collect()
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

/// The rows stacked, each panel blown up by whole pixels so a small picture is big enough to judge.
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
                    let to = (((y0 + y) * width + x0 + x) * 4) as usize;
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
        "image-parity" => "The generated page of pictures, in the order of the table. **The eight `orient-N.jpg` rows** show the same lopsided picture (a gradient with a white F, a red block top left, a blue one bottom right, a yellow disc) turned the way each EXIF orientation says: the left and middle panels must show the same way up, and 5 to 8 are tall rather than wide. **`exif.png`** is the same picture with the orientation in a PNG chunk. **`p3.jpg`** (a Display-P3-style profile): the first row of patches is P3's red, green and blue and orange; both panels should show the same colours, and the difference is thin lines where one patch meets another (chroma at an edge). **`iccp.png`, `grey-icc.jpg`, `gama.png`, `srgb-gama.png`, `gama-chrm.png`, `chrm.png`** are colour management: the two panels agree, and the difference is black. **`low-alpha.png`**: a table of colours at alpha 1 to 32 on top (nearly invisible) and a soft disc below; the natural row is black in the difference, the resized rows have a faint speckle in the top band (alpha rounding), nothing in the disc. **`bad-profile.jpg`** decodes like an ordinary picture. **`texture-srgb.jpg`** is the nearest to a photograph: the difference should be faint grain.",
        "blur-radius" | "layer-as-driver" => "A photo and a grey depth picture, 640 x 480. The photo's difference is black at full size and a faint grain when shrunk; the grey picture has a faint noise (the canvas dithers smooth greys).",
        "depth-map" => "A photo, a 16-bit grey depth picture with alpha, and a cut-out with soft edges. Nothing should show but faint noise on the depth map and, on the cut-out shrunk, a few dots along the edge where alpha is nearly nothing.",
        "levels-curve" => "One photo, full size and shrunk. The difference is black or faint grain.",
        "render-parity" => "Coloured orbs and stripes with alpha, a ground, masks, and the background picture. The orbs and ground rows shrunk have dots at their soft edges where alpha is a few levels; everything else is black.",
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
        names = common::names();
    }
    let mut readme = String::from(
        "# Oblique image parity\n\n\
         Each PNG here is one document: a row for every picture file its layers (and its background) use, then a row for each size the app's cook drew it at while the document settled, \
         drawn three ways, left to right: **pinned** (what the webview made of the file, the premultiplied canvas round trip included), **new** (the image crate), and the **difference** (brightened eight times; black means identical).\n\n\
         - A **natural** row is the picture decoded (EXIF turned upright, profiles converted to sRGB). A **resized** row is the same picture drawn at a cook size: an eighth (while you drag) or a half (once it settles).\n\
         - Where the difference is a thin bright line along a hard colour edge, it is JPEG chroma: the webview repeats each colour sample over a 2 x 2 block, the crate smooths between them. Where it is dots in nearly transparent areas, it is how alpha of a few levels rounds. Neither is visible at the picture's own size.\n\
         - A bright area, a shifted or turned picture or a different colour is not expected.\n\n",
    );
    for name in &names {
        let dump = common::load(name)?;
        let mut rows = vec![];
        let mut table = String::new();
        let mut pooled = Diff::default();
        let mut n = 0;
        for (i, s) in dump.sources.iter().enumerate() {
            let got = decode(&std::fs::read(&s.file).map_err(|e| e.to_string())?)
                .map_err(|e| format!("{name}/{}: {e}", s.path))?;
            let label = s.path.rsplit('/').next().unwrap_or(&s.path);
            let mut add = |what: &str, got: &Rgba8, expected: &Rgba8| -> Result<(), String> {
                let d = diff(got, expected).map_err(|e| format!("{name}/{}: {e}", s.path))?;
                pooled.add(&d);
                n += 1;
                rows.push(Row {
                    w: got.width,
                    h: got.height,
                    k: (360 / got.width.max(got.height)).clamp(1, 6),
                    panels: [show(expected), show(got), difference(got, expected)],
                });
                table += &format!(
                    "| {n} | {label} | {what} | {} x {} | {:.3} | {:.3}% | {} |\n",
                    got.width,
                    got.height,
                    d.mean(),
                    d.over16() * 100.0,
                    d.max
                );
                Ok(())
            };
            add("natural", &got, &s.natural)?;
            for r in dump.resizes.iter().filter(|r| r.source == i) {
                add("resized", &resize(&got, r.width, r.height), &r.expected)?;
            }
        }
        if rows.is_empty() {
            continue;
        }
        common::write_rgba(&out.join(format!("{name}.png")), &sheet(&rows))?;
        println!(
            "{name}: {} rows, mean {:.3}, {:.3}% over 16, max {}",
            rows.len(),
            pooled.mean(),
            pooled.over16() * 100.0,
            pooled.max
        );
        readme += &format!("## {name}.png\n\n{}\n\n", look_for(name));
        readme += "| row | picture | draw | size | mean difference (of 255) | pixels off by more than 16 | worst |\n|---|---|---|---|---|---|---|\n";
        readme += &table;
        readme += "\n";
    }
    std::fs::write(out.join("README.md"), readme).map_err(|e| e.to_string())?;
    Ok(())
}
