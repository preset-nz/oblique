//! Installed-font catalogue for the webview (Epic 20, story 1).
//!
//! The scan, the faces and the closest-font matcher live in `oblique-text`, so the headless
//! cook reads the same catalogue. This is the command that serves it: it scans once, caches the
//! result for the process lifetime and hands the frontend a flat, deterministically ordered list.

use oblique_text::FontFace;

#[tauri::command]
pub async fn list_fonts() -> Vec<FontFace> {
    if let Some(cached) = oblique_text::cached_catalogue() {
        return cached.to_vec();
    }
    tauri::async_runtime::spawn_blocking(|| oblique_text::catalogue().to_vec())
        .await
        .unwrap_or_default()
}
