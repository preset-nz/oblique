//! Dev only (debug builds): the parity dump of Epic 29 story 2. `OBLIQUE_RENDER_DUMP` holds a
//! JSON plan, `{"document": "<.oblique>", "out": "<folder>"}`; the window opens that document,
//! the webview (`src/dev/renderDump.ts`) writes what today's Canvas 2D compositor made of it
//! (the cooked layers it drew and its own buffer) into `out` through `render_dump_write`, then
//! quits through `render_dump_exit`. `just render-parity-dump` drives it. In a release build
//! there is no plan, and the commands refuse.

use std::path::PathBuf;

use serde::Deserialize;
use tauri::ipc::{InvokeBody, Request};
use tauri::AppHandle;

#[derive(Deserialize)]
pub struct Plan {
    pub document: String,
    pub out: String,
}

fn plan_text() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("OBLIQUE_RENDER_DUMP").ok()
}

pub fn plan() -> Option<Plan> {
    serde_json::from_str(&plan_text()?).ok()
}

#[tauri::command]
pub fn render_dump_plan() -> Option<String> {
    plan_text()
}

/// Raw body is the file's bytes; its path rides in the `x-path` header and must lie inside the
/// plan's `out` folder.
#[tauri::command]
pub fn render_dump_write(request: Request<'_>) -> Result<(), String> {
    let plan = plan().ok_or("no render dump is running")?;
    let path = request
        .headers()
        .get("x-path")
        .and_then(|v| v.to_str().ok())
        .ok_or("no x-path")?;
    let path = PathBuf::from(percent_decode(path));
    let out = PathBuf::from(&plan.out);
    if !path.starts_with(&out) || path.components().any(|c| c.as_os_str() == "..") {
        return Err(format!("{} is outside {}", path.display(), out.display()));
    }
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("a raw body is expected".into());
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, bytes).map_err(|e| e.to_string())
}

/// `exit`, not a close: an unsaved document would otherwise put up the close guard's dialog.
#[tauri::command]
pub fn render_dump_exit(app: AppHandle, code: i32) {
    if plan().is_some() {
        app.exit(code);
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_decode_from_the_header() {
        assert_eq!(percent_decode("/a%20b/c.json"), "/a b/c.json");
        assert_eq!(percent_decode("/plain"), "/plain");
        assert_eq!(percent_decode("/100%"), "/100%");
    }
}
