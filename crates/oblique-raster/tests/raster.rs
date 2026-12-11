//! The four rasterisers on tiny shapes with known answers, and the TypeScript's own
//! `rasterizeVectorMask` cases (node-pinned against document-pinned, a raster rect that starts
//! left of the page) run through the real fill. The match with today's Canvas 2D output is
//! `tests/parity.rs`.

use oblique_raster::{
    rasterize_pixel_mask, rasterize_text, rasterize_vector, rasterize_vector_mask, Anchor,
    FillRule, MaskSpace, PixelChannel, PixelMask, PixelMaskRef, Plane, Point, RasterError,
    RasterRect, Rgba8, TextRaster, TextStroke, TextStyle, Transform2D, VectorMask, VectorMaskRef,
    VectorPath, VectorRaster,
};

const ID: Transform2D = Transform2D {
    x: 0.0,
    y: 0.0,
    scale_x: 1.0,
    scale_y: 1.0,
    rotation: 0.0,
};
const ORIGIN: Point = Point { x: 0.0, y: 0.0 };

fn corner(x: f64, y: f64) -> Anchor {
    Anchor {
        point: Point { x, y },
        handle_in: None,
        handle_out: None,
    }
}

fn square(x0: f64, y0: f64, x1: f64, y1: f64) -> VectorPath {
    VectorPath {
        closed: true,
        anchors: vec![
            corner(x0, y0),
            corner(x1, y0),
            corner(x1, y1),
            corner(x0, y1),
        ],
    }
}

fn rect(w: f64, h: f64) -> RasterRect {
    RasterRect {
        x: 0.0,
        y: 0.0,
        w,
        h,
    }
}

fn px(img: &Rgba8, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.width + x) * 4) as usize;
    img.data[i..i + 4].try_into().unwrap()
}

fn at(p: &Plane, x: u32, y: u32) -> u8 {
    p.data[(y * p.width + x) as usize]
}

fn vector(paths: Vec<VectorPath>, fill_rule: FillRule, w: u32, h: u32, factor: f64) -> Rgba8 {
    rasterize_vector(&VectorRaster {
        paths,
        fill_rule,
        rect: rect(w as f64 / factor, h as f64 / factor),
        width: w,
        height: h,
        factor,
    })
    .unwrap()
}

#[test]
fn a_pixel_aligned_square_is_white_with_full_coverage_and_nothing_outside() {
    let img = vector(
        vec![square(2.0, 2.0, 6.0, 6.0)],
        FillRule::Nonzero,
        8,
        8,
        1.0,
    );
    assert_eq!(px(&img, 3, 3), [255, 255, 255, 255]);
    // outside the shape the colour is still the fill: only alpha is zero (triage #23)
    assert_eq!(px(&img, 1, 3), [255, 255, 255, 0]);
    assert_eq!(px(&img, 6, 6), [255, 255, 255, 0]);
    assert_eq!(
        img.data
            .iter()
            .skip(3)
            .step_by(4)
            .filter(|&&a| a == 255)
            .count(),
        16
    );
}

#[test]
fn a_half_covered_pixel_has_half_alpha_and_straight_white_colour() {
    let img = vector(
        vec![square(2.5, 2.0, 6.0, 6.0)],
        FillRule::Nonzero,
        8,
        8,
        1.0,
    );
    let [r, g, b, a] = px(&img, 2, 3);
    assert!((a as i32 - 128).abs() <= 2, "alpha {a}");
    assert_eq!(
        [r, g, b],
        [255, 255, 255],
        "colour is straight, not premultiplied"
    );
}

#[test]
fn the_fill_colour_is_in_every_pixel_and_the_shape_only_in_alpha() {
    // a half-covered edge, a hole and plain outside: RGB is 255 at every alpha
    let nested = vec![square(1.5, 1.0, 11.0, 11.0), square(4.0, 4.0, 8.0, 8.0)];
    let img = vector(nested, FillRule::Evenodd, 12, 12, 1.0);
    let alphas: std::collections::BTreeSet<u8> = img.data.chunks_exact(4).map(|p| p[3]).collect();
    assert!(alphas.contains(&0), "has fully transparent pixels");
    assert!(alphas.contains(&255), "has solid pixels");
    assert!(alphas.iter().any(|&a| a != 0 && a != 255), "has an edge");
    for p in img.data.chunks_exact(4) {
        assert_eq!(&p[..3], &[255, 255, 255], "alpha {}", p[3]);
    }
}

