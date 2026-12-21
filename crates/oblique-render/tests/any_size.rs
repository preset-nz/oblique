//! `Renderer::composite_at` (Epic 32 story 4): a frame of any size, each layer contributing its
//! best fresh bitmap, drawn down by area averaging instead of bilinear. Skips with a printed
//! reason when there is no GPU.

mod common;

use oblique_render::{
    Background, Bitmap, Blend, Layers, Level, NodeKind, Output, Plan, PlanNode, Rgba8, Transform,
};

fn node(id: &str) -> PlanNode {
    PlanNode {
        id: id.into(),
        kind: NodeKind::Pixel,
        visible: true,
        output: Output::Image,
        locked: false,
        blend: Blend::Normal,
        opacity: 1.0,
        transform: None,
        source_size: None,
    }
}

fn plan(size: [f64; 2], nodes: Vec<PlanNode>) -> Plan {
    Plan {
        document_size: size,
        background: None,
        nodes,
    }
}

fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Bitmap {
    Bitmap::new(w, h, rgba.repeat((w * h) as usize)).unwrap()
}

fn px(img: &Rgba8, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.width + x) * 4) as usize;
    img.data[i..i + 4].try_into().unwrap()
}

/// A square of 1 px black and white lines: `pattern` picks columns, rows or a checkerboard.
#[derive(Clone, Copy, Debug)]
enum Hatch {
    Columns,
    Rows,
    Checker,
}

fn hatch(n: u32, pattern: Hatch) -> Bitmap {
    let mut rgba = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let on = match pattern {
                Hatch::Columns => x % 2 == 0,
                Hatch::Rows => y % 2 == 0,
                Hatch::Checker => (x + y) % 2 == 0,
            };
            let v = if on { 255 } else { 0 };
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
    }
    Bitmap::new(n, n, rgba).unwrap()
}

/// One pixel layer, `source` pixels square, as the whole of a `doc` px page.
fn one_layer(doc: f64, source: u32, bitmap: Bitmap) -> (Plan, Layers) {
    one_layer_at(doc, source, bitmap, 0.0)
}

/// The same, moved `offset` document pixels right and down.
fn one_layer_at(doc: f64, source: u32, bitmap: Bitmap, offset: f64) -> (Plan, Layers) {
    let mut n = node("hatch");
    n.source_size = Some([source as f64, source as f64]);
    if offset != 0.0 {
        n.transform = Some(Transform {
            x: offset,
            y: offset,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
        });
    }
    let p = plan([doc, doc], vec![n]);
    let mut l = Layers::new();
    l.put("hatch", Level::Baked, bitmap, None);
    (p, l)
}

