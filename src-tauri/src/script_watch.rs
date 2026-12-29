//! What the app knows of each script layer outside the cook (sketchbook story 1): its declared
//! params (`script.describe`), the folders it is watched in, and the status the webview shows.
//!
//! - **Describe.** Rust asks the sidecar for each script layer's declarations when a document
//!   opens or changes a script, when the file (or a sibling it imports) is saved, and after a
//!   trust. The reply is kept per layer, so a webview that reloads gets it again
//!   ([`script_status_all`]).
//! - **Watch.** `notify` watches the folder of every script and of every sibling it imported,
//!   each non-recursive, and filters by file name because editors save by replacing the file.
//!   A save is debounced 100 ms per burst; then the layer is described again and the loop is
//!   told to cook. The new stamp makes the layer's key differ, so the cook goes through the usual
//!   throttle.
//! - **Status.** One `script-status` event per layer: `{layerId, describe?, error?, warnings,
//!   log, running}`, the describe reply merged with what the last run said ([`ScriptState::said`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use oblique_cook::keys::stamp_of;
use oblique_cook::live::ScriptStatus;
use oblique_cook::resolve_source_path;
use oblique_cook::scene::{read_scene_lenient, Generator, Kind};
use oblique_cook::script::{describe_request, describe_trust};
use oblique_cook::shared::Shared;
use oblique_cook::sidecar::SidecarLink;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::cook::CookState;
use crate::document::DocumentHost;
use crate::script_trust::Trusted;
use crate::sidecar::SidecarState;

/// The error `code` of a script whose file can't be found or read: the inspector shows its path
/// field as missing, as it does an image's, and the cook has already drawn the layer's placeholder.
const MISSING: &str = "missing";

/// A save is a burst of events (a write, a rename, a chmod): wait for it to end.
const DEBOUNCE: Duration = Duration::from_millis(100);

/// A script layer as the document has it.
pub struct ScriptLayer {
    pub layer: String,
    /// The stored units, `None` when unset: the script's default applies.
    pub units: Option<String>,
    /// The file as resolved, or why it can't be.
    pub path: Result<PathBuf, String>,
}

/// The document's script layers, `None` while there is no document to read.
pub fn script_layers(app: &AppHandle) -> Option<Vec<ScriptLayer>> {
    let host = app.try_state::<DocumentHost>()?;
    let (scene, project) =
        host.read(|tree, path| (read_scene_lenient(tree), path.map(Path::to_path_buf)))?;
    let scene = scene.ok()?;
    Some(
        scene
            .layers
            .iter()
            .filter_map(|l| match &l.kind {
                Kind::Pixel {
                    generator: Some(Generator::Script(s)),
                    ..
                } => Some(ScriptLayer {
                    layer: l.id.clone(),
                    units: s.units.clone(),
                    path: resolve_source_path(&s.file, project.as_deref())
                        .map_err(|_| format!("{} can't be found", s.file)),
                }),
                _ => None,
            })
            .collect(),
    )
}

/// What the loop is asked to do, on the watcher's thread.
enum Job {
    /// The document changed or opened, or a sidecar came up: describe what isn't described.
    Refresh,
    /// A file was saved.
    Saved(PathBuf),
    /// Forget everything (a new document).
    Reset,
}

/// What is held for one layer.
#[derive(Default)]
struct Held {
    file: Option<(PathBuf, (u64, i128))>,
    describe: Option<Value>,
    run: Option<ScriptStatus>,
    imports: Vec<PathBuf>,
    /// The describe failed for a reason that isn't the script's (no sidecar yet): ask again.
    retry: bool,
    /// A `script.run` for the layer is with the sidecar ([`oblique_cook::live::Out::ScriptRunning`]).
    /// The webview shows the layer as cooking once that has lasted 300 ms.
    running: bool,
    /// The digest of the file as it was at the last describe, so a save can carry its trust.
    digest: Option<String>,
    /// Whether the last describe was of a trusted file, so imported in full. An untrusted one was
    /// read from the source alone (no sibling `imports`, params with non-literal arguments left
    /// out), and is done again once the file is trusted.
    trusted: bool,
    /// The stored units the last describe was sent: its length labels name them.
    units: Option<String>,
}

