//! The proof sheet's chrome (Epic 29 story 7b; guidance `12-print-toolkit/registration-marks-and-
//! colour-bars.md`), a line-for-line port of `src/project/proofSheet.ts` so the window, story 9's
//! `--proof` and the tests draw one sheet. An export decoration, never scene content: the composited
//! work is copied once at native size into a margin carrying registration marks and colour-bar
//! patches, so the sheet's work region is the plain export's pixels, byte for byte.
//!
//! - [`proof_layout`]: pure arithmetic (canvas size, work rect, marks, patches), in `f64` as the
//!   TypeScript had it. **JavaScript's `Math.round` is `floor(x + 0.5)`**, not Rust's `f64::round`
//!   (they differ on half values below zero), so every rounding here is [`js_round`].
//! - [`paint_proof`]: paper in the margin strips only, the work, the patches as opaque integer
//!   rects, then the marks, stroked with `tiny-skia` (anti-aliased, butt caps) and blended in
//!   straight alpha. The marks are held to Canvas's by tolerance; the work, patches and paper are
//!   exact.
//!
//! Deterministic: no timestamps, no text. The caption (`proof-caption.md`) is later, and Rust-only:
//! [`ProofOptions`] puts `#[serde(default)]` on every field after `margin` so a field can be added
//! without breaking a request, and the chrome is painted as one list of drawables (patches, then
//! marks), where a caption's glyph fills would be a third kind.

use std::fmt;

use serde::{Deserialize, Serialize};
use tiny_skia::{LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::Rgba8;

/// What the margin is filled with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProofPaper {
    #[default]
    White,
    Transparent,
}

/// Which edge carries the colour bars.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProofBarEdge {
    #[default]
    Bottom,
    Right,
}

/// Steps per ink in the colour bars: 3, 5 or 7, and nothing else (a request for another is
/// refused when it is read, not drawn as something near).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct ProofSteps(u8);

impl ProofSteps {
    pub const THREE: ProofSteps = ProofSteps(3);
    pub const FIVE: ProofSteps = ProofSteps(5);
    pub const SEVEN: ProofSteps = ProofSteps(7);

    pub fn get(self) -> u8 {
        self.0
    }
}

impl Default for ProofSteps {
    fn default() -> ProofSteps {
        ProofSteps::FIVE
    }
}

impl TryFrom<u8> for ProofSteps {
    type Error = String;

    fn try_from(n: u8) -> Result<ProofSteps, String> {
        match n {
            3 | 5 | 7 => Ok(ProofSteps(n)),
            _ => Err(format!("the colour bars have 3, 5 or 7 steps, not {n}")),
        }
    }
}

impl From<ProofSteps> for u8 {
    fn from(s: ProofSteps) -> u8 {
        s.0
    }
}

fn yes() -> bool {
    true
}

/// What the Export Proof dialog asks for (`ProofDialogOptions` in the webview).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofOptions {
    /// Margin in px on every side; `None` is the default, [`default_proof_margin`].
    pub margin: Option<u32>,
    #[serde(default)]
    pub paper: ProofPaper,
    /// Registration marks at the four corners.
    #[serde(default = "yes")]
    pub marks: bool,
    /// Extra marks at the four edge centres.
    #[serde(default)]
    pub edge_marks: bool,
    #[serde(default = "yes")]
    pub bars: bool,
    #[serde(default)]
    pub steps: ProofSteps,
    #[serde(default)]
    pub bar_edge: ProofBarEdge,
}