#[test]
fn evenodd_leaves_a_hole_where_nonzero_fills_it() {
    let nested = vec![square(1.0, 1.0, 11.0, 11.0), square(4.0, 4.0, 8.0, 8.0)];
    let evenodd = vector(nested.clone(), FillRule::Evenodd, 12, 12, 1.0);
    let nonzero = vector(nested, FillRule::Nonzero, 12, 12, 1.0);
    assert_eq!(px(&evenodd, 6, 6)[3], 0);
    assert_eq!(px(&evenodd, 2, 2)[3], 255);
    assert_eq!(px(&nonzero, 6, 6)[3], 255);
}

#[test]
fn the_factor_scales_and_the_rect_origin_shifts() {
    // a 4 x 4 square at (10, 10), half size, over a raster rect starting at (8, 8)
    let img = rasterize_vector(&VectorRaster {
        paths: vec![square(10.0, 10.0, 14.0, 14.0)],
        fill_rule: FillRule::Nonzero,
        rect: RasterRect {
            x: 8.0,
            y: 8.0,
            w: 16.0,
            h: 16.0,
        },
        width: 8,
        height: 8,
        factor: 0.5,
    })
    .unwrap();
    // (10 - 8) * 0.5 = 1 .. (14 - 8) * 0.5 = 3
    assert_eq!(px(&img, 1, 1)[3], 255);
    assert_eq!(px(&img, 2, 2)[3], 255);
    assert_eq!(px(&img, 0, 0)[3], 0);
    assert_eq!(px(&img, 3, 3)[3], 0);
}

#[test]
fn an_open_path_is_filled_as_closed_and_an_empty_one_is_transparent() {
    let open = VectorPath {
        closed: false,
        anchors: vec![
            corner(1.0, 1.0),
            corner(7.0, 1.0),
            corner(7.0, 7.0),
            corner(1.0, 7.0),
        ],
    };
    assert_eq!(
        px(&vector(vec![open], FillRule::Nonzero, 8, 8, 1.0), 4, 4)[3],
        255
    );
    let nothing = vector(vec![], FillRule::Nonzero, 4, 4, 1.0);
    // transparent, with the fill colour in RGB like every pixel outside a shape (triage 23)
    assert!(nothing.data.chunks(4).all(|p| p == [255, 255, 255, 0]));
}

#[test]
fn a_raster_of_no_pixels_is_an_error() {
    let r = rasterize_vector(&VectorRaster {
        paths: vec![],
        fill_rule: FillRule::Nonzero,
        rect: rect(0.0, 0.0),
        width: 0,
        height: 4,
        factor: 1.0,
    });
    assert_eq!(
        r,
        Err(RasterError::Size {
            width: 0,
            height: 4
        })
    );
}

// ---- text

fn text(fill: Option<&str>, stroke: Option<(&str, f64)>) -> Result<Rgba8, RasterError> {
    rasterize_text(&TextRaster {
        node: TextStyle {
            fill: fill.map(String::from),
            stroke: stroke.map(|(color, width)| TextStroke {
                color: color.into(),
                width,
            }),
            position: Point { x: 4.0, y: 2.0 },
        },
        paths: vec![square(0.0, 0.0, 6.0, 6.0)],
        rect: rect(16.0, 16.0),
        width: 16,
        height: 16,
        factor: 1.0,
    })
}

#[test]
fn text_fills_in_its_colour_at_its_position() {
    let img = text(Some("#7fb7ff"), None).unwrap();
    assert_eq!(px(&img, 6, 4), [0x7f, 0xb7, 0xff, 255]);
    assert_eq!(px(&img, 2, 4)[3], 0, "the position moves the glyphs right");
    assert_eq!(px(&img, 6, 1)[3], 0, "and down");
}