#[test]
fn a_one_pixel_hatch_drawn_smaller_is_an_even_grey_not_moire() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    // The layer sits flush with the page, or one pixel in: bilinear lands on texel boundaries in
    // the first and on texel centres (pure black or white) in the second, at 4 to 1.
    for (pattern, offset) in [
        (Hatch::Columns, 0.0),
        (Hatch::Rows, 0.0),
        (Hatch::Checker, 0.0),
        (Hatch::Columns, 1.0),
        (Hatch::Rows, 1.0),
        (Hatch::Checker, 1.0),
    ] {
        let source = 1024 - 2 * offset as u32;
        let (p, l) = one_layer_at(1024.0, source, hatch(source, pattern), offset);
        // 25 %, 50 %, and 3 to 1 and 5 to 1 (ratios no mip level matches exactly)
        for w in [256u32, 512, 341, 205] {
            let img = r.composite_at(&p, &l, (w, w)).unwrap();
            assert_eq!((img.width, img.height), (w, w));
            let (lo, hi) = (4, w - 4);
            // the mean of every 8 x 8 block inside the layer
            let mut by = lo;
            while by + 8 <= hi {
                let mut bx = lo;
                while bx + 8 <= hi {
                    let mut sum = 0u32;
                    for y in by..by + 8 {
                        for x in bx..bx + 8 {
                            sum += px(&img, x, y)[0] as u32;
                        }
                    }
                    let mean = sum as f64 / 64.0;
                    assert!(
                        (mean - 127.5).abs() <= 2.0,
                        "{pattern:?} +{offset} at {w}: block ({bx}, {by}) has mean {mean}"
                    );
                    bx += 8;
                }
                by += 8;
            }
            // no row (and, with a pattern this even, no pixel) strays: that is moire
            for y in lo..hi {
                let row: f64 =
                    (lo..hi).map(|x| px(&img, x, y)[0] as f64).sum::<f64>() / (hi - lo) as f64;
                assert!(
                    (row - 127.5).abs() <= 8.0,
                    "{pattern:?} +{offset} at {w}: row {y} has mean {row}"
                );
                for x in lo..hi {
                    let v = px(&img, x, y);
                    assert!(
                        (v[0] as i32 - 127).abs() <= 8 && v[3] == 255,
                        "{pattern:?} +{offset} at {w}: ({x}, {y}) is {v:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn at_one_pixel_to_one_the_hatch_is_drawn_as_it_is() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let (p, l) = one_layer(64.0, 64, hatch(64, Hatch::Columns));
    let img = r.composite_at(&p, &l, (64, 64)).unwrap();
    assert_eq!(px(&img, 0, 5), [255, 255, 255, 255]);
    assert_eq!(px(&img, 1, 5), [0, 0, 0, 255]);
    assert_eq!(px(&img, 62, 9), [255, 255, 255, 255]);
    assert_eq!(px(&img, 63, 9), [0, 0, 0, 255]);
}

#[test]
fn a_frame_at_the_documents_size_is_the_baked_composite_byte_for_byte() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    // a page with a background, a rotated and scaled layer, a blend and a mask: everything drawn
    // at or above one bitmap pixel per frame pixel, so area averaging has nothing to do
    let mut p = plan([48.0, 32.0], vec![]);
    p.background = Some(Background::Colour("#262a33".into()));
    let mut l = Layers::new();
    let mut a = node("a");
    a.source_size = Some([24.0, 24.0]);
    a.transform = Some(Transform {
        x: 6.0,
        y: 4.0,
        scale_x: 1.4,
        scale_y: 1.1,
        rotation: 0.4,
    });
    a.opacity = 0.8;
    p.nodes.push(a);
    l.put("a", Level::Baked, hatch(24, Hatch::Checker), None);
    let mut b = node("b");
    b.blend = Blend::Multiply;
    p.nodes.push(b);
    l.put("b", Level::Baked, solid(48, 32, [200, 120, 40, 255]), None);
    let mut m = node("m");
    m.source_size = Some([24.0, 32.0]);
    m.output = Output::Mask;
    p.nodes.push(m);
    l.put("m", Level::Baked, hatch(24, Hatch::Rows), None);
    let mut c = node("c");
    c.blend = Blend::Screen;
    c.transform = Some(Transform {
        x: 3.0,
        y: 1.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
    });
    c.source_size = Some([40.0, 20.0]);
    p.nodes.push(c);
    l.put("c", Level::Baked, solid(40, 20, [30, 60, 90, 200]), None);

    let want = r.composite(&p, &l, Level::Baked).unwrap();
    let got = r.composite_at(&p, &l, (48, 32)).unwrap();
    assert_eq!((got.width, got.height), (want.width, want.height));
    // a rotated checker is drawn bilinear in both (it is 1:1 or magnified), so the bytes match
    assert!(got.data == want.data, "composite_at differs from composite");
}

#[test]
fn a_transparent_edge_does_not_darken_when_averaged() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    // white columns alternating with fully transparent ones: averaged straight, the colour would
    // go grey; averaged premultiplied it stays white at half alpha
    let n = 64u32;
    let mut rgba = Vec::new();
    for _y in 0..n {
        for x in 0..n {
            rgba.extend_from_slice(if x % 2 == 0 {
                &[255u8, 255, 255, 255]
            } else {
                &[0u8, 0, 0, 0]
            });
        }
    }
    let (p, l) = one_layer(64.0, 64, Bitmap::new(n, n, rgba).unwrap());
    let img = r.composite_at(&p, &l, (21, 21)).unwrap();
    for y in 2..19 {
        for x in 2..19 {
            let v = px(&img, x, y);
            assert!(
                v[0] >= 250 && v[1] >= 250 && v[2] >= 250,
                "({x}, {y}) darkened to {v:?}"
            );
            assert!(v[3].abs_diff(128) <= 2, "({x}, {y}) alpha {}", v[3]);
        }
    }
}

#[test]
fn a_mask_drawn_smaller_averages_its_coverage_too() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    // a red page clipped by a mask of 1 px opaque and clear columns, over a blue background:
    // at about 1/3 the clip is half coverage, so a 50 / 50 mix, not stripes
    let mut p = plan([64.0, 64.0], vec![]);
    p.background = Some(Background::Colour("#0000ff".into()));
    let mut l = Layers::new();
    let mut red = node("red");
    red.source_size = Some([64.0, 64.0]);
    p.nodes.push(red);
    l.put("red", Level::Baked, solid(64, 64, [255, 0, 0, 255]), None);
    let mut mask = node("mask");
    mask.source_size = Some([64.0, 64.0]);
    mask.output = Output::Mask;
    p.nodes.push(mask);
    let mut rgba = Vec::new();
    for _y in 0..64 {
        for x in 0..64 {
            rgba.extend_from_slice(if x % 2 == 0 {
                &[0u8, 0, 0, 255]
            } else {
                &[0u8, 0, 0, 0]
            });
        }
    }
    l.put(
        "mask",
        Level::Baked,
        Bitmap::new(64, 64, rgba).unwrap(),
        None,
    );
    let img = r.composite_at(&p, &l, (21, 21)).unwrap();
    for y in 2..19 {
        for x in 2..19 {
            let v = px(&img, x, y);
            assert!(
                v[0].abs_diff(128) <= 3 && v[2].abs_diff(127) <= 3 && v[3] == 255,
                "({x}, {y}) is {v:?}"
            );
        }
    }
}

#[test]
fn odd_sized_bitmaps_average_to_their_own_colour() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    // widths and heights that halve unevenly (99 -> 49 -> 24 -> 12 ...), and a strip one pixel wide
    for (w, h, size) in [
        (99u32, 77u32, (25u32, 19u32)),
        (1, 40, (1, 10)),
        (37, 5, (10, 1)),
    ] {
        let mut n = node("a");
        n.source_size = Some([w as f64, h as f64]);
        let p = plan([w as f64, h as f64], vec![n]);
        let mut l = Layers::new();
        l.put("a", Level::Baked, solid(w, h, [200, 100, 50, 255]), None);
        let img = r.composite_at(&p, &l, size).unwrap();
        assert_eq!((img.width, img.height), size);
        for y in 0..size.1 {
            for x in 0..size.0 {
                let v = px(&img, x, y);
                assert!(
                    v[0].abs_diff(200) <= 1
                        && v[1].abs_diff(100) <= 1
                        && v[2].abs_diff(50) <= 1
                        && v[3] == 255,
                    "{w} x {h} at {size:?}: ({x}, {y}) is {v:?}"
                );
            }
        }
    }
}

