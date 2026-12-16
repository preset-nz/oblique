//! The pinned TypeScript dumps in `tests/parity/` are exactly what they were (see `BASELINE.md`
//! there). `BASELINE.sha256` lists a SHA-256 for every file under the folder, and this checks the
//! list both ways: every file on disk is listed and unchanged, and every listed file is there. No
//! GPU, no sidecar, no fonts: it runs everywhere, CI included.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Files in the folder that are not dumps: the note, the manifest itself and a Finder's litter.
const NOT_DUMPS: [&str; 3] = ["BASELINE.md", "BASELINE.sha256", ".DS_Store"];

fn collect(dir: &Path, root: &Path, into: &mut BTreeMap<String, String>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .map(|e| e.expect("a directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect(&path, root, into);
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if NOT_DUMPS.contains(&name) {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .expect("under the root")
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let bytes = fs::read(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
        let hex: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        into.insert(rel, hex);
    }
}

#[test]
fn the_pinned_dumps_are_the_ones_listed_and_unchanged() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parity");
    let manifest = fs::read_to_string(root.join("BASELINE.sha256")).expect("BASELINE.sha256");
    let mut listed = BTreeMap::new();
    for (n, line) in manifest.lines().enumerate().filter(|(_, l)| !l.is_empty()) {
        let (hash, path) = line.split_once("  ").unwrap_or_else(|| {
            panic!(
                "BASELINE.sha256 line {}: expected `<sha256>  <path>`",
                n + 1
            )
        });
        assert!(
            listed.insert(path.to_string(), hash.to_string()).is_none(),
            "BASELINE.sha256 lists {path} twice"
        );
    }
    let mut found = BTreeMap::new();
    collect(&root, &root, &mut found);

    let mut problems = Vec::new();
    for (path, hash) in &found {
        match listed.get(path) {
            None => problems.push(format!("not listed (added?): {path}")),
            Some(want) if want != hash => problems.push(format!("changed: {path}")),
            Some(_) => {}
        }
    }
    for path in listed.keys().filter(|p| !found.contains_key(*p)) {
        problems.push(format!("missing (deleted?): {path}"));
    }
    assert!(
        problems.is_empty(),
        "the pinned parity dumps are never changed, added or deleted (tests/parity/BASELINE.md):\n{}",
        problems.join("\n")
    );
    assert!(!listed.is_empty(), "BASELINE.sha256 lists nothing");
}
