//! The compositor on tiny documents with known answers: what each rule of `compositeScene`
//! must give, small enough to check by hand. Skips with a printed reason when there is no GPU.

mod common;

use oblique_render::{
    Background, Bitmap, Blend, Layers, Level, NodeKind, Output, Plan, PlanNode, Rect, Rgba8,
    Transform,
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

/// A pixel layer of `w` x `h` filled with `rgba`, cooked at baked.
fn add(layers: &mut Layers, p: &mut Plan, id: &str, w: u32, h: u32, rgba: [u8; 4]) {
    let mut n = node(id);
    n.source_size = Some([w as f64, h as f64]);
    p.nodes.push(n);
    layers.put(id, Level::Baked, solid(w, h, rgba), None);
}

fn px(img: &Rgba8, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.width + x) * 4) as usize;
    img.data[i..i + 4].try_into().unwrap()
}

fn near(got: [u8; 4], want: [u8; 4], tol: u8) -> bool {
    got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= tol)
}

#[track_caller]
fn expect(img: &Rgba8, x: u32, y: u32, want: [u8; 4], tol: u8) {
    let got = px(img, x, y);
    assert!(
        near(got, want, tol),
        "pixel ({x}, {y}): got {got:?}, want {want:?}"
    );
}

#[test]
fn a_colour_background_fills_the_buffer_and_a_transparent_one_stays_clear() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([6.0, 4.0], vec![]);
    p.background = Some(Background::Colour("#262a33".into()));
    let img = r.composite(&p, &Layers::new(), Level::Baked).unwrap();
    assert_eq!((img.width, img.height), (6, 4));
    expect(&img, 0, 0, [0x26, 0x2a, 0x33, 255], 0);
    expect(&img, 5, 3, [0x26, 0x2a, 0x33, 255], 0);

    p.background = None;
    let img = r.composite(&p, &Layers::new(), Level::Baked).unwrap();
    assert!(img.data.iter().all(|&b| b == 0));
}

#[test]
fn the_buffer_follows_the_level() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let p = plan([20.0, 10.0], vec![]);
    let l = Layers::new();
    for (level, size) in [
        (Level::Baked, (20, 10)),
        (Level::Working, (10, 5)),
        (Level::Draft, (3, 1)),
    ] {
        let img = r.composite(&p, &l, level).unwrap();
        assert_eq!((img.width, img.height), size, "{level:?}");
        assert_eq!(img.data.len(), (size.0 * size.1 * 4) as usize);
    }
}

#[test]
fn opacity_scales_the_layer_and_straight_alpha_comes_back_unmultiplied() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([4.0, 4.0], vec![]);
    let mut l = Layers::new();
    add(&mut l, &mut p, "red", 4, 4, [200, 0, 0, 255]);
    p.nodes[0].opacity = 0.5;
    // over nothing: the colour stays, the alpha halves
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 1, 1, [200, 0, 0, 128], 1);
    // over a background: a plain mix
    p.background = Some(Background::Colour("#0000ff".into()));
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 1, 1, [100, 0, 127, 255], 1);
}

#[test]
fn a_semi_transparent_pixel_keeps_its_straight_colour() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([2.0, 2.0], vec![]);
    let mut l = Layers::new();
    add(&mut l, &mut p, "a", 2, 2, [250, 120, 60, 200]);
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 0, 0, [250, 120, 60, 200], 1);
}

/// The W3C separable formulas on opaque colours, 0..1.
fn w3c(blend: Blend, s: f64, d: f64) -> f64 {
    match blend {
        Blend::Normal => s,
        Blend::Multiply => s * d,
        Blend::Screen => s + d - s * d,
        Blend::Overlay => {
            if d <= 0.5 {
                2.0 * s * d
            } else {
                1.0 - 2.0 * (1.0 - s) * (1.0 - d)
            }
        }
        Blend::Darken => s.min(d),
        Blend::Lighten => s.max(d),
        Blend::Difference => (s - d).abs(),
    }
}

