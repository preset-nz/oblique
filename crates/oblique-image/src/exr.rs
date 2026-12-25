//! An EXR with named channels, as the PNGs an import makes of it: the picture, its mask and its
//! depth. Which of them the file has is `preset-image`'s to say.
//!
//! The PNGs hold straight alpha as the file gives it. The canvas's rounding is left to [`decode`]
//! (`crate::decode`), which every later read of them goes through.

use preset_image::{info, read_channel, read_picture, Error, DEPTH, MASK};

/// What one PNG holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExrPlane {
    /// `R`, `G`, `B` and `A`, as sRGB with straight alpha.
    Picture,
    /// `mask`, as opaque grey.
    Mask,
    /// `depth` (near is white) as grey, with the picture's alpha: what a depth map is.
    Depth,
}

impl ExrPlane {
    pub fn name(self) -> &'static str {
        match self {
            ExrPlane::Picture => "picture",
            ExrPlane::Mask => "mask",
            ExrPlane::Depth => "depth",
        }
    }
}

/// The PNGs of one EXR, all the same size.
#[derive(Debug)]
pub struct ExrPngs {
    pub width: u32,
    pub height: u32,
    /// In the order picture, mask, depth; only those the file has, and at least one.
    pub planes: Vec<(ExrPlane, Vec<u8>)>,
}

/// Splits an EXR. Other channels (`mask.<group>`, `ao`, ...) are left out.
pub fn split_exr(bytes: &[u8]) -> Result<ExrPngs, Error> {
    let info = info(bytes)?;
    let (width, height) = (info.width, info.height);
    let has = |name: &str| info.channels.iter().any(|c| c.name == name);
    let png = |colour, data: &[u8]| encode(width, height, colour, data);

    let mut planes = Vec::new();
    let mut alpha = None;
    if let Some(picture) = read_picture(bytes)? {
        alpha = Some(
            picture
                .pixels
                .chunks_exact(4)
                .map(|p| p[3])
                .collect::<Vec<u8>>(),
        );
        planes.push((
            ExrPlane::Picture,
            png(png::ColorType::Rgba, &picture.pixels)?,
        ));
    }
    if has(MASK) {
        let grey: Vec<u8> = read_channel(bytes, MASK)?.into_iter().map(byte).collect();
        planes.push((ExrPlane::Mask, png(png::ColorType::Grayscale, &grey)?));
    }
    if has(DEPTH) {
        let depth = read_channel(bytes, DEPTH)?;
        let data: Vec<u8> = depth
            .into_iter()
            .enumerate()
            .flat_map(|(i, v)| [byte(v), alpha.as_ref().map_or(255, |a| a[i])])
            .collect();
        planes.push((ExrPlane::Depth, png(png::ColorType::GrayscaleAlpha, &data)?));
    }

    if planes.is_empty() {
        return Err(Error::NothingToShow);
    }
    Ok(ExrPngs {
        width,
        height,
        planes,
    })
}

