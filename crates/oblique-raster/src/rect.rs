//! Where a layer's bitmap sits (`src/scene/rasterRect.ts`, layer-overflow.md) and the tight
//! bounds of a vector's paths (`src/scene/vectorBounds.ts`). Pure.

use crate::{Anchor, Point, RasterRect, VectorPath};

/// Room past the content on a side that crosses the page edge, so a blur or edge noise fits.
pub const OVERFLOW_MARGIN_PX: f64 = 64.0;

/// A grown edge snaps outward to a multiple of this, from the document origin. Without it each
/// keystroke on text that runs off the left or top moves the origin, and the grain swims. A
/// multiple of 8 keeps the origin a whole pixel at every cook level (1/8, 1/2, 1).
pub const OVERFLOW_STEP_PX: f64 = 64.0;

/// How far past each page edge a raster may reach, in page sizes. Content further out is cut.
pub const OVERFLOW_CLAMP_PAGES: f64 = 1.0;

/// What `raster_rect_for` needs to know of a layer: its kind and the content that decides how
/// far its bitmap reaches. The TypeScript reads a `SceneNode`; the raster crate has none.
#[derive(Clone, Copy, Debug)]
pub enum RectNode<'a> {
    /// `{0, 0, sourceSize}`, always.
    Pixel { source_size: [f64; 2] },
    /// The paths' tight bounds.
    Vector { paths: &'a [VectorPath] },
    /// The glyph bounds moved by `position` and widened by half the stroke. `glyph_bounds` is
    /// the shaped geometry's `bounds` in anchor space, `None` for text with no ink or whose
    /// geometry isn't there yet (then the page).
    Text {
        glyph_bounds: Option<RasterRect>,
        position: Point,
        stroke_width: f64,
    },
}

/// The layer's logical frame at the origin: `sourceSize` for a pixel layer, the page otherwise.
pub fn logical_frame_for(node: &RectNode<'_>, document_size: [f64; 2]) -> RasterRect {
    let [w, h] = match node {
        RectNode::Pixel { source_size } => *source_size,
        _ => document_size,
    };
    RasterRect {
        x: 0.0,
        y: 0.0,
        w,
        h,
    }
}

/// The content's bounds in the layer's own space; `None` when there's nothing to bound.
fn content_bounds(node: &RectNode<'_>) -> Option<RasterRect> {
    match node {
        RectNode::Pixel { .. } => None,
        RectNode::Vector { paths } => vector_content_bounds(paths),
        RectNode::Text {
            glyph_bounds,
            position,
            stroke_width,
        } => {
            let b = (*glyph_bounds)?;
            let half = if *stroke_width > 0.0 {
                stroke_width / 2.0
            } else {
                0.0
            };
            Some(RasterRect {
                x: b.x + position.x - half,
                y: b.y + position.y - half,
                w: b.w + 2.0 * half,
                h: b.h + 2.0 * half,
            })
        }
    }
}

/// One axis of the rect: `[start, end]` of the page `[0, page]`, each end grown only when the
/// content crosses it (by the margin, snapped outward), then clamped to one page beyond.
fn axis(lo: f64, hi: f64, page: f64) -> (f64, f64) {
    let reach = OVERFLOW_CLAMP_PAGES * page;
    let start = if lo < 0.0 {
        (-reach).max(((lo - OVERFLOW_MARGIN_PX) / OVERFLOW_STEP_PX).floor() * OVERFLOW_STEP_PX)
    } else {
        0.0
    };
    let end = if hi > page {
        (page + reach).min(((hi + OVERFLOW_MARGIN_PX) / OVERFLOW_STEP_PX).ceil() * OVERFLOW_STEP_PX)
    } else {
        page
    };
    (start, end)
}

