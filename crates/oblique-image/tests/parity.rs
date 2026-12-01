//! Parity with today's decode (Epic 29 story 4): every source a document held while it cooked
//! in the app (`tests/parity/<name>/`, written by `just image-parity-dump`), decoded through this
//! crate and compared with the draw at natural size the webview gave, then resized to every cook
//! size it was drawn at and compared with that draw. Width and height exactly; pixels by the
//! mean channel difference and the share of pixels off by more than 16 of 255. The renders for a
//! person to judge are `just image-parity`.
//!
//! No GPU is involved, so this runs everywhere, CI included, and never skips.

mod common;

use common::{diff, Diff};
use oblique_image::{decode, resize};

/// What a picture may differ by from today's, checked on every recorded source and size: the mean
/// channel difference (out of 255) and the share of pixels with a channel off by more than 16.
/// Set from the first run (2026-12-01, Apple M5 Pro, 6 documents, 39 sources, 76 cook sizes; `cmyk.jpg` dropped after) with
/// about twice what was seen, and written here so a change that moves a number has to say so.
///
/// What was seen (the worst picture of each kind: mean, share over 16, largest difference):
///
/// | | natural size | resized |
/// |---|---|---|
/// | PNG | 0.25, 0.11%, 64 (16-bit grey with alpha) | 2.3, 3.1%, 255 (grey with alpha, at 1/2) |
/// | JPEG | 0.86, 0.49%, 43 (progressive) | 0.53, 0.05%, 24 |
/// | JPEG, saturated patches | 2.1, 9.0%, 156 (`p3.jpg`) | 2.3, 12%, 88 |
/// | PNG, alpha 1 to 32 | 0, 0%, 0 | 2.5, 12%, 255 (`low-alpha.png`) |
///
/// **What the residue is.**
///
/// - *JPEG chroma.* The webview replicates each chroma sample over its 2 x 2 block; the decoder
///   here (zune-jpeg, through the `image` crate) interpolates between them. Away from an edge
///   that is a level or two; at a hard colour edge the pixel next to it takes some of its
///   neighbour's colour, which is the 26 to 43 maxima. `p3.jpg` is all such edges, between the
///   most saturated colours, and a profile conversion that clips amplifies them (156). A
///   photograph (`texture-srgb.jpg`) sits at 0.7. Nothing here can change it: neither `image`'s
///   JPEG decoders offers replicated chroma.
/// - *Near-transparent pixels.* Where alpha is under about 12 the colour it holds means nothing
///   (it is stored in 8 bits premultiplied), and the canvas rounds the averaged alpha its own
///   way: where this gives alpha 1 it gives 0, or the reverse, and the straight colour of such a
///   pixel is anything. Hence the 255 maxima on `grey-alpha.png`, `low-alpha.png` and the
///   rendered orbs. Whole pictures with alpha above that match exactly. A resize is bilinear on
///   the premultiplied bytes, rounded to nearest; how the canvas rounds the ties is not a single
///   rule (it rounds 4.5 up and 8.5 down), so this doesn't try.
/// - *Smooth grey.* An 8-bit grey PNG with a gradient (a depth map) comes back from the canvas
///   with +-1 to 3 of noise that isn't a function of the value, as if dithered: 0.2 mean, not
///   reproducible.
/// - *CMYK JPEG* is refused (`tests/decode.rs`), so it isn't here. ImageIO converts CMYK through
///   a profile Apple builds in, which pulls saturated colour in (a pure blue comes out
///   (55, 75, 131)); a naive conversion was at 10.8 mean, 69% over 16.
/// - *Profiles and gamma.* Colour-managed pictures (P3 and sRGB profiles, a grey profile, a PNG
///   profile, `gAMA` and `cHRM`) match to 1 or 2 levels.
struct Limit {
    mean: f64,
    over16: f64,
}

#[derive(Clone, Copy)]
enum Draw {
    Natural,
    Resized,
}

