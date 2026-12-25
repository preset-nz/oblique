//! The document host: the one open document as Tauri state, and app-kit's `History` and
//! `Document` for it (Epic 22, slice a). Edit > Undo and Redo, File > New, Open, Save, the
//! unsaved mark and the close guard all run against this type once app-kit is installed on it.
//!
//! **It exists from launch; the document does not.** app-kit finds the host with
//! `app.state::<DocumentHost>()` at `RunEvent::Ready`, on a Finder open and on every menu
//! command, and Tauri panics on unmanaged state. The [`Pom`] can't be made until the sidecar's
//! op catalogue arrives, because the catalogue defines the modifier kinds (rhizome decision
//! 52), and Rust never fetches it (architecture.md). So the `Pom` sits behind a `OnceLock`
//! that [`DocumentHost::init`] fills:
//!
//! - Before init the document reads as `Untitled-1`, saved, with nothing to undo or redo.
//! - An `open` asked for before init (restore, Finder) is held; [`DocumentHost::apply_held`]
//!   applies it after init, and it emits as any open does. A second held path replaces the
//!   first, since the newer request is the one the person meant.
//! - `save` and `new_document` before init answer an error ([`NOT_READY`]).
//!
//! The host owns the shared `Arc<Pom<Oblique>>`; the transport's [`PomHost`] holds the same
//! one, so the `pom_*` commands the webview calls and Oblique's own Rust see one document.
//!
//! **Events.** Whatever replaces or steps the document under the webview says so, because the
//! webview's scene is a projection it must rebuild:
//!
//! - rhizome's own `pom://commit` / `pom://status`, through `rhizome_pom_tauri::emit`, for
//!   every call that changes the document: the webview's mirror needs them to stay current.
//! - [`HISTORY_STEPPED`] after an undo or redo that changed something, after the commit
//!   events: `{undid, label}` ([`Stepped`]), `label` being the step's own name ("Move").
//! - [`DOCUMENT_OPENED`] after open and new, after the status events: `{issues, path}`
//!   ([`DocumentOpened`]), what the load could not take as written and the file it came from
//!   (none for a new document). The webview rebuilds its store on this event and on no other:
//!   the status events that precede it only tell it a replacement is in flight.
//! - The replaced hooks ([`DocumentHost::on_replaced`]) run first of all, as soon as the swap is
//!   done and before any of the events above: the cook loop drops its caches there.
//! - [`DOCUMENT_SAVED`] after a save, after the status events: `{previous, path, held}`
//!   ([`Saved`]), so the webview can write the baked bitmaps beside the file and re-check
//!   relative sources when the folder changed.
//!
//! **Held files** (`held.rs`): what an Untitled document keeps in memory is written by `save`
//! itself, so the file is complete when it returns, with or without a webview.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use preset_app_kit::{Document, History, NOTE_EVENT};
use rhizome_core::Tree;
use rhizome_pom::{Error, Host, Issue, Pom, Ran};
use rhizome_pom_tauri::{emit, PomHost};
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter, Runtime};

use super::held::{self, HeldFiles};
use super::{Oblique, EXTENSION};

/// An undo or redo changed the document; the payload is a [`Stepped`].
pub const HISTORY_STEPPED: &str = "history-stepped";
/// The document was replaced by a file or a new one; the payload is a [`DocumentOpened`].
pub const DOCUMENT_OPENED: &str = "document-opened";
/// The document was saved to a file; the payload is a [`Saved`].
pub const DOCUMENT_SAVED: &str = "document-saved";

/// What save and new answer before the op catalogue has arrived.
pub const NOT_READY: &str = "The document isn't ready yet.";

/// What an undo or redo did.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Stepped {
    pub undid: bool,
    /// The step's own name, without "Undo " or "Redo ".
    pub label: String,
}

/// A file or a new document replaced the open one.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DocumentOpened {
    /// What the load couldn't take as written; the document opened anyway. Empty for new.
    pub issues: Vec<Issue>,
    /// The file it came from; `None` for a new document.
    pub path: Option<String>,
}

