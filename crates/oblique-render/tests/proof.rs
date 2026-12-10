//! The proof sheet's layout and painter (Epic 29 story 7b), no GPU, so CI runs all of it:
//!
//! 1. **Layout, exact.** `proof_layout` against `proof-<set>.layout.json` recorded from today's
//!    `proofLayout` (floats within 1e-9), for three documents and seven sets of options.
//! 2. **The TypeScript's cases,** ported one for one from `proofSheet.test.ts`, with the one case a
//!    half value adds: `js_round`, which is `Math.round`, not `f64::round`.
//! 3. **The painter, on a synthetic work image.**
//! 4. **Against today's sheet.** The recorded composite (`export.png`) painted as the app now does
//!    and decoded against the recorded `proof-<set>.png`. The work region, the patches and the paper
//!    outside the marks are held **exactly**; the marks, which are anti-aliased arcs and differ
//!    between Canvas and `tiny-skia`, by tolerance inside their bounding boxes.
//!
//! The proof sheets were written once by the TypeScript this replaces (`paintProof`,
//! `proofLayout`), which is gone from the app: the files are the pinned baseline.
#![allow(dead_code)]

#[path = "../../oblique-cook/tests/common/dump.rs"]
mod dump;

use std::path::PathBuf;

use oblique_render::proof::{
    js_round, mark_bounds, overlaps, patch_colour, tint_steps, Ink, Mark, ProofRect,
};
use oblique_render::{
    default_proof_margin, paint_proof, proof_layout, ProofBarEdge, ProofError, ProofLayout,
    ProofOptions, ProofPaper, ProofSteps, Rgba8,
};
use serde_json::Value;

const DOCUMENTS: [&str; 3] = ["levels-curve", "text-overflow", "render-parity"];

fn base() -> ProofOptions {
    ProofOptions {
        margin: Some(40),
        paper: ProofPaper::White,
        marks: true,
        edge_marks: false,
        bars: true,
        steps: ProofSteps::FIVE,
        bar_edge: ProofBarEdge::Bottom,
    }
}

fn steps(n: u8) -> ProofSteps {
    ProofSteps::try_from(n).unwrap()
}

// ------------------------------------------------------------------ 1. the recorded layouts

struct Recorded {
    document: String,
    set: String,
    options: ProofOptions,
    layout: Value,
    sheet: PathBuf,
    export: PathBuf,
}

fn recorded() -> Vec<Recorded> {
    let mut all = vec![];
    for name in DOCUMENTS {
        let dir = dump::parity_dir().join(name);
        let meta: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json")).unwrap()).unwrap();
        for p in meta["proofs"].as_array().expect("the proofs were recorded") {
            all.push(Recorded {
                document: name.to_string(),
                set: p["set"].as_str().unwrap().to_string(),
                options: serde_json::from_value(p["options"].clone())
                    .unwrap_or_else(|e| panic!("{name}: the options: {e}")),
                layout: serde_json::from_str(
                    &std::fs::read_to_string(dir.join(p["layout"].as_str().unwrap())).unwrap(),
                )
                .unwrap(),
                sheet: dir.join(p["png"].as_str().unwrap()),
                export: dir.join(meta["export"].as_str().unwrap()),
            });
        }
    }
    all
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("{v} isn't a number"))
}

fn close(got: f64, want: &Value, what: &str) -> Result<(), String> {
    if (got - num(want)).abs() > 1e-9 {
        return Err(format!("{what}: {got}, recorded {want}"));
    }
    Ok(())
}