#[test]
fn text_stroke_only_is_centred_on_the_outline_and_hollow() {
    let img = text(None, Some(("#ff0000", 2.0))).unwrap();
    // the outline runs along x = 4 (position) .. 10, y = 2 .. 8; a 2 px stroke covers 3..5
    assert_eq!(px(&img, 3, 5), [255, 0, 0, 255]);
    assert_eq!(px(&img, 4, 5), [255, 0, 0, 255]);
    assert_eq!(px(&img, 7, 5)[3], 0, "the inside is empty");
    assert_eq!(px(&img, 1, 5)[3], 0);
}

#[test]
fn text_fill_and_stroke_draw_the_stroke_on_top() {
    let img = text(Some("#0000ff"), Some(("#ffff00", 2.0))).unwrap();
    assert_eq!(
        px(&img, 4, 5),
        [255, 255, 0, 255],
        "stroke over the fill's edge"
    );
    assert_eq!(px(&img, 7, 5), [0, 0, 255, 255], "fill inside");
}

#[test]
fn text_with_no_fill_and_no_stroke_is_transparent_and_a_zero_width_stroke_draws_nothing() {
    assert!(text(None, None).unwrap().data.iter().all(|&b| b == 0));
    assert!(text(None, Some(("#fff", 0.0)))
        .unwrap()
        .data
        .iter()
        .all(|&b| b == 0));
}

#[test]
fn text_refuses_a_colour_it_does_not_know_naming_it() {
    let e = text(Some("cornflowerblue"), None).unwrap_err();
    assert_eq!(e, RasterError::Colour("cornflowerblue".into()));
    assert!(e.to_string().contains("cornflowerblue"));
    assert_eq!(
        text(None, Some(("rgb(1,2,3)", 2.0))),
        Err(RasterError::Colour("rgb(1,2,3)".into()))
    );
}

// ---- vector masks

fn plain() -> VectorMaskRef {
    VectorMaskRef {
        feather_px: 0.0,
        expand: 0.0,
        invert: false,
        space: None,
        attach_transform: None,
    }
}

fn mask(paths: &[VectorPath], r: VectorMaskRef, consumer: Transform2D, w: u32, h: u32) -> Plane {
    rasterize_vector_mask(&VectorMask {
        paths: paths.to_vec(),
        fill_rule: FillRule::Nonzero,
        reference: r,
        vector_transform2d: ID,
        document_size: [200.0, 160.0],
        consumer_transform2d: consumer,
        consumer_source_size: [100.0, 80.0],
        width: w,
        height: h,
        factor: 1.0,
        consumer_origin: ORIGIN,
    })
    .unwrap()
}

#[test]
fn a_mask_is_the_shapes_alpha() {
    let p = mask(&[square(20.0, 15.0, 60.0, 50.0)], plain(), ID, 100, 80);
    assert_eq!(at(&p, 30, 30), 255);
    assert_eq!(at(&p, 10, 30), 0);
    assert_eq!(at(&p, 70, 30), 0);
}

#[test]
fn invert_flips_the_mask() {
    let p = mask(
        &[square(20.0, 15.0, 60.0, 50.0)],
        VectorMaskRef {
            invert: true,
            ..plain()
        },
        ID,
        100,
        80,
    );
    assert_eq!(at(&p, 30, 30), 0);
    assert_eq!(at(&p, 10, 30), 255);
}

#[test]
fn positive_expand_grows_by_the_distance_and_negative_shrinks() {
    let shape = [square(30.0, 30.0, 60.0, 60.0)];
    let grown = mask(
        &shape,
        VectorMaskRef {
            expand: 5.0,
            ..plain()
        },
        ID,
        100,
        80,
    );
    let shrunk = mask(
        &shape,
        VectorMaskRef {
            expand: -5.0,
            ..plain()
        },
        ID,
        100,
        80,
    );
    assert_eq!(
        at(&grown, 27, 45),
        255,
        "3 px outside the edge is inside once grown by 5"
    );
    assert_eq!(at(&grown, 23, 45), 0, "7 px outside is not");
    assert_eq!(
        at(&shrunk, 33, 45),
        0,
        "3 px inside is gone once shrunk by 5"
    );
    assert_eq!(at(&shrunk, 38, 45), 255, "8 px inside stays");
    // round joins: a grown corner is rounded, not square
    assert!(
        at(&grown, 26, 26) < 255,
        "the corner of the grown square is cut"
    );
}