/// The document was written to `path`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Saved {
    /// The file it had before this save; `None` for the first save of an Untitled document.
    pub previous: Option<String>,
    /// The file it has now (a Save As moves it).
    pub path: String,
    /// The source paths of the files this save wrote from memory, as the layers now have them.
    /// The webview must not look for them beside `previous`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<String>,
}

type Hook = Box<dyn Fn() + Send + Sync>;

/// Hooks, run in the order they were added. Locked briefly by whoever adds one and by the
/// commit hook that runs them, so nothing in a hook may add another.
type Hooks = Arc<Mutex<Vec<Hook>>>;

fn run_hooks(hooks: &Hooks) {
    for f in hooks.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        f();
    }
}

/// The open document as it was at one moment, for work that takes longer than a lock should be
/// held (an export's cook, which can take minutes): an owned copy of the tree, its file, and
/// whether it had unsaved changes. All three are read in one call, so they describe the same
/// moment; edits made after don't reach it.
pub struct Snapshot {
    pub tree: Tree,
    /// The document's file; `None` for an Untitled document.
    pub path: Option<PathBuf>,
    pub unsaved: bool,
}

pub struct DocumentHost {
    /// Set once, when the op catalogue is in.
    pom: OnceLock<Arc<Pom<Oblique>>>,
    /// An `open` asked for before the `Pom` existed. Checked and filled together with `pom`
    /// (see `init` and `open`): a path must not fall between the two.
    held: Mutex<Option<PathBuf>>,
    /// The bytes of the files the open document holds in memory.
    files: Mutex<HeldFiles>,
    /// Which "Untitled N" the document is, while it has no file. app-kit counts and tells us;
    /// the first is 1.
    untitled_number: AtomicU32,
    /// Told after every commit, under the document's lock. See [`DocumentHost::on_change`].
    changed: Hooks,
    /// Told after every status change, under the document's lock: a commit's, and a gesture's
    /// end, which commits nothing. See [`DocumentHost::on_status`].
    status: Hooks,
    /// Told once the document has been replaced (open, new), without its lock. See
    /// [`DocumentHost::on_replaced`].
    replaced_hooks: Hooks,
}

impl Default for DocumentHost {
    fn default() -> Self {
        Self::new()
    }
}

impl DocumentHost {
    /// A host with no document yet. Manage it at launch.
    pub fn new() -> Self {
        Self {
            pom: OnceLock::new(),
            held: Mutex::new(None),
            files: Mutex::default(),
            untitled_number: AtomicU32::new(1),
            changed: Hooks::default(),
            status: Hooks::default(),
            replaced_hooks: Hooks::default(),
        }
    }

    /// Reads the open document under its lock: `f` gets the tree and the file it came from.
    /// `None` until the op catalogue has arrived. For work that only reads and takes as long as a
    /// lock should be held (the cook loop reading a scene): not a cook, and not a call back into
    /// the `Pom`.
    pub fn read<T>(&self, f: impl FnOnce(&Tree, Option<&Path>) -> T) -> Option<T> {
        let pom = self.pom.get()?;
        Some(pom.read(|d| f(d.tree(), d.path())))
    }

    /// Takes the bytes of a `pending://` file, for the next save to write.
    pub fn hold_file(&self, source: String, bytes: Vec<u8>) {
        self.held_files().hold(source, bytes);
    }

    fn held_files(&self) -> std::sync::MutexGuard<'_, HeldFiles> {
        self.files.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the document exists (the op catalogue has arrived).
    pub fn is_ready(&self) -> bool {
        self.pom.get().is_some()
    }