fn same_layout(got: &ProofLayout, want: &Value) -> Result<(), String> {
    close(f64::from(got.width), &want["width"], "width")?;
    close(f64::from(got.height), &want["height"], "height")?;
    for (k, v) in [
        ("x", got.work.x),
        ("y", got.work.y),
        ("w", got.work.w),
        ("h", got.work.h),
    ] {
        close(v, &want["work"][k], &format!("work.{k}"))?;
    }
    let marks = want["marks"].as_array().unwrap();
    if got.marks.len() != marks.len() {
        return Err(format!(
            "{} marks, recorded {}",
            got.marks.len(),
            marks.len()
        ));
    }
    for (i, (m, w)) in got.marks.iter().zip(marks).enumerate() {
        for (k, v) in [
            ("cx", m.cx),
            ("cy", m.cy),
            ("r", m.r),
            ("arm", m.arm),
            ("lineWidth", m.line_width),
        ] {
            close(v, &w[k], &format!("mark {i} {k}"))?;
        }
    }
    let patches = want["patches"].as_array().unwrap();
    if got.patches.len() != patches.len() {
        return Err(format!(
            "{} patches, recorded {}",
            got.patches.len(),
            patches.len()
        ));
    }
    for (i, (p, w)) in got.patches.iter().zip(patches).enumerate() {
        for (k, v) in [
            ("x", p.x),
            ("y", p.y),
            ("w", p.w),
            ("h", p.h),
            ("tint", p.tint),
        ] {
            close(v, &w[k], &format!("patch {i} {k}"))?;
        }
        let ink = serde_json::to_value(p.ink).unwrap();
        if ink != w["ink"] || p.css() != w["colour"].as_str().unwrap() {
            return Err(format!("patch {i}: {ink} {}, recorded {w}", p.css()));
        }
    }
    Ok(())
}

fn doc_size(r: &Recorded) -> (u32, u32) {
    let export = dump::read_png(&r.export).unwrap();
    (export.width, export.height)
}