#[test]
fn a_feather_of_half_a_pixel_or_more_softens_the_edge_and_less_leaves_it_hard() {
    let shape = [square(30.0, 30.0, 60.0, 60.0)];
    let hard = mask(
        &shape,
        VectorMaskRef {
            feather_px: 0.4,
            ..plain()
        },
        ID,
        100,
        80,
    );
    assert!(hard.data.iter().all(|&v| v == 0 || v == 255));
    let soft = mask(
        &shape,
        VectorMaskRef {
            feather_px: 4.0,
            ..plain()
        },
        ID,
        100,
        80,
    );
    assert!(soft.data.iter().any(|&v| v != 0 && v != 255));
    assert_eq!(at(&soft, 45, 45), 255);
}

// The cases of rasterizeVectorMask's node-pinned describe in src/scene/maskRasterize.test.ts.

#[test]
fn node_pinned_after_the_consumer_moves_is_byte_identical_to_document_pinned_at_the_attach() {
    let shape = [square(20.0, 15.0, 60.0, 50.0)];
    let attached_at = Transform2D {
        x: 12.0,
        y: 7.0,
        rotation: 0.2,
        ..ID
    };
    let document_at_t = mask(&shape, plain(), attached_at, 100, 80);
    assert!(document_at_t.data.contains(&255) && document_at_t.data.contains(&0));
    let moves = [
        Transform2D { x: 100.0, ..ID },
        Transform2D {
            rotation: std::f64::consts::FRAC_PI_6,
            ..ID
        },
        Transform2D {
            scale_x: 1.5,
            scale_y: 0.75,
            ..ID
        },
        Transform2D {
            x: 33.0,
            y: -12.0,
            scale_x: 1.25,
            scale_y: 1.25,
            rotation: -0.5,
        },
    ];
    for later in moves {
        let node_pinned = mask(
            &shape,
            VectorMaskRef {
                space: Some(MaskSpace::Node),
                attach_transform: Some(attached_at),
                ..plain()
            },
            later,
            100,
            80,
        );
        assert_eq!(node_pinned, document_at_t, "{later:?}");
    }
}

#[test]
fn document_pinned_stays_on_the_page_so_moving_the_consumer_changes_the_plane() {
    let shape = [square(20.0, 15.0, 60.0, 50.0)];
    let at_t = mask(
        &shape,
        plain(),
        Transform2D {
            x: 12.0,
            y: 7.0,
            rotation: 0.2,
            ..ID
        },
        100,
        80,
    );
    let later = mask(&shape, plain(), Transform2D { x: 100.0, ..ID }, 100, 80);
    assert_ne!(at_t, later);
    let explicit = mask(
        &shape,
        VectorMaskRef {
            space: Some(MaskSpace::Document),
            ..plain()
        },
        Transform2D { x: 100.0, ..ID },
        100,
        80,
    );
    assert_eq!(
        explicit, later,
        "an explicit document space is the absent one"
    );
}

#[test]
fn a_consumer_whose_rect_starts_left_of_the_page_covers_the_same_page_pixels() {
    let shape = [square(20.0, 15.0, 60.0, 50.0)];
    let consumer = Transform2D {
        x: 8.0,
        y: -4.0,
        rotation: 0.15,
        ..ID
    };
    for factor in [1.0, 0.5, 0.125] {
        let doc = [200.0, 160.0];
        let run = |w: f64, h: f64, origin: Point| {
            rasterize_vector_mask(&VectorMask {
                paths: shape.to_vec(),
                fill_rule: FillRule::Nonzero,
                reference: plain(),
                vector_transform2d: ID,
                document_size: doc,
                consumer_transform2d: consumer,
                consumer_source_size: doc,
                width: (w * factor) as u32,
                height: (h * factor) as u32,
                factor,
                consumer_origin: origin,
            })
            .unwrap()
        };
        let on_page = run(200.0, 160.0, ORIGIN);
        let grown = run(264.0, 224.0, Point { x: -64.0, y: -64.0 });
        assert!(on_page.data.contains(&255));
        let (ox, oy) = ((64.0 * factor) as usize, (64.0 * factor) as usize);
        let (pw, ph) = (on_page.width as usize, on_page.height as usize);
        let gw = grown.width as usize;
        let mut off = 0;
        for y in 0..ph {
            for x in 0..pw {
                if on_page.data[y * pw + x] != grown.data[(y + oy) * gw + x + ox] {
                    off += 1;
                }
            }
        }
        assert_eq!(off, 0, "factor {factor}: {off} of {} differ", pw * ph);
    }
}