struct Inner {
    app: AppHandle,
    held: Mutex<HashMap<String, Held>>,
    tx: Mutex<Sender<Job>>,
}

/// Managed at launch. Cloning shares it.
#[derive(Clone)]
pub struct ScriptState {
    inner: Arc<Inner>,
}

impl ScriptState {
    /// Starts the thread. The document host and the sidecar are found with `app.state` as they
    /// are needed.
    pub fn start(app: &AppHandle) -> ScriptState {
        let (tx, rx) = mpsc::channel();
        let inner = Arc::new(Inner {
            app: app.clone(),
            held: Mutex::new(HashMap::new()),
            tx: Mutex::new(tx.clone()),
        });
        let state = ScriptState {
            inner: Arc::clone(&inner),
        };
        let working = ScriptState { inner };
        thread::Builder::new()
            .name("oblique-script-watch".into())
            .spawn(move || working.run(rx, tx))
            .expect("the script watcher thread starts");
        state
    }

    fn send(&self, job: Job) {
        let _ = self
            .inner
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(job);
    }

    /// Tells it to look at the document again: every commit, and a sidecar coming up.
    pub fn refresh_soon(&self) {
        self.send(Job::Refresh);
    }

    /// Hooks the document: a commit may add, remove or repoint a script layer, and a replaced
    /// document starts from nothing.
    pub fn listen_to(&self, host: &DocumentHost) {
        let state = self.clone();
        host.on_change(move || state.send(Job::Refresh));
        let state = self.clone();
        host.on_replaced(move || {
            state.send(Job::Reset);
            state.send(Job::Refresh);
        });
    }

    /// What the cook loop said of a layer's run: kept, and sent as the layer's status.
    pub fn said(&self, layer: &str, status: &ScriptStatus) {
        {
            let mut held = self.inner.held.lock().unwrap_or_else(|e| e.into_inner());
            held.entry(layer.to_string()).or_default().run = Some(status.clone());
        }
        self.emit(layer);
    }

    /// A layer's `script.run` went to the sidecar, or came back: sent as the layer's status.
    /// A run that ends for a layer nothing is held for (a new document replaced it) says nothing.
    pub fn running(&self, layer: &str, running: bool) {
        {
            let mut held = self.inner.held.lock().unwrap_or_else(|e| e.into_inner());
            match held.get_mut(layer) {
                Some(h) => h.running = running,
                None if running => held.entry(layer.to_string()).or_default().running = true,
                None => return,
            }
        }
        self.emit(layer);
    }

    /// Every layer's status, for a webview that has just loaded.
    pub fn all(&self) -> Vec<Value> {
        let held = self.inner.held.lock().unwrap_or_else(|e| e.into_inner());
        held.iter().map(|(id, h)| status_json(id, h)).collect()
    }

    fn emit(&self, layer: &str) {
        let payload = {
            let held = self.inner.held.lock().unwrap_or_else(|e| e.into_inner());
            held.get(layer).map(|h| status_json(layer, h))
        };
        if let Some(payload) = payload {
            let _ = self.inner.app.emit("script-status", payload);
        }
    }

