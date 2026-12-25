//! Parity with today's compositor (Epic 29 story 2): every dump in `tests/parity/` composited at
//! WORKING and compared with the buffer the webview's Canvas 2D made of the same document.
//! Tolerance, not bytes (design/native-compositor.md, Limits): the mean channel difference and the
//! share of pixels off by more than 16 of 255. The renders for a person to judge are
//! `just render-parity`.

mod common;
#[path = "../../oblique-cook/tests/common/shrunk.rs"]
mod shrunk;

use std::time::Instant;

use common::dump::{self, Diff};
use oblique_render::Level;

/// What a fixture may differ by: the mean channel difference (out of 255) and the share of
/// pixels with a channel off by more than 16. Set from the first run (2026-11-29, Apple M5 Pro)
/// with room above what was seen, and written here so a change that moves a number has to say so.
///
/// - The window fixtures matched to the byte (mean 0.000, 0%; `layers-left` and `text-overflow`
///   are off by 1 in a few channels), rotated edge included, so they get a small margin for
///   another GPU's rounding.
/// - `render-parity` (the generated document) saw mean 0.242 and 0.599%. What is over 16 there
///   is nearly all the striped placeholder's antialiased stripe edges (Canvas's are a little
///   softer than one pixel wide) and the edges of the turned and squashed layers; a handful are
///   near-transparent pixels (alpha 1 or 2) whose straight colour is rounding noise.
struct Limit {
    mean: f64,
    over16: f64,
}

fn limit(name: &str) -> Limit {
    match name {
        "render-parity" => Limit {
            mean: 0.5,
            over16: 0.010,
        },
        _ => Limit {
            mean: 0.1,
            over16: 0.001,
        },
    }
}

#[test]
fn every_dump_matches_todays_compositor_within_its_limits() {
    let names = dump::names();
    assert!(!names.is_empty(), "no dumps in tests/parity/");
    let Some(mut renderer) = common::renderer() else {
        return;
    };
    eprintln!("renderer: {}", renderer.adapter());
    eprintln!(
        "{:<18} {:>9} {:>8} {:>10} {:>9} {:>5} {:>9}",
        "fixture", "buffer", "mean", ">16 (%)", ">16 pm(%)", "max", "composite"
    );
    let mut failures = vec![];
    for name in &names {
        let d = match dump::load(name) {
            Ok(d) => d,
            Err(e) => {
                failures.push(format!("{name}: {e}"));
                continue;
            }
        };
        // the first composite uploads the layers; time the second, as the app would
        let first = renderer.composite(&d.plan, &d.layers, Level::Working);
        let t = Instant::now();
        let got = renderer.composite(&d.plan, &d.layers, Level::Working);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let (Ok(first), Ok(got)) = (first, got) else {
            failures.push(format!("{name}: the composite failed"));
            continue;
        };
        assert_eq!(
            first, got,
            "{name}: a second composite differs from the first"
        );
        if (got.width, got.height) != (d.expected.width, d.expected.height) {
            failures.push(format!(
                "{name}: buffer is {} x {}, today's is {} x {}",
                got.width, got.height, d.expected.width, d.expected.height
            ));
            continue;
        }
        let Diff {
            mean,
            over16,
            over16_premultiplied,
            max,
        } = dump::diff_outside(
            &got,
            &d.expected,
            // the shrunk stripe layers of render-parity: see `shrunk.rs`
            &shrunk::shrunk_stripes(name, &d.plan, got.width, got.height),
        );
        eprintln!(
            "{:<18} {:>9} {:>8.3} {:>10.3} {:>9.3} {:>5} {:>7.1}ms",
            d.name,
            format!("{}x{}", got.width, got.height),
            mean,
            over16 * 100.0,
            over16_premultiplied * 100.0,
            max,
            ms
        );
        let l = limit(name);
        if mean > l.mean || over16 > l.over16 {
            failures.push(format!(
                "{name}: mean {mean:.3} (limit {}), {:.3}% over 16 (limit {}%)",
                l.mean,
                over16 * 100.0,
                l.over16 * 100.0
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// What the layers left out of the comparison above are now (`shrunk.rs`: Georg, 2026-12-22).
#[test]
fn the_shrunk_stripes_of_render_parity_are_their_averaged_tone() {
    let Some(mut renderer) = common::renderer() else {
        return;
    };
    let d = dump::load("render-parity").expect("the render-parity dump loads");
    let line = shrunk::pins_the_average(&mut renderer, &d.plan, &d.layers, Level::Working)
        .unwrap_or_else(|e| panic!("{e}"));
    eprintln!("{line}");
}
