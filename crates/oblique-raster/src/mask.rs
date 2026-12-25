//! The plane maths of the masks: the feather's box blur, invert, and the pixel mask's plane.
//! Ported number for number from JavaScript: the blur keeps its planes in `f32` (a
//! `Float32Array` there) and its running sums in `f64` (a JS number), and every JS `Math.round`
//! is `floor(x + 0.5)`, which differs from Rust's `round` on negative halves.

use serde::Deserialize;

/// JS `Math.round`: halves go toward positive infinity.
pub(crate) fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// Three-pass box blur approximating a gaussian of sigma about `radius` (Kovesi's sizes) on a
/// single-channel plane, in place (measured at 0.96-0.99 x radius for radius 4-30). Three box
/// passes are indistinguishable from a true gaussian for a feather, and each is a running sum,
/// O(px) whatever the radius. A radius that rounds below 1 is a no-op. `radius` is in
/// target-resolution px: the caller scales `featherPx` by the cook factor first.
pub fn box_blur_mask(data: &mut [u8], width: usize, height: usize, radius: f64) {
    let r = js_round(radius);
    if r < 1.0 {
        return;
    }
    let boxes = box_sizes_for_gaussian(r, 3);
    let mut scratch = vec![0f32; data.len()];
    let mut plane: Vec<f32> = data.iter().map(|&v| v as f32).collect();
    for size in boxes {
        box_blur_pass(&mut plane, &mut scratch, width, height, (size - 1.0) / 2.0);
    }
    for (out, v) in data.iter_mut().zip(&plane) {
        *out = js_round(*v as f64).clamp(0.0, 255.0) as u8;
    }
}

/// The standard box-size derivation for approximating a gaussian with `n` box passes.
fn box_sizes_for_gaussian(sigma: f64, n: usize) -> Vec<f64> {
    let nf = n as f64;
    let w_ideal = ((12.0 * sigma * sigma) / nf + 1.0).sqrt();
    let mut wl = w_ideal.floor();
    if wl % 2.0 == 0.0 {
        wl -= 1.0;
    }
    let wu = wl + 2.0;
    let m_ideal =
        (12.0 * sigma * sigma - nf * wl * wl - 4.0 * nf * wl - 3.0 * nf) / (-4.0 * wl - 4.0);
    let m = js_round(m_ideal);
    (0..n)
        .map(|i| if (i as f64) < m { wl } else { wu })
        .collect()
}

fn clamp_index(i: i64, n: usize) -> usize {
    if i < 0 {
        0
    } else if i >= n as i64 {
        n - 1
    } else {
        i as usize
    }
}

/// One horizontal and one vertical running-sum box pass with edge clamping.
fn box_blur_pass(plane: &mut [f32], scratch: &mut [f32], width: usize, height: usize, r: f64) {
    let rr = js_round(r).max(0.0) as i64;
    let norm = 1.0 / (2 * rr + 1) as f64;

    // Horizontal: plane -> scratch.
    for y in 0..height {
        let row = y * width;
        let mut sum = 0f64;
        for x in -rr..=rr {
            sum += plane[row + clamp_index(x, width)] as f64;
        }
        for x in 0..width as i64 {
            scratch[row + x as usize] = (sum * norm) as f32;
            sum += plane[row + clamp_index(x + rr + 1, width)] as f64
                - plane[row + clamp_index(x - rr, width)] as f64;
        }
    }

    // Vertical: scratch -> plane.
    for x in 0..width {
        let mut sum = 0f64;
        for y in -rr..=rr {
            sum += scratch[clamp_index(y, height) * width + x] as f64;
        }
        for y in 0..height as i64 {
            plane[y as usize * width + x] = (sum * norm) as f32;
            sum += scratch[clamp_index(y + rr + 1, height) * width + x] as f64
                - scratch[clamp_index(y - rr, height) * width + x] as f64;
        }
    }
}

