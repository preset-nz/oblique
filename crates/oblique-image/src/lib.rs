//! Oblique's image decode and resize in Rust, without Tauri or a GPU (Epic 29 story 4, guidance
//! `features/29-render-cli/image-decode.md`). Two functions, each matching what the cook sees
//! today of a pixel layer:
//!
//! | today (TypeScript, the webview) | here | gives |
//! |---|---|---|
//! | `createImageBitmap`, then a draw at natural size and `getImageData` | [`decode`] | [`Rgba8`], straight alpha, oriented |
//! | `realDownscale` (`src/cook/cook.ts`): `drawImage` at a size, `getImageData` | [`resize`] | [`Rgba8`] |
//!
//! PNG and JPEG only. The files are read by `preset-image`, the reader the family's apps share;
//! [`decode`] adds what Oblique's canvas does to the pixels. The third format the app imports, EXR,
//! is turned into PNGs on the way in ([`split_exr`]).

mod decode;
mod exr;
mod resize;

use std::fmt;

pub use decode::decode;
pub use exr::{split_exr, ExrPlane, ExrPngs};
pub use oblique_model::Rgba8;
pub use resize::resize;

/// Why a file couldn't be decoded. The messages name the reason, as the import toast does.
#[derive(Debug, PartialEq)]
pub enum ImageError {
    /// Not a PNG or a JPEG.
    UnsupportedFormat,
    /// A PNG or JPEG that stops before its pixels do.
    Truncated,
    /// A CMYK JPEG, which isn't supported: its colours can't be matched to the app's.
    Cmyk,
    /// A PNG or JPEG that is damaged or uses something the decoder doesn't read.
    Corrupt(String),
    /// A picture of more than 268 million pixels (16384 x 16384).
    Size { width: u32, height: u32 },
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageError::UnsupportedFormat => {
                write!(f, "not a PNG or JPEG file (only those two are supported)")
            }
            ImageError::Truncated => {
                write!(f, "the file is cut short: its picture data stops early")
            }
            ImageError::Cmyk => {
                write!(
                    f,
                    "a CMYK JPEG, which isn't supported: save it as RGB and try again"
                )
            }
            ImageError::Corrupt(m) => write!(f, "the file can't be decoded: {m}"),
            ImageError::Size { width, height } => {
                write!(f, "can't hold a {width} x {height} picture")
            }
        }
    }
}

impl std::error::Error for ImageError {}