#[test]
fn a_bitmap_replaced_after_its_mips_were_made_draws_the_new_one() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let (p, mut l) = one_layer(64.0, 64, hatch(64, Hatch::Columns));
    let first = r.composite_at(&p, &l, (16, 16)).unwrap();
    assert!(px(&first, 8, 8)[0].abs_diff(128) <= 2);
    l.put("hatch", Level::Baked, solid(64, 64, [255, 0, 0, 255]), None);
    let second = r.composite_at(&p, &l, (16, 16)).unwrap();
    assert_eq!(px(&second, 8, 8), [255, 0, 0, 255]);
}

// ---- which level each layer draws ----

fn two_levels() -> (Plan, Layers) {
    let mut n = node("a");
    n.source_size = Some([8.0, 8.0]);
    let p = plan([8.0, 8.0], vec![n]);
    (p, Layers::new())
}

#[test]
fn baked_wins_at_any_frame_size() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let (p, mut l) = two_levels();
    l.put("a", Level::Baked, solid(8, 8, [255, 0, 0, 255]), None);
    l.put("a", Level::Working, solid(4, 4, [0, 255, 0, 255]), None);
    for size in [(2, 2), (4, 4), (8, 8), (16, 16)] {
        let img = r.composite_at(&p, &l, size).unwrap();
        assert_eq!(px(&img, 1, 1), [255, 0, 0, 255], "at {size:?}");
    }
}

#[test]
fn with_only_working_held_working_draws() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let (p, mut l) = two_levels();
    l.put("a", Level::Working, solid(4, 4, [0, 255, 0, 255]), None);
    for size in [(2, 2), (4, 4), (8, 8)] {
        let img = r.composite_at(&p, &l, size).unwrap();
        assert_eq!(px(&img, 1, 1), [0, 255, 0, 255], "at {size:?}");
    }
    // and draft when that is all there is
    let (p, mut l) = two_levels();
    l.put("a", Level::Draft, solid(1, 1, [0, 0, 255, 255]), None);
    let img = r.composite_at(&p, &l, (4, 4)).unwrap();
    assert_eq!(px(&img, 2, 2), [0, 0, 255, 255]);
}

#[test]
fn a_locked_node_draws_baked_through_composite_at_as_it_does_through_composite() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    // `composite` at working sends a locked node to its baked cook; `composite_at` sends every
    // node there, so both draw the same
    let (mut p, mut l) = two_levels();
    p.nodes[0].locked = true;
    l.put("a", Level::Baked, solid(8, 8, [255, 0, 0, 255]), None);
    l.put("a", Level::Working, solid(4, 4, [0, 255, 0, 255]), None);
    let at = r.composite_at(&p, &l, (4, 4)).unwrap();
    let working = r.composite(&p, &l, Level::Working).unwrap();
    assert_eq!(at.data, working.data);
}
