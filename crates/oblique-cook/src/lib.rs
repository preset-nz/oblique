//! Oblique's cook, without Tauri or a GPU (Epic 29, story 5a): the sidecar client, the frame
//! protocol it speaks, and every layer of a document cooked in one call.
//!
//! [`Cooker`] opens a document with the live op catalogue and overrides, and [`Cooker::cook`]
//! gives back every layer `oblique-render` composites at a level, as plain bitmaps. It is the
//! export path of the app (`renderFullRes` with `cookNodeFullRes`, `src/cook/cook.ts`)
//! generalised to a level: one-shot, no cache, drivers first, and a failure stops it rather than
//! being replaced with something else.
//!
//! Not `oblique-render`, and no `wgpu`: the cook's tests run on a machine with no GPU.

use std::fmt;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

mod cook;
pub mod frame;
pub mod keys;
pub mod live;
pub mod prefix;
pub mod scene;
pub mod schedule;
pub mod script;
pub mod shared;
pub mod sidecar;
pub mod sources;

pub use cook::{
    js_json, resolve_source_path, Caches, Cooked, CookedLayer, Cooker, LayerCook, Override, Placed,
    RunWatch, ScriptEntry, Tap, Tapped, TrustCheck, BAKED_TIMEOUT,
};
pub use oblique_model::{Level, Rgba8};
pub use oblique_raster::RasterRect;

/// Where a cook is in its layers: `done` layers have been started of `total` (the plan's visible
/// layers, not the drivers cooked on their behalf), and `label` is the one about to be cooked.
/// `done` counts from 0.
pub struct Progress<'a> {
    pub done: usize,
    pub total: usize,
    pub label: &'a str,
}

/// A flag another thread sets to stop a cook: looked at between layers and while a sidecar
/// request is waited on.
pub type Cancel = Arc<AtomicBool>;

/// Why a cook, or a request to the sidecar, failed. The first failure stops a run: there's no
/// partial result and no respawn.
#[derive(Debug)]
pub enum CookError {
    /// The sidecar didn't start: what was run, and why.
    Start { launch: String, reason: String },
    /// The sidecar exited: its status and the last lines it wrote to stderr.
    Exited { status: String, stderr: String },
    /// The sidecar didn't answer in time: which request, and how long it was given.
    TimedOut { request: String, after: Duration },
    /// The sidecar answered `ok: false`: its `error` verbatim, and its `code` when it sent one.
    Sidecar { error: String, code: Option<String> },
    /// The stream between us is broken: a bad frame, a closed pipe, a reply that isn't what
    /// `list_ops` is.
    Protocol(String),
    /// The document couldn't be opened, or isn't one a cook can read.
    Document(String),
    /// An override that doesn't fit the document: the whole batch is refused.
    Override(String),
    /// A layer of a kind that exists only with the app (a mesh or a splat, say).
    Unsupported {
        label: String,
        id: String,
        kind: String,
    },
    /// A picture a layer (or the background) reads isn't there or can't be read. `label` is the
    /// layer's name (`background` for the page's picture).
    Source {
        label: String,
        path: String,
        reason: SourceFailure,
    },
    /// An op of the `rust` backend, which doesn't exist yet.
    RustOp { label: String, op: String },
    /// A layer's failure, with the layer named: its text couldn't be shaped, a raster couldn't
    /// be made, or the sidecar failed on it (the `cause`).
    Layer {
        label: String,
        cause: Box<CookError>,
    },
    /// A script layer's run failed. `code` is `script`, `timeout`, `superseded` or `untrusted`;
    /// `line` is in `file` (the script or a sibling it imported).
    Script {
        file: String,
        message: String,
        line: Option<u32>,
        code: String,
    },
    /// Text that couldn't be shaped (a font that isn't installed and has no substitute).
    Text(String),
    /// A rasteriser refused its input.
    Raster(String),
    /// The cook's cancel flag was set. The sidecar request in flight, if any, was abandoned.
    Cancelled,
}

/// Why a source picture couldn't be had.
#[derive(Debug, PartialEq)]
pub enum SourceFailure {
    NotFound,
    /// A `scheme://` path, which only the app reads.
    Scheme,
    /// A relative path in a document with no file yet (Untitled), so there is no folder to be
    /// relative to.
    Unsaved,
    Unreadable(String),
    /// The decoder's own words.
    Decode(String),
}

impl CookError {
    /// Whether this is the cancel flag's doing, and so not a failure to report.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, CookError::Cancelled)
    }
}

impl fmt::Display for CookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CookError::Start { launch, reason } => {
                write!(f, "the sidecar didn't start ({launch}): {reason}")
            }
            CookError::Exited { status, stderr } if stderr.is_empty() => {
                write!(f, "the sidecar exited: {status}")
            }
            CookError::Exited { status, stderr } => {
                write!(f, "the sidecar exited: {status}\n{stderr}")
            }
            CookError::TimedOut { request, after } => write!(
                f,
                "the sidecar didn't answer {request} within {} s",
                after.as_secs_f64()
            ),
            CookError::Sidecar { error, .. } => f.write_str(error),
            CookError::Protocol(why) => write!(f, "the sidecar's stream: {why}"),
            CookError::Document(why) => f.write_str(why),
            CookError::Override(why) => write!(f, "can't apply the overrides: {why}"),
            CookError::Unsupported { label, id, kind } => write!(
                f,
                "layer \"{label}\" ({id}) is a {kind}, which can't be cooked without the app"
            ),
            CookError::Source {
                label,
                path,
                reason,
            } => match reason {
                // the same, once its bytes are asked for and not held
                SourceFailure::NotFound if path.starts_with("pending://") => write!(
                    f,
                    "\"{label}\": this layer's file is only in memory until the document is saved: save it first"
                ),
                SourceFailure::NotFound => write!(f, "\"{label}\": {path} not found"),
                // Create Depth Map in an Untitled document: its file is held in memory until Save
                SourceFailure::Scheme if path.starts_with("pending://") => write!(
                    f,
                    "\"{label}\": this layer's file is only in memory until the document is saved: save it first"
                ),
                SourceFailure::Scheme => write!(
                    f,
                    "\"{label}\": {path} is a link the app resolves, which can't be read without it"
                ),
                SourceFailure::Unsaved => write!(
                    f,
                    "\"{label}\": {path} is relative to the document's folder, and the document isn't saved yet: save it first"
                ),
                SourceFailure::Unreadable(why) => write!(f, "\"{label}\": {path}: {why}"),
                SourceFailure::Decode(why) => write!(f, "\"{label}\": {path}: {why}"),
            },
            CookError::RustOp { label, op } => {
                write!(f, "\"{label}\": rust op backend not yet implemented ({op})")
            }
            CookError::Layer { label, cause } => write!(f, "\"{label}\": {cause}"),
            CookError::Script {
                file,
                message,
                line,
                ..
            } => {
                let name = std::path::Path::new(file)
                    .file_name()
                    .map_or_else(|| file.clone(), |n| n.to_string_lossy().into_owned());
                match line {
                    Some(line) => write!(f, "{name}, line {line}: {message}"),
                    None => write!(f, "{name}: {message}"),
                }
            }
            CookError::Text(why) => f.write_str(why),
            CookError::Raster(why) => f.write_str(why),
            CookError::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for CookError {}