fn limit(path: &str, draw: Draw) -> Limit {
    let file = path.rsplit('/').next().unwrap_or(path);
    let (mean, over16) = match (file, draw) {
        ("p3.jpg", Draw::Natural) => (4.5, 0.20),
        ("p3.jpg", Draw::Resized) => (4.5, 0.25),
        ("low-alpha.png", Draw::Resized) => (5.0, 0.25),
        (f, Draw::Natural) if f.ends_with(".jpg") => (1.7, 0.01),
        (f, Draw::Resized) if f.ends_with(".jpg") => (1.1, 0.002),
        (_, Draw::Natural) => (0.5, 0.0025),
        (_, Draw::Resized) => (5.0, 0.08),
    };
    Limit { mean, over16 }
}

#[test]
fn every_recorded_source_and_size_matches_todays() {
    let names = common::names();
    assert!(!names.is_empty(), "no dumps in tests/parity/");
    eprintln!(
        "{:<16} {:<18} {:<8} {:>9} {:>8} {:>9} {:>4}",
        "dump", "source", "draw", "size", "mean", ">16 (%)", "max"
    );
    let mut failures = vec![];
    let (mut sources, mut sizes) = (0, 0);
    for name in &names {
        let dump = match common::load(name) {
            Ok(d) => d,
            Err(e) => {
                failures.push(e);
                continue;
            }
        };
        for (i, s) in dump.sources.iter().enumerate() {
            let bytes = std::fs::read(&s.file).unwrap();
            let got = match decode(&bytes) {
                Ok(g) => g,
                Err(e) => {
                    failures.push(format!("{name}/{}: {e}", s.path));
                    continue;
                }
            };
            let label = s.path.rsplit('/').next().unwrap_or(&s.path);
            // the size the document stored came from a decode in the app: the oriented size
            if let Some(ds) = s.document_size {
                if ds != (s.width, s.height) {
                    failures.push(format!(
                        "{name}/{}: the document stores {ds:?}, the webview's bitmap is {} x {}",
                        s.path, s.width, s.height
                    ));
                }
            }
            if (got.width, got.height) != (s.width, s.height) {
                failures.push(format!(
                    "{name}/{}: this is {} x {}, today's {} x {}",
                    s.path, got.width, got.height, s.width, s.height
                ));
                continue;
            }
            sources += 1;
            let check = |draw: Draw, d: &Diff, size: String, what: &str| -> Option<String> {
                eprintln!(
                    "{:<16} {:<18} {:<8} {:>9} {:>8.3} {:>9.3} {:>4}",
                    name,
                    label,
                    what,
                    size,
                    d.mean(),
                    d.over16() * 100.0,
                    d.max
                );
                let l = limit(&s.path, draw);
                (d.mean() > l.mean || d.over16() > l.over16).then(|| {
                    format!(
                        "{name}/{} {what} {}: mean {:.3} (limit {}), {:.3}% over 16 (limit {}%), max {}",
                        s.path,
                        size,
                        d.mean(),
                        l.mean,
                        d.over16() * 100.0,
                        l.over16 * 100.0,
                        d.max
                    )
                })
            };
            let d = diff(&got, &s.natural).unwrap();
            failures.extend(check(
                Draw::Natural,
                &d,
                format!("{}x{}", got.width, got.height),
                "natural",
            ));
            for r in dump.resizes.iter().filter(|r| r.source == i) {
                let small = resize(&got, r.width, r.height);
                match diff(&small, &r.expected) {
                    Ok(d) => failures.extend(check(
                        Draw::Resized,
                        &d,
                        format!("{}x{}", r.width, r.height),
                        "resized",
                    )),
                    Err(e) => failures.push(format!(
                        "{name}/{} at {}x{}: {e}",
                        s.path, r.width, r.height
                    )),
                }
                sizes += 1;
            }
        }
    }
    // a dump that lost a source or a cook size must not pass for a thin one
    assert!(
        sources >= 39 && sizes >= 76,
        "{sources} sources, {sizes} sizes"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
