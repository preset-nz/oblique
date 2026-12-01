/// A 2D affine map, the Canvas matrix: `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aff(pub [f64; 6]);

impl Aff {
    pub const IDENTITY: Aff = Aff([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// `self` applied after `o`, as Canvas does when a transform call follows another.
    pub fn mul(self, o: Aff) -> Aff {
        let [a, b, c, d, e, f] = self.0;
        let [a2, b2, c2, d2, e2, f2] = o.0;
        Aff([
            a * a2 + c * b2,
            b * a2 + d * b2,
            a * c2 + c * d2,
            b * c2 + d * d2,
            a * e2 + c * f2 + e,
            b * e2 + d * f2 + f,
        ])
    }

    pub fn translate(x: f64, y: f64) -> Aff {
        Aff([1.0, 0.0, 0.0, 1.0, x, y])
    }

    pub fn scale(x: f64, y: f64) -> Aff {
        Aff([x, 0.0, 0.0, y, 0.0, 0.0])
    }

    pub fn rotate(r: f64) -> Aff {
        let (s, c) = r.sin_cos();
        Aff([c, s, -s, c, 0.0, 0.0])
    }

    /// A whole-pixel shift and nothing else: sampling needs no filtering.
    pub fn is_pixel_aligned(&self) -> bool {
        let [a, b, c, d, e, f] = self.0;
        (a - 1.0).abs() < 1e-9
            && (d - 1.0).abs() < 1e-9
            && b.abs() < 1e-9
            && c.abs() < 1e-9
            && (e - e.round()).abs() < 1e-6
            && (f - f.round()).abs() < 1e-6
    }

    /// `None` when the map collapses an axis (a zero scale draws nothing).
    pub fn invert(&self) -> Option<Aff> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let (ia, ib, ic, id) = (d / det, -b / det, -c / det, a / det);
        Some(Aff([
            ia,
            ib,
            ic,
            id,
            -(ia * e + ic * f),
            -(ib * e + id * f),
        ]))
    }

    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn a_node_transform_turns_about_the_nodes_centre() {
        // withNodeTransform: translate(t), translate(c), rotate, scale, translate(-c)
        let (cx, cy) = (50.0, 20.0);
        let m = Aff::translate(10.0, 5.0)
            .mul(Aff::translate(cx, cy))
            .mul(Aff::rotate(std::f64::consts::FRAC_PI_2))
            .mul(Aff::scale(2.0, 1.0))
            .mul(Aff::translate(-cx, -cy));
        // the centre only moves by the translation
        assert!(close(m.apply(cx, cy), (60.0, 25.0)));
        // a point 10 right of the centre: scaled to 20, then turned a quarter to point down
        assert!(close(m.apply(cx + 10.0, cy), (60.0, 45.0)));
    }

    #[test]
    fn inverse_undoes_the_map_and_a_zero_scale_has_none() {
        let m = Aff::translate(3.0, -2.0)
            .mul(Aff::rotate(0.7))
            .mul(Aff::scale(1.5, 0.5));
        let inv = m.invert().unwrap();
        let (x, y) = m.apply(12.0, 34.0);
        assert!(close(inv.apply(x, y), (12.0, 34.0)));
        assert!(Aff::scale(0.0, 1.0).invert().is_none());
    }

    #[test]
    fn only_a_whole_pixel_shift_is_aligned() {
        assert!(Aff::translate(4.0, -7.0).is_pixel_aligned());
        assert!(!Aff::translate(4.5, 0.0).is_pixel_aligned());
        assert!(!Aff::rotate(0.1).is_pixel_aligned());
        assert!(!Aff::scale(0.5, 0.5).is_pixel_aligned());
    }
}