#[test]
fn every_blend_matches_the_compositing_formula_on_opaque_colours() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let (back, front) = ([200u8, 40, 130], [90u8, 180, 250]);
    for blend in [
        Blend::Normal,
        Blend::Multiply,
        Blend::Screen,
        Blend::Overlay,
        Blend::Darken,
        Blend::Lighten,
        Blend::Difference,
    ] {
        let mut p = plan([3.0, 3.0], vec![]);
        let mut l = Layers::new();
        add(
            &mut l,
            &mut p,
            "back",
            3,
            3,
            [back[0], back[1], back[2], 255],
        );
        add(
            &mut l,
            &mut p,
            "front",
            3,
            3,
            [front[0], front[1], front[2], 255],
        );
        p.nodes[1].blend = blend;
        let img = r.composite(&p, &l, Level::Baked).unwrap();
        let want: Vec<u8> = (0..3)
            .map(|c| {
                (w3c(blend, front[c] as f64 / 255.0, back[c] as f64 / 255.0) * 255.0).round() as u8
            })
            .collect();
        expect(&img, 1, 1, [want[0], want[1], want[2], 255], 1);
    }
}

#[test]
fn a_blend_over_transparency_acts_as_normal() {
    // nothing below to blend with: multiply of a layer over empty is the layer
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([2.0, 2.0], vec![]);
    let mut l = Layers::new();
    add(&mut l, &mut p, "a", 2, 2, [90, 180, 250, 255]);
    p.nodes[0].blend = Blend::Multiply;
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 0, 0, [90, 180, 250, 255], 1);
}

#[test]
fn a_hidden_or_non_image_node_draws_nothing() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([2.0, 2.0], vec![]);
    let mut l = Layers::new();
    add(&mut l, &mut p, "hidden", 2, 2, [255, 0, 0, 255]);
    add(&mut l, &mut p, "data", 2, 2, [0, 255, 0, 255]);
    p.nodes[0].visible = false;
    p.nodes[1].output = Output::Data;
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    assert!(img.data.iter().all(|&b| b == 0));
}

#[test]
fn a_node_with_nothing_cooked_draws_nothing_and_the_rest_still_draw() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([2.0, 2.0], vec![]);
    let mut l = Layers::new();
    add(&mut l, &mut p, "a", 2, 2, [255, 0, 0, 255]);
    let mut n = node("uncooked");
    n.source_size = Some([2.0, 2.0]);
    p.nodes.push(n);
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 0, 0, [255, 0, 0, 255], 0);
}

#[test]
fn a_node_draws_the_best_bitmap_below_the_requested_level_scaled_to_fit() {
    // a 4x4 page; the layer is only cooked at draft (1/8: a 1x1 picture of a 4x4 frame is
    // too small to show, so use a 16x16 page)
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([16.0, 16.0], vec![]);
    let mut l = Layers::new();
    let mut n = node("a");
    n.source_size = Some([16.0, 16.0]);
    p.nodes.push(n);
    l.put("a", Level::Draft, solid(2, 2, [10, 200, 30, 255]), None);
    let img = r.composite(&p, &l, Level::Working).unwrap();
    assert_eq!((img.width, img.height), (8, 8));
    expect(&img, 0, 0, [10, 200, 30, 255], 1);
    expect(&img, 7, 7, [10, 200, 30, 255], 1);
}

#[test]
fn a_node_moves_by_the_level_scaled_translation() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([16.0, 8.0], vec![]);
    let mut l = Layers::new();
    // cooked at working: an 4x4 picture of an 8x8 frame
    let mut n = node("a");
    n.source_size = Some([8.0, 8.0]);
    n.transform = Some(Transform {
        x: 8.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
    });
    p.nodes.push(n);
    l.put("a", Level::Working, solid(4, 4, [255, 255, 0, 255]), None);
    let img = r.composite(&p, &l, Level::Working).unwrap();
    assert_eq!((img.width, img.height), (8, 4));
    // 8 document px at 1/2 = 4 buffer px right
    expect(&img, 3, 0, [0, 0, 0, 0], 0);
    expect(&img, 4, 0, [255, 255, 0, 255], 0);
    expect(&img, 7, 3, [255, 255, 0, 255], 0);
}

