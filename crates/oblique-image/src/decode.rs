use std::io::Cursor;

use image::codecs::jpeg::JpegDecoder;
use image::codecs::png::PngDecoder;
use image::{DynamicImage, ImageDecoder};
use moxcms::{ColorProfile, DataColorSpace, Layout, RenderingIntent, TransformOptions};
use oblique_model::Rgba8;

use crate::gamma::gamma_to_srgb;
use crate::png_meta::png_colour;
use crate::ImageError;

fn decode_err(e: image::ImageError) -> ImageError {
    let message = e.to_string();
    let cut_short = matches!(&e, image::ImageError::IoError(io) if io.kind() == std::io::ErrorKind::UnexpectedEof)
        || message.contains("end of file")
        || message.contains("Not enough bytes");
    if cut_short {
        ImageError::Truncated
    } else {
        ImageError::Corrupt(message)
    }
}

/// The JPEG decoder is lenient: a file cut off in its last scan decodes, with the rest grey.
/// A whole file has an end-of-image marker after its last start-of-scan.
fn jpeg_is_whole(bytes: &[u8]) -> bool {
    let last_scan = bytes.windows(2).rposition(|w| w == [0xff, 0xda]);
    match last_scan {
        Some(at) => bytes[at..].windows(2).any(|w| w == [0xff, 0xd9]),
        None => false,
    }
}

/// The number of colour components in a JPEG's frame header (3 for YCbCr, 1 for grey, 4 for
/// CMYK or YCCK), walking the marker segments up to the first start-of-frame.
fn jpeg_components(bytes: &[u8]) -> Option<u8> {
    let mut at = 2;
    while at + 4 <= bytes.len() {
        if bytes[at] != 0xff {
            return None;
        }
        let marker = bytes[at + 1];
        if marker == 0xff {
            at += 1; // fill byte
            continue;
        }
        let len = u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]) as usize;
        // SOF0 to SOF15, except DHT (C4), JPG (C8) and DAC (CC)
        if (0xc0..=0xcf).contains(&marker) && ![0xc4, 0xc8, 0xcc].contains(&marker) {
            return bytes.get(at + 9).copied();
        }
        if marker == 0xda {
            return None; // a scan before any frame header
        }
        at += 2 + len;
    }
    None
}

/// A PNG or JPEG as the cook sees it: straight-alpha sRGB RGBA8, turned upright, `width` and
/// `height` as `createImageBitmap` reports them (swapped for EXIF orientations 5 to 8).
///
/// What the webview does, as measured on the parity dumps (`tests/parity.rs`) and followed here:
///
/// - **Orientation** from the EXIF block is applied to a JPEG and to a PNG's `eXIf` chunk alike.
/// - **A profile** (JPEG APP2, PNG `iCCP`) is converted to sRGB, colours outside sRGB clipped
///   channel by channel; a grey profile on a grey picture likewise. A profile that can't be
///   read is ignored, and the picture decodes as if it had none.
/// - **`sRGB` beats `gAMA`**: with an `sRGB` chunk the gamma is ignored. With `gAMA` alone the
///   numbers are taken as encoded with that gamma and converted to sRGB (a linear PNG is lifted
///   by the sRGB curve); `cHRM` beside it gives the primaries; `cHRM` alone is ignored.
/// - **16-bit** PNG samples go to 8 bits the way the `image` crate does it (matches exactly).
/// - **The canvas holds premultiplied alpha**, so colour is rounded to what alpha can carry and
///   comes back out: `(c * a + 127) / 255`, then `(p * 255 + a / 2) / a`. Exact on a table of
///   every colour value at alpha 1 to 32.
///
/// A file that is cut short is an error ([`ImageError::Truncated`]); the JPEG decoder alone
/// would give a half-grey picture. A CMYK JPEG is refused ([`ImageError::Cmyk`], Georg,
/// 2026-12-01): the webview converts it through a profile Apple builds in, which nothing here
/// can match, and a naive conversion was visibly off (mean 10.8 of 255).
pub fn decode(bytes: &[u8]) -> Result<Rgba8, ImageError> {
    let is_png = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    let is_jpeg = bytes.starts_with(&[0xff, 0xd8, 0xff]);
    let mut gamma = None;
    let (mut img, icc, orientation) = if is_png {
        let colour = png_colour(bytes);
        // a profile outranks an sRGB chunk, which outranks a gamma; chromaticities only count with one
        if !colour.has_profile && !colour.srgb {
            gamma = colour.gamma.map(|g| (g, colour.chromaticities));
        }
        let mut d = PngDecoder::new(Cursor::new(bytes)).map_err(decode_err)?;
        let icc = d.icc_profile().map_err(decode_err)?;
        let o = d.orientation().map_err(decode_err)?;
        (DynamicImage::from_decoder(d).map_err(decode_err)?, icc, o)
    } else if is_jpeg {
        if !jpeg_is_whole(bytes) {
            return Err(ImageError::Truncated);
        }
        if jpeg_components(bytes) == Some(4) {
            return Err(ImageError::Cmyk);
        }
        let mut d = JpegDecoder::new(Cursor::new(bytes)).map_err(decode_err)?;
        let icc = d.icc_profile().map_err(decode_err)?;
        let o = d.orientation().map_err(decode_err)?;
        (DynamicImage::from_decoder(d).map_err(decode_err)?, icc, o)
    } else {
        return Err(ImageError::UnsupportedFormat);
    };
    img.apply_orientation(orientation);
    let (width, height) = (img.width(), img.height());
    let mut data = to_srgb(img, icc.as_deref());
    if let Some((g, chrm)) = gamma {
        gamma_to_srgb(&mut data, g, chrm);
    }
    round_trip_premultiplied(&mut data);
    Ok(Rgba8 {
        width,
        height,
        data,
    })
}

/// The picture as straight RGBA8 in sRGB: the profile's colours converted, a grey widened.
fn to_srgb(img: DynamicImage, icc: Option<&[u8]>) -> Vec<u8> {
    let profile = icc.and_then(|b| ColorProfile::new_from_slice(b).ok());
    let srgb = ColorProfile::new_srgb();
    let opts = TransformOptions {
        rendering_intent: RenderingIntent::Perceptual,
        ..TransformOptions::default()
    };
    let grey = matches!(
        img,
        DynamicImage::ImageLuma8(_) | DynamicImage::ImageLumaA8(_)
    );
    if let Some(p) = profile.filter(|p| (p.color_space == DataColorSpace::Gray) == grey) {
        if p.color_space == DataColorSpace::Gray || p.color_space == DataColorSpace::Rgb {
            let (src_layout, src) = match &img {
                DynamicImage::ImageLuma8(i) => (Layout::Gray, i.as_raw().clone()),
                DynamicImage::ImageLumaA8(i) => (Layout::GrayAlpha, i.as_raw().clone()),
                other => (Layout::Rgba, other.to_rgba8().into_raw()),
            };
            let mut out = vec![0u8; (img.width() * img.height() * 4) as usize];
            if let Ok(t) = p.create_transform_8bit(src_layout, &srgb, Layout::Rgba, opts) {
                if t.transform(&src, &mut out).is_ok() {
                    return out;
                }
            }
        }
    }
    img.to_rgba8().into_raw()
}

/// What the canvas does to every pixel: it holds premultiplied alpha, so a colour is rounded to
/// what alpha can carry (`(c * a + 127) / 255`) and comes back as `(p * 255 + a / 2) / a`. Fully
/// transparent pixels come out as zeros. Measured against the webview on a table of every colour
/// value at alpha 1 to 32: all of it exact.
fn round_trip_premultiplied(data: &mut [u8]) {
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
