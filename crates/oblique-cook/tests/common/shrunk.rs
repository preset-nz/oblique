//! The shrunk stripe layers of the `render-parity` document, left out of the comparison with the
//! pinned TypeScript dumps, and the test that pins what they are now instead. Included (`#[path]`)
//! by the render crate's parity test, the cook's and the render command's, so nothing here may use
//! `super`.
//!
//! **Georg, 2026-12-22: export area-averages shrunk layers, Epic 32 story 5.** The window's
//! compositor and the export are one path now: a layer drawn smaller than its picture is area
//! averaged (a mip chain), where the TypeScript Canvas the dumps were made by sampled it bilinear.
//! `render-parity` draws `stripes.png` (hard 4 px stripes) at 0.3 and, squashed and turned, at
//! 1.5 x 0.45. Bilinear leaves those aliased and hard-edged; the average is their true tone. Both
//! are right of their time, and no limit is loosened for it: the pixels those layers cover are
//! left out of the comparison with the dumps ([`shrunk_stripes`], on that document only), the rest
//! of the picture keeps today's limits, and [`pins_the_average`] holds what they should be now.
//! The dumps themselves stay as they are.
#![allow(dead_code)]

use oblique_render::{Layers, Level, NodeKind, Output, Plan, PlanNode, Renderer};

/// The size of `stripes.png`, the one picture in `render-parity` that is 200 x 200.
const STRIPES: [f64; 2] = [200.0, 200.0];

/// How far outside the layer's edge the exclusion reaches, in buffer pixels: the pixels its
/// antialiased edge touches.
const EDGE: f64 = 1.5;

fn is_shrunk_stripes(n: &PlanNode) -> bool {
    n.kind == NodeKind::Pixel
        && n.output == Output::Image
        && n.visible
        && n.source_size == Some(STRIPES)
        && n.transform
            .is_some_and(|t| t.scale_x < 1.0 || t.scale_y < 1.0)
}

/// The corners of the node's frame in a `scale`-times buffer, clockwise on screen: the frame is
/// the picture's size at the origin, and the transform turns and scales about its centre.
fn corners(n: &PlanNode, scale: f64) -> [(f64, f64); 4] {
    let [w, h] = n.source_size.unwrap_or(STRIPES);
    let t = n.transform.expect("a shrunk layer has a transform");
    let (s, c) = t.rotation.sin_cos();
    [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| {
        let (qx, qy) = ((x - w / 2.0) * t.scale_x, (y - h / 2.0) * t.scale_y);
        let (rx, ry) = (c * qx - s * qy, s * qx + c * qy);
        ((rx + w / 2.0 + t.x) * scale, (ry + h / 2.0 + t.y) * scale)
    })
}

/// Whether the buffer point is inside the quad, or within `EDGE` of it.
fn near(quad: &[(f64, f64); 4], px: f64, py: f64) -> bool {
    (0..4).all(|i| {
        let (p, q) = (quad[i], quad[(i + 1) % 4]);
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        let len = dx.hypot(dy).max(1e-9);
        (dx * (py - p.1) - dy * (px - p.0)) / len >= -EDGE
    })
}

/// For a `width x height` buffer of document `name` (as `plan` says it): `true` for each pixel the
/// shrunk stripe layers cover, row by row. Empty for any other document: nothing is left out.
pub fn shrunk_stripes(name: &str, plan: &Plan, width: u32, height: u32) -> Vec<bool> {
    if name != "render-parity" || plan.document_size[0] <= 0.0 {
        return vec![];
    }
    let scale = width as f64 / plan.document_size[0];
    let quads: Vec<[(f64, f64); 4]> = plan
        .nodes
        .iter()
        .filter(|n| is_shrunk_stripes(n))
        .map(|n| corners(n, scale))
        .collect();
    let mut mask = vec![false; width as usize * height as usize];
    for y in 0..height {
        for x in 0..width {
            let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
            mask[(y * width + x) as usize] = quads.iter().any(|q| near(q, px, py));
        }
    }
    mask
}