#[test]
fn rotation_and_scale_turn_about_the_nodes_own_centre() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    // a 6x2 bar centred on a 10x10 page's pixel row 4..6, turned a quarter: it stands upright
    let mut p = plan([10.0, 10.0], vec![]);
    let mut l = Layers::new();
    let mut n = node("bar");
    n.source_size = Some([6.0, 2.0]);
    n.transform = Some(Transform {
        x: 2.0,
        y: 4.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: std::f64::consts::FRAC_PI_2,
    });
    p.nodes.push(n);
    l.put("bar", Level::Baked, solid(6, 2, [255, 0, 255, 255]), None);
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    // frame centre (3, 1) lands on (5, 5); upright it spans x 4..6, y 2..8
    expect(&img, 4, 2, [255, 0, 255, 255], 2);
    expect(&img, 5, 7, [255, 0, 255, 255], 2);
    expect(&img, 3, 5, [0, 0, 0, 0], 2);
    expect(&img, 6, 5, [0, 0, 0, 0], 2);
    expect(&img, 4, 1, [0, 0, 0, 0], 2);
    expect(&img, 5, 8, [0, 0, 0, 0], 2);
}

#[test]
fn a_raster_rect_places_the_bitmap_in_the_nodes_space() {
    // a text or vector layer's bitmap reaches past the page: it is drawn at its own rect
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([8.0, 8.0], vec![]);
    let mut l = Layers::new();
    let mut n = node("t");
    n.kind = NodeKind::Text;
    p.nodes.push(n);
    l.put(
        "t",
        Level::Baked,
        solid(8, 8, [0, 200, 200, 255]),
        Some(Rect {
            x: -4.0,
            y: 2.0,
            w: 8.0,
            h: 8.0,
        }),
    );
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 0, 2, [0, 200, 200, 255], 0);
    expect(&img, 3, 7, [0, 200, 200, 255], 0);
    expect(&img, 4, 2, [0, 0, 0, 0], 0);
    expect(&img, 0, 1, [0, 0, 0, 0], 0);
}

// ---- masked spans ----

/// Blue background, a red layer over the whole page, a mask over its left half.
fn masked() -> (Plan, Layers) {
    let mut p = plan([8.0, 4.0], vec![]);
    p.background = Some(Background::Colour("#0000ff".into()));
    let mut l = Layers::new();
    add(&mut l, &mut p, "red", 8, 4, [255, 0, 0, 255]);
    add(&mut l, &mut p, "mask", 4, 4, [0, 0, 0, 255]);
    p.nodes[1].output = Output::Mask;
    // the mask's own blend and opacity are ignored
    p.nodes[1].opacity = 0.3;
    p.nodes[1].blend = Blend::Multiply;
    (p, l)
}

#[test]
fn a_mask_clips_its_span_and_leaves_the_backdrop_outside_its_own_rect() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let (p, l) = masked();
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 0, 0, [255, 0, 0, 255], 0);
    expect(&img, 3, 3, [255, 0, 0, 255], 0);
    // outside the mask image the span contributes nothing and the background stays whole
    expect(&img, 4, 0, [0, 0, 255, 255], 0);
    expect(&img, 7, 3, [0, 0, 255, 255], 0);
}

#[test]
fn a_feathered_mask_mixes_the_span_and_the_backdrop_without_a_halo() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let (p, mut l) = masked();
    // half-covered mask: the span and the backdrop mix, alpha stays opaque over an opaque page
    l.put("mask", Level::Baked, solid(4, 4, [0, 0, 0, 128]), None);
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 1, 1, [128, 0, 127, 255], 1);
}

