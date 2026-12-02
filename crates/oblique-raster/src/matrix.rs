//! The matrices of `src/scene/maskRasterize.ts`, in the same arithmetic (f64, same operation
//! order), so a plane is placed where today's is.

use oblique_model::Transform2D;

use crate::Point;

/// Column-major 2D affine matrix, `[a, b, c, d, e, f]` as `ctx.setTransform` takes it:
/// `x' = a x + c y + e`, `y' = b x + d y + f`.
pub type Matrix2D = [f64; 6];

pub const IDENTITY: Matrix2D = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Document space to node-local for a node with transform `t` and source extent `w` x `h`: the
/// inverse of `world = centre + R(rotation) S(scale) (local - localCentre)`. A zero scale reads
/// as zero (its inverse is 0, not infinity).
pub fn doc_to_local_matrix(t: &Transform2D, w: f64, h: f64) -> Matrix2D {
    let (cos, sin) = (t.rotation.cos(), t.rotation.sin());
    let sx = if t.scale_x == 0.0 {
        0.0
    } else {
        1.0 / t.scale_x
    };
    let sy = if t.scale_y == 0.0 {
        0.0
    } else {
        1.0 / t.scale_y
    };
    let cx = t.x + w / 2.0;
    let cy = t.y + h / 2.0;

    // Row 1 of S^-1 R^-1 is (cos, sin) / scaleX; row 2 is (-sin, cos) / scaleY.
    let a = cos * sx;
    let c = sin * sx;
    let b = -sin * sy;
    let d = cos * sy;
    let e = w / 2.0 - (a * cx + c * cy);
    let f = h / 2.0 - (b * cx + d * cy);
    [a, b, c, d, e, f]
}

/// The forward companion: a node's placement, local space to composited document space (scale
/// and turn about the raster centre), the compositor's `withNodeTransform` convention. The exact
/// algebraic inverse of [`doc_to_local_matrix`] for the same `(t, w, h)`.
pub fn local_to_doc_matrix(t: &Transform2D, w: f64, h: f64) -> Matrix2D {
    let (cos, sin) = (t.rotation.cos(), t.rotation.sin());
    let cx = t.x + w / 2.0;
    let cy = t.y + h / 2.0;

    let a = cos * t.scale_x;
    let b = sin * t.scale_x;
    let c = -sin * t.scale_y;
    let d = cos * t.scale_y;
    let e = cx - (a * (w / 2.0) + c * (h / 2.0));
    let f = cy - (b * (w / 2.0) + d * (h / 2.0));
    [a, b, c, d, e, f]
}

/// Apply a matrix to a point.
pub fn apply_matrix(m: &Matrix2D, x: f64, y: f64) -> Point {
    Point {
        x: m[0] * x + m[2] * y + m[4],
        y: m[1] * x + m[3] * y + m[5],
    }
}

/// `m1 . m2`: the matrix that applies `m2` first, then `m1`. (Canvas's `ctx.transform(m2)` after
/// `setTransform(m1)` leaves exactly this.)
pub fn multiply_matrix(m1: &Matrix2D, m2: &Matrix2D) -> Matrix2D {
    [
        m1[0] * m2[0] + m1[2] * m2[1],
        m1[1] * m2[0] + m1[3] * m2[1],
        m1[0] * m2[2] + m1[2] * m2[3],
        m1[1] * m2[2] + m1[3] * m2[3],
        m1[0] * m2[4] + m1[2] * m2[5] + m1[4],
        m1[1] * m2[4] + m1[3] * m2[5] + m1[5],
    ]
}