    fn run(&self, rx: Receiver<Job>, tx: Sender<Job>) {
        let mut watcher: Option<RecommendedWatcher> = None;
        let mut watched: HashSet<PathBuf> = HashSet::new();
        let files: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        loop {
            let Ok(first) = rx.recv() else { return };
            // a burst is one job: wait for it to end, then take everything that came meanwhile
            thread::sleep(DEBOUNCE);
            let mut jobs = vec![first];
            jobs.extend(rx.try_iter());
            let mut saved: HashSet<PathBuf> = HashSet::new();
            for job in jobs {
                match job {
                    Job::Refresh => {}
                    Job::Saved(p) => {
                        saved.insert(p);
                    }
                    Job::Reset => {
                        self.inner
                            .held
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clear();
                    }
                }
            }
            let changed = self.refresh(&saved);
            // the folders to watch: each script's and each import's
            let mut folders: HashSet<PathBuf> = HashSet::new();
            let mut names: HashSet<PathBuf> = HashSet::new();
            for h in self
                .inner
                .held
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .values()
            {
                for p in h.file.iter().map(|(p, _)| p).chain(h.imports.iter()) {
                    if let Some(dir) = p.parent() {
                        folders.insert(dir.to_path_buf());
                    }
                    names.insert(p.clone());
                }
            }
            *files.lock().unwrap_or_else(|e| e.into_inner()) = names;
            if folders != watched {
                let sending = tx.clone();
                let filter = Arc::clone(&files);
                let made =
                    notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                        let Ok(event) = event else { return };
                        if event.kind.is_access() {
                            return;
                        }
                        let known = filter.lock().unwrap_or_else(|e| e.into_inner());
                        for path in event.paths {
                            if known.contains(&path) {
                                let _ = sending.send(Job::Saved(path));
                            }
                        }
                    });
                watcher = match made {
                    Ok(mut w) => {
                        for dir in &folders {
                            let _ = w.watch(dir, RecursiveMode::NonRecursive);
                        }
                        Some(w)
                    }
                    Err(e) => {
                        eprintln!("[script] can't watch for saves: {e}");
                        None
                    }
                };
                watched = folders;
            }
            if changed {
                if let Some(cook) = self.inner.app.try_state::<CookState>() {
                    cook.cook.changed();
                }
            }
            let _ = &watcher;
        }
    }

    /// Describes each layer whose file is new, was saved, or has an import that was; forgets the
    /// layers that are gone. Returns whether a saved file was among them (so the loop should
    /// cook).
    fn refresh(&self, saved: &HashSet<PathBuf>) -> bool {
        let Some(layers) = script_layers(&self.inner.app) else {
            return false;
        };
        {
            let mut held = self.inner.held.lock().unwrap_or_else(|e| e.into_inner());
            let alive: HashSet<&str> = layers.iter().map(|l| l.layer.as_str()).collect();
            held.retain(|id, _| alive.contains(id.as_str()));
        }
        let mut any = false;
        for l in layers {
            let stamp = l.path.as_ref().ok().map(|p| stamp_of(p));
            let (mut due, was_saved) = {
                let held = self.inner.held.lock().unwrap_or_else(|e| e.into_inner());
                match (held.get(&l.layer), &l.path) {
                    (Some(h), Ok(p)) => {
                        let hit = saved.contains(p) || h.imports.iter().any(|i| saved.contains(i));
                        let moved =
                            h.file.as_ref().map(|(hp, hs)| (hp, *hs)) != stamp.map(|s| (p, s));
                        let again = h.retry || h.describe.is_none() || h.units != l.units;
                        (hit || moved || again, hit)
                    }
                    (None, _) => (true, false),
                    (Some(_), Err(_)) => (false, false),
                }
            };
            if !due {
                // trust was granted (the Run button) since an untrusted describe
                let described_trusted = self
                    .inner
                    .held
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&l.layer)
                    .is_none_or(|h| h.trusted);
                due = trust_granted(described_trusted, || {
                    l.path
                        .as_ref()
                        .is_ok_and(|p| self.describe_trust_of(p).is_some())
                });
            }
            if !due {
                continue;
            }
            any |= was_saved;
            self.describe(&l, stamp);
        }
        any
    }

    fn describe(&self, l: &ScriptLayer, stamp: Option<(u64, i128)>) {
        let digest = self.carry_trust(l);
        let mut retry = false;
        let mut trusted = false;
        let reply = match &l.path {
            Err(why) => json!({"ok": false, "error": {"code": MISSING, "message": why}}),
            // a file that isn't there (or a folder) is the layer's source missing, as an image's is
            Ok(path) if !path.is_file() => {
                json!({"ok": false, "error": {"code": MISSING, "message": "File not found"}})
            }
            Ok(path) => {
                let Some(sidecar) = self.inner.app.try_state::<SidecarState>() else {
                    return;
                };
                let mut link: Shared = sidecar.shared.clone();
                let sha = self.describe_trust_of(path);
                trusted = sha.is_some();
                let request = describe_request(
                    &path.display().to_string(),
                    l.units.as_deref(),
                    sha.as_deref(),
                );
                match link.request(request, &[], Duration::from_secs(35), None) {
                    Ok((header, _)) => header,
                    Err(e) => {
                        retry = !matches!(e, oblique_cook::CookError::Script { .. });
                        json!({"ok": false, "error": {"code": "script", "message": e.to_string()}})
                    }
                }
            }
        };
        let imports: Vec<PathBuf> = reply
            .get("imports")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str().map(PathBuf::from))
            .collect();
        {
            let mut held = self.inner.held.lock().unwrap_or_else(|e| e.into_inner());
            let h = held.entry(l.layer.clone()).or_default();
            h.file = l.path.as_ref().ok().cloned().zip(stamp);
            h.describe = Some(reply);
            h.imports = imports;
            h.retry = retry;
            h.digest = digest;
            h.trusted = trusted;
            h.units = l.units.clone();
        }
        self.emit(&l.layer);
    }

    /// The digest to describe `path` under: `Some` when its contents are on the trusted list. An
    /// unreadable file, or no list, is untrusted: the worker then never imports it.
    fn describe_trust_of(&self, path: &Path) -> Option<String> {
        let bytes = std::fs::read(path).ok()?;
        let list = self.inner.app.try_state::<Arc<Trusted>>()?;
        describe_trust(Some(&list.check()), &bytes)
    }

    /// An edit saved while Oblique watches a trusted script stays trusted: the new contents are
    /// added to the list when the same layer read the same file, trusted, at its last describe.
    /// A file changed while it wasn't watched (another layer, a relink, the app closed) still
    /// asks (design note, Trust: "an edit made elsewhere asks again"). Returns the file's digest
    /// now.
    fn carry_trust(&self, l: &ScriptLayer) -> Option<String> {
        let path = l.path.as_ref().ok()?;
        let bytes = std::fs::read(path).ok()?;
        let now = Trusted::digest_of(&bytes);
        let before = {
            let held = self.inner.held.lock().unwrap_or_else(|e| e.into_inner());
            held.get(&l.layer)
                .filter(|h| h.file.as_ref().is_some_and(|(p, _)| p == path))
                .and_then(|h| h.digest.clone())
        };
        if let (Some(before), Some(trusted)) = (before, self.inner.app.try_state::<Arc<Trusted>>())
        {
            if carries(&before, &now, |d| trusted.contains(d)) {
                if let Err(e) = trusted.add(&bytes) {
                    eprintln!("[script] {e}");
                }
            }
        }
        Some(now)
    }
}