#[test]
fn a_blend_inside_a_masked_span_sees_the_backdrop() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let (mut p, l) = masked();
    p.nodes[0].blend = Blend::Multiply;
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    // red x blue = black inside the mask; the unmasked half is still the backdrop
    expect(&img, 1, 1, [0, 0, 0, 255], 1);
    expect(&img, 6, 1, [0, 0, 255, 255], 0);
}

#[test]
fn a_hidden_mask_stops_clipping() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let (mut p, l) = masked();
    p.nodes[1].visible = false;
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 1, 1, [255, 0, 0, 255], 0);
    expect(&img, 6, 1, [255, 0, 0, 255], 0);
}

#[test]
fn a_mask_still_cooking_hides_its_span_rather_than_showing_it_unclipped() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let (p, mut l) = masked();
    l.remove("mask", Level::Baked);
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 1, 1, [0, 0, 255, 255], 0);
    expect(&img, 6, 1, [0, 0, 255, 255], 0);
}

#[test]
fn a_mask_does_not_reach_the_span_above_it_and_the_background_is_immune() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let (mut p, mut l) = masked();
    add(&mut l, &mut p, "green", 8, 4, [0, 255, 0, 255]);
    p.nodes[2].opacity = 0.5;
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    // above the mask: unclipped over both halves
    expect(&img, 1, 1, [128, 127, 0, 255], 1);
    expect(&img, 6, 1, [0, 128, 127, 255], 1);
}

#[test]
fn a_mask_at_the_stack_bottom_has_nothing_to_clip() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([4.0, 4.0], vec![]);
    let mut l = Layers::new();
    add(&mut l, &mut p, "mask", 4, 4, [0, 0, 0, 255]);
    p.nodes[0].output = Output::Mask;
    add(&mut l, &mut p, "above", 4, 4, [255, 0, 0, 255]);
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 0, 0, [255, 0, 0, 255], 0);
}

// ---- layers on the GPU ----

#[test]
fn replacing_a_bitmap_shows_in_the_next_composite() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([2.0, 2.0], vec![]);
    let mut l = Layers::new();
    add(&mut l, &mut p, "a", 2, 2, [255, 0, 0, 255]);
    let first = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&first, 0, 0, [255, 0, 0, 255], 0);
    l.put("a", Level::Baked, solid(2, 2, [0, 0, 255, 255]), None);
    let second = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&second, 0, 0, [0, 0, 255, 255], 0);
    // and an unchanged layer composites the same again
    assert_eq!(second, r.composite(&p, &l, Level::Baked).unwrap());
}

#[test]
fn a_locked_node_draws_its_baked_cook_at_the_working_level() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([8.0, 8.0], vec![]);
    let mut l = Layers::new();
    add(&mut l, &mut p, "a", 8, 8, [255, 0, 0, 255]);
    l.put("a", Level::Working, solid(4, 4, [0, 255, 0, 255]), None);
    let unlocked = r.composite(&p, &l, Level::Working).unwrap();
    expect(&unlocked, 0, 0, [0, 255, 0, 255], 0);
    p.nodes[0].locked = true;
    let locked = r.composite(&p, &l, Level::Working).unwrap();
    assert_eq!((locked.width, locked.height), (4, 4));
    expect(&locked, 0, 0, [255, 0, 0, 255], 0);
}

#[test]
fn a_locked_node_with_no_baked_cook_yet_falls_back_to_what_is_cooked() {
    // the bake is not rehydrated: the cascade walks down from baked to the working cook
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([8.0, 8.0], vec![]);
    let mut l = Layers::new();
    let mut n = node("a");
    n.source_size = Some([8.0, 8.0]);
    n.locked = true;
    p.nodes.push(n);
    l.put("a", Level::Working, solid(4, 4, [0, 255, 0, 255]), None);
    let img = r.composite(&p, &l, Level::Working).unwrap();
    assert_eq!((img.width, img.height), (4, 4));
    expect(&img, 0, 0, [0, 255, 0, 255], 0);
    expect(&img, 3, 3, [0, 255, 0, 255], 0);
}