/// Driver-local px (its source extent) to the consumer's cook buffer px: the driver's placement
/// into the document, the document into the consumer's local frame (its current transform), then
/// the cook factor. `consumer_origin` is the consumer's raster rect origin; an origin of zero
/// keeps the matrix exactly as it was.
pub fn driver_to_target_matrix(
    driver_transform: &Transform2D,
    driver_source_size: [f64; 2],
    consumer_transform: &Transform2D,
    consumer_source_size: [f64; 2],
    factor: f64,
    consumer_origin: Point,
) -> Matrix2D {
    let to_doc = local_to_doc_matrix(
        driver_transform,
        driver_source_size[0],
        driver_source_size[1],
    );
    let to_consumer = doc_to_local_matrix(
        consumer_transform,
        consumer_source_size[0],
        consumer_source_size[1],
    );
    // target = factor * (local - origin)
    let ex = if consumer_origin.x == 0.0 {
        0.0
    } else {
        -consumer_origin.x * factor
    };
    let ey = if consumer_origin.y == 0.0 {
        0.0
    } else {
        -consumer_origin.y * factor
    };
    multiply_matrix(
        &[factor, 0.0, 0.0, factor, ex, ey],
        &multiply_matrix(&to_consumer, &to_doc),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: Transform2D = Transform2D {
        x: 0.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
    };
    fn at(m: &Matrix2D, x: f64, y: f64) -> (f64, f64) {
        let p = apply_matrix(m, x, y);
        (p.x, p.y)
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 0.005, "{a} vs {b}");
    }

    // The cases of src/scene/maskRasterize.test.ts, `toEqual` as `==`, `toBeCloseTo` as 0.005.

    #[test]
    fn doc_to_local_identity_maps_straight_through() {
        let m = doc_to_local_matrix(&ID, 100.0, 50.0);
        assert_eq!(at(&m, 0.0, 0.0), (0.0, 0.0));
        assert_eq!(at(&m, 100.0, 50.0), (100.0, 50.0));
    }

    #[test]
    fn doc_to_local_undoes_a_pure_translation() {
        let m = doc_to_local_matrix(
            &Transform2D {
                x: 30.0,
                y: -10.0,
                ..ID
            },
            100.0,
            50.0,
        );
        assert_eq!(at(&m, 30.0, -10.0), (0.0, 0.0));
        assert_eq!(at(&m, 130.0, 40.0), (100.0, 50.0));
    }

    #[test]
    fn doc_to_local_undoes_scale_about_the_node_centre() {
        let t = Transform2D {
            scale_x: 2.0,
            scale_y: 2.0,
            ..ID
        };
        let m = doc_to_local_matrix(&t, 100.0, 50.0);
        assert_eq!(at(&m, 50.0, 25.0), (50.0, 25.0));
        assert_eq!(at(&m, 150.0, 75.0), (100.0, 50.0));
    }

    #[test]
    fn doc_to_local_undoes_a_90_degree_rotation_about_the_node_centre() {
        let t = Transform2D {
            rotation: std::f64::consts::FRAC_PI_2,
            ..ID
        };
        let m = doc_to_local_matrix(&t, 100.0, 50.0);
        let (x, y) = at(&m, 50.0, 75.0);
        near(x, 100.0);
        near(y, 25.0);
    }

    #[test]
    fn doc_to_local_with_a_zero_scale_reads_zero_not_infinity() {
        let t = Transform2D { scale_x: 0.0, ..ID };
        let m = doc_to_local_matrix(&t, 10.0, 10.0);
        assert!(m.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn local_to_doc_is_the_exact_inverse_of_doc_to_local() {
        let t = Transform2D {
            x: 37.0,
            y: -12.0,
            scale_x: 1.8,
            scale_y: 0.6,
            rotation: 0.7,
        };
        let fwd = local_to_doc_matrix(&t, 100.0, 50.0);
        let inv = doc_to_local_matrix(&t, 100.0, 50.0);
        for (px, py) in [(0.0, 0.0), (100.0, 50.0), (12.5, 43.0)] {
            let (dx, dy) = at(&fwd, px, py);
            let (x, y) = at(&inv, dx, dy);
            near(x, px);
            near(y, py);
        }
    }

    #[test]
    fn local_to_doc_places_a_pure_translation_where_the_compositor_paints_it() {
        let m = local_to_doc_matrix(
            &Transform2D {
                x: 30.0,
                y: -10.0,
                ..ID
            },
            100.0,
            50.0,
        );
        assert_eq!(at(&m, 0.0, 0.0), (30.0, -10.0));
        assert_eq!(at(&m, 100.0, 50.0), (130.0, 40.0));
    }

    #[test]
    fn driver_with_a_consumer_raster_that_starts_left_of_and_above_its_frame_lands_further_in() {
        let consumer = Transform2D {
            rotation: 0.3,
            x: 5.0,
            ..ID
        };
        let m = |origin| {
            driver_to_target_matrix(&ID, [100.0, 80.0], &consumer, [200.0, 160.0], 0.5, origin)
        };
        let zero = Point { x: 0.0, y: 0.0 };
        for (px, py) in [(0.0, 0.0), (40.0, 70.0), (100.0, 80.0)] {
            let flat = at(&m(zero), px, py);
            let grown = at(
                &m(Point {
                    x: -64.0,
                    y: -128.0,
                }),
                px,
                py,
            );
            near(grown.0, flat.0 + 32.0);
            near(grown.1, flat.1 + 64.0);
        }
        // an origin of zero is exactly the matrix it always was
        assert_eq!(
            m(zero),
            driver_to_target_matrix(&ID, [100.0, 80.0], &consumer, [200.0, 160.0], 0.5, zero)
        );
    }

    #[test]
    fn driver_unmoved_layers_of_one_size_map_straight_through_scaled_to_the_cook_level() {
        let z = Point { x: 0.0, y: 0.0 };
        let m = driver_to_target_matrix(&ID, [100.0, 80.0], &ID, [100.0, 80.0], 0.5, z);
        assert_eq!(at(&m, 0.0, 0.0), (0.0, 0.0));
        assert_eq!(at(&m, 100.0, 80.0), (50.0, 40.0));
    }

    #[test]
    fn driver_moved_right_lands_right_and_moves_with_a_consumer_that_moved_too() {
        let z = Point { x: 0.0, y: 0.0 };
        let moved = Transform2D {
            x: 20.0,
            y: 5.0,
            ..ID
        };
        let m = driver_to_target_matrix(&moved, [100.0, 80.0], &ID, [100.0, 80.0], 1.0, z);
        assert_eq!(at(&m, 0.0, 0.0), (20.0, 5.0));
        let both = driver_to_target_matrix(&moved, [100.0, 80.0], &moved, [100.0, 80.0], 1.0, z);
        let (x, y) = at(&both, 30.0, 40.0);
        near(x, 30.0);
        near(y, 40.0);
    }

    #[test]
    fn driver_goes_through_scale_and_rotation_of_both_layers() {
        let z = Point { x: 0.0, y: 0.0 };
        let d = Transform2D {
            x: 3.0,
            y: -7.0,
            scale_x: 1.5,
            scale_y: 0.5,
            rotation: 0.4,
        };
        let c = Transform2D {
            x: -12.0,
            y: 9.0,
            scale_x: 2.0,
            scale_y: -1.0,
            rotation: -1.1,
        };
        let m = driver_to_target_matrix(&d, [64.0, 48.0], &c, [100.0, 80.0], 0.25, z);
        let doc = apply_matrix(&local_to_doc_matrix(&d, 64.0, 48.0), 10.0, 20.0);
        let local = apply_matrix(&doc_to_local_matrix(&c, 100.0, 80.0), doc.x, doc.y);
        let (x, y) = at(&m, 10.0, 20.0);
        near(x, local.x * 0.25);
        near(y, local.y * 0.25);
    }

    #[test]
    fn multiply_applies_the_right_hand_matrix_first() {
        let translate = [1.0, 0.0, 0.0, 1.0, 10.0, 0.0];
        let scale = [2.0, 0.0, 0.0, 2.0, 0.0, 0.0];
        assert_eq!(
            at(&multiply_matrix(&scale, &translate), 1.0, 1.0),
            (22.0, 2.0)
        );
    }
}
