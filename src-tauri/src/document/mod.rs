//! Oblique's document in the app: the host (`host.rs`, app-kit's `History` and `Document` over
//! one open document) and the commands the webview calls. The object model itself, with no
//! Tauri, is the `oblique-model` crate (`crates/oblique-model`), re-exported here so
//! `document::Oblique`, `document::EXTENSION` and the rest keep their paths.
//!
//! The webview edits only through commands (rhizome decision 46).

use std::sync::Arc;

use rhizome_pom::{Error, Pom};

mod host;
#[cfg(test)]
mod tests;

pub use host::DocumentHost;
pub use oblique_model::*;

/// Prints a message from the webview in the terminal running the app (reconcile
/// differences, refusals), where it stays readable.
#[tauri::command]
pub fn document_log(message: String) {
    eprintln!("[document] {message}");
}

/// Writes the open document to its own file again, through the same `Document::save` that
/// File > Save and the close guard run, so the webview's `document-saved` follows as for any
/// save. For the webview that changed the document while handling a save (a depth map made in
/// an Untitled document is repointed from `pending://` to its file) and must not leave the file
/// behind it. Answers whether it wrote: `false`, and nothing written, for a document with no
/// file or nothing unsaved.
#[tauri::command]
pub fn document_resave<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> Result<bool, String> {
    use preset_app_kit::Document as _;
    use tauri::Manager;
    let host = app.state::<DocumentHost>();
    let Some(path) = host.path() else {
        return Ok(false);
    };
    if !host.is_unsaved() {
        return Ok(false);
    }
    host.save(&app, &path)?;
    Ok(true)
}

/// Fills the document host once the webview has the op catalogue, and manages the transport's
/// host over it. The host itself is managed at launch (`lib.rs`), because app-kit asks for it
/// before there is a document; a reloaded webview finds it already filled.
///
/// An `open` the host held until now (a restored document, a Finder open) is applied last, so
/// it emits to a webview whose transport state exists. If it fails the document stays
/// untitled: the failure goes to the webview as an app-kit note (`apply_held`) and
/// `document_init` still succeeds, or the webview would never get a document at all.
///
/// Answers whether it opened a held file. The webview needs to know, because the
/// `document-opened` event for it and this command's reply travel by different routes and may
/// arrive in either order: it keeps the store as it is until that event has been handled.
#[tauri::command]
pub fn document_init<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    ops: Vec<Op>,
) -> Result<bool, String> {
    use tauri::Manager;
    let host = app.state::<DocumentHost>();
    if host.is_ready() {
        return Ok(false);
    }
    let pom =
        Pom::<Oblique>::files_in(Arc::new(Catalogue(ops))).map_err(|e: Error| e.to_string())?;
    let Some(transport) = host.init(pom) else {
        return Ok(false);
    };
    app.manage(transport);
    // an error is already a note for the webview; the document stays untitled
    Ok(host.apply_held(&app).unwrap_or(false))
}
