//! Ask once per script (sketchbook story 1, "Trust"): the SHA-256 of every script this machine
//! has been told it may run, in `trusted-scripts.json` in the app's data folder.
//!
//! A script is trusted by its content, not its path: an edit asks again, and a copy of a trusted
//! script elsewhere doesn't. The starter Oblique writes is trusted as it is written. The list is
//! handed to the cook loop as a check ([`Trusted::check`]); `oblique render` has none.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use oblique_cook::TrustCheck;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, State};

use crate::cook::CookState;
use crate::script_watch::{script_layers, ScriptState};

/// The trusted digests, as lower-case hex, and the file they are kept in.
pub struct Trusted {
    file: Option<PathBuf>,
    hashes: Mutex<BTreeSet<String>>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Trusted {
    /// The list in `dir`, empty when there is none yet (or it can't be read: nothing is trusted
    /// then, which is the safe way to fail). `None` keeps the list in memory only.
    pub fn load(dir: Option<PathBuf>) -> Arc<Trusted> {
        let file = dir.map(|d| d.join("trusted-scripts.json"));
        let hashes = file
            .as_ref()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok())
            .unwrap_or_default();
        Arc::new(Trusted {
            file,
            hashes: Mutex::new(hashes.into_iter().collect()),
        })
    }

    /// The check the cook loop asks before it runs a script.
    pub fn check(self: &Arc<Self>) -> TrustCheck {
        let list = Arc::clone(self);
        Arc::new(move |digest: &[u8; 32]| list.contains(&hex(digest)))
    }

    /// The digest a script with these contents is listed by.
    pub fn digest_of(contents: &[u8]) -> String {
        hex(&Sha256::digest(contents))
    }

    /// Whether a script with this digest may run.
    pub fn contains(&self, digest: &str) -> bool {
        self.hashes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(digest)
    }

    /// Trusts a script with these contents, and writes the list.
    pub fn add(&self, contents: &[u8]) -> Result<(), String> {
        let digest = Trusted::digest_of(contents);
        let mut hashes = self.hashes.lock().unwrap_or_else(|e| e.into_inner());
        if !hashes.insert(digest) {
            return Ok(());
        }
        let Some(file) = &self.file else {
            return Ok(());
        };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let list: Vec<&String> = hashes.iter().collect();
        std::fs::write(
            file,
            serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("couldn't save the list of scripts that may run: {e}"))
    }
}

/// The data folder's list, started with the app.
pub fn load(app: &AppHandle) -> Arc<Trusted> {
    Trusted::load(app.path().app_data_dir().ok())
}

/// The **Run** button: trusts the script this layer reads as it is on disk now, then asks the
/// loop to cook (`trusted` is in the layer's key, so the layer is stale) and the panel to
/// describe it again.
#[tauri::command]
pub fn script_trust(
    app: AppHandle,
    cook: State<CookState>,
    trusted: State<Arc<Trusted>>,
    script: State<ScriptState>,
    layer_id: String,
) -> Result<(), String> {
    let layers = script_layers(&app).ok_or("the document isn't open yet")?;
    let found = layers
        .iter()
        .find(|l| l.layer == layer_id)
        .ok_or("that layer doesn't read a script")?;
    let path = found.path.as_ref().map_err(String::clone)?;
    let bytes =
        std::fs::read(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    trusted.add(&bytes)?;
    script.refresh_soon();
    cook.cook.changed();
    Ok(())
}

/// What Layer ▸ Add ▸ Script writes: the starter swirl, from the one file the sidecar's folder
/// keeps (`sidecar/script/starter.py`), compiled in so the frozen app carries it too.
const STARTER: &str = include_str!("../../sidecar/script/starter.py");

/// Writes the starter beside the saved document as `scripts/sketch.py` (`sketch-2.py` and on if
/// that is taken), trusts it, and returns the path as a layer stores it: relative to the document.
fn write_starter(document: &std::path::Path, trusted: &Trusted) -> Result<String, String> {
    let dir = document
        .parent()
        .ok_or("the document has no folder")?
        .join("scripts");
    std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't make the scripts folder: {e}"))?;
    let name = (1..)
        .map(|n| {
            if n == 1 {
                "sketch.py".to_string()
            } else {
                format!("sketch-{n}.py")
            }
        })
        .find(|name| !dir.join(name).exists())
        .expect("an unbounded range");
    std::fs::write(dir.join(&name), STARTER).map_err(|e| format!("couldn't write {name}: {e}"))?;
    trusted.add(STARTER.as_bytes())?;
    Ok(format!("scripts/{name}"))
}

/// Layer ▸ Add ▸ Script: the starter written beside the document. A saved document only: an
/// Untitled one has no folder (the menu items are off, and this is the last line).
#[tauri::command]
pub fn script_new(app: AppHandle, trusted: State<Arc<Trusted>>) -> Result<String, String> {
    let host = app
        .try_state::<crate::document::DocumentHost>()
        .ok_or("the document isn't open yet")?;
    let path = host
        .read(|_, path| path.map(std::path::Path::to_path_buf))
        .flatten()
        .ok_or("Save the document first: a script lives beside it.")?;
    write_starter(&path, &trusted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_is_trusted_by_its_contents_and_the_list_is_kept() {
        let dir = std::env::temp_dir().join(format!("oblique-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let list = Trusted::load(Some(dir.clone()));
        let check = list.check();
        let digest: [u8; 32] = Sha256::digest(b"print(1)").into();
        assert!(!check(&digest), "nothing is trusted to begin with");
        list.add(b"print(1)").unwrap();
        assert!(check(&digest));
        let other: [u8; 32] = Sha256::digest(b"print(2)").into();
        assert!(!check(&other), "an edit asks again");
        // a new session reads the list back
        let again = Trusted::load(Some(dir.clone())).check();
        assert!(again(&digest) && !again(&other));
        let text = std::fs::read_to_string(dir.join("trusted-scripts.json")).unwrap();
        assert!(text.contains(&hex(&digest)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_starter_is_written_beside_the_document_trusted_and_never_over_another() {
        let dir = std::env::temp_dir().join(format!("oblique-starter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let list = Trusted::load(None);
        let doc = dir.join("page.oblique");
        assert_eq!(write_starter(&doc, &list).unwrap(), "scripts/sketch.py");
        assert_eq!(write_starter(&doc, &list).unwrap(), "scripts/sketch-2.py");
        let written = std::fs::read_to_string(dir.join("scripts/sketch.py")).unwrap();
        assert!(written.starts_with("\"\"\"Swirl"));
        let digest: [u8; 32] = Sha256::digest(written.as_bytes()).into();
        assert!(
            list.check()(&digest),
            "what Oblique writes is trusted as it is written"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_list_that_cannot_be_read_trusts_nothing() {
        let dir = std::env::temp_dir().join(format!("oblique-trust-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("trusted-scripts.json"), "not json").unwrap();
        let digest: [u8; 32] = Sha256::digest(b"x").into();
        assert!(!Trusted::load(Some(dir.clone())).check()(&digest));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
