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
/// Set (2026-12-01, Apple M5 Pro, 108 calls in five documents) with about twice what was seen, and
/// written here so a change that moves a number has to say so.
///
/// What was seen (worst call per kind and level: mean, share over 16, largest difference), with in
/// brackets what it was when `tiny-skia` filled the paths:
///
/// | | working | draft |
/// |---|---|---|
/// | vector | 0.15, 0.39%, 255 (0.31, 0.35%, 255) | 0.20, 0.38%, 255 (0.68, 0.54%, 255) |
/// | text | 0.11, 0.31%, 255 (0.51, 0.79%, 255) | 0.22, 0.79%, 255 (1.54, 3.17%, 255) |
/// | vector mask | 0.11, 0%, 12 (0.22, 0.02%, 47) | 0.47, 0.15%, 22 (2.84, 6.30%, 79) |
/// | pixel mask | 0.02, 0%, 3 (same) | 0.02, 0%, 3 (same) |
///
/// By document, pooled per kind and level: `text-overflow` text at draft went from 0.75 to 0.10
/// and at working from 0.15 to 0.03; `raster-parity` text at draft from 0.90 to 0.16, its vector
/// masks at draft from 1.24 to 0.28.
///
/// The fills are `zeno`'s exact-area coverage, as CoreGraphics computes it, with every curve cut
/// into lines within 0.01 px first (`zeno` alone cuts them coarsely and a glyph lost 1% of its
/// ink). Strokes are turned into outlines and filled, so a stroke under a pixel wide keeps its
/// ink: a 3 px text stroke at draft (0.375 px) has 0.97 of today's, where hairline mode gave
/// about 0.8.
///
/// What is left is the edge of every shape, and small: the two rasterisers still round a faint
/// edge pixel differently by a few levels. The 255 maxima are the straight colour of a pixel that
/// is almost transparent, where today's has alpha 1 to 20 and this gives none, or the reverse: a
/// colour that means nothing at that alpha. Layers whose edges fall on whole pixels (the white
/// boxes in `layers-left`) match to 1 level, and the pixel masks, which are a bilinear draw
/// `tiny-skia` still does and have no hard edge, to 3. The draft rows are looser because a raster
/// an eighth the size is nearly all edge.
/// Only one pooled number got worse against the `tiny-skia` fills: `layers-left` vectors at draft,
/// 0.000 to 0.001 (still within 1 level, on shapes that sit on whole pixels).
struct Limit {
    mean: f64,
    over16: f64,
}

fn limit(kind: Kind, level: &str) -> Limit {
    let draft = level == "draft";
    let (mean, over16) = match (kind, draft) {
        (Kind::Vector, false) => (0.3, 0.008),
        (Kind::Vector, true) => (0.4, 0.008),
        (Kind::Text, false) => (0.25, 0.007),
        (Kind::Text, true) => (0.45, 0.016),
        (Kind::VectorMask, false) => (0.25, 0.001),
        (Kind::VectorMask, true) => (1.0, 0.004),
        (Kind::PixelMask, _) => (0.05, 0.001),
    };
    Limit { mean, over16 }
}

#[test]
fn every_recorded_call_matches_todays_rasteriser_within_its_limits() {
    let names = common::names();
    assert!(!names.is_empty(), "no dumps in tests/parity/");
    eprintln!(
        "{:<18} {:<12} {:<8} {:>6} {:>8} {:>10} {:>5}",
        "fixture", "kind", "level", "calls", "mean", ">16 (%)", "max"
    );
    let mut failures = vec![];
    let mut seen: BTreeMap<Kind, usize> = BTreeMap::new();
    // the worst call of each kind at each level, for the table in the limits' doc comment
    let mut worst: BTreeMap<(Kind, &str), (f64, f64, u8)> = BTreeMap::new();
    for name in &names {
        let calls = match common::load(name) {
            Ok(c) => c,
            Err(e) => {
                failures.push(e);
                continue;
            }
        };
        let mut pooled: BTreeMap<(Kind, &str), (usize, Diff)> = BTreeMap::new();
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
            let w = worst.entry((call.kind, call.level())).or_default();
            w.0 = w.0.max(d.mean());
            w.1 = w.1.max(d.over16() * 100.0);
            w.2 = w.2.max(d.max);
            let e = pooled.entry((call.kind, call.level())).or_default();
            e.0 += 1;
            e.1.add(&d);
        }
        for ((kind, level), (n, d)) in pooled {
            eprintln!(
                "{:<18} {:<12} {:<8} {:>6} {:>8.3} {:>10.3} {:>5}",
                name,
                kind.label(),
                level,
                n,
                d.mean(),
                d.over16() * 100.0,
                d.max
            );
        }
    }
    eprintln!("worst call per kind and level (mean, % over 16, max):");
    for ((kind, level), (mean, over16, max)) in &worst {
        eprintln!(
            "  {:<12} {:<8} {mean:.2}, {over16:.2}%, {max}",
            kind.label(),
            level
        );
    }
    // a dump that lost a kind of call (a recorder that missed a cook) must not pass for a thin one
    for kind in [Kind::Vector, Kind::Text, Kind::VectorMask, Kind::PixelMask] {
        if seen.get(&kind).copied().unwrap_or(0) == 0 {
            failures.push(format!("no {} call in any dump", kind.label()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