/// Whether a layer whose last describe was (`described_trusted`) of a trusted file needs another
/// now: when it wasn't and the file is trusted since. `now` is asked only then.
fn trust_granted(described_trusted: bool, now: impl FnOnce() -> bool) -> bool {
    !described_trusted && now()
}

/// Whether a save from `before` to `now` passes trust on: the old contents were trusted and the
/// new ones aren't yet.
fn carries(before: &str, now: &str, trusted: impl Fn(&str) -> bool) -> bool {
    before != now && trusted(before) && !trusted(now)
}

/// The payload of `script-status`.
fn status_json(layer: &str, h: &Held) -> Value {
    let mut out = json!({"layerId": layer, "warnings": 0, "log": [], "running": h.running});
    if let Some(d) = &h.describe {
        if d.get("ok") == Some(&Value::Bool(false)) {
            out["error"] = d.get("error").cloned().unwrap_or_else(|| {
                json!({"code": d.get("code"), "message": d.get("error"), "file": d.get("file"), "line": d.get("line")})
            });
        } else {
            out["describe"] = d.clone();
            if let Some(e) = d.get("error").filter(|e| !e.is_null()) {
                out["error"] = e.clone();
            }
        }
    }
    // a file that isn't there has no run to speak of: the last one was of the file before it went
    let missing = out["error"]["code"] == MISSING;
    match h.run.as_ref().filter(|_| !missing) {
        Some(ScriptStatus::Ran { log, warnings }) => {
            out["warnings"] = json!(warnings);
            out["log"] = json!(log);
        }
        Some(ScriptStatus::Failed {
            code,
            message,
            file,
            line,
        }) => {
            out["error"] = json!({"code": code, "message": message, "file": file, "line": line});
        }
        None => {}
    }
    out
}