/// The raster rect a layer cooks over (layer-overflow.md, Behaviour). Pixel layers get
/// `sourceSize` at the origin; vector layers read their paths; text reads its glyph bounds and
/// without them is the page.
pub fn raster_rect_for(node: &RectNode<'_>, document_size: [f64; 2]) -> RasterRect {
    let frame = logical_frame_for(node, document_size);
    if matches!(node, RectNode::Pixel { .. }) {
        return frame;
    }
    let Some(b) = content_bounds(node) else {
        return frame;
    };
    let (x0, x1) = axis(b.x, b.x + b.w, frame.w);
    let (y0, y1) = axis(b.y, b.y + b.h, frame.h);
    RasterRect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

// ---------------------------------------------------------------- vector bounds

/// One cubic axis value at t.
fn cubic_axis(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let u = 1.0 - t;
    u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
}

/// Interior extrema parameters of one cubic axis: roots of the quadratic derivative, kept to the
/// open interval (0, 1): the endpoints are always sampled anyway.
fn cubic_extrema_ts(p0: f64, p1: f64, p2: f64, p3: f64) -> Vec<f64> {
    // B'(t) = 3(at² + bt + c) with:
    let a = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
    let b = 2.0 * (p0 - 2.0 * p1 + p2);
    let c = p1 - p0;
    let mut ts = vec![];
    if a.abs() < 1e-12 {
        if b.abs() > 1e-12 {
            ts.push(-c / b);
        }
    } else {
        let disc = b * b - 4.0 * a * c;
        if disc >= 0.0 {
            let sq = disc.sqrt();
            ts.push((-b + sq) / (2.0 * a));
            ts.push((-b - sq) / (2.0 * a));
        }
    }
    ts.retain(|t| *t > 0.0 && *t < 1.0);
    ts
}

struct Bounds {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl Bounds {
    fn new() -> Bounds {
        Bounds {
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    fn add_x(&mut self, v: f64) {
        self.min_x = self.min_x.min(v);
        self.max_x = self.max_x.max(v);
    }

    fn add_y(&mut self, v: f64) {
        self.min_y = self.min_y.min(v);
        self.max_y = self.max_y.max(v);
    }

    fn add_point(&mut self, p: Point) {
        self.add_x(p.x);
        self.add_y(p.y);
    }

    /// Endpoints plus interior extrema of one cubic segment, per axis.
    fn add_cubic(&mut self, from: Point, c1: Point, c2: Point, to: Point) {
        self.add_point(from);
        self.add_point(to);
        for t in cubic_extrema_ts(from.x, c1.x, c2.x, to.x) {
            self.add_x(cubic_axis(from.x, c1.x, c2.x, to.x, t));
        }
        for t in cubic_extrema_ts(from.y, c1.y, c2.y, to.y) {
            self.add_y(cubic_axis(from.y, c1.y, c2.y, to.y, t));
        }
    }

    fn into_rect(self) -> Option<RasterRect> {
        if self.min_x > self.max_x || self.min_y > self.max_y {
            return None;
        }
        Some(RasterRect {
            x: self.min_x,
            y: self.min_y,
            w: self.max_x - self.min_x,
            h: self.max_y - self.min_y,
        })
    }
}

/// Tight bbox of `paths` (true curve extrema, not the control-point hull), or `None` for no
/// anchors at all. Mirrors `path_commands_for`'s segment rules: corner-to-corner segments are
/// straight lines (endpoints suffice); any handle makes the segment a cubic (missing handles pin
/// to the segment's own endpoints); a closed path adds the wrap-around segment.
pub fn vector_content_bounds(paths: &[VectorPath]) -> Option<RasterRect> {
    let mut acc = Bounds::new();
    for path in paths {
        let anchors = &path.anchors;
        if anchors.len() == 1 {
            acc.add_point(anchors[0].point);
        }
        let last = anchors.len();
        let segments = if path.closed && last > 1 {
            last
        } else {
            last.saturating_sub(1)
        };
        for i in 0..segments {
            let from: &Anchor = &anchors[i];
            let to: &Anchor = &anchors[(i + 1) % last];
            if from.handle_out.is_none() && to.handle_in.is_none() {
                acc.add_point(from.point);
                acc.add_point(to.point);
            } else {
                acc.add_cubic(
                    from.point,
                    from.handle_out.unwrap_or(from.point),
                    to.handle_in.unwrap_or(to.point),
                    to.point,
                );
            }
        }
    }
    acc.into_rect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: [f64; 2] = [2048.0, 1536.0];
    const PAGE: RasterRect = RasterRect {
        x: 0.0,
        y: 0.0,
        w: 2048.0,
        h: 1536.0,
    };

    fn rect(x: f64, y: f64, w: f64, h: f64) -> RasterRect {
        RasterRect { x, y, w, h }
    }

    fn corner(x: f64, y: f64) -> Anchor {
        Anchor {
            point: Point { x, y },
            handle_in: None,
            handle_out: None,
        }
    }

    /// A vector rectangle from (x0, y0) to (x1, y1), corner anchors only.
    fn box_paths(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<VectorPath> {
        vec![VectorPath {
            closed: true,
            anchors: vec![
                corner(x0, y0),
                corner(x1, y0),
                corner(x1, y1),
                corner(x0, y1),
            ],
        }]
    }

    fn of_box(x0: f64, y0: f64, x1: f64, y1: f64) -> RasterRect {
        raster_rect_for(
            &RectNode::Vector {
                paths: &box_paths(x0, y0, x1, y1),
            },
            DOC,
        )
    }

    fn text(position: (f64, f64), stroke: f64, w: Option<f64>) -> RasterRect {
        raster_rect_for(
            &RectNode::Text {
                glyph_bounds: w.map(|w| rect(0.0, -60.0, w, 70.0)),
                position: Point {
                    x: position.0,
                    y: position.1,
                },
                stroke_width: stroke,
            },
            DOC,
        )
    }

    // The cases of src/scene/rasterRect.test.ts.

    #[test]
    fn a_pixel_layer_is_its_source_size_at_the_origin_whatever_the_page() {
        let n = RectNode::Pixel {
            source_size: [640.0, 480.0],
        };
        assert_eq!(raster_rect_for(&n, DOC), rect(0.0, 0.0, 640.0, 480.0));
    }

    #[test]
    fn a_vector_shape_well_inside_the_page_is_exactly_the_page() {
        assert_eq!(of_box(100.0, 100.0, 900.0, 700.0), PAGE);
    }

    #[test]
    fn a_shape_within_the_margin_of_every_edge_is_still_exactly_the_page() {
        // the byte-identical rule: only a side the content crosses grows
        assert_eq!(of_box(1.0, 1.0, 2047.0, 1535.0), PAGE);
        assert_eq!(of_box(0.0, 0.0, 2048.0, 1536.0), PAGE);
        assert_eq!(text((10.0, 80.0), 0.0, Some(500.0)), PAGE);
    }

    #[test]
    fn past_the_right_edge_the_right_side_grows_by_the_margin_snapped_out_to_the_step() {
        let r = of_box(1800.0, 100.0, 2300.0, 400.0);
        // 2300 + 64 = 2364, up to the next multiple of 64
        assert_eq!(r, rect(0.0, 0.0, 2368.0, 1536.0));
        assert_eq!((r.x + r.w) % OVERFLOW_STEP_PX, 0.0);
        assert!(r.x + r.w >= 2300.0 + OVERFLOW_MARGIN_PX);
    }

    #[test]
    fn past_the_left_and_top_edges_a_negative_origin_snapped_from_the_document_origin() {
        // -300 - 64 = -364 -> -384; -10 - 64 = -74 -> -128
        assert_eq!(
            of_box(-300.0, -10.0, 400.0, 400.0),
            rect(-384.0, -128.0, 2048.0 + 384.0, 1536.0 + 128.0)
        );
    }

    #[test]
    fn past_the_bottom_only_grows_the_bottom() {
        assert_eq!(
            of_box(100.0, 1400.0, 600.0, 1700.0),
            rect(0.0, 0.0, 2048.0, 1792.0)
        );
    }

    #[test]
    fn the_snap_keeps_the_origin_still_while_a_line_grows_leftwards_a_few_px_at_a_time() {
        let origins: Vec<f64> = [-100.0, -103.0, -110.0, -120.0]
            .iter()
            .map(|x| of_box(*x, 10.0, 300.0, 50.0).x)
            .collect();
        assert!(origins.windows(2).all(|w| w[0] == w[1]), "{origins:?}");
    }

    #[test]
    fn it_is_clamped_to_one_page_beyond_each_edge() {
        assert_eq!(
            of_box(-9000.0, -9000.0, 9000.0, 9000.0),
            rect(-2048.0, -1536.0, 3.0 * 2048.0, 3.0 * 1536.0)
        );
    }

    #[test]
    fn content_entirely_right_of_the_page_is_the_page_plus_the_reach_to_it() {
        assert_eq!(
            of_box(2500.0, 100.0, 2600.0, 200.0),
            rect(0.0, 0.0, 2688.0, 1536.0)
        );
    }

    #[test]
    fn text_is_the_glyph_bounds_moved_by_position() {
        // 1700 .. 2300 across: 2300 + 64 = 2364, up to 2368
        assert_eq!(
            text((1700.0, 200.0), 0.0, Some(600.0)),
            rect(0.0, 0.0, 2368.0, 1536.0)
        );
        // past the left edge
        assert_eq!(text((-200.0, 200.0), 0.0, Some(600.0)).x, -320.0);
    }

    #[test]
    fn a_strokes_half_width_counts_as_content() {
        // glyphs end exactly at the page's right edge; a 20 px stroke reaches 10 px past it
        assert_eq!(text((1448.0, 200.0), 0.0, Some(600.0)), PAGE);
        assert_eq!(
            text((1448.0, 200.0), 20.0, Some(600.0)).w,
            2048.0 + 64.0 + 64.0
        );
    }

    #[test]
    fn text_without_geometry_or_with_empty_bounds_is_the_page() {
        assert_eq!(text((-500.0, 0.0), 0.0, None), PAGE);
    }

    #[test]
    fn a_vector_layer_with_no_paths_is_the_page() {
        assert_eq!(raster_rect_for(&RectNode::Vector { paths: &[] }, DOC), PAGE);
    }

    #[test]
    fn the_frame_is_source_size_for_pixel_and_the_page_otherwise() {
        let pixel = RectNode::Pixel {
            source_size: [10.0, 20.0],
        };
        assert_eq!(logical_frame_for(&pixel, DOC), rect(0.0, 0.0, 10.0, 20.0));
        let v = RectNode::Vector { paths: &[] };
        assert_eq!(logical_frame_for(&v, DOC), PAGE);
    }

    // The cases of src/scene/vectorBounds.test.ts.

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn no_paths_or_no_anchors_is_none() {
        assert_eq!(vector_content_bounds(&[]), None);
        assert_eq!(
            vector_content_bounds(&[VectorPath {
                anchors: vec![],
                closed: false
            }]),
            None
        );
    }

    #[test]
    fn a_straight_line_polygon_is_the_bbox_of_its_corners() {
        let paths = [VectorPath {
            anchors: vec![corner(10.0, 20.0), corner(50.0, 20.0), corner(30.0, 60.0)],
            closed: true,
        }];
        assert_eq!(
            vector_content_bounds(&paths),
            Some(rect(10.0, 20.0, 40.0, 40.0))
        );
    }

    #[test]
    fn an_open_path_has_no_wrap_around_segment_and_still_covers_all_anchors() {
        let paths = [VectorPath {
            anchors: vec![corner(0.0, 0.0), corner(10.0, 5.0)],
            closed: false,
        }];
        assert_eq!(
            vector_content_bounds(&paths),
            Some(rect(0.0, 0.0, 10.0, 5.0))
        );
    }

    #[test]
    fn a_bulging_segment_reaches_its_curve_extrema_not_the_control_point_hull() {
        // Horizontal segment (0,0)-(30,0) with both handles pulled to y=-30: the curve's
        // topmost point is y = -22.5 (t=0.5), not -30.
        let paths = [VectorPath {
            anchors: vec![
                Anchor {
                    point: pt(0.0, 0.0),
                    handle_in: None,
                    handle_out: Some(pt(10.0, -30.0)),
                },
                Anchor {
                    point: pt(30.0, 0.0),
                    handle_in: Some(pt(20.0, -30.0)),
                    handle_out: None,
                },
            ],
            closed: false,
        }];
        let b = vector_content_bounds(&paths).unwrap();
        assert!((b.y + 22.5).abs() < 1e-5, "{b:?}");
        assert!((b.h - 22.5).abs() < 1e-5, "{b:?}");
        assert_eq!((b.x, b.w), (0.0, 30.0));
    }

    #[test]
    fn several_paths_union_into_one_box() {
        let paths = [
            VectorPath {
                anchors: vec![corner(0.0, 0.0), corner(10.0, 10.0)],
                closed: false,
            },
            VectorPath {
                anchors: vec![corner(90.0, 90.0), corner(100.0, 100.0)],
                closed: false,
            },
        ];
        assert_eq!(
            vector_content_bounds(&paths),
            Some(rect(0.0, 0.0, 100.0, 100.0))
        );
    }

    #[test]
    fn a_closed_wrap_around_segment_with_handles_counts_toward_the_box() {
        // Two anchors; the closing segment bulges right via its handles. The forward segment
        // (0,0)-(0,30) is straight (no handleOut / handleIn on that side); the wrap segment
        // (0,30)-(0,0) uses handleOut/handleIn at x=40, whose curve peaks at x = 30.
        let paths = [VectorPath {
            anchors: vec![
                Anchor {
                    point: pt(0.0, 0.0),
                    handle_in: Some(pt(40.0, 0.0)),
                    handle_out: None,
                },
                Anchor {
                    point: pt(0.0, 30.0),
                    handle_in: None,
                    handle_out: Some(pt(40.0, 30.0)),
                },
            ],
            closed: true,
        }];
        let b = vector_content_bounds(&paths).unwrap();
        assert_eq!(b.x, 0.0);
        assert!((b.w - 30.0).abs() < 1e-5, "{b:?}");
    }
}