/// What the shrunk stripes should be now: the layer `normal-full` (the stripes at 0.3, normal
/// blend, opaque) composited alone at `level` from the bitmap `layers` holds for it. Inside the
/// swatch (2 px in from its edge) the output's mean colour is the picture's mean colour over the
/// same area, within 2 levels, and no row of it deviates from the picture's row of that area by
/// more than 6: a hard-edged, aliased draw wanders further than that, and a moire would show as
/// rows. `Ok` carries a line to print.
pub fn pins_the_average(
    renderer: &mut Renderer,
    plan: &Plan,
    layers: &Layers,
    level: Level,
) -> Result<String, String> {
    let node = plan
        .nodes
        .iter()
        .find(|n| n.id == "normal-full")
        .ok_or("no layer normal-full in the document")?;
    assert!(is_shrunk_stripes(node), "normal-full is the shrunk stripes");
    let alone = Plan {
        document_size: plan.document_size,
        background: None,
        nodes: vec![node.clone()],
    };
    let image = renderer
        .composite(&alone, layers, level)
        .map_err(|e| format!("the composite failed: {e}"))?;
    let (picture, _) = layers
        .bitmap("normal-full", level)
        .ok_or("normal-full has no bitmap at that level")?;

    // the swatch in buffer pixels (an unturned frame), and the part of it that is measured
    let scale = image.width as f64 / plan.document_size[0];
    let quad = corners(node, scale);
    let (left, top, right, bottom) = (quad[0].0, quad[0].1, quad[2].0, quad[2].1);
    let (x0, y0) = ((left + 2.0).ceil() as u32, (top + 2.0).ceil() as u32);
    let (x1, y1) = ((right - 2.0).floor() as u32, (bottom - 2.0).floor() as u32);
    if x1 <= x0 + 4 || y1 <= y0 + 4 {
        return Err("the swatch is too small to measure".into());
    }
    // a buffer pixel column or row to the picture's fraction of it
    let u = |x: f64| (x - left) / (right - left);
    let v = |y: f64| (y - top) / (bottom - top);
    // the picture's mean colour over a fractional box, by the pixels whose centres are in it
    let mean_of = |ua: f64, ub: f64, va: f64, vb: f64| -> [f64; 3] {
        let (w, h) = (picture.width as f64, picture.height as f64);
        let mut sum = [0.0; 3];
        let mut n = 0.0f64;
        for py in 0..picture.height {
            let fy = (py as f64 + 0.5) / h;
            if fy < va || fy >= vb {
                continue;
            }
            for px in 0..picture.width {
                let fx = (px as f64 + 0.5) / w;
                if fx < ua || fx >= ub {
                    continue;
                }
                let i = ((py * picture.width + px) * 4) as usize;
                for (k, s) in sum.iter_mut().enumerate() {
                    *s += picture.rgba[i + k] as f64;
                }
                n += 1.0;
            }
        }
        sum.map(|s| s / n.max(1.0))
    };
    let out_row = |y: u32| -> [f64; 3] {
        let mut sum = [0.0; 3];
        for x in x0..x1 {
            let i = ((y * image.width + x) * 4) as usize;
            assert_eq!(image.data[i + 3], 255, "the swatch is opaque");
            for (k, s) in sum.iter_mut().enumerate() {
                *s += image.data[i + k] as f64;
            }
        }
        sum.map(|s| s / (x1 - x0) as f64)
    };
    let (ua, ub) = (u(x0 as f64), u(x1 as f64));

    // the whole measured area
    let mut got = [0.0; 3];
    for y in y0..y1 {
        let r = out_row(y);
        for k in 0..3 {
            got[k] += r[k] / (y1 - y0) as f64;
        }
    }
    let want = mean_of(ua, ub, v(y0 as f64), v(y1 as f64));
    let tone = (0..3).map(|k| (got[k] - want[k]).abs()).fold(0.0, f64::max);
    // each row of it
    let mut worst = 0.0f64;
    for y in y0..y1 {
        let (r, w) = (out_row(y), mean_of(ua, ub, v(y as f64), v(y as f64 + 1.0)));
        worst = worst.max((0..3).map(|k| (r[k] - w[k]).abs()).fold(0.0, f64::max));
    }
    let line = format!(
        "{level:?}: the shrunk stripes' mean tone is {tone:.2} off the picture's, the worst row {worst:.2}"
    );
    if tone > 2.0 || worst > 6.0 {
        return Err(format!("{line} (limits 2 and 6)"));
    }
    Ok(line)
}