/// Every script layer's status, for a webview that has just loaded or reloaded.
#[tauri::command]
pub fn script_status_all(state: State<ScriptState>) -> Vec<Value> {
    state.all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_failure_wins_over_the_describe_and_a_good_run_carries_the_log() {
        let mut h = Held {
            describe: Some(json!({"ok": true, "class": "Swirl", "params": []})),
            ..Held::default()
        };
        let s = status_json("a", &h);
        assert_eq!(s["describe"]["class"], "Swirl");
        assert!(s.get("error").is_none());
        h.run = Some(ScriptStatus::Ran {
            log: vec![("warn".into(), "thin".into())],
            warnings: 1,
        });
        let s = status_json("a", &h);
        assert_eq!(s["warnings"], 1);
        assert_eq!(s["log"][0][1], "thin");
        h.run = Some(ScriptStatus::Failed {
            code: "untrusted".into(),
            message: "Run this script?".into(),
            file: "/x/sketch.py".into(),
            line: None,
        });
        let s = status_json("a", &h);
        assert_eq!(s["error"]["code"], "untrusted");
        assert_eq!(
            s["describe"]["class"], "Swirl",
            "the last good params stay beside the error"
        );
    }

    #[test]
    fn a_describe_with_a_declaration_error_keeps_its_params_and_shows_the_error() {
        let h = Held {
            describe: Some(
                json!({"ok": true, "params": [], "error": {"message": "no Sketch subclass", "line": 1}}),
            ),
            ..Held::default()
        };
        let s = status_json("a", &h);
        assert_eq!(s["error"]["message"], "no Sketch subclass");
        assert!(s["describe"]["params"].is_array());
    }

    #[test]
    fn a_run_in_flight_is_running_and_the_last_run_is_kept_beside_it() {
        let mut h = Held {
            run: Some(ScriptStatus::Ran {
                log: vec![],
                warnings: 2,
            }),
            ..Held::default()
        };
        assert_eq!(status_json("a", &h)["running"], false);
        h.running = true;
        let s = status_json("a", &h);
        assert_eq!(s["running"], true);
        assert_eq!(
            s["warnings"], 2,
            "the last run's words stay while the next runs"
        );
    }

    #[test]
    fn a_missing_file_says_so_and_the_old_run_says_nothing() {
        let h = Held {
            describe: Some(
                json!({"ok": false, "error": {"code": "missing", "message": "File not found"}}),
            ),
            run: Some(ScriptStatus::Failed {
                code: "script".into(),
                message: "NameError".into(),
                file: "/x/old.py".into(),
                line: Some(4),
            }),
            ..Held::default()
        };
        let s = status_json("a", &h);
        assert_eq!(s["error"]["code"], "missing");
        assert_eq!(s["error"]["message"], "File not found");
    }

    #[test]
    fn granting_trust_asks_for_a_full_describe_once() {
        assert!(
            trust_granted(false, || true),
            "trusted since an untrusted describe"
        );
        assert!(
            !trust_granted(false, || false),
            "still untrusted: nothing new to read"
        );
        assert!(
            !trust_granted(true, || panic!("a full describe is already held")),
            "the list isn't asked again"
        );
    }

    #[test]
    fn a_save_carries_trust_only_from_a_trusted_version() {
        let trusted = |d: &str| d == "old";
        assert!(carries("old", "new", trusted));
        assert!(
            !carries("other", "new", trusted),
            "an untrusted version passes nothing on"
        );
        assert!(
            !carries("old", "old", trusted),
            "an unchanged file adds nothing"
        );
    }

    #[test]
    fn a_failed_describe_is_an_error_with_no_describe() {
        let h = Held {
            describe: Some(
                json!({"ok": false, "error": {"code": "script", "message": "process stopped (exit 1)"}}),
            ),
            ..Held::default()
        };
        let s = status_json("a", &h);
        assert_eq!(s["error"]["message"], "process stopped (exit 1)");
        assert!(s.get("describe").is_none());
    }
}
