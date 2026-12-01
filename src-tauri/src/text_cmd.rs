//! IPC wrapper for the text engine. Kept outside `oblique-text` so the engine stays Tauri-free.

use oblique_text::{TextGeometry, TextSpec};

#[tauri::command]
pub async fn text_outlines(spec: TextSpec) -> Result<TextGeometry, String> {
    tauri::async_runtime::spawn_blocking(move || {
        oblique_text::layout(oblique_text::database(), &spec)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}
