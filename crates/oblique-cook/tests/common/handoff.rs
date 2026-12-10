//! Handing a cook to the render crate, and the two things a test of the cook against today's needs
//! of this machine: a GPU and the documents' fonts. Included by the parity test and the sheet
//! example (`#[path]`), so nothing here may use `super`.
#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use oblique_model::{Catalogue, Oblique};
use rhizome_core::IdSource;

use oblique_render::Renderer;

/// A headless renderer, or `None` with the reason printed when this machine has no adapter (CI on
/// Ubuntu). `OBLIQUE_REQUIRE_GPU=1` turns that into a failure, so the local `just check` never
/// skips silently on the Mac.
pub fn renderer() -> Option<Renderer> {
    match Renderer::new() {
        Ok(r) => Some(r),
        Err(e) => {
            if std::env::var("OBLIQUE_REQUIRE_GPU").is_ok_and(|v| v == "1") {
                panic!("OBLIQUE_REQUIRE_GPU=1 but there is no GPU renderer: {e}");
            }
            eprintln!("SKIPPED (no GPU adapter): {e}");
            None
        }
    }
}

/// The fonts a document's text layers ask for that this machine lacks, by PostScript name; a
/// document with none of them missing can be held to today's. With `OBLIQUE_REQUIRE_FONTS=1` a
/// missing font is a failure, so the local `just check` never skips silently on the Mac.
pub fn missing_fonts(path: &Path) -> Vec<String> {
    use oblique_cook::scene::{read_scene, Kind};
    use rhizome_pom::{Document, FileStore};
    let (doc, _) = Document::<Oblique>::open_in(
        Arc::new(Catalogue(vec![])),
        FileStore,
        path,
        IdSource::sequential(),
    )
    .expect("the document opens");
    let scene = read_scene(doc.tree()).expect("the document reads");
    let faces = oblique_text::catalogue();
    let mut missing: Vec<String> = scene
        .layers
        .iter()
        .filter_map(|l| match &l.kind {
            Kind::Text(t) => Some(t.font.postscript_name.clone()),
            _ => None,
        })
        .filter(|ps| !faces.iter().any(|f| &f.postscript_name == ps))
        .collect();
    missing.sort();
    missing.dedup();
    if !missing.is_empty() && std::env::var("OBLIQUE_REQUIRE_FONTS").is_ok_and(|v| v == "1") {
        panic!(
            "OBLIQUE_REQUIRE_FONTS=1 but {} needs {}, which isn't installed",
            path.display(),
            missing.join(", ")
        );
    }
    missing
}