    /// A copy of the document to work on while it stays editable: `None` until the op catalogue
    /// has arrived. The tree is serialised under the document's lock and loaded again after it is
    /// released (`Tree` isn't `Clone`), which costs milliseconds for a document that is a few
    /// hundred KB of JSON, and means a long cook never holds up an edit or a drag.
    pub fn snapshot(&self) -> Option<Snapshot> {
        let pom = self.pom.get()?;
        let (text, registry, path, unsaved) = pom.read(|d| {
            (
                d.tree().serialise(),
                Arc::clone(d.tree().registry()),
                d.path().map(Path::to_path_buf),
                d.tree().is_unsaved(),
            )
        });
        match Tree::load(&text, registry) {
            Ok((tree, _report)) => Some(Snapshot {
                tree,
                path,
                unsaved,
            }),
            Err(e) => {
                // a tree that was just serialised should load; say so rather than hide it
                eprintln!("[document] the snapshot didn't load: {e}");
                None
            }
        }
    }

    /// Takes the document, attaches the change hook (`Pom::on_change` is a builder, so it must
    /// happen before the `Arc` is made), and returns the transport's [`PomHost`] over the same
    /// document, to manage. `None` if the host already has its document (a reloaded webview
    /// asking again): the argument is dropped.
    ///
    /// A path held by `open` is not applied here: call [`apply_held`](Self::apply_held) once
    /// the [`PomHost`] is managed, because applying it emits.
    pub fn init(&self, pom: Pom<Oblique>) -> Option<PomHost> {
        let changed = self.changed.clone();
        // Runs with the document locked, on every commit (a drag frame included): it only
        // hands over to whoever called `on_change`, and that must not call back into the Pom.
        // `on_status` also sees a gesture's end, which changes the history but commits nothing:
        // that is the hooks of `DocumentHost::on_status`, and not those of `on_change`.
        let status = self.status.clone();
        let pom = Arc::new(
            pom.on_change(move |_doc| run_hooks(&changed))
                .on_status(move |_status| run_hooks(&status)),
        );
        let transport = PomHost::new(pom.clone());
        // Under `held`'s lock, so an `open` either sees the Pom or leaves its path for
        // `apply_held`.
        let _held = self.held.lock().expect("document host poisoned");
        self.pom.set(pom).ok()?;
        Some(transport)
    }

    /// Opens the path an `open` held before init, if there is one: `Ok(true)` when it did.
    /// Emits as any open does, then refreshes app-kit's title and menu (the open happened
    /// outside app-kit's own refresh, which saw only a held path). Call after
    /// [`init`](Self::init) and after managing its [`PomHost`], with no document lock held.
    ///
    /// A path that fails to open leaves the document as it was (untitled), and the failure
    /// reaches the webview as an app-kit note ([`NOTE_EVENT`]), not a dialog and not a log line.
    pub fn apply_held<R: Runtime>(&self, app: &AppHandle<R>) -> Result<bool, String> {
        let held = self.held.lock().expect("document host poisoned").take();
        let Some(path) = held else {
            return Ok(false);
        };
        match self.open(app, &path) {
            Ok(()) => {
                preset_app_kit::refresh_history(app);
                Ok(true)
            }
            Err(e) => {
                let _ = app.emit_to("main", NOTE_EVENT, open_failed(&path, &e));
                Err(e)
            }
        }
    }

