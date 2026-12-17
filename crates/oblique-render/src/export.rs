//! A document to a file: what File > Export PNG in the app and `oblique render` both do (Epic 29
//! stories 7 and 8). [`export_document`] cooks the tree at full size, composites it on the GPU,
//! encodes the PNG and writes it, so the window, the command line and the Python module can't write
//! different pictures. No Tauri here: `src-tauri` calls it from a thread of its own.
//!
//! The file appears only on success: it is written beside its destination and renamed over it
//! ([`write_atomically`]), so a failed or cancelled export leaves no partial file and an existing
//! one alone.

use std::fmt;
use std::path::{Path, PathBuf};

use oblique_cook::{Cooker, Progress};
use rhizome_core::Tree;

use crate::proof::{paint_proof, proof_layout, ProofError, ProofOptions};
use crate::{
    buffer_size, encode_png, plan_from, render_tree_with, Failure, Level, RenderError, Renderer,
};

/// What to write. (`oblique_render::Output` is the plan's node output, so this is
/// [`crate::ExportOutput`] at the crate root.)
pub enum Output {
    /// The plain export: the composite as a PNG.
    Png,
    /// The composite wrapped in a margin carrying registration marks and colour bars
    /// ([`crate::proof`]). `margin: None` is the default for the document's size.
    Proof(ProofOptions),
}

/// What was written: the picture's size in px.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exported {
    pub width: u32,
    pub height: u32,
}

/// Why an export wrote nothing.
#[derive(Debug)]
pub enum ExportError {
    /// The cook or the composite failed, or the cook was cancelled ([`ExportError::is_cancelled`]).
    Render(Failure),
    /// The proof sheet can't be laid out: its margin is too small for its marks or bars.
    Proof(ProofError),
    /// The file couldn't be written: its path and the I/O error.
    Write { path: PathBuf, why: String },
}

impl ExportError {
    /// Whether the cook's cancel flag stopped the export: a cancel is not a failure to report.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, ExportError::Render(f) if f.is_cancelled())
    }
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExportError::Render(e) => e.fmt(f),
            ExportError::Proof(e) => e.fmt(f),
            ExportError::Write { path, why } => write!(f, "{}: {why}", path.display()),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<ProofError> for ExportError {
    fn from(e: ProofError) -> ExportError {
        ExportError::Proof(e)
    }
}

impl From<Failure> for ExportError {
    fn from(e: Failure) -> ExportError {
        ExportError::Render(e)
    }
}

/// Cooks `tree` at full size ([`Level::Baked`]), composites it, and writes `output` to `dest`.
/// `project` is the document's file (`None`: Untitled). `on_layer` is told before each visible
/// layer's cook. A document with no size is refused here, so no caller has to check.
pub fn export_document(
    cooker: &mut Cooker,
    renderer: &mut Renderer,
    tree: &Tree,
    project: Option<&Path>,
    output: &Output,
    dest: &Path,
    on_layer: &mut dyn FnMut(Progress<'_>),
) -> Result<Exported, ExportError> {
    let plan = plan_from(tree).map_err(Failure::from)?;
    if plan.document_size[0] < 1.0 || plan.document_size[1] < 1.0 {
        return Err(Failure::Render(RenderError::Plan("the document has no size".into())).into());
    }
    // a proof's layout is checked before the cook: a margin too small for its marks is known now
    let layout = match output {
        Output::Png => None,
        Output::Proof(opts) => {
            let (w, h) = buffer_size(plan.document_size, Level::Baked);
            Some(proof_layout(w, h, opts)?)
        }
    };
    let image = render_tree_with(cooker, renderer, tree, project, Level::Baked, on_layer)?;
    let (bytes, width, height) = match (output, layout) {
        (Output::Proof(opts), Some(layout)) => {
            let sheet = paint_proof(&image, &layout, opts);
            (encode_png(&sheet), sheet.width, sheet.height)
        }
        _ => (encode_png(&image), image.width, image.height),
    };
    write_atomically(dest, &bytes).map_err(|e| ExportError::Write {
        path: dest.to_path_buf(),
        why: e.to_string(),
    })?;
    Ok(Exported { width, height })
}

/// `bytes` written to `<dest>.<pid>.tmp` and renamed over `dest`, so a failed or interrupted write
/// never leaves a partial file, and an existing `dest` is replaced only on success.
pub fn write_atomically(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let outcome = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, dest));
    if outcome.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    outcome
}
