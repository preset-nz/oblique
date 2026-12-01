//! A PNG with a `gAMA` chunk (and maybe `cHRM`) and no profile: the numbers are encoded with that
//! gamma, in those primaries. The webview converts them to sRGB, so this does: decode the gamma,
//! take the primaries to sRGB's through XYZ, encode with the sRGB curve, clip. Measured: a `gAMA`
//! of 1.0 lifts a grey ramp as the sRGB curve does (not a plain 2.2 power), `gAMA` 0.45455 with
//! `cHRM` at P3's primaries gives the colours a P3 profile does, and `cHRM` alone is ignored.

type M3 = [[f64; 3]; 3];

const SRGB_PRIMARIES: [(f64, f64); 3] = [(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)];
const D65: (f64, f64) = (0.3127, 0.3290);
const BRADFORD: M3 = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

fn mul(a: &M3, b: &M3) -> M3 {
    let mut o = [[0.0; 3]; 3];
    for (i, row) in o.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    o
}

fn vec(m: &M3, v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| (0..3).map(|k| m[i][k] * v[k]).sum())
}

fn inv(m: &M3) -> M3 {
    let [[a, b, c], [d, e, f], [g, h, i]] = *m;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    [
        [
            (e * i - f * h) / det,
            (c * h - b * i) / det,
            (b * f - c * e) / det,
        ],
        [
            (f * g - d * i) / det,
            (a * i - c * g) / det,
            (c * d - a * f) / det,
        ],
        [
            (d * h - e * g) / det,
            (b * g - a * h) / det,
            (a * e - b * d) / det,
        ],
    ]
}

fn xyz(x: f64, y: f64) -> [f64; 3] {
    [x / y, 1.0, (1.0 - x - y) / y]
}

/// RGB (linear) to XYZ for these primaries and this white.
fn rgb_to_xyz(p: [(f64, f64); 3], white: (f64, f64)) -> M3 {
    let cols = p.map(|(x, y)| xyz(x, y));
    let m: M3 = [0, 1, 2].map(|i| [cols[0][i], cols[1][i], cols[2][i]]);
    let s = vec(&inv(&m), xyz(white.0, white.1));
    [0, 1, 2].map(|i| [m[i][0] * s[0], m[i][1] * s[1], m[i][2] * s[2]])
}

/// The Bradford adaptation from one white to another.
fn adapt(from: (f64, f64), to: (f64, f64)) -> M3 {
    let a = vec(&BRADFORD, xyz(from.0, from.1));
    let b = vec(&BRADFORD, xyz(to.0, to.1));
    let scale: M3 = [
        [b[0] / a[0], 0.0, 0.0],
        [0.0, b[1] / a[1], 0.0],
        [0.0, 0.0, b[2] / a[2]],
    ];
    mul(&inv(&BRADFORD), &mul(&scale, &BRADFORD))
}

fn srgb_encode(l: f64) -> f64 {
    let l = l.clamp(0.0, 1.0);
    if l <= 0.003_130_8 {
        12.92 * l
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

/// Converts straight RGBA8 in place from `gamma` (and `chromaticities`, white then red, green and
/// blue as x, y) to sRGB. Alpha is left as it is.
pub fn gamma_to_srgb(data: &mut [u8], gamma: f64, chromaticities: Option<[f64; 8]>) {
    let decode: Vec<f64> = (0..256)
        .map(|v| (v as f64 / 255.0).powf(1.0 / gamma))
        .collect();
    let encode: Vec<u8> = (0..=4095)
        .map(|i| (srgb_encode(i as f64 / 4095.0) * 255.0).round() as u8)
        .collect();
    let to_code = |l: f64| encode[(l.clamp(0.0, 1.0) * 4095.0).round() as usize];
    let matrix = chromaticities.map(|c| {
        let white = (c[0], c[1]);
        let to_xyz = rgb_to_xyz([(c[2], c[3]), (c[4], c[5]), (c[6], c[7])], white);
        let adapted = mul(&adapt(white, D65), &to_xyz);
        mul(&inv(&rgb_to_xyz(SRGB_PRIMARIES, D65)), &adapted)
    });
    for px in data.chunks_exact_mut(4) {
        let lin = [
            decode[px[0] as usize],
            decode[px[1] as usize],
            decode[px[2] as usize],
        ];
        let out = match &matrix {
            Some(m) => vec(m, lin),
            None => lin,
        };
        for k in 0..3 {
            px[k] = to_code(out[k]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_srgb_gamma_leaves_a_grey_alone_within_a_few_levels() {
        // from the mid-tones up: gamma 2.2 and the sRGB curve part ways in the deepest shadows
        let mut data: Vec<u8> = (100..=255u8).flat_map(|v| [v, v, v, 255]).collect();
        let before = data.clone();
        gamma_to_srgb(&mut data, 0.45455, None);
        for (a, b) in data.iter().zip(&before) {
            assert!(a.abs_diff(*b) <= 4, "{a} vs {b}");
        }
    }

    #[test]
    fn linear_data_is_lifted_by_the_srgb_curve() {
        // sRGB encodes linear 0.2118 as 0.4975, which is code 127
        let mut data = vec![54, 54, 54, 255];
        gamma_to_srgb(&mut data, 1.0, None);
        assert_eq!(data[..3], [127, 127, 127]);
    }

    #[test]
    fn srgb_primaries_given_explicitly_change_nothing() {
        let mut data = vec![200, 100, 50, 255];
        let want = data.clone();
        let c = [0.3127, 0.3290, 0.64, 0.33, 0.30, 0.60, 0.15, 0.06];
        gamma_to_srgb(&mut data, 0.45455, Some(c));
        for (a, b) in data.iter().zip(&want) {
            assert!(a.abs_diff(*b) <= 4);
        }
    }
}
