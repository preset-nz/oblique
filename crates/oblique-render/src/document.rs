//! From a document to a picture: the path `oblique render` takes, and the one the app's export and
//! the Python module take (Epic 29 stories 7 and 8), so they can't write different pictures.
//!
//! [`render_tree`] cooks a tree at a level through the sidecar, composites it on the GPU and gives
//! back straight-alpha RGBA8. [`encode_png`] writes that as the PNG today's export writes, by its
//! decoded pixels and its colour chunks (an `sRGB` chunk, nothing else: what WebKit's
//! `convertToBlob` writes for the export, read from the cook dumps' `export.png`).

use std::fmt;
use std::path::Path;

use oblique_cook::{CookError, Cooked, Cooker, Progress};
use rhizome_core::Tree;

use crate::{plan_from, Bitmap, Layers, Level, Rect, RenderError, Renderer, Rgba8};

impl Layers {
    /// The cooked layers as the compositor takes them: each at the level it was cooked, with the
    /// rect it was cooked over, and the decoded background picture.
    pub fn from_cooked(cooked: &Cooked) -> Layers {
        let mut layers = Layers::new();
        for l in &cooked.layers {
            let bitmap = Bitmap::new(l.bitmap.width, l.bitmap.height, l.bitmap.data.clone())
                .expect("a cooked layer is a whole bitmap");
            let rect = l.rect.map(|r| Rect {
                x: r.x,
                y: r.y,
                w: r.w,
                h: r.h,
            });
            layers.put(&l.id, l.level, bitmap, rect);
        }
        layers.set_background(cooked.background.as_ref().map(|b| {
            Bitmap::new(b.width, b.height, b.data.clone()).expect("a decoded background is whole")
        }));
        layers
    }
}

/// Why a document couldn't be rendered: the cook's, or the compositor's. Each is passed on as it
/// says itself.
#[derive(Debug)]
pub enum Failure {
    Cook(CookError),
    Render(RenderError),
}

impl Failure {
    /// Whether the cook's cancel flag stopped it: a cancel is not a failure to report.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Failure::Cook(e) if e.is_cancelled())
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Cook(e) => e.fmt(f),
            Failure::Render(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Failure {}

impl From<CookError> for Failure {
    fn from(e: CookError) -> Failure {
        Failure::Cook(e)
    }
}

impl From<RenderError> for Failure {
    fn from(e: RenderError) -> Failure {
        Failure::Render(e)
    }
}

/// Cooks `tree` at `level` and composites it: straight-alpha RGBA8 at
/// `buffer_size(documentSize, level)`. `project` is the document's file: pictures resolve beside
/// it, and a locked layer reads `<project>.baked/`. `None` is a document with no file yet
/// (Untitled): a relative source is then a `SourceFailure::Unsaved`.
pub fn render_tree(
    cooker: &mut Cooker,
    renderer: &mut Renderer,
    tree: &Tree,
    project: Option<&Path>,
    level: Level,
) -> Result<Rgba8, Failure> {
    render_tree_with(cooker, renderer, tree, project, level, &mut |_| {})
}

/// [`render_tree`], with `on_layer` told before each visible layer's cook ([`Cooker::cook_with`]).
/// A set cancel flag on the cooker arrives as [`Failure::is_cancelled`].
pub fn render_tree_with(
    cooker: &mut Cooker,
    renderer: &mut Renderer,
    tree: &Tree,
    project: Option<&Path>,
    level: Level,
    on_layer: &mut dyn FnMut(Progress<'_>),
) -> Result<Rgba8, Failure> {
    let plan = plan_from(tree)?;
    let cooked = cooker.cook_with(tree, project, level, on_layer)?;
    let layers = Layers::from_cooked(&cooked);
    Ok(renderer.composite(&plan, &layers, level)?)
}

/// An 8-bit RGBA PNG, straight alpha, with an `sRGB` chunk (perceptual intent): the colour chunks
/// of the file today's export writes. `oblique-image` reads that as sRGB, so a render read back as
/// a source is unchanged.
pub fn encode_png(image: &Rgba8) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header().expect("a PNG header into memory");
    writer
        .write_image_data(&image.data)
        .expect("a whole RGBA8 image into memory");
    writer.finish().expect("a PNG into memory");
    out
}
