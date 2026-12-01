//! The pixel buffer the crates pass between them.

/// Straight-alpha RGBA8, `width * height * 4` bytes, row 0 at the top: what `getImageData` gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba8 {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}