#[test]
fn every_recorded_layout_is_what_proof_layout_gives() {
    let all = recorded();
    assert_eq!(
        all.len(),
        DOCUMENTS.len() * 7,
        "three documents, seven sets"
    );
    let mut failures = vec![];
    for r in &all {
        let (w, h) = doc_size(r);
        match proof_layout(w, h, &r.options) {
            Ok(layout) => {
                if let Err(e) = same_layout(&layout, &r.layout) {
                    failures.push(format!("{} {}: {e}", r.document, r.set));
                }
            }
            Err(e) => failures.push(format!("{} {}: {e}", r.document, r.set)),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ------------------------------------------------------------------ 2. proofSheet.test.ts

#[test]
fn the_default_margin_is_eight_percent_of_the_short_edge_rounded() {
    // the same four pairs as `proofSheet.test.ts`'s `defaultProofMargin`
    assert_eq!(default_proof_margin(1000, 600), 48);
    assert_eq!(default_proof_margin(333, 900), 27);
    assert_eq!(default_proof_margin(200, 100), 8);
    assert_eq!(default_proof_margin(1280, 960), 77);
    // and a missing margin is that, in the layout
    let none = ProofOptions {
        margin: None,
        ..base()
    };
    let l = proof_layout(200, 100, &none).unwrap();
    assert_eq!((l.width, l.height), (216, 116));
}

#[test]
fn js_round_is_math_round_not_f64_round() {
    // halves go up, including below zero, where `f64::round` goes away from zero
    assert_eq!(js_round(0.5), 1.0);
    assert_eq!(js_round(2.5), 3.0);
    assert_eq!(js_round(-0.5), 0.0);
    assert_eq!(js_round(-1.5), -1.0);
    assert_eq!(js_round(-2.5), -2.0);
    assert_eq!((-2.5f64).round(), -3.0, "what Rust's round would have said");
    assert_eq!(js_round(1.4999999999999998), 1.0);
    assert_eq!(js_round(27.44), 27.0);
}

#[test]
fn tints_are_spaced_evenly_and_inks_have_their_screen_colours() {
    let close_to = |got: Vec<f64>, want: &[f64]| {
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(want) {
            assert!((g - w).abs() < 1e-10, "{g} vs {w}");
        }
    };
    close_to(tint_steps(5), &[1.0, 0.8, 0.6, 0.4, 0.2]);
    close_to(tint_steps(3), &[1.0, 2.0 / 3.0, 1.0 / 3.0]);

    assert_eq!(patch_colour(Ink::C, 1.0), [0, 255, 255]);
    assert_eq!(patch_colour(Ink::M, 1.0), [255, 0, 255]);
    assert_eq!(patch_colour(Ink::Y, 1.0), [255, 255, 0]);
    assert_eq!(patch_colour(Ink::K, 1.0), [0, 0, 0]);
    assert_eq!(patch_colour(Ink::Grey, 0.5), [128, 128, 128]);
}

#[test]
fn the_sheet_is_the_document_plus_twice_the_margin_with_the_work_at_the_margin() {
    let l = proof_layout(300, 200, &base()).unwrap();
    assert_eq!((l.width, l.height), (380, 280));
    assert_eq!(
        l.work,
        ProofRect {
            x: 40.0,
            y: 40.0,
            w: 300.0,
            h: 200.0
        }
    );
}

#[test]
fn the_patches_are_cmyk_runs_then_a_grey_one() {
    let l = proof_layout(
        2000,
        1000,
        &ProofOptions {
            steps: steps(3),
            ..base()
        },
    )
    .unwrap();
    let want: Vec<Ink> = [Ink::C, Ink::M, Ink::Y, Ink::K]
        .into_iter()
        .flat_map(|i| [i; 3])
        .chain([Ink::Grey])
        .collect();
    assert_eq!(l.patches.iter().map(|p| p.ink).collect::<Vec<_>>(), want);
    assert_eq!(l.patches[0].tint, 1.0);
    assert_eq!((l.patches[0].w, l.patches[0].h), (20.0, 20.0)); // margin x 0.5
}

#[test]
fn four_corner_marks_and_the_edge_centres_when_asked_with_the_spec_radius_and_stroke() {
    let corners = proof_layout(
        2000,
        1000,
        &ProofOptions {
            margin: Some(120),
            bars: false,
            ..base()
        },
    )
    .unwrap();
    assert_eq!(corners.marks.len(), 4);
    let m = corners.marks[0];
    assert_eq!((m.cx, m.cy, m.r, m.line_width), (60.0, 60.0, 30.0, 1.0));
    let edges = proof_layout(
        2000,
        1000,
        &ProofOptions {
            margin: Some(120),
            bars: false,
            edge_marks: true,
            ..base()
        },
    )
    .unwrap();
    assert_eq!(edges.marks.len(), 8);
}

#[test]
fn nothing_is_drawn_when_marks_and_bars_are_off() {
    let l = proof_layout(
        300,
        200,
        &ProofOptions {
            marks: false,
            bars: false,
            ..base()
        },
    )
    .unwrap();
    assert!(l.marks.is_empty() && l.patches.is_empty());
}

#[test]
fn the_edge_centre_mark_that_would_sit_on_the_colour_bar_is_dropped() {
    let l = proof_layout(
        2000,
        1000,
        &ProofOptions {
            edge_marks: true,
            bar_edge: ProofBarEdge::Bottom,
            ..base()
        },
    )
    .unwrap();
    assert_eq!(l.marks.len(), 7);
    let (w, h) = (f64::from(l.width), f64::from(l.height));
    assert!(!l.marks.iter().any(|m| m.cy == h - 20.0 && m.cx == w / 2.0));
}

#[test]
fn the_patches_shrink_to_fit_when_the_strip_would_be_longer_than_the_edge() {
    let l = proof_layout(
        200,
        200,
        &ProofOptions {
            margin: Some(40),
            steps: steps(7),
            ..base()
        },
    )
    .unwrap(); // 29 patches
    assert_eq!(l.patches.len(), 29);
    let side = l.patches[0].w;
    assert!(side < 20.0);
    assert!(l.patches[28].x + side <= 40.0 + 200.0);
}

#[test]
fn every_mark_and_patch_stays_out_of_the_work_area_and_inside_the_sheet() {
    for steps_n in [3u8, 5, 7] {
        for bar_edge in [ProofBarEdge::Bottom, ProofBarEdge::Right] {
            for edge_marks in [false, true] {
                for (w, h, margin) in [
                    (600, 400, 32),
                    (1200, 300, 96),
                    (100, 80, 8),
                    (4000, 3000, 240),
                ] {
                    let what = format!(
                        "{steps_n} steps, {bar_edge:?}, edge marks {edge_marks}, {w}x{h} m{margin}"
                    );
                    let l = proof_layout(
                        w,
                        h,
                        &ProofOptions {
                            margin: Some(margin),
                            steps: steps(steps_n),
                            bar_edge,
                            edge_marks,
                            ..base()
                        },
                    )
                    .unwrap_or_else(|e| panic!("{what}: {e}"));
                    assert!(!l.marks.is_empty(), "{what}");
                    let (sw, sh) = (f64::from(l.width), f64::from(l.height));
                    for m in &l.marks {
                        let b = mark_bounds(m);
                        assert!(!overlaps(&b, &l.work), "{what}");
                        assert!(b.x >= -1e-9 && b.y >= -1e-9, "{what}");
                        assert!(b.x + b.w <= sw + 1e-9 && b.y + b.h <= sh + 1e-9, "{what}");
                    }
                    assert_eq!(l.patches.len(), 4 * usize::from(steps_n) + 1, "{what}");
                    for p in &l.patches {
                        let r = ProofRect {
                            x: p.x,
                            y: p.y,
                            w: p.w,
                            h: p.h,
                        };
                        assert!(!overlaps(&r, &l.work), "{what}");
                        assert!(p.x >= 0.0 && p.y >= 0.0, "{what}");
                        assert!(p.x + p.w <= sw && p.y + p.h <= sh, "{what}");
                    }
                }
            }
        }
    }
}

#[test]
fn touching_the_work_is_not_overlapping_it_and_the_overlap_error_has_the_typescripts_words() {
    let work = ProofRect {
        x: 10.0,
        y: 10.0,
        w: 10.0,
        h: 10.0,
    };
    let beside = ProofRect {
        x: 20.0,
        y: 10.0,
        w: 5.0,
        h: 10.0,
    };
    let across = ProofRect { x: 19.0, ..beside };
    assert!(!overlaps(&beside, &work));
    assert!(overlaps(&across, &work));
    // a mark's box is the arm tip plus half the stroke
    let m = Mark {
        cx: 5.0,
        cy: 5.0,
        r: 2.0,
        arm: 3.0,
        line_width: 2.0,
    };
    assert_eq!(
        mark_bounds(&m),
        ProofRect {
            x: 1.0,
            y: 1.0,
            w: 8.0,
            h: 8.0
        }
    );
    // the clamps make an overlap unreachable through `proof_layout` (the test above holds them to
    // it); the error is kept as the TypeScript threw it
    assert_eq!(
        ProofError::Overlap("proof mark overlaps the work area").to_string(),
        "proof mark overlaps the work area"
    );
}

#[test]
fn only_three_five_or_seven_steps_are_a_request() {
    for n in [3, 5, 7] {
        assert_eq!(ProofSteps::try_from(n).unwrap().get(), n);
    }
    for n in [0, 1, 4, 6, 9] {
        assert!(ProofSteps::try_from(n).is_err(), "{n}");
    }
    let refused = serde_json::from_value::<ProofOptions>(serde_json::json!({
        "margin": null, "steps": 4
    }))
    .unwrap_err();
    assert!(refused.to_string().contains("3, 5 or 7"), "{refused}");
}

#[test]
fn a_request_missing_fields_takes_the_dialogs_defaults() {
    let o: ProofOptions = serde_json::from_value(serde_json::json!({"margin": null})).unwrap();
    assert_eq!(o, ProofOptions::default());
    let o: ProofOptions = serde_json::from_value(serde_json::json!({
        "margin": 12, "paper": "transparent", "marks": false, "edgeMarks": true,
        "bars": false, "steps": 7, "barEdge": "right"
    }))
    .unwrap();
    assert_eq!(
        o,
        ProofOptions {
            margin: Some(12),
            paper: ProofPaper::Transparent,
            marks: false,
            edge_marks: true,
            bars: false,
            steps: steps(7),
            bar_edge: ProofBarEdge::Right,
        }
    );
}

// ------------------------------------------------------------------ 3. the painter

/// A work image with a different colour at every pixel, some of it translucent.
fn work(w: u32, h: u32) -> Rgba8 {
    let mut data = vec![];
    for y in 0..h {
        for x in 0..w {
            data.extend([
                (x * 7 % 251) as u8,
                (y * 11 % 251) as u8,
                ((x + y) * 3 % 251) as u8,
                if (x + y) % 5 == 0 { 100 } else { 255 },
            ]);
        }
    }
    Rgba8 {
        width: w,
        height: h,
        data,
    }
}

fn px(img: &Rgba8, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * img.width + x) * 4) as usize;
    img.data[at..at + 4].try_into().unwrap()
}

fn inside(r: &ProofRect, x: u32, y: u32) -> bool {
    let (x, y) = (f64::from(x), f64::from(y));
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// Whether pixel (`x`, `y`) touches any mark's bounding box: a pixel the box only grazes counts,
/// since that is where an anti-aliased edge puts its last coverage.
fn near_a_mark(l: &ProofLayout, x: u32, y: u32) -> bool {
    l.marks.iter().any(|m| {
        let b = mark_bounds(m);
        let (x, y) = (f64::from(x), f64::from(y));
        x + 1.0 > b.x && x < b.x + b.w && y + 1.0 > b.y && y < b.y + b.h
    })
}

#[test]
fn the_work_is_copied_once_at_native_size_byte_for_byte() {
    let w = work(300, 200);
    for paper in [ProofPaper::White, ProofPaper::Transparent] {
        let opts = ProofOptions { paper, ..base() };
        let l = proof_layout(300, 200, &opts).unwrap();
        let sheet = paint_proof(&w, &l, &opts);
        assert_eq!((sheet.width, sheet.height), (380, 280));
        for y in 0..200 {
            for x in 0..300 {
                assert_eq!(
                    px(&sheet, 40 + x, 40 + y),
                    px(&w, x, y),
                    "{paper:?} at {x},{y}"
                );
            }
        }
    }
}

#[test]
fn white_paper_fills_the_margin_only() {
    let w = work(300, 200);
    let opts = ProofOptions {
        marks: false,
        bars: false,
        ..base()
    };
    let l = proof_layout(300, 200, &opts).unwrap();
    let sheet = paint_proof(&w, &l, &opts);
    let mut paper = 0;
    for y in 0..sheet.height {
        for x in 0..sheet.width {
            if inside(&l.work, x, y) {
                continue;
            }
            assert_eq!(px(&sheet, x, y), [255, 255, 255, 255], "{x},{y}");
            paper += 1;
        }
    }
    assert_eq!(paper, 380 * 280 - 300 * 200);
}

#[test]
fn transparent_paper_leaves_the_margin_at_alpha_zero_away_from_the_chrome() {
    let w = work(300, 200);
    let opts = ProofOptions {
        paper: ProofPaper::Transparent,
        ..base()
    };
    let l = proof_layout(300, 200, &opts).unwrap();
    let sheet = paint_proof(&w, &l, &opts);
    let on_patch = |x: u32, y: u32| {
        l.patches.iter().any(|p| {
            inside(
                &ProofRect {
                    x: p.x,
                    y: p.y,
                    w: p.w,
                    h: p.h,
                },
                x,
                y,
            )
        })
    };
    let mut bare = 0;
    for y in 0..sheet.height {
        for x in 0..sheet.width {
            if inside(&l.work, x, y) || on_patch(x, y) || near_a_mark(&l, x, y) {
                continue;
            }
            assert_eq!(px(&sheet, x, y), [0, 0, 0, 0], "{x},{y}");
            bare += 1;
        }
    }
    assert!(bare > 1000);
}

#[test]
fn the_patches_are_the_exact_integer_rects_in_their_colours() {
    let w = work(300, 200);
    for paper in [ProofPaper::White, ProofPaper::Transparent] {
        let opts = ProofOptions { paper, ..base() };
        let l = proof_layout(300, 200, &opts).unwrap();
        let sheet = paint_proof(&w, &l, &opts);
        assert_eq!(l.patches.len(), 21);
        for p in &l.patches {
            assert_eq!(p.x.fract() + p.y.fract() + p.w.fract() + p.h.fract(), 0.0);
            let [r, g, b] = p.colour;
            for y in p.y as u32..(p.y + p.h) as u32 {
                for x in p.x as u32..(p.x + p.w) as u32 {
                    assert_eq!(px(&sheet, x, y), [r, g, b, 255], "{:?} at {x},{y}", p.ink);
                }
            }
        }
    }
}

#[test]
fn each_mark_is_black_with_its_centre_crossing_and_the_circle_drawn() {
    let w = work(300, 200);
    let opts = ProofOptions {
        bars: false,
        ..base()
    };
    let l = proof_layout(300, 200, &opts).unwrap();
    let sheet = paint_proof(&w, &l, &opts);
    assert_eq!(l.marks.len(), 4);
    for m in &l.marks {
        // on the crosshair's arm, past the circle: black on white (alpha 255 at the line's pixel)
        let (cx, cy) = (m.cx as u32, m.cy as u32);
        let on_arm = px(&sheet, cx, cy - (m.r + (m.arm - m.r) / 2.0) as u32);
        assert!(on_arm[0] < 200 && on_arm[3] == 255, "{on_arm:?}");
        // on the circle, a little below its right-hand point: dark too (the stroke is centred on
        // x = cx + sqrt(r^2 - 3^2), about half a pixel inside `cx + r`)
        let on_circle = px(&sheet, cx + m.r as u32 - 1, cy + 3);
        assert!(on_circle[0] < 255, "{on_circle:?}");
        // between the arms and off the circle, still paper
        assert_eq!(px(&sheet, cx + 2, cy + 2), [255, 255, 255, 255]);
    }
    // and the marks never reached the work
    for y in 0..200 {
        for x in 0..300 {
            assert_eq!(px(&sheet, 40 + x, 40 + y), px(&w, x, y));
        }
    }
}

// ------------------------------------------------------------------ 4. against today's sheets

/// How far two sheets are from each other inside the marks' bounding boxes (clipped to the margin):
/// the mean channel difference (premultiplied, out of 255, alpha included) and the share of
/// pixels with a channel off by more than 16, over the pixels there. Where there is no alpha there
/// is no colour to compare.
struct Diff {
    mean: f64,
    over16: f64,
    max: u8,
    pixels: usize,
}

fn marks_diff(l: &ProofLayout, got: &Rgba8, want: &Rgba8) -> Diff {
    let (mut sum, mut over16, mut max, mut pixels) = (0u64, 0usize, 0u8, 0usize);
    let pm = |p: [u8; 4]| [0, 1, 2].map(|c| (u32::from(p[c]) * u32::from(p[3]) + 127) / 255);
    for y in 0..got.height {
        for x in 0..got.width {
            if inside(&l.work, x, y) || !near_a_mark(l, x, y) {
                continue;
            }
            pixels += 1;
            let (a, b) = (px(got, x, y), px(want, x, y));
            let (pa, pb) = (pm(a), pm(b));
            let mut worst = a[3].abs_diff(b[3]);
            sum += u64::from(worst);
            for c in 0..3 {
                let d = pa[c].abs_diff(pb[c]) as u8;
                worst = worst.max(d);
                sum += u64::from(d);
            }
            max = max.max(worst);
            if worst > 16 {
                over16 += 1;
            }
        }
    }
    Diff {
        mean: sum as f64 / (pixels.max(1) * 4) as f64,
        over16: over16 as f64 / pixels.max(1) as f64,
        max,
        pixels,
    }
}

/// What the marks may differ by from Canvas's, written from the first run (2026-12-11, Apple M5
/// Pro) with room above what was seen: at most mean 6.0 and 19.8% over 16 (`render-parity`, whose
/// 13 px marks are the smallest of the normal sets), and mean 26.3 and 66.7% on `tight`. Both are anti-aliased strokes of the same circle and
/// crosshair: the crosshair's arms match to a unit or two (`tiny-skia` splits a one-pixel line's
/// coverage 127/128 where Canvas gives 127/127), and the residue is the circle's edge, where the two
/// rasterisers cover a curve's pixels differently by up to about 100 of 255. A margin of 6 px
/// makes a mark about 4 px across, nearly all edge, so `tight` gets its own.
fn marks_limit(set: &str) -> (f64, f64) {
    match set {
        "tight" => (32.0, 0.75),
        _ => (8.0, 0.25),
    }
}

/// `marks_limit` is meaningful only if marks that weren't drawn at all would fail it: ours must be
/// closer to Canvas's than a sheet with no marks is, by at least this factor.
const BETTER_THAN_NO_MARKS: f64 = 3.0;

#[test]
fn every_recorded_sheet_matches_work_patches_and_paper_exactly_and_the_marks_within_limits() {
    let mut failures = vec![];
    eprintln!(
        "{:<14} {:<16} {:>10} {:>8} {:>8} {:>9} {:>5} {:>11}",
        "document", "set", "sheet", "marks px", "mean", ">16 (%)", "max", "no marks"
    );
    for r in recorded() {
        let name = format!("{} {}", r.document, r.set);
        let work = dump::read_png(&r.export).unwrap();
        let want = dump::read_png(&r.sheet).unwrap();
        let l = proof_layout(work.width, work.height, &r.options).unwrap();
        let sheet = paint_proof(&work, &l, &r.options);
        if (sheet.width, sheet.height) != (want.width, want.height) {
            failures.push(format!("{name}: sheet {}x{}", sheet.width, sheet.height));
            continue;
        }

        // everything outside the marks' boxes: exactly the recorded pixels
        let (mut bad, mut in_work, mut on_patch) = (0, 0, 0);
        for y in 0..sheet.height {
            for x in 0..sheet.width {
                if near_a_mark(&l, x, y) && !inside(&l.work, x, y) {
                    continue;
                }
                if px(&sheet, x, y) != px(&want, x, y) {
                    bad += 1;
                    in_work += usize::from(inside(&l.work, x, y));
                    on_patch += usize::from(l.patches.iter().any(|p| {
                        inside(
                            &ProofRect {
                                x: p.x,
                                y: p.y,
                                w: p.w,
                                h: p.h,
                            },
                            x,
                            y,
                        )
                    }));
                }
            }
        }
        if bad > 0 {
            failures.push(format!(
                "{name}: {bad} pixels outside the marks differ ({in_work} in the work, {on_patch} in the patches)"
            ));
        }

        // the marks: by tolerance, and visibly better than none
        let d = marks_diff(&l, &sheet, &want);
        let none = ProofOptions {
            marks: false,
            edge_marks: false,
            ..r.options.clone()
        };
        let none_sheet = paint_proof(
            &work,
            &proof_layout(work.width, work.height, &none).unwrap(),
            &none,
        );
        let n = marks_diff(&l, &none_sheet, &want);
        eprintln!(
            "{:<14} {:<16} {:>10} {:>8} {:>8.3} {:>9.3} {:>5} {:>11.3}",
            r.document,
            r.set,
            format!("{}x{}", sheet.width, sheet.height),
            d.pixels,
            d.mean,
            d.over16 * 100.0,
            d.max,
            n.mean
        );
        let (mean_limit, over16_limit) = marks_limit(&r.set);
        if d.mean > mean_limit || d.over16 > over16_limit {
            failures.push(format!(
                "{name}: marks mean {:.3} (limit {mean_limit}), {:.3}% over 16 (limit {}%)",
                d.mean,
                d.over16 * 100.0,
                over16_limit * 100.0
            ));
        }
        if d.pixels > 0 && d.mean * BETTER_THAN_NO_MARKS > n.mean {
            failures.push(format!(
                "{name}: the marks are {:.3} from Canvas's, a sheet with none is {:.3}",
                d.mean, n.mean
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