    /// Adds what is told after every commit, a drag frame included. Hooks run in the order they
    /// were added, under the document's lock: they must not touch the `Pom`, and must only hand
    /// over (a send, a flag).
    pub fn on_change(&self, f: impl Fn() + Send + Sync + 'static) {
        self.changed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Box::new(f));
    }

    /// Adds what is told after every change of the document's status: a commit's, and a
    /// gesture's end, which changes the history and commits nothing. Under the document's lock,
    /// as [`on_change`](Self::on_change)'s are. The cook is told by `on_change` only: a gesture's
    /// end is no edit.
    pub fn on_status(&self, f: impl Fn() + Send + Sync + 'static) {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Box::new(f));
    }

    /// Adds what is told once the open document has been replaced (an open, a new document),
    /// before the webview hears of it, and without the document's lock. After the swap, not
    /// before: whoever it tells may read the new document at once.
    pub fn on_replaced(&self, f: impl Fn() + Send + Sync + 'static) {
        self.replaced_hooks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Box::new(f));
    }

    /// After every change, re-reads the history for app-kit's menu and window title
    /// (`preset_app_kit::refresh_history`), on the main thread.
    ///
    /// The change hook runs with the document locked, and `refresh_history` reads it, so it
    /// is only ever scheduled, never called. `run_on_main_thread` runs its closure *inline*
    /// when already on the main thread (tauri-runtime-wry's `send_user_message`), and a sync
    /// command or a menu undo is on the main thread: that would lock the `Pom` again from
    /// inside its own lock. So the request is sent from a short-lived thread, which always
    /// queues. A burst of drag ticks coalesces into one refresh.
    ///
    /// Until app-kit is installed `refresh_history` finds no state and does nothing.
    pub fn refresh_on_change<R: Runtime>(&self, app: AppHandle<R>) {
        let pending = Arc::new(AtomicBool::new(false));
        let refresh = Arc::new(move || {
            if pending.swap(true, Ordering::SeqCst) {
                return;
            }
            let (app, pending) = (app.clone(), pending.clone());
            std::thread::spawn(move || {
                let inner = app.clone();
                let sent = app.run_on_main_thread(move || {
                    pending.store(false, Ordering::SeqCst);
                    preset_app_kit::refresh_history(&inner);
                });
                // The loop is gone (quitting): nothing will run it, and nothing needs to.
                let _ = sent;
            });
        });
        // a commit, and a gesture's end (which changes the history and commits nothing)
        let on_status = Arc::clone(&refresh);
        self.on_change(move || refresh());
        self.on_status(move || on_status());
    }

    /// Runs `edit.undo` or `edit.redo` through the host, so the commit reaches the webview's
    /// mirror, then says it was stepped. Nothing to step (or no document yet) is not an error.
    fn step<R: Runtime>(&self, app: &AppHandle<R>, undid: bool) -> Result<(), String> {
        let Some(pom) = self.pom.get() else {
            return Ok(());
        };
        let (id, prefix) = if undid {
            ("edit.undo", "Undo ")
        } else {
            ("edit.redo", "Redo ")
        };
        match pom.run(id, &json!({}), None) {
            Ok((ran, events)) => {
                emit(app, events);
                if let Ran::Committed(c) = ran {
                    let label = c.label.strip_prefix(prefix).unwrap_or(&c.label).to_string();
                    let _ = app.emit(HISTORY_STEPPED, Stepped { undid, label });
                }
                Ok(())
            }
            // nothing to step, or a gesture is open (a drag in progress)
            Err(Error::Disabled(_)) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn replaced<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        events: Vec<rhizome_pom::Event>,
        opened: DocumentOpened,
    ) {
        // the last document's held files are nobody's now
        if let Some(layers) = self.read(|tree, _| held::held_layers(tree)) {
            self.held_files().replaced(layers);
        }
        // after the swap and before the webview hears of it
        run_hooks(&self.replaced_hooks);
        emit(app, events);
        let _ = app.emit(DOCUMENT_OPENED, opened);
    }
}

/// app-kit's wording for a document that won't open (`restore.rs`): the file name in curly
/// quotes, then why. Its own `note` is crate-private, so the text is written here and sent as
/// the same event.
fn open_failed(path: &Path, why: &str) -> String {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    format!("\u{201c}{name}\u{201d} couldn't be opened: {why}")
}

impl History for DocumentHost {
    // What `Status` reports is what app-kit shows: it is `None` while a gesture is open, so
    // Undo greys out during a drag. app-kit adds the verb.
    fn undo_label(&self) -> Option<String> {
        self.pom.get().and_then(|p| p.status().undo)
    }

    fn redo_label(&self) -> Option<String> {
        self.pom.get().and_then(|p| p.status().redo)
    }

