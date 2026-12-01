//! The PNG chunks that say what a picture's numbers mean when there is no profile: `iCCP`
//! (the profile itself, which the decoder hands over), `sRGB`, `gAMA` and `cHRM`.

/// What a PNG's colour chunks say. A profile (`iCCP`) outranks `sRGB`, which outranks the rest,
/// as the PNG specification orders them, and as the webview treats them (measured: an `sRGB`
/// chunk beside a `gAMA` of 1.0 leaves the picture alone).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PngColour {
    pub has_profile: bool,
    pub srgb: bool,
    /// The file gamma (`gAMA`), 1.0 for linear.
    pub gamma: Option<f64>,
    /// `cHRM`: white point, then red, green and blue, each as x, y.
    pub chromaticities: Option<[f64; 8]>,
}

/// Reads the chunks up to the first `IDAT`. A file that isn't laid out as a PNG gives nothing.
pub fn png_colour(bytes: &[u8]) -> PngColour {
    let mut out = PngColour::default();
    let mut at = 8;
    while at + 8 <= bytes.len() {
        let len =
            u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize;
        let kind = &bytes[at + 4..at + 8];
        let Some(data) = bytes.get(at + 8..at + 8 + len) else {
            break;
        };
        match kind {
            b"iCCP" => out.has_profile = true,
            b"sRGB" => out.srgb = true,
            b"gAMA" if len == 4 => {
                let v = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                if v > 0 {
                    out.gamma = Some(v as f64 / 100_000.0);
                }
            }
            b"cHRM" if len == 32 => {
                let mut v = [0.0; 8];
                for (i, c) in data.chunks_exact(4).enumerate() {
                    v[i] = u32::from_be_bytes([c[0], c[1], c[2], c[3]]) as f64 / 100_000.0;
                }
                out.chromaticities = Some(v);
            }
            b"IDAT" | b"IEND" => break,
            _ => {}
        }
        at += 12 + len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = (data.len() as u32).to_be_bytes().to_vec();
        c.extend(kind);
        c.extend(data);
        c.extend([0; 4]); // the CRC isn't read
        c
    }

    #[test]
    fn reads_gamma_and_stops_at_the_pixels() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(chunk(b"IHDR", &[0; 13]));
        png.extend(chunk(b"gAMA", &45455u32.to_be_bytes()));
        png.extend(chunk(b"IDAT", &[]));
        png.extend(chunk(b"sRGB", &[0]));
        let c = png_colour(&png);
        assert_eq!(c.gamma, Some(0.45455));
        assert!(!c.srgb && !c.has_profile);
    }

    #[test]
    fn a_cut_off_chunk_gives_what_came_before() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(chunk(b"sRGB", &[0]));
        png.extend([0, 0, 1, 0, b'g', b'A', b'M', b'A', 1]);
        assert!(png_colour(&png).srgb);
    }
}
