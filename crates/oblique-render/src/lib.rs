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
//!   RGBA8, the bytes `getImageData` gives on today's buffer. [`Renderer::composite_at`] draws a
//!   frame of any size from each layer's best fresh bitmap, area averaging what it draws smaller
//!   (Epic 32 story 4).
//!
//! [`render_tree`] and [`encode_png`] are the document-to-PNG path (Epic 29 story 8): `oblique-cli`
//! renders through them, and so does the app's File > Export PNG (story 7), through
//! [`export_document`], which also writes the file. The window's preview doesn't use the
//! compositor yet (story 6 switches it).

mod affine;
mod document;
pub mod export;
mod gpu;
mod layers;
mod plan;
pub mod proof;

use std::fmt;

pub use document::{encode_png, render_tree, render_tree_with, Failure};
pub use export::{
    export_document, write_atomically, ExportError, Exported, Output as ExportOutput,
};
pub use gpu::Renderer;
pub use layers::{Bitmap, Layers, Rect};
pub use plan::{
    plan_from, plan_from_file, Background, Blend, NodeKind, Output, Plan, PlanNode, Span, Transform,
};
pub use proof::{
    default_proof_margin, paint_proof, proof_layout, ProofBarEdge, ProofError, ProofLayout,
    ProofOptions, ProofPaper, ProofSteps,
};

pub use oblique_model::{buffer_size, Level, Rgba8};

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