impl Default for ProofOptions {
    /// The dialog's defaults (`DEFAULT_PROOF_OPTIONS`).
    fn default() -> ProofOptions {
        ProofOptions {
            margin: None,
            paper: ProofPaper::White,
            marks: true,
            edge_marks: false,
            bars: true,
            steps: ProofSteps::FIVE,
            bar_edge: ProofBarEdge::Bottom,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ProofRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A circle-and-crosshair registration mark, centred at (`cx`, `cy`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    pub cx: f64,
    pub cy: f64,
    /// Circle radius.
    pub r: f64,
    /// Half-length of each crosshair arm (the arms overshoot the circle).
    pub arm: f64,
    pub line_width: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Ink {
    C,
    M,
    Y,
    K,
    Grey,
}

/// One square colour-bar patch.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Patch {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub ink: Ink,
    /// Ink coverage, 0..1.
    pub tint: f64,
    /// The screen approximation of the tint ([`patch_colour`]).
    pub colour: [u8; 3],
}

impl Patch {
    /// The colour as the TypeScript wrote it, `rgb(r, g, b)`.
    pub fn css(&self) -> String {
        let [r, g, b] = self.colour;
        format!("rgb({r}, {g}, {b})")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProofLayout {
    pub width: u32,
    pub height: u32,
    pub work: ProofRect,
    pub marks: Vec<Mark>,
    pub patches: Vec<Patch>,
}

/// Why a sheet can't be laid out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProofError {
    /// A mark or patch would land on the work area: the margin is too small for it. The text is
    /// the TypeScript's.
    Overlap(&'static str),
    /// The sheet or the work isn't a size a picture can have.
    Size(String),
}

impl fmt::Display for ProofError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProofError::Overlap(what) => f.write_str(what),
            ProofError::Size(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ProofError {}

const MARK_ARM_OVERSHOOT: f64 = 1.3;
const GREY_TINT: f64 = 0.5;
/// Float slack: a mark clamped to exactly fill the margin touches the work rect, it doesn't
/// overlap it.
const EPSILON: f64 = 1e-9;

/// JavaScript's `Math.round`: halves go up, including below zero (`-0.5` is `-0`, `-1.5` is `-1`).
pub fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// Default margin: 8 % of the document's short edge, rounded. The dialog shows this number
/// before anything is exported, so `src/project/proofSheet.ts` has the same arithmetic; a test in
/// each language holds the same cases.
pub fn default_proof_margin(doc_w: u32, doc_h: u32) -> u32 {
    js_round(f64::from(doc_w.min(doc_h)) * 0.08) as u32
}

/// The ink tints for one bar group: evenly spaced from 100 % down to `100 / steps` %.
pub fn tint_steps(steps: u8) -> Vec<f64> {
    (0..steps)
        .map(|i| f64::from(steps - i) / f64::from(steps))
        .collect()
}

/// Screen approximation of an ink at coverage `k` (0..1).
pub fn patch_colour(ink: Ink, k: f64) -> [u8; 3] {
    let lift = js_round(255.0 * (1.0 - k)) as u8;
    match ink {
        Ink::C => [lift, 255, 255],
        Ink::M => [255, lift, 255],
        Ink::Y => [255, 255, lift],
        // black and 50 % grey
        Ink::K | Ink::Grey => [lift, lift, lift],
    }
}

pub fn overlaps(a: &ProofRect, b: &ProofRect) -> bool {
    a.x < b.x + b.w - EPSILON
        && b.x < a.x + a.w - EPSILON
        && a.y < b.y + b.h - EPSILON
        && b.y < a.y + a.h - EPSILON
}

/// A mark's conservative bounding box (arm tip plus half the stroke).
pub fn mark_bounds(m: &Mark) -> ProofRect {
    let half = m.arm + m.line_width / 2.0;
    ProofRect {
        x: m.cx - half,
        y: m.cy - half,
        w: half * 2.0,
        h: half * 2.0,
    }
}

fn build_marks(doc_w: f64, doc_h: f64, m: f64, opts: &ProofOptions) -> Vec<Mark> {
    if !opts.marks || m < 4.0 {
        return vec![];
    }
    let line_width = js_round(m / 120.0).max(1.0);
    // Radius max(6, margin x 0.25), clamped so the whole mark (arms included) still fits inside
    // the margin on a small margin.
    let fit = (m / 2.0 - line_width / 2.0) / MARK_ARM_OVERSHOOT;
    let r = (m * 0.25).max(6.0).min(fit);
    if r < 1.0 {
        return vec![];
    }
    let arm = r * MARK_ARM_OVERSHOOT;
    let w = doc_w + 2.0 * m;
    let h = doc_h + 2.0 * m;
    let mid = m / 2.0;
    let at = |cx: f64, cy: f64| Mark {
        cx,
        cy,
        r,
        arm,
        line_width,
    };

    let mut marks = vec![
        at(mid, mid),
        at(w - mid, mid),
        at(mid, h - mid),
        at(w - mid, h - mid),
    ];
    if opts.edge_marks {
        // The bar strip is centred in its margin, exactly where that edge's centre mark would
        // sit, so that one mark is dropped when bars are on.
        let bars_on = |edge: ProofBarEdge| opts.bars && opts.bar_edge == edge;
        marks.push(at(w / 2.0, mid)); // top
        if !bars_on(ProofBarEdge::Bottom) {
            marks.push(at(w / 2.0, h - mid));
        }
        marks.push(at(mid, h / 2.0)); // left
        if !bars_on(ProofBarEdge::Right) {
            marks.push(at(w - mid, h / 2.0));
        }
    }
    marks
}

fn build_patches(doc_w: f64, doc_h: f64, m: f64, opts: &ProofOptions) -> Vec<Patch> {
    if !opts.bars {
        return vec![];
    }
    let mut sequence: Vec<(Ink, f64)> = vec![];
    for ink in [Ink::C, Ink::M, Ink::Y, Ink::K] {
        for tint in tint_steps(opts.steps.get()) {
            sequence.push((ink, tint));
        }
    }
    sequence.push((Ink::Grey, GREY_TINT));

    let horizontal = opts.bar_edge == ProofBarEdge::Bottom;
    let along = if horizontal { doc_w } else { doc_h }; // strip stays between the corner marks
    let count = sequence.len() as f64;
    // Side = margin x 0.5, shrunk if the strip would be longer than the edge.
    let side = (m * 0.5).min(along / count).floor();
    if side < 1.0 {
        return vec![];
    }

    let start = js_round(m + (along - side * count) / 2.0);
    let across = if horizontal {
        m + doc_h + js_round((m - side) / 2.0)
    } else {
        m + doc_w + js_round((m - side) / 2.0)
    };
    sequence
        .into_iter()
        .enumerate()
        .map(|(i, (ink, tint))| {
            let pos = start + i as f64 * side;
            Patch {
                x: if horizontal { pos } else { across },
                y: if horizontal { across } else { pos },
                w: side,
                h: side,
                ink,
                tint,
                colour: patch_colour(ink, tint),
            }
        })
        .collect()
}

/// Pure layout of a proof sheet around a `doc_w x doc_h` work area. Every mark and patch lands
/// in the margin; the work rect is asserted clear of both.
pub fn proof_layout(
    doc_w: u32,
    doc_h: u32,
    opts: &ProofOptions,
) -> Result<ProofLayout, ProofError> {
    let m = opts
        .margin
        .unwrap_or_else(|| default_proof_margin(doc_w, doc_h));
    let (dw, dh, mf) = (f64::from(doc_w), f64::from(doc_h), f64::from(m));
    let work = ProofRect {
        x: mf,
        y: mf,
        w: dw,
        h: dh,
    };
    let marks = build_marks(dw, dh, mf, opts);
    let patches = build_patches(dw, dh, mf, opts);

    for mark in &marks {
        if overlaps(&mark_bounds(mark), &work) {
            return Err(ProofError::Overlap("proof mark overlaps the work area"));
        }
    }
    for patch in &patches {
        let rect = ProofRect {
            x: patch.x,
            y: patch.y,
            w: patch.w,
            h: patch.h,
        };
        if overlaps(&rect, &work) {
            return Err(ProofError::Overlap("proof patch overlaps the work area"));
        }
    }
    let (width, height) = (dw + 2.0 * mf, dh + 2.0 * mf);
    // a sheet whose pixels don't fit in 4 GiB is a margin typed wrong, not a picture
    if !(width * height * 4.0 <= f64::from(u32::MAX)) {
        return Err(ProofError::Size(format!(
            "the proof sheet would be {width} x {height} px: use a smaller margin"
        )));
    }
    Ok(ProofLayout {
        width: width as u32,
        height: height as u32,
        work,
        marks,
        patches,
    })
}

/// The four margin strips (top, bottom, left, right): the paper never touches the work area.
fn margin_rects(layout: &ProofLayout) -> Vec<ProofRect> {
    let (width, height) = (f64::from(layout.width), f64::from(layout.height));
    let w = &layout.work;
    [
        ProofRect {
            x: 0.0,
            y: 0.0,
            w: width,
            h: w.y,
        },
        ProofRect {
            x: 0.0,
            y: w.y + w.h,
            w: width,
            h: height - w.y - w.h,
        },
        ProofRect {
            x: 0.0,
            y: w.y,
            w: w.x,
            h: w.h,
        },
        ProofRect {
            x: w.x + w.w,
            y: w.y,
            w: width - w.x - w.w,
            h: w.h,
        },
    ]
    .into_iter()
    .filter(|r| r.w > 0.0 && r.h > 0.0)
    .collect()
}

/// Fills an integer rect of `sheet` with one opaque or transparent colour.
fn fill_rect(sheet: &mut Rgba8, r: &ProofRect, rgba: [u8; 4]) {
    let (x0, y0) = (r.x as usize, r.y as usize);
    let x1 = ((r.x + r.w) as usize).min(sheet.width as usize);
    let y1 = ((r.y + r.h) as usize).min(sheet.height as usize);
    for y in y0..y1 {
        let row = y * sheet.width as usize;
        for x in x0..x1 {
            sheet.data[(row + x) * 4..(row + x) * 4 + 4].copy_from_slice(&rgba);
        }
    }
}

/// `src` (registration black, straight alpha `a`) over the straight-alpha pixel `dst`.
fn black_over(dst: &mut [u8], a: u8) {
    let sa = f32::from(a) / 255.0;
    let da = f32::from(dst[3]) / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        return;
    }
    // the source is black: only the backdrop's colour is left, weighted by what shows through
    for c in dst.iter_mut().take(3) {
        *c = (f32::from(*c) * da * (1.0 - sa) / out_a).round() as u8;
    }
    dst[3] = (out_a * 255.0).round() as u8;
}

/// Paints a proof sheet of `layout`'s size around `work`. The work is copied once, at native
/// size, so a plain export's pixels survive byte for byte; transparent paper leaves the margin at
/// alpha 0 except for the patches and marks. `layout` must be [`proof_layout`] of the work's size
/// and `opts`.
pub fn paint_proof(work: &Rgba8, layout: &ProofLayout, opts: &ProofOptions) -> Rgba8 {
    let (width, height) = (layout.width as usize, layout.height as usize);
    let mut sheet = Rgba8 {
        width: layout.width,
        height: layout.height,
        data: vec![0; width * height * 4],
    };
    if opts.paper == ProofPaper::White {
        for r in margin_rects(layout) {
            fill_rect(&mut sheet, &r, [255, 255, 255, 255]);
        }
    }

    // the work, once, at native size
    let (wx, wy) = (layout.work.x as usize, layout.work.y as usize);
    let row = work.width as usize * 4;
    for y in 0..work.height as usize {
        let at = ((wy + y) * width + wx) * 4;
        sheet.data[at..at + row].copy_from_slice(&work.data[y * row..(y + 1) * row]);
    }

    // the chrome: patches, then marks
    for p in &layout.patches {
        let [r, g, b] = p.colour;
        let rect = ProofRect {
            x: p.x,
            y: p.y,
            w: p.w,
            h: p.h,
        };
        fill_rect(&mut sheet, &rect, [r, g, b, 255]);
    }
    paint_marks(&mut sheet, &layout.marks);
    sheet
}

/// The marks, stroked into a transparent pixmap and blended over the sheet where they have any
/// alpha: anti-aliased, butt caps, `line_width` wide, in registration black.
fn paint_marks(sheet: &mut Rgba8, marks: &[Mark]) {
    if marks.is_empty() {
        return;
    }
    let Some(mut pixmap) = Pixmap::new(sheet.width, sheet.height) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(0, 0, 0, 255);
    paint.anti_alias = true;
    for m in marks {
        let mut path = PathBuilder::new();
        path.push_circle(m.cx as f32, m.cy as f32, m.r as f32);
        path.move_to((m.cx - m.arm) as f32, m.cy as f32);
        path.line_to((m.cx + m.arm) as f32, m.cy as f32);
        path.move_to(m.cx as f32, (m.cy - m.arm) as f32);
        path.line_to(m.cx as f32, (m.cy + m.arm) as f32);
        let Some(path) = path.finish() else {
            continue;
        };
        let stroke = Stroke {
            width: m.line_width as f32,
            line_cap: LineCap::Butt,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
    // registration black is black at any coverage, so premultiplied or not, alpha is all there is
    for (dst, src) in sheet.data.chunks_exact_mut(4).zip(pixmap.pixels()) {
        if src.alpha() > 0 {
            black_over(dst, src.alpha());
        }
    }
}
