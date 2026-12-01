//! Parity with today's rasterisers (Epic 29 story 3): every call the cook made of the four
//! injected rasterisers while a document cooked in the app (`tests/parity/<name>/`, written by
//! `just render-parity-dump`), replayed through this crate and compared with the bytes Canvas 2D
//! gave. Tolerance, not bytes: the mean channel difference and the share of pixels off by more
//! than 16 of 255. The renders for a person to judge are `just raster-parity`.
//!
//! No GPU is involved, so this runs everywhere, CI included, and never skips.

mod common;

use std::collections::BTreeMap;

use common::{diff, Diff, Kind};

/// What a kind of call may differ by at one level, checked on every recorded call: the mean
/// channel difference (out of 255) and the share of pixels with a channel off by more than 16.
/// Set from the first run (2026-12-01, Apple M5 Pro, 108 calls in five documents) with about
/// twice what was seen, and written here so a change that moves a number has to say so.
///
/// What was seen (worst call per kind and level: mean, share over 16, largest difference):
///
/// | | working | draft |
/// |---|---|---|
/// | vector | 0.31, 0.35%, 255 | 0.68, 0.54%, 255 |
/// | text | 0.51, 0.79%, 255 | 1.54, 3.17%, 255 |
/// | vector mask | 0.22, 0.02%, 47 | 2.84, 6.30%, 79 |
/// | pixel mask | 0.02, 0%, 3 | 0.02, 0%, 3 |
///
/// The residue is the edge of every shape, and nothing else. `tiny-skia` and CoreGraphics cover
/// an edge pixel a little differently, so where today's gives a faint coverage (alpha 1 to 20)
/// this gives none, or the reverse; those pixels have a colour that means nothing at that alpha,
/// which is what the 255 maxima are (the straight colour of a pixel that is almost transparent).
/// Layers whose edges fall on whole pixels (the white boxes in `layers-left`) match to 1 level,
/// and the pixel masks, which have no hard edge, to 3. The draft rows are looser because a raster
/// an eighth the size is nearly all edge: a glyph stroke is under a pixel wide, so a small
/// difference in how thin coverage rounds shows as a large share of the pixels. The vector masks
/// are worst there (a text-shaped mask, 45 x 30, its feather under the 0.5 px that turns it on).
struct Limit {
    mean: f64,
    over16: f64,
}

fn limit(kind: Kind, level: &str) -> Limit {
    let draft = level == "draft";
    let (mean, over16) = match (kind, draft) {
        (Kind::Vector, false) => (0.6, 0.008),
        (Kind::Vector, true) => (1.2, 0.012),
        (Kind::Text, false) => (1.0, 0.015),
        (Kind::Text, true) => (2.5, 0.05),
        (Kind::VectorMask, false) => (0.5, 0.001),
        (Kind::VectorMask, true) => (4.0, 0.10),
        (Kind::PixelMask, _) => (0.1, 0.001),
    };
    Limit { mean, over16 }
}

#[test]
fn every_recorded_call_matches_todays_rasteriser_within_its_limits() {
    let names = common::names();
    assert!(!names.is_empty(), "no dumps in tests/parity/");
    eprintln!(
        "{:<18} {:<12} {:>6} {:>8} {:>10} {:>5}",
        "fixture", "kind", "calls", "mean", ">16 (%)", "max"
    );
    let mut failures = vec![];
    let mut seen: BTreeMap<Kind, usize> = BTreeMap::new();
    for name in &names {
        let calls = match common::load(name) {
            Ok(c) => c,
            Err(e) => {
                failures.push(e);
                continue;
            }
        };
        let mut pooled: BTreeMap<Kind, (usize, Diff)> = BTreeMap::new();
        for call in &calls {
            let got = match call.run() {
                Ok(g) => g,
                Err(e) => {
                    failures.push(e);
                    continue;
                }
            };
            let d = match diff(&got, &call.expected) {
                Ok(d) => d,
                Err(e) => {
                    failures.push(format!("{name}/{} ({}): {e}", call.id, call.kind.label()));
                    continue;
                }
            };
            let l = limit(call.kind, call.level());
            if d.mean() > l.mean || d.over16() > l.over16 {
                failures.push(format!(
                    "{name}/{} ({} at {}, {:?}): mean {:.3} (limit {}), {:.3}% over 16 (limit {}%), max {}",
                    call.id,
                    call.kind.label(),
                    call.level(),
                    got.size(),
                    d.mean(),
                    l.mean,
                    d.over16() * 100.0,
                    l.over16 * 100.0,
                    d.max
                ));
            }
            *seen.entry(call.kind).or_default() += 1;
            let e = pooled.entry(call.kind).or_default();
            e.0 += 1;
            e.1.add(&d);
        }
        for (kind, (n, d)) in pooled {
            eprintln!(
                "{:<18} {:<12} {:>6} {:>8.3} {:>10.3} {:>5}",
                name,
                kind.label(),
                n,
                d.mean(),
                d.over16() * 100.0,
                d.max
            );
        }
    }
    // a dump that lost a kind of call (a recorder that missed a cook) must not pass for a thin one
    for kind in [Kind::Vector, Kind::Text, Kind::VectorMask, Kind::PixelMask] {
        if seen.get(&kind).copied().unwrap_or(0) == 0 {
            failures.push(format!("no {} call in any dump", kind.label()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