/// In place `255 - v`: the mask's `invert` flag, applied after feathering.
pub fn invert_mask(data: &mut [u8]) {
    for v in data {
        *v = 255 - *v;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PixelChannel {
    Luminance,
    Alpha,
}

/// What a pixel-driven mask reads its driver through (`PixelMaskRef`, less its layer).
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct PixelMaskRef {
    pub channel: PixelChannel,
    pub low: f64,
    pub high: f64,
    pub invert: bool,
}

/// Rec. 709 luma weights: `sidecar/ops/__init__.py`'s `LUMA_*709`, the ones `desaturate` uses.
const LUMA_R709: f64 = 0.2126;
const LUMA_G709: f64 = 0.7152;
const LUMA_B709: f64 = 0.0722;

/// A driver's sampled straight-alpha RGBA8 pixels to the single-channel plane the sidecar blends
/// by. `luminance` is Rec. 709 on the stored sRGB bytes times alpha (a transparent pixel reads as
/// black); `alpha` is the alpha channel. `low` maps to 0 and `high` to 1, linear and clamped
/// (`high < low` runs the ramp backwards, `high == low` is a hard step); `invert` flips after.
pub fn pixel_mask_plane(rgba: &[u8], reference: &PixelMaskRef) -> Vec<u8> {
    let span = reference.high - reference.low;
    rgba.chunks_exact(4)
        .map(|p| {
            let alpha = p[3] as f64 / 255.0;
            let v = match reference.channel {
                PixelChannel::Alpha => alpha,
                PixelChannel::Luminance => {
                    ((LUMA_R709 * p[0] as f64 + LUMA_G709 * p[1] as f64 + LUMA_B709 * p[2] as f64)
                        / 255.0)
                        * alpha
                }
            };
            let mut t = if span == 0.0 {
                if v >= reference.low {
                    1.0
                } else {
                    0.0
                }
            } else {
                (v - reference.low) / span
            };
            t = t.clamp(0.0, 1.0);
            if reference.invert {
                t = 1.0 - t;
            }
            js_round(t * 255.0) as u8
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_radius_below_one_is_a_no_op() {
        let mut data = [0u8, 255, 0, 0];
        box_blur_mask(&mut data, 4, 1, 0.4);
        assert_eq!(data, [0, 255, 0, 0]);
    }

    #[test]
    fn a_uniform_plane_stays_uniform() {
        let mut data = vec![200u8; 16 * 16];
        box_blur_mask(&mut data, 16, 16, 3.0);
        assert!(data.iter().all(|&v| v == 200));
    }

    #[test]
    fn a_hard_edge_spreads_into_a_monotonic_ramp() {
        let width = 32;
        let mut data = vec![0u8; width];
        data[..16].fill(255);
        box_blur_mask(&mut data, width, 1, 4.0);
        for x in 1..width {
            assert!(
                data[x] <= data[x - 1],
                "x {x}: {} after {}",
                data[x],
                data[x - 1]
            );
        }
        assert_eq!(data[0], 255);
        assert_eq!(data[width - 1], 0);
        assert!(data[15] < 255);
        assert!(data[16] > 0);
    }

    #[test]
    fn a_centred_spike_blurs_symmetrically() {
        let width = 17;
        let mut data = vec![0u8; width];
        data[8] = 255;
        box_blur_mask(&mut data, width, 1, 2.0);
        for d in 1..=8 {
            assert_eq!(data[8 - d], data[8 + d], "d {d}");
        }
        assert!(data[8] > data[7]);
    }

    #[test]
    fn the_box_sizes_are_kovesis() {
        // read off the TypeScript this was ported from (run under Node)
        assert_eq!(box_sizes_for_gaussian(3.0, 3), vec![5.0, 5.0, 7.0]);
        assert_eq!(box_sizes_for_gaussian(1.0, 3), vec![1.0, 1.0, 3.0]);
        assert_eq!(box_sizes_for_gaussian(2.0, 3), vec![3.0, 3.0, 5.0]);
        assert_eq!(box_sizes_for_gaussian(7.0, 3), vec![13.0, 13.0, 15.0]);
        // a negative m (small sigma) rounds as JS does, toward positive infinity
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(0.5), 1.0);
    }

    #[test]
    fn invert_flips_every_value() {
        let mut data = [0u8, 64, 255];
        invert_mask(&mut data);
        assert_eq!(data, [255, 191, 0]);
    }

    fn lum() -> PixelMaskRef {
        PixelMaskRef {
            channel: PixelChannel::Luminance,
            low: 0.0,
            high: 1.0,
            invert: false,
        }
    }

    #[test]
    fn luminance_is_rec_709_on_the_stored_bytes() {
        let rgba = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255];
        assert_eq!(
            pixel_mask_plane(&rgba, &lum()),
            vec![
                js_round(0.2126 * 255.0) as u8,
                js_round(0.7152 * 255.0) as u8,
                js_round(0.0722 * 255.0) as u8
            ]
        );
        assert_eq!(
            pixel_mask_plane(&[255, 255, 255, 255, 0, 0, 0, 255], &lum()),
            vec![255, 0]
        );
    }

    #[test]
    fn luminance_is_weighted_by_alpha_and_alpha_reads_alpha() {
        assert_eq!(
            pixel_mask_plane(&[255, 255, 255, 0, 255, 255, 255, 128], &lum()),
            vec![0, 128]
        );
        let alpha = PixelMaskRef {
            channel: PixelChannel::Alpha,
            ..lum()
        };
        assert_eq!(pixel_mask_plane(&[0, 0, 0, 200], &alpha), vec![200]);
    }

    #[test]
    fn low_maps_to_zero_and_high_to_one_clamped_then_inverted() {
        let greys = [51, 51, 51, 255, 128, 128, 128, 255, 204, 204, 204, 255]; // 0.2, ~0.5, 0.8
        let levels = PixelMaskRef {
            low: 0.2,
            high: 0.8,
            ..lum()
        };
        assert_eq!(pixel_mask_plane(&greys, &levels), vec![0, 128, 255]);
        assert_eq!(
            pixel_mask_plane(
                &greys,
                &PixelMaskRef {
                    invert: true,
                    ..levels
                }
            ),
            vec![255, 127, 0]
        );
        // high below low runs the ramp backwards; equal levels are a hard step
        assert_eq!(
            pixel_mask_plane(
                &greys,
                &PixelMaskRef {
                    low: 0.8,
                    high: 0.2,
                    ..lum()
                }
            ),
            vec![255, 127, 0]
        );
        assert_eq!(
            pixel_mask_plane(
                &greys,
                &PixelMaskRef {
                    low: 0.5,
                    high: 0.5,
                    ..lum()
                }
            ),
            vec![0, 255, 255]
        );
    }
}
