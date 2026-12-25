//! Files held in memory until the document has a file (triage 27). A layer made in an Untitled
//! document names `pending://<kind>/<file>`; a save writes its bytes to `<project>.<kind>/<file>`
//! and points the layer there. All of it happens inside `Document::save`, because app-kit's close
//! guard destroys the window or replaces the document as soon as that returns.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rhizome_core::{Tree, Value};
use rhizome_pom::{Event, Host, Pom};
use serde_json::json;

use super::{Oblique, PENDING_SCHEME};

/// The folders a held file may go to: `<project>.<kind>/`.
const KINDS: [&str; 2] = ["depth", "images"];

/// A pixel layer whose source is a held file.
pub(super) struct HeldLayer {
    at: String,
    label: String,
    source: String,
}

pub(super) fn held_layers(tree: &Tree) -> Vec<HeldLayer> {
    tree.nodes()
        .into_iter()
        .filter(|n| n.type_name() == "pixel")
        .filter_map(|n| {
            let source = n.reference("source")?.file.as_deref()?;
            source.starts_with(PENDING_SCHEME).then(|| HeldLayer {
                at: n.path().to_string(),
                label: match n.value("label") {
                    Some(Value::Text(label)) => label,
                    _ => n.name().to_string(),
                },
                source: source.to_string(),
            })
        })
        .collect()
}

/// The kind and file name of `pending://<kind>/<file>`; `None` for anything that could write
/// outside `<project>.<kind>/`.
fn parse(source: &str) -> Option<(&str, &str)> {
    let (kind, name) = source.strip_prefix(PENDING_SCHEME)?.split_once('/')?;
    let plain = !name.is_empty()
        && name != "."
        && !name.contains("..")
        && !name.contains(['/', '\\', '\0']);
    (KINDS.contains(&kind) && plain).then_some((kind, name))
}

/// A held file and where a save of the project puts it.
pub(super) struct Placed {
    at: String,
    label: String,
    /// The `pending://` path the layer has now.
    pending: String,
    /// What it will be, relative to the project's folder.
    pub(super) relative: String,
    file: PathBuf,
    bytes: Arc<Vec<u8>>,
}

/// The bytes of the open document's held files, by `pending://` path.
#[derive(Default)]
pub(super) struct HeldFiles {
    files: HashMap<String, Arc<Vec<u8>>>,
    /// Held paths the opened file already named. Their bytes went before it was written, so
    /// saving it again loses nothing more, and must not be refused.
    lost: HashSet<String>,
}

impl HeldFiles {
    pub(super) fn hold(&mut self, source: String, bytes: Vec<u8>) {
        self.files.insert(source, Arc::new(bytes));
    }

    /// The document was replaced; `layers` are the new one's.
    pub(super) fn replaced(&mut self, layers: Vec<HeldLayer>) {
        self.files.clear();
        self.lost = layers.into_iter().map(|l| l.source).collect();
    }

    /// Where each layer's held file goes for a save to `project`. An error for a layer whose
    /// file this save would lose: it isn't held (yet), or its name can't be written.
    pub(super) fn place(
        &self,
        layers: Vec<HeldLayer>,
        project: &Path,
    ) -> Result<Vec<Placed>, String> {
        let name = project
            .file_name()
            .ok_or("That isn't a file name.")?
            .to_string_lossy();
        let mut placed = Vec::new();
        for layer in layers {
            if self.lost.contains(&layer.source) && !self.files.contains_key(&layer.source) {
                continue;
            }
            let (Some((kind, file)), Some(bytes)) =
                (parse(&layer.source), self.files.get(&layer.source))
            else {
                return Err(format!(
                    "The picture for \u{201c}{}\u{201d} isn't ready to be saved, and the file \
                     would be left without it. Try again. If this keeps happening, delete that \
                     layer and make it again.",
                    layer.label
                ));
            };
            let mut dir = project.as_os_str().to_owned();
            dir.push(format!(".{kind}"));
            placed.push(Placed {
                file: PathBuf::from(dir).join(file),
                relative: format!("{name}.{kind}/{file}"),
                bytes: Arc::clone(bytes),
                at: layer.at,
                label: layer.label,
                pending: layer.source,
            });
        }
        Ok(placed)
    }
}

/// Writes each file once, whole or not at all: beside its name first, then renamed over it.
pub(super) fn write(placed: &[Placed]) -> Result<(), String> {
    let mut done = HashSet::new();
    for p in placed {
        if !done.insert(&p.file) {
            continue;
        }
        let mut beside = p.file.clone().into_os_string();
        beside.push(".saving");
        p.file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&beside, p.bytes.as_slice()))
            .and_then(|()| std::fs::rename(&beside, &p.file))
            .map_err(|e| {
                let _ = std::fs::remove_file(&beside);
                format!(
                    "Couldn't write the picture for \u{201c}{}\u{201d} to {}: {e}",
                    p.label, p.relative
                )
            })?;
    }
    Ok(())
}

/// Points the layers at the written files and saves to `path`, all of them one undo step. If
/// the save fails they get their held names back, which leaves no step. The events are the
/// webview's to hear either way.
pub(super) fn save_repointed(
    pom: &Pom<Oblique>,
    path: &Path,
    placed: &[Placed],
) -> (Vec<Event>, Result<(), String>) {
    let mut events = Vec::new();
    // a gesture already open (a drag) takes the repoints into its own step: don't end it
    let gesture = if pom.status().gesture {
        None
    } else {
        match pom.begin("Replace Image") {
            Ok((token, began)) => {
                events.extend(began);
                Some(token)
            }
            Err(e) => return (events, Err(e.to_string())),
        }
    };
    let keep = |events: &mut Vec<Event>, at: &str, source: &str| {
        let payload = json!({ "at": at, "sourcePath": source });
        let (_, ran) = pom.run("layer.keep_source", &payload, None)?;
        events.extend(ran);
        Ok::<_, rhizome_pom::Error>(())
    };
    let mut moved = 0;
    let saved = placed
        .iter()
        .try_for_each(|p| {
            keep(&mut events, &p.at, &p.relative)?;
            moved += 1;
            Ok(())
        })
        .and_then(|()| {
            events.extend(pom.save_as(path)?);
            Ok(())
        })
        .map_err(|e: rhizome_pom::Error| e.to_string());
    if saved.is_err() {
        for p in &placed[..moved] {
            if let Err(e) = keep(&mut events, &p.at, &p.pending) {
                eprintln!("[document] {} kept the name of an unsaved file: {e}", p.at);
            }
        }
    }
    if let Some(token) = gesture {
        match pom.end(token) {
            Ok(ended) => events.extend(ended),
            Err(e) => eprintln!("[document] the save's undo step didn't close: {e}"),
        }
    }
    (events, saved)
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn only_a_plain_file_name_of_a_known_kind_may_be_written() {
        assert_eq!(parse("pending://depth/a.png"), Some(("depth", "a.png")));
        assert_eq!(parse("pending://images/a.png"), Some(("images", "a.png")));
        for bad in [
            "pending://baked/a.png",
            "pending:///a.png",
            "pending://depth",
            "pending://depth/",
            "pending://depth/.",
            "pending://depth/..",
            "pending://depth/../a.png",
            "pending://depth/a/b.png",
            "pending://depth/a\\b.png",
            "pending://depth/a..png",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
