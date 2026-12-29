use oblique_model::Rgba8;
use preset_image::{read_image_file, FileError};

use crate::ImageError;

/// A PNG or JPEG as the cook sees it: straight-alpha sRGB RGBA8, turned upright, `width` and
/// `height` as `createImageBitmap` reports them (swapped for EXIF orientations 5 to 8).
///
/// The file is read by `preset-image` ([`read_image_file`]), whose README says what it does with
/// orientation, colour profiles, gamma and 16-bit samples, and what it refuses. The rules are
/// what the webview does, as measured on the parity dumps (`tests/parity.rs`).
///
/// One thing is added here, because it is the canvas's and not the file's: **the canvas holds
/// premultiplied alpha**, so colour is rounded to what alpha can carry and comes back out:
/// `(c * a + 127) / 255`, then `(p * 255 + a / 2) / a`. Exact on a table of every colour value
/// at alpha 1 to 32.
pub fn decode(bytes: &[u8]) -> Result<Rgba8, ImageError> {
    let picture = read_image_file(bytes).map_err(image_error)?;
    let mut data = picture.pixels;
    round_trip_premultiplied(&mut data);
    Ok(Rgba8 {
        width: picture.width,
        height: picture.height,
        data,
    })
}

fn image_error(e: FileError) -> ImageError {
    match e {
        FileError::UnsupportedFormat => ImageError::UnsupportedFormat,
        FileError::Truncated => ImageError::Truncated,
        FileError::Cmyk => ImageError::Cmyk,
        FileError::Corrupt(m) => ImageError::Corrupt(m),
        FileError::Size { width, height } => ImageError::Size { width, height },
    }
}

/// What the canvas does to every pixel: it holds premultiplied alpha, so a colour is rounded to
/// what alpha can carry (`(c * a + 127) / 255`) and comes back as `(p * 255 + a / 2) / a`. Fully
/// transparent pixels come out as zeros. Measured against the webview on a table of every colour
/// value at alpha 1 to 32: all of it exact.
pub(crate) fn round_trip_premultiplied(data: &mut [u8]) {
    for px in data.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a == 255 {
            continue;
        }
        if a == 0 {
            px.fill(0);
            continue;
        }
        for c in &mut px[..3] {
            let p = (*c as u32 * a + 127) / 255;
            *c = ((p * 255 + a / 2) / a).min(255) as u8;
        }
    }
}