fn byte(v: f32) -> u8 {
    // NaN casts to 0.
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn encode(width: u32, height: u32, colour: png::ColorType, data: &[u8]) -> Result<Vec<u8>, Error> {
    let failed = |e: png::EncodingError| Error::Invalid(format!("couldn't write a PNG: {e}"));
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(colour);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(failed)?;
    writer.write_image_data(data).map_err(failed)?;
    writer.finish().map_err(failed)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use preset_image::{picture_channels, write, Channel, Image};

    use super::*;
    use crate::decode::{decode, round_trip_premultiplied};

    fn exr(width: u32, channels: Vec<Channel>) -> Vec<u8> {
        let height = (channels[0].samples.len() / width as usize) as u32;
        write(&Image {
            width,
            height,
            channels,
        })
        .unwrap()
    }

    fn planes(split: &ExrPngs) -> Vec<ExrPlane> {
        split.planes.iter().map(|(plane, _)| *plane).collect()
    }

    /// The PNG of `plane` as the cook will read it.
    fn read(split: &ExrPngs, plane: ExrPlane) -> Vec<u8> {
        let (_, png) = split.planes.iter().find(|(p, _)| *p == plane).unwrap();
        let picture = decode(png).unwrap();
        assert_eq!(
            (picture.width, picture.height),
            (split.width, split.height)
        );
        picture.data
    }

    /// Every alpha from 0 to 255, each under a different colour.
    fn every_alpha() -> Vec<u8> {
        (0..=255u8)
            .flat_map(|a| [a, 255 - a, a.wrapping_mul(7), a])
            .collect()
    }

    #[test]
    fn the_picture_png_reads_like_the_exr_itself_with_the_canvas_rounding() {
        let bytes = exr(16, picture_channels(&every_alpha()).unwrap());

        let mut direct = read_picture(&bytes).unwrap().unwrap().pixels;
        round_trip_premultiplied(&mut direct);
        let split = split_exr(&bytes).unwrap();

        assert_eq!(planes(&split), [ExrPlane::Picture]);
        assert_eq!(read(&split, ExrPlane::Picture), direct);
    }

    #[test]
    fn an_opaque_colour_arrives_as_it_was() {
        let bytes = exr(1, picture_channels(&[200, 100, 40, 255]).unwrap());
        let split = split_exr(&bytes).unwrap();
        assert_eq!(read(&split, ExrPlane::Picture), [200, 100, 40, 255]);
    }

    #[test]
    fn the_mask_is_opaque_grey_and_near_depth_is_white_with_the_pictures_alpha() {
        let mut channels = picture_channels(&[9, 9, 9, 255, 9, 9, 9, 0]).unwrap();
        channels.push(Channel::new(MASK, vec![1.0, 0.2]));
        channels.push(Channel::new(DEPTH, vec![1.0, 0.6]));
        let split = split_exr(&exr(2, channels)).unwrap();

        assert_eq!(
            planes(&split),
            [ExrPlane::Picture, ExrPlane::Mask, ExrPlane::Depth]
        );
        assert_eq!(
            read(&split, ExrPlane::Mask),
            [255, 255, 255, 255, 51, 51, 51, 255]
        );
        // the second pixel is outside the picture: transparent, as Create Depth Map leaves it
        assert_eq!(
            read(&split, ExrPlane::Depth),
            [255, 255, 255, 255, 0, 0, 0, 0]
        );
    }

    #[test]
    fn without_a_picture_the_mask_and_depth_are_opaque_greys() {
        let channels = vec![
            Channel::new(DEPTH, vec![0.0, 0.4]),
            Channel::new(MASK, vec![0.0, 1.0]),
        ];
        let split = split_exr(&exr(2, channels)).unwrap();

        assert_eq!(planes(&split), [ExrPlane::Mask, ExrPlane::Depth]);
        assert_eq!(
            read(&split, ExrPlane::Depth),
            [0, 0, 0, 255, 102, 102, 102, 255]
        );
    }

    #[test]
    fn a_file_with_only_depth_gives_only_depth() {
        let split = split_exr(&exr(1, vec![Channel::new(DEPTH, vec![0.5])])).unwrap();
        assert_eq!(planes(&split), [ExrPlane::Depth]);
    }

    #[test]
    fn a_file_with_no_picture_mask_or_depth_is_refused() {
        let channels = vec![
            Channel::new("ao", vec![0.5]),
            Channel::new(preset_image::group_mask("body"), vec![1.0]),
        ];
        assert!(matches!(
            split_exr(&exr(1, channels)),
            Err(Error::NothingToShow)
        ));
    }

    #[test]
    fn a_damaged_file_is_an_error() {
        let whole = exr(16, picture_channels(&every_alpha()).unwrap());
        assert!(split_exr(b"not an exr").is_err());
        assert!(split_exr(&[]).is_err());
        for cut in [8, whole.len() / 2, whole.len() - 1] {
            assert!(split_exr(&whole[..cut]).is_err(), "cut to {cut} bytes");
        }
        // any one byte spoiled: an answer either way, never a panic
        for at in 0..whole.len() {
            let mut spoiled = whole.clone();
            spoiled[at] ^= 0xff;
            let _ = split_exr(&spoiled);
        }
    }
}
