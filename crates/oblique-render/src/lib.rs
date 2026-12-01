//! Oblique's compositor on `wgpu`, without Tauri (Epic 29 story 2, guidance
//! `design/native-compositor.md`). It does what `compositeScene` (`src/compositor/composite.ts`)
//! does in the webview's Canvas 2D, given the cooked layers it is handed:
//!
//! - [`Plan`]: the document's size, background and layer stack, read from the object model
//!   ([`plan_from`]), so a CLI needs nothing from the webview.
//! - [`Layers`]: what the plan can't hold: each node's cooked bitmaps per [`Level`] (with the
//!   raster rect each was cooked over), which are stale, which sources are missing, and the
//!   decoded background image. They upload to GPU textures once and stay until replaced.
//! - [`Renderer`]: [`Renderer::composite`] draws the plan at a level and gives back straight-alpha
//!   RGBA8, the bytes `getImageData` gives on today's buffer.
//!
//! Nothing in the app uses it yet (story 6 switches the preview). Out of scope here: path, mask
//! and text fill (story 3), image decode (story 4), cooking (story 5), export (story 7).

mod affine;
mod gpu;
mod layers;
mod level;
mod plan;

use std::fmt;

pub use gpu::Renderer;
pub use layers::{Bitmap, Layers, Rect};
pub use level::{buffer_size, Level};
pub use plan::{
    plan_from, plan_from_file, Background, Blend, NodeKind, Output, Plan, PlanNode, Span, Transform,
};

/// Straight-alpha RGBA8, `width * height * 4` bytes, row 0 at the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba8 {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Debug)]
pub enum RenderError {
    /// No GPU adapter: the message says why (no backend in this build, no device, a driver error).
    NoAdapter(String),
    /// The adapter gave no device, or a GPU call failed.
    Device(String),
    /// A bitmap whose bytes don't match its size, or that the GPU can't hold.
    Bitmap(String),
    /// A document the plan can't be read from.
    Plan(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenderError::NoAdapter(m) => write!(f, "no GPU adapter: {m}"),
            RenderError::Device(m) => write!(f, "GPU error: {m}"),
            RenderError::Bitmap(m) => write!(f, "bad bitmap: {m}"),
            RenderError::Plan(m) => write!(f, "can't read the document: {m}"),
        }
    }
}

impl std::error::Error for RenderError {}