    fn undo_labels(&self) -> Vec<String> {
        self.pom.get().map_or_else(Vec::new, |p| {
            p.read(|d| d.tree().undo_labels().map(String::from).collect())
        })
    }

    fn redo_labels(&self) -> Vec<String> {
        self.pom.get().map_or_else(Vec::new, |p| {
            p.read(|d| d.tree().redo_labels().map(String::from).collect())
        })
    }

    fn undo<R: Runtime>(&self, app: &AppHandle<R>) -> Result<(), String> {
        self.step(app, true)
    }

    fn redo<R: Runtime>(&self, app: &AppHandle<R>) -> Result<(), String> {
        self.step(app, false)
    }
}

impl Document for DocumentHost {
    /// Derived from the tree (`Tree::is_unsaved`), so undoing back to the saved state clears it.
    fn is_unsaved(&self) -> bool {
        self.pom.get().is_some_and(|p| p.status().unsaved)
    }

    fn path(&self) -> Option<PathBuf> {
        self.pom
            .get()
            .and_then(|p| p.read(|d| d.path().map(Path::to_path_buf)))
    }

    fn untitled_number(&self) -> u32 {
        self.untitled_number.load(Ordering::Relaxed)
    }

    fn save<R: Runtime>(&self, app: &AppHandle<R>, path: &Path) -> Result<(), String> {
        let pom = self.pom.get().ok_or(NOT_READY)?;
        let previous = self.path();
        // held files are named after the project file, so settle its name as rhizome will
        let mut target = path.to_path_buf();
        if target.extension().is_none() {
            target.set_extension(EXTENSION);
        }
        let layers = pom.read(|d| held::held_layers(d.tree()));
        let placed = self.held_files().place(layers, &target)?;
        if placed.is_empty() {
            emit(app, pom.save_as(path).map_err(|e| e.to_string())?);
        } else {
            // the files first: the project never names one that isn't there
            held::write(&placed)?;
            let (events, saved) = held::save_repointed(pom, &target, &placed);
            emit(app, events);
            saved?;
            // the cook may have read the new names while the document had the old path
            run_hooks(&self.changed);
        }
        // the file as rhizome names it, which is not always the one asked for
        let now = self.path().unwrap_or_else(|| path.to_path_buf());
        let _ = app.emit(
            DOCUMENT_SAVED,
            Saved {
                previous: previous.map(|p| p.to_string_lossy().into_owned()),
                path: now.to_string_lossy().into_owned(),
                held: placed.into_iter().map(|p| p.relative).collect(),
            },
        );
        Ok(())
    }

    /// Before init the path is held, and this is `Ok`: it opens once the catalogue is in.
    fn open<R: Runtime>(&self, app: &AppHandle<R>, path: &Path) -> Result<(), String> {
        let pom = {
            let mut held = self.held.lock().expect("document host poisoned");
            match self.pom.get() {
                Some(pom) => pom,
                None => {
                    *held = Some(path.to_path_buf());
                    return Ok(());
                }
            }
        };
        let (issues, events) = pom.open(path).map_err(|e| e.to_string())?;
        let path = self.path().unwrap_or_else(|| path.to_path_buf());
        let opened = DocumentOpened {
            issues,
            path: Some(path.to_string_lossy().into_owned()),
        };
        self.replaced(app, events, opened);
        Ok(())
    }

    fn new_document<R: Runtime>(&self, app: &AppHandle<R>, untitled: u32) -> Result<(), String> {
        let pom = self.pom.get().ok_or(NOT_READY)?;
        // before the swap, so the window title the change schedules is already Untitled-N
        let before = self.untitled_number.swap(untitled, Ordering::Relaxed);
        match pom.new_document() {
            Ok(events) => {
                self.replaced(app, events, DocumentOpened::default());
                Ok(())
            }
            Err(e) => {
                self.untitled_number.store(before, Ordering::Relaxed);
                Err(e.to_string())
            }
        }
    }
}