// ---- pixel masks

fn pixel_mask(
    w: u32,
    h: u32,
    driver_size: [f64; 2],
    driver: Transform2D,
    r: PixelMaskRef,
) -> PixelMask {
    PixelMask {
        reference: r,
        driver_transform2d: driver,
        driver_source_size: driver_size,
        consumer_transform2d: ID,
        consumer_source_size: [w as f64, h as f64],
        width: w,
        height: h,
        factor: 1.0,
        consumer_origin: ORIGIN,
    }
}

fn levels(channel: PixelChannel) -> PixelMaskRef {
    PixelMaskRef {
        channel,
        low: 0.0,
        high: 1.0,
        invert: false,
    }
}

fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Rgba8 {
    Rgba8 {
        width: w,
        height: h,
        data: rgba
            .iter()
            .copied()
            .cycle()
            .take((w * h * 4) as usize)
            .collect(),
    }
}

#[test]
fn no_raster_is_the_plane_of_a_transparent_buffer() {
    let input = pixel_mask(4, 4, [4.0, 4.0], ID, levels(PixelChannel::Luminance));
    assert!(rasterize_pixel_mask(None, &input)
        .unwrap()
        .data
        .iter()
        .all(|&v| v == 0));
    let inverted = PixelMaskRef {
        invert: true,
        ..levels(PixelChannel::Luminance)
    };
    let input = pixel_mask(4, 4, [4.0, 4.0], ID, inverted);
    assert!(rasterize_pixel_mask(None, &input)
        .unwrap()
        .data
        .iter()
        .all(|&v| v == 255));
}

#[test]
fn a_driver_at_one_to_one_reads_back_its_own_luminance_and_alpha() {
    let grey = solid(8, 8, [128, 128, 128, 255]);
    let input = pixel_mask(8, 8, [8.0, 8.0], ID, levels(PixelChannel::Luminance));
    assert!(rasterize_pixel_mask(Some(&grey), &input)
        .unwrap()
        .data
        .iter()
        .all(|&v| v == 128));
    let faint = solid(8, 8, [0, 0, 0, 51]);
    let input = pixel_mask(8, 8, [8.0, 8.0], ID, levels(PixelChannel::Alpha));
    assert!(rasterize_pixel_mask(Some(&faint), &input)
        .unwrap()
        .data
        .iter()
        .all(|&v| v == 51));
}

#[test]
fn outside_the_drivers_footprint_reads_as_transparent() {
    // an 8 x 8 white driver moved right by 4 on an 8 x 8 consumer: the left half is outside it
    let white = solid(8, 8, [255, 255, 255, 255]);
    let input = pixel_mask(
        8,
        8,
        [8.0, 8.0],
        Transform2D { x: 4.0, ..ID },
        levels(PixelChannel::Luminance),
    );
    let p = rasterize_pixel_mask(Some(&white), &input).unwrap();
    assert_eq!(at(&p, 1, 4), 0);
    assert_eq!(at(&p, 6, 4), 255);
}

#[test]
fn a_raster_cooked_smaller_than_its_source_is_drawn_at_the_source_extent() {
    // a 4 x 4 raster standing for an 8 x 8 driver (a WORKING cook): it covers the whole 8 x 8
    let white = solid(4, 4, [255, 255, 255, 255]);
    let input = pixel_mask(8, 8, [8.0, 8.0], ID, levels(PixelChannel::Alpha));
    let p = rasterize_pixel_mask(Some(&white), &input).unwrap();
    assert_eq!(at(&p, 7, 7), 255);
    assert_eq!(at(&p, 0, 0), 255);
}

#[test]
fn a_raster_whose_bytes_do_not_match_its_size_is_an_error() {
    let bad = Rgba8 {
        width: 4,
        height: 4,
        data: vec![0; 10],
    };
    let input = pixel_mask(4, 4, [4.0, 4.0], ID, levels(PixelChannel::Alpha));
    assert!(matches!(
        rasterize_pixel_mask(Some(&bad), &input),
        Err(RasterError::Raster(_))
    ));
}
