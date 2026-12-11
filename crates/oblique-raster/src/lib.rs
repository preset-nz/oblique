//! Oblique's path, mask and text rasterisers on `zeno` and `tiny-skia`, without Tauri or a GPU (Epic 29
//! story 3, guidance `features/29-render-cli/raster-crate.md`). The four functions the cook
//! injects as `CookDeps` in `src/cook/cook.ts`, with the same arguments and the same output shape:
//!
//! | today (TypeScript, Canvas 2D) | here | gives |
//! |---|---|---|
//! | `rasterizeVector` (`src/scene/vectorRasterize.ts`) | [`rasterize_vector`] | [`Rgba8`], white in every pixel, alpha is coverage |
//! | `rasterizeText` (`src/scene/textRasterize.ts`) | [`rasterize_text`] | [`Rgba8`] |
//! | `rasterizeVectorMask` (`src/scene/maskRasterize.ts`) | [`rasterize_vector_mask`] | [`Plane`], one byte per pixel |
//! | `rasterizePixelMask` (same file) | [`rasterize_pixel_mask`] | [`Plane`] |
//!
//! The pure maths those use is ported exactly (`pathCommandsFor`, the matrices, `boxBlurMask`,
//! `invertMask`, `pixelMaskPlane`) and tested with the TypeScript tests' cases. The fills
//! themselves are held to today's by tolerance (`tests/parity.rs`). Coverage is `zeno`'s exact
//! area, as CoreGraphics computes it, with strokes made into outlines before they are filled;
//! `tiny-skia` holds the pixels, composites and draws the pixel mask's bilinear sample.
//!
//! Inputs are plain structs that mirror the TypeScript arguments and deserialise from the scene's
//! camelCase JSON, so a cook (story 5a) can fill them from the document and a recorded call
//! reads straight into them. Text outlines come in as [`VectorPath`]s, as the cook passes them
//! today; nothing here shapes text or decodes images. Nothing in the app uses this yet.

mod colour;
mod mask;
mod matrix;
mod paths;
mod raster;
mod rect;

use std::fmt;

use serde::Deserialize;

pub use colour::{parse_colour, Colour};
pub use mask::{box_blur_mask, invert_mask, pixel_mask_plane, PixelChannel, PixelMaskRef};
pub use matrix::{
    apply_matrix, doc_to_local_matrix, driver_to_target_matrix, local_to_doc_matrix,
    multiply_matrix, Matrix2D,
};
pub use oblique_model::{Rgba8, Transform2D};
pub use paths::{path_commands_for, PathCommand};
pub use raster::{
    rasterize_pixel_mask, rasterize_text, rasterize_vector, rasterize_vector_mask, MaskSpace,
    PixelMask, TextRaster, TextStroke, TextStyle, VectorMask, VectorMaskRef, VectorRaster,
};
pub use rect::{
    logical_frame_for, raster_rect_for, vector_content_bounds, RectNode, OVERFLOW_CLAMP_PAGES,
    OVERFLOW_MARGIN_PX, OVERFLOW_STEP_PX,
};

/// A point in document (or path-local) space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// One point on a path: the anchor and its cubic handles (absolute, not deltas). A missing
/// handle is a corner on that side.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    pub point: Point,
    #[serde(default)]
    pub handle_in: Option<Point>,
    #[serde(default)]
    pub handle_out: Option<Point>,
}

/// One contour. `closed` joins the last anchor back to the first with the same segment rule; an
/// open path never gets a closing segment (it is still filled as if closed, as Canvas does).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct VectorPath {
    pub anchors: Vec<Anchor>,
    pub closed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FillRule {
    #[default]
    Nonzero,
    Evenodd,
}

/// Where a layer's bitmap sits, in document px (`RasterRect`, `src/scene/rasterRect.ts`): the
/// page, grown on each side the content crosses.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct RasterRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// One byte per pixel, row 0 at the top: a mask or driver plane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plane {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, PartialEq)]
pub enum RasterError {
    /// A colour string that isn't one of the forms the app writes (`#rgb`, `#rgba`, `#rrggbb`,
    /// `#rrggbbaa`). Names the string.
    Colour(String),
    /// A raster of no pixels, or too big to allocate.
    Size { width: u32, height: u32 },
    /// A driver raster whose bytes don't match its size.
    Raster(String),
}

impl fmt::Display for RasterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RasterError::Colour(s) => write!(
                f,
                "can't read the colour {s:?}: expected #rgb, #rgba, #rrggbb or #rrggbbaa"
            ),
            RasterError::Size { width, height } => {
                write!(f, "can't make a {width} x {height} raster")
            }
            RasterError::Raster(m) => write!(f, "bad driver raster: {m}"),
        }
    }
}

impl std::error::Error for RasterError {}