#[test]
fn a_masks_raster_rect_is_where_it_clips() {
    // a text or vector mask reaches past the page: the clip is its bitmap at its own rect
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([8.0, 4.0], vec![]);
    let mut l = Layers::new();
    add(&mut l, &mut p, "red", 8, 4, [255, 0, 0, 255]);
    let mut m = node("mask");
    m.kind = NodeKind::Text;
    m.output = Output::Mask;
    p.nodes.push(m);
    l.put(
        "mask",
        Level::Baked,
        solid(8, 4, [0, 0, 0, 255]),
        Some(Rect {
            x: -4.0,
            y: 0.0,
            w: 8.0,
            h: 4.0,
        }),
    );
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    // the mask covers x in [-4, 4): the span shows there and is clipped away from the rest
    expect(&img, 0, 0, [255, 0, 0, 255], 0);
    expect(&img, 3, 3, [255, 0, 0, 255], 0);
    expect(&img, 4, 0, [0, 0, 0, 0], 0);
    expect(&img, 7, 3, [0, 0, 0, 0], 0);
}

#[test]
fn an_image_background_draws_at_its_own_size_from_the_top_left_once_decoded() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([8.0, 8.0], vec![]);
    p.background = Some(Background::Image {
        source_path: "bg.png".into(),
        source_size: [4.0, 4.0],
    });
    let mut l = Layers::new();
    // not decoded yet: nothing
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    assert!(img.data.iter().all(|&b| b == 0));
    l.set_background(Some(solid(4, 4, [9, 99, 199, 255])));
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    expect(&img, 3, 3, [9, 99, 199, 255], 0);
    expect(&img, 4, 4, [0, 0, 0, 0], 0);
    // at working it is scaled by the factor
    let img = r.composite(&p, &l, Level::Working).unwrap();
    expect(&img, 1, 1, [9, 99, 199, 255], 0);
    expect(&img, 2, 2, [0, 0, 0, 0], 0);
}

#[test]
fn a_missing_source_draws_the_striped_placeholder_and_a_cooked_one_does_not() {
    let Some(mut r) = common::renderer() else {
        return;
    };
    let mut p = plan([160.0, 160.0], vec![]);
    let mut l = Layers::new();
    let mut n = node("gone");
    n.source_size = Some([160.0, 160.0]);
    p.nodes.push(n);
    l.set_source_missing("gone", true);
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    let count = |rgb: [u8; 3]| {
        img.data
            .chunks_exact(4)
            .filter(|c| near([c[0], c[1], c[2], c[3]], [rgb[0], rgb[1], rgb[2], 255], 1))
            .count()
    };
    let (bg, fg) = (count([0x3a, 0x2a, 0x1a]), count([0xf5, 0x9e, 0x0b]));
    // both colours, nearly every pixel one of them: 8 px stripes every 16 px along x, so the
    // stripe is 8 of every 11.3 px across
    assert!(bg > 3000 && fg > 3000 && fg > bg, "bg {bg}, fg {fg}");
    assert!(bg + fg > 160 * 160 * 6 / 10, "bg {bg}, fg {fg}");
    // stripes lean the same way all across: the pixel one row down is the stripe one column over
    let at = |x: u32, y: u32| px(&img, x, y);
    assert_eq!(at(80, 80), at(81, 81));
    // the placeholder ignores opacity and blend
    p.nodes[0].opacity = 0.2;
    p.nodes[0].blend = Blend::Multiply;
    assert_eq!(img, r.composite(&p, &l, Level::Baked).unwrap());
    // a cooked bitmap wins nothing over a missing source: a source that came back clears the flag
    l.set_source_missing("gone", false);
    let img = r.composite(&p, &l, Level::Baked).unwrap();
    assert!(img.data.iter().all(|&b| b == 0));
}
