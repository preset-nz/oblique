//! The document host's contracts, with a mock app: the events it emits, app-kit's `History` and
//! `Document` over it, and `document_resave`. The object model's own contracts, with no window,
//! are `crates/oblique-model/src/tests.rs`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use preset_app_kit::{
    edit_titles, Document as _, DocumentState, History as _, HistoryState, NOTE_EVENT,
};
use rhizome_core::IdSource;
use rhizome_pom::{MemoryStore, Pom};
use rhizome_pom_tauri::PomHost;
use serde_json::{json, Value as Json};
use tauri::test::{mock_app, MockRuntime};
use tauri::Listener as _;

use crate::test_dir::TestDir;

use super::host::{DOCUMENT_OPENED, DOCUMENT_SAVED, HISTORY_STEPPED, NOT_READY};
use super::{document_resave, Catalogue, DocumentHost, Oblique, Op, OpDriver, OpParam};

fn param(name: &str, kind: &str, default: Json, min: Option<f64>, max: Option<f64>) -> OpParam {
    OpParam {
        name: name.into(),
        label: None,
        description: None,
        kind: kind.into(),
        default,
        min,
        max,
        choice_labels: Default::default(),
        choices: if kind == "enum" {
            vec!["soft".into(), "hard".into()]
        } else {
            vec![]
        },
        scale: None,
        hard_max: false,
    }
}

/// What `list_ops` might report, with each param kind that has a kind of value in rhizome.
fn catalogue() -> Arc<Catalogue> {
    Arc::new(Catalogue(vec![Op {
        name: "blur".into(),
        label: None,
        description: None,
        category: None,
        drivers: vec![OpDriver {
            kind: "radius".into(),
            label: Some("Blur follows a layer".into()),
            description: None,
        }],
        params: vec![
            param("radius", "float", json!(5.0), Some(0.0), Some(100.0)),
            param("steps", "int", json!(3), Some(1.0), Some(10.0)),
            param("gain", "float", json!(1.0), None, None),
            param("mode", "enum", json!("soft"), None, None),
            param("tint", "color", json!("#ff0000"), None, None),
            param("on", "bool", json!(true), None, None),
        ],
        backend: "python".to_string(),
        histogram: false,
    }]))
}

fn pom(store: &MemoryStore) -> Pom<Oblique> {
    let store = store.clone();
    Pom::new_in(
        catalogue(),
        move || Box::new(store.clone()),
        IdSource::sequential,
    )
    .unwrap()
}

/// A `SceneNode` as TypeScript builds it (src/scene/types.ts).
fn node(id: &str, kind: &str) -> Json {
    let mut n = json!({
        "id": id,
        "type": kind,
        "label": "Layer",
        "state": "active",
        "output": "image",
        "visible": true,
        "blendMode": "normal",
        "opacity": 1.0,
        "modifiers": [],
    });
    let extra = match kind {
        "pixel" => json!({"sourcePath": "photo.png", "sourceSize": [640.0, 480.0]}),
        "vector" => json!({
            "paths": [{"anchors": [{"point": {"x": 1.0, "y": 2.0}}], "closed": false}],
            "fillRule": "nonzero",
        }),
        _ => json!({
            "content": "Hello",
            "label": "Hello",
            "font": {"family": "Inter", "style": "Regular", "postscriptName": "Inter-Regular",
                     "weight": 400.0, "italic": false, "category": "sans-serif"},
            "fontSize": 72.0,
            "tracking": 0.0,
            "kerning": 100.0,
            "lineHeight": 1.2,
            "align": "left",
            "fill": "#ffffff",
            "stroke": null,
            "position": {"x": 10.0, "y": 20.0},
        }),
    };
    n.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    n
}

// ---- the document host as app-kit's History and Document (Epic 22, slice a) ----

/// What the mock app heard: (event name, payload JSON), in order.
type Heard = Arc<Mutex<Vec<(String, String)>>>;

/// A mock app, listening to everything the host and rhizome's transport emit.
fn app_hearing() -> (tauri::App<MockRuntime>, Heard) {
    let app = mock_app();
    let heard = Heard::default();
    for name in [
        "pom://commit",
        "pom://status",
        HISTORY_STEPPED,
        DOCUMENT_OPENED,
        DOCUMENT_SAVED,
        NOTE_EVENT,
    ] {
        let heard = heard.clone();
        app.listen_any(name, move |e| {
            heard
                .lock()
                .unwrap()
                .push((name.to_string(), e.payload().to_string()));
        });
    }
    (app, heard)
}

fn names(heard: &Heard) -> Vec<String> {
    heard
        .lock()
        .unwrap()
        .iter()
        .map(|(n, _)| n.clone())
        .collect()
}

/// The payload of the one event called `name`.
fn payload(heard: &Heard, name: &str) -> Json {
    let all = heard.lock().unwrap();
    let mut it = all.iter().filter(|(n, _)| n == name);
    let (_, p) = it.next().unwrap_or_else(|| panic!("no {name} event"));
    assert!(it.next().is_none(), "more than one {name} event");
    serde_json::from_str(p).unwrap()
}

/// A host with its document, over a store.
fn ready(store: &MemoryStore) -> (DocumentHost, PomHost) {
    let host = DocumentHost::new();
    let transport = host.init(pom(store)).expect("first init");
    (host, transport)
}

fn has_layer(transport: &PomHost, id: &str) -> bool {
    let at = format!("/layers/{id}");
    transport
        .host()
        .view()
        .rows
        .iter()
        .any(|r| r.path.to_string() == at)
}

fn add_layer(transport: &PomHost, id: &str) {
    transport
        .host()
        .run("layer.add", &json!({ "node": node(id, "pixel") }), None)
        .unwrap();
}

#[test]
fn the_document_host_shares_its_pom_with_the_transports_host() {
    let (document, transport) = ready(&MemoryStore::default());
    let told = Arc::new(AtomicU32::new(0));
    let seen = told.clone();
    document.on_change(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    });

    // a command through the transport's host (what `pom_run` calls) ...
    add_layer(&transport, "a");

    // ... is in the document the host reads, and the hook heard of it (on the commit and on the
    // status, which `on_status` also reports: the hook is a refresh, so hearing twice is fine)
    assert!(has_layer(&transport, "a"));
    assert!(told.load(Ordering::SeqCst) >= 1);
}

#[test]
fn before_init_the_document_is_untitled_and_saved_with_nothing_to_undo() {
    let (app, heard) = app_hearing();
    let host = DocumentHost::new();
    assert!(!host.is_ready());
    assert_eq!(host.untitled_number(), 1);
    assert_eq!(host.path(), None);
    assert!(!host.is_unsaved());
    assert_eq!(
        (host.undo_label(), host.redo_label()),
        (None, None),
        "nothing to undo or redo"
    );
    assert!(host.undo_labels().is_empty() && host.redo_labels().is_empty());
    let state = DocumentState::of(&host);
    assert_eq!(
        (state.name.as_str(), state.title.as_str()),
        ("Untitled-1", "Untitled-1")
    );
    let titles = edit_titles(&HistoryState::of(&host), false);
    assert_eq!((titles.undo.as_str(), titles.undo_enabled), ("Undo", false));
    assert_eq!((titles.redo.as_str(), titles.redo_enabled), ("Redo", false));

    // undo and redo have nothing to do, and say nothing
    host.undo(app.handle()).unwrap();
    host.redo(app.handle()).unwrap();
    // save and new say the document isn't ready, and change nothing
    assert_eq!(
        host.save(app.handle(), Path::new("/a.oblique")),
        Err(NOT_READY.into())
    );
    assert_eq!(host.new_document(app.handle(), 2), Err(NOT_READY.into()));
    assert_eq!(host.untitled_number(), 1);
    assert!(names(&heard).is_empty());
}

#[test]
fn an_open_before_init_is_held_and_applied_after_it() {
    let store = MemoryStore::default();
    {
        // a saved document to open: one layer, written through a Pom of its own
        let (_, transport) = ready(&store);
        add_layer(&transport, "kept");
        transport
            .host()
            .save_as(Path::new("/held.oblique"))
            .unwrap();
    }
    let (app, heard) = app_hearing();
    let host = DocumentHost::new();

    // before the catalogue: held (the newest request wins), nothing opens, nothing is heard
    host.open(app.handle(), Path::new("/older.oblique"))
        .unwrap();
    host.open(app.handle(), Path::new("/held.oblique")).unwrap();
    assert!(!host.is_ready() && host.path().is_none());
    assert!(names(&heard).is_empty());

    // init alone does not apply it (the transport isn't managed yet) ...
    let transport = host.init(pom(&store)).expect("first init");
    assert!(host.is_ready() && host.path().is_none());
    assert!(names(&heard).is_empty());

    // ... apply_held does, and emits as any open does
    assert_eq!(host.apply_held(app.handle()), Ok(true));
    assert_eq!(host.path(), Some(PathBuf::from("/held.oblique")));
    assert!(!host.is_unsaved());
    assert!(has_layer(&transport, "kept"));
    let heard_names = names(&heard);
    assert!(heard_names.contains(&"pom://status".to_string()));
    assert_eq!(
        heard_names.last().map(String::as_str),
        Some(DOCUMENT_OPENED),
        "document-opened comes after the transport's events"
    );
    assert_eq!(
        payload(&heard, DOCUMENT_OPENED),
        json!({"issues": [], "path": "/held.oblique"})
    );

    // it was held once
    assert_eq!(host.apply_held(app.handle()), Ok(false));
}

#[test]
fn a_held_open_that_fails_leaves_an_untitled_document() {
    let (app, heard) = app_hearing();
    let host = DocumentHost::new();
    host.open(app.handle(), Path::new("/missing.oblique"))
        .unwrap();
    host.init(pom(&MemoryStore::default())).unwrap();
    assert!(host.apply_held(app.handle()).is_err());
    assert!(host.is_ready());
    assert_eq!(host.path(), None);
    assert!(!names(&heard).contains(&DOCUMENT_OPENED.to_string()));
    // the failure is an app-kit note for the webview, in app-kit's own wording
    let note = payload(&heard, NOTE_EVENT);
    let note = note.as_str().expect("a note is a string");
    assert!(
        note.starts_with("\u{201c}missing.oblique\u{201d} couldn't be opened: "),
        "{note}"
    );
    // and it is not held again
    assert_eq!(host.apply_held(app.handle()), Ok(false));
}

#[test]
fn init_fills_the_host_once() {
    let host = DocumentHost::new();
    assert!(host.init(pom(&MemoryStore::default())).is_some());
    assert!(host.init(pom(&MemoryStore::default())).is_none());
}

#[test]
fn an_open_after_init_opens_at_once() {
    let store = MemoryStore::default();
    let (app, heard) = app_hearing();
    let (host, transport) = ready(&store);
    add_layer(&transport, "a");
    host.save(app.handle(), Path::new("/doc.oblique")).unwrap();
    add_layer(&transport, "b");
    assert!(host.is_unsaved());
    heard.lock().unwrap().clear();

    host.open(app.handle(), Path::new("/doc.oblique")).unwrap();
    assert_eq!(host.path(), Some(PathBuf::from("/doc.oblique")));
    assert!(!host.is_unsaved(), "a fresh open is saved");
    assert!(host.undo_labels().is_empty(), "with an empty history");
    assert_eq!(
        payload(&heard, DOCUMENT_OPENED),
        json!({"issues": [], "path": "/doc.oblique"})
    );
}

#[test]
fn undo_and_redo_titles_come_from_the_status() {
    let (app, heard) = app_hearing();
    let (host, transport) = ready(&MemoryStore::default());
    add_layer(&transport, "a");
    let step = transport.host().status().undo.expect("a step to undo");

    // app-kit's menu titles, read through History from POM's status
    assert_eq!(host.undo_label().as_deref(), Some(step.as_str()));
    assert_eq!(host.undo_labels(), vec![step.clone()]);
    let titles = edit_titles(&HistoryState::of(&host), false);
    assert_eq!(titles.undo, format!("Undo {step}"));
    assert!(titles.undo_enabled);
    assert_eq!((titles.redo.as_str(), titles.redo_enabled), ("Redo", false));

    heard.lock().unwrap().clear();
    host.undo(app.handle()).unwrap();
    assert!(!has_layer(&transport, "a"));
    assert_eq!(host.undo_label(), None);
    assert_eq!(host.redo_label().as_deref(), Some(step.as_str()));
    assert_eq!(host.redo_labels(), vec![step.clone()]);
    let titles = edit_titles(&HistoryState::of(&host), false);
    assert_eq!(titles.redo, format!("Redo {step}"));
    assert!(titles.redo_enabled && !titles.undo_enabled);

    // rhizome's commit reaches the webview's mirror, then history-stepped, with the bare label
    let heard_names = names(&heard);
    assert_eq!(
        heard_names.last().map(String::as_str),
        Some(HISTORY_STEPPED),
        "{heard_names:?}"
    );
    assert!(heard_names.contains(&"pom://commit".to_string()));
    assert_eq!(
        payload(&heard, HISTORY_STEPPED),
        json!({"undid": true, "label": step})
    );

    heard.lock().unwrap().clear();
    host.redo(app.handle()).unwrap();
    assert!(has_layer(&transport, "a"));
    assert_eq!(host.redo_label(), None);
    assert_eq!(
        payload(&heard, HISTORY_STEPPED),
        json!({"undid": false, "label": step})
    );
}

#[test]
fn undo_with_nothing_to_undo_is_quiet() {
    let (app, heard) = app_hearing();
    let (host, _transport) = ready(&MemoryStore::default());
    host.undo(app.handle()).unwrap();
    host.redo(app.handle()).unwrap();
    assert!(!names(&heard).contains(&HISTORY_STEPPED.to_string()));
}

#[test]
fn unsaved_is_derived_not_flagged() {
    let (app, _heard) = app_hearing();
    let (host, transport) = ready(&MemoryStore::default());
    assert!(!host.is_unsaved());

    add_layer(&transport, "a");
    assert!(host.is_unsaved());
    host.save(app.handle(), Path::new("/doc.oblique")).unwrap();
    assert!(!host.is_unsaved());
    assert_eq!(host.path(), Some(PathBuf::from("/doc.oblique")));

    add_layer(&transport, "b");
    assert!(host.is_unsaved());
    // back to what is on disk: saved again, without a save
    host.undo(app.handle()).unwrap();
    assert!(!host.is_unsaved());
    host.redo(app.handle()).unwrap();
    assert!(host.is_unsaved());
}

#[test]
fn new_replaces_the_document_and_takes_app_kits_number() {
    let (app, heard) = app_hearing();
    let (host, transport) = ready(&MemoryStore::default());
    add_layer(&transport, "a");
    host.save(app.handle(), Path::new("/doc.oblique")).unwrap();
    heard.lock().unwrap().clear();

    host.new_document(app.handle(), 2).unwrap();
    assert_eq!(host.untitled_number(), 2);
    assert_eq!(host.path(), None);
    assert!(!host.is_unsaved());
    assert!(host.undo_labels().is_empty());
    let state = DocumentState::of(&host);
    assert_eq!(state.name, "Untitled-2");
    // a new document has no file to say
    assert_eq!(
        payload(&heard, DOCUMENT_OPENED),
        json!({"issues": [], "path": null})
    );
}

#[test]
fn a_snapshot_is_none_before_init_and_a_copy_that_later_edits_do_not_reach() {
    assert!(DocumentHost::new().snapshot().is_none());

    let (app, _heard) = app_hearing();
    let (host, transport) = ready(&MemoryStore::default());
    add_layer(&transport, "a");

    // an Untitled document with changes: no file, unsaved
    let untitled = host.snapshot().expect("ready");
    assert_eq!(untitled.path, None);
    assert!(untitled.unsaved);
    assert_eq!(
        untitled.tree.serialise(),
        host.snapshot().unwrap().tree.serialise()
    );

    // saved: the file, and nothing unsaved
    host.save(app.handle(), Path::new("/doc.oblique")).unwrap();
    let saved = host.snapshot().unwrap();
    assert_eq!(saved.path, Some(PathBuf::from("/doc.oblique")));
    assert!(!saved.unsaved);

    // an edit after the snapshot isn't in it, and the live document keeps it
    add_layer(&transport, "b");
    assert!(has_layer(&transport, "b"));
    assert_ne!(
        saved.tree.serialise(),
        host.snapshot().unwrap().tree.serialise()
    );
}

#[test]
fn a_save_says_where_it_came_from_and_where_it_went() {
    let (app, heard) = app_hearing();
    let (host, transport) = ready(&MemoryStore::default());
    add_layer(&transport, "a");

    // the first save of an Untitled document has no previous file
    host.save(app.handle(), Path::new("/a/doc.oblique"))
        .unwrap();
    assert_eq!(
        payload(&heard, DOCUMENT_SAVED),
        json!({"previous": null, "path": "/a/doc.oblique"})
    );
    // rhizome's status events come first, so the webview's path is current when this arrives
    let heard_names = names(&heard);
    assert_eq!(
        heard_names.last().map(String::as_str),
        Some(DOCUMENT_SAVED),
        "{heard_names:?}"
    );
    assert!(heard_names.contains(&"pom://status".to_string()));

    // a plain Save is the same path twice; a Save As moves it
    heard.lock().unwrap().clear();
    host.save(app.handle(), Path::new("/a/doc.oblique"))
        .unwrap();
    assert_eq!(
        payload(&heard, DOCUMENT_SAVED),
        json!({"previous": "/a/doc.oblique", "path": "/a/doc.oblique"})
    );
    heard.lock().unwrap().clear();
    host.save(app.handle(), Path::new("/b/copy.oblique"))
        .unwrap();
    assert_eq!(
        payload(&heard, DOCUMENT_SAVED),
        json!({"previous": "/a/doc.oblique", "path": "/b/copy.oblique"})
    );
}

#[test]
fn document_resave_writes_an_unsaved_file_again_and_nothing_else() {
    use tauri::Manager;
    let (app, heard) = app_hearing();
    let (host, transport) = ready(&MemoryStore::default());
    add_layer(&transport, "a");
    host.save(app.handle(), Path::new("/a/doc.oblique"))
        .unwrap();
    // an edit made while the webview handled that save: the file is behind it
    add_layer(&transport, "b");
    assert!(host.is_unsaved());
    app.manage(host);

    heard.lock().unwrap().clear();
    assert_eq!(document_resave(app.handle().clone()), Ok(true));
    assert_eq!(
        payload(&heard, DOCUMENT_SAVED),
        json!({"previous": "/a/doc.oblique", "path": "/a/doc.oblique"})
    );
    assert!(!app.state::<DocumentHost>().is_unsaved());

    // nothing unsaved now: no write, no event
    heard.lock().unwrap().clear();
    assert_eq!(document_resave(app.handle().clone()), Ok(false));
    assert!(names(&heard).is_empty());
}

#[test]
fn document_resave_leaves_an_untitled_document_alone() {
    use tauri::Manager;
    let (app, heard) = app_hearing();
    let (host, transport) = ready(&MemoryStore::default());
    add_layer(&transport, "a");
    app.manage(host);
    assert_eq!(document_resave(app.handle().clone()), Ok(false));
    assert!(!names(&heard).contains(&DOCUMENT_SAVED.to_string()));
}

#[test]
fn the_change_hook_may_be_scheduled_while_the_document_is_locked() {
    // `refresh_on_change` sets the hook; a command runs it under the Pom's lock. It must only
    // queue the refresh, so the command returns (a refresh run inline would lock the Pom
    // again from inside its own lock and hang here).
    let app = mock_app();
    let (host, transport) = ready(&MemoryStore::default());
    host.refresh_on_change(app.handle().clone());
    for id in ["a", "b", "c"] {
        add_layer(&transport, id);
    }
    assert!(host.is_unsaved());
}

/// A hook that counts, and the count.
fn counting() -> (Arc<AtomicU32>, impl Fn() + Send + Sync + 'static) {
    let n = Arc::new(AtomicU32::new(0));
    let seen = n.clone();
    (n, move || {
        seen.fetch_add(1, Ordering::SeqCst);
    })
}

#[test]
fn every_change_hook_runs_on_a_commit_and_none_touches_the_pom() {
    // the cook loop's hook and the history refresh's both hang on commits: the second must not
    // replace the first (it did, when there was one slot)
    let app = mock_app();
    let (host, transport) = ready(&MemoryStore::default());
    host.refresh_on_change(app.handle().clone());
    let (first, f) = counting();
    let (second, g) = counting();
    host.on_change(f);
    host.on_change(g);
    add_layer(&transport, "a");
    assert!(first.load(Ordering::SeqCst) >= 1);
    assert_eq!(
        first.load(Ordering::SeqCst),
        second.load(Ordering::SeqCst),
        "each hook hears each commit"
    );
}

#[test]
fn a_gesture_that_commits_nothing_is_no_change_to_the_cook() {
    // `begin` and `end` change the status and commit nothing: the history refresh wants them
    // (`on_status`), and the cook, hung on `on_change`, must not hear of them
    let (host, transport) = ready(&MemoryStore::default());
    let (changes, f) = counting();
    let (statuses, g) = counting();
    host.on_change(f);
    host.on_status(g);
    let h = transport.host();
    let (token, _) = h.begin("Move").unwrap();
    h.end(token).unwrap();
    assert!(
        statuses.load(Ordering::SeqCst) >= 1,
        "the status hook hears a gesture"
    );
    assert_eq!(
        changes.load(Ordering::SeqCst),
        0,
        "and the change hook does not"
    );
    add_layer(&transport, "a");
    assert!(changes.load(Ordering::SeqCst) >= 1);
}

#[test]
fn the_replaced_hooks_run_after_the_swap_and_before_the_event() {
    let (app, heard) = app_hearing();
    let store = MemoryStore::default();
    let (host, transport) = ready(&store);
    add_layer(&transport, "a");
    let (n, f) = counting();
    // what the cook loop's reset does not: it reads the new document at once
    let saw = Arc::new(Mutex::new(Vec::<(bool, Vec<String>)>::new()));
    let (seen, told) = (saw.clone(), heard.clone());
    let reads = Arc::new(host);
    let reader = reads.clone();
    reads.on_replaced(move || {
        f();
        let has_a = reader
            .read(|tree, _| tree.at("/layers/a").is_some())
            .unwrap();
        seen.lock().unwrap().push((has_a, names(&told)));
    });
    use preset_app_kit::Document as _;
    // the probe sees a layer where there is one
    assert!(reads
        .read(|tree, _| tree.at("/layers/a").is_some())
        .unwrap());
    reads.new_document(app.handle(), 2).unwrap();
    assert_eq!(n.load(Ordering::SeqCst), 1);
    let saw = saw.lock().unwrap();
    assert!(!saw[0].0, "the new document is what the hook reads");
    assert!(
        !saw[0].1.contains(&DOCUMENT_OPENED.to_string()),
        "before the webview hears of it: {:?}",
        saw[0].1
    );
    assert!(names(&heard).contains(&DOCUMENT_OPENED.to_string()));
}

#[test]
fn a_failed_open_tells_the_replaced_hooks_nothing() {
    let (app, _heard) = app_hearing();
    let (host, _transport) = ready(&MemoryStore::default());
    let (n, f) = counting();
    host.on_replaced(f);
    use preset_app_kit::Document as _;
    assert!(host
        .open(app.handle(), Path::new("/definitely/not/here.oblique"))
        .is_err());
    assert_eq!(n.load(Ordering::SeqCst), 0);
}

#[test]
fn reading_the_document_is_none_before_init() {
    let host = DocumentHost::new();
    assert!(host.read(|_, _| ()).is_none());
}

// ---- AI off (platform-support.md): a document made where AI runs opens where it doesn't ----

/// A fixture the window checks open (`tests/window/fixtures/`).
fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/window/fixtures")
        .join(format!("{name}.oblique"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// A document holding AI results (`depth-map`: the depth layers Create Depth Map writes, beside
/// the photo and its cut-out) opens with AI off, and a Save As writes it back byte for byte. Nothing in the document host reads the platform: the AI gate
/// is in the menu, the model list and the webview, so a Windows build must open and keep what
/// a Mac build made. The `Platform::Windows` lines are what makes this "AI off", and say so.
#[test]
fn a_document_with_ai_results_round_trips_unchanged_with_ai_off() {
    use preset_app_kit::platform::{ai_available, Platform};
    assert!(!ai_available(Platform::Windows));
    assert!(crate::models::registry(Platform::Windows).is_empty());

    for name in ["depth-map"] {
        let original = fixture(name);
        let store = MemoryStore::default();
        let from = PathBuf::from(format!("/mac/{name}.oblique"));
        store.put(&from, &original);

        let (app, heard) = app_hearing();
        let (host, transport) = ready(&store);
        host.open(app.handle(), &from).unwrap();
        assert!(
            payload(&heard, DOCUMENT_OPENED)["issues"]
                .as_array()
                .unwrap()
                .is_empty(),
            "{name} opened with issues"
        );
        assert!(
            !host.is_unsaved(),
            "{name} is unsaved straight after opening"
        );
        // the AI results are all there
        assert!(
            transport.host().view().rows.len() > 3,
            "{name} opened with no layers"
        );

        let to = PathBuf::from(format!("/windows/{name}.oblique"));
        host.save(app.handle(), &to).unwrap();
        assert_eq!(
            store.get(&to).as_deref(),
            Some(original.as_str()),
            "{name} changed on the way through"
        );
    }
}

// ---- held files: a save puts them beside the project itself (triage 27) ----

const PNG: &[u8] = b"\x89PNG the depth map";

/// A host over real files, with one layer `a` showing the held `pending://<kind>/f1.png`.
fn holding(kind: &str) -> (DocumentHost, PomHost) {
    let host = DocumentHost::new();
    let pom = Pom::<Oblique>::files_in(catalogue()).unwrap();
    let transport = host.init(pom).expect("first init");
    add_pending_layer(&transport, "a", &format!("pending://{kind}/f1.png"));
    (host, transport)
}

fn add_pending_layer(transport: &PomHost, id: &str, source: &str) {
    let mut layer = node(id, "pixel");
    layer["sourcePath"] = json!(source);
    transport
        .host()
        .run("layer.add", &json!({ "node": layer }), None)
        .unwrap();
}

#[test]
fn a_save_writes_held_files_and_names_them_without_the_webview() {
    let dir = TestDir::new();
    let (app, _heard) = app_hearing();
    let (host, _transport) = holding("depth");
    host.hold_file("pending://depth/f1.png".into(), PNG.to_vec());

    // the close guard: nothing runs after this
    let file = dir.path().join("proj.oblique");
    host.save(app.handle(), &file).unwrap();

    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("pending://"), "{text}");
    assert!(text.contains("proj.oblique.depth/f1.png"), "{text}");
    assert_eq!(
        std::fs::read(dir.path().join("proj.oblique.depth/f1.png")).unwrap(),
        PNG
    );
    assert!(!host.is_unsaved());
}

fn source_of(host: &DocumentHost, id: &str) -> String {
    host.read(|tree, _| {
        let layer = tree.at(format!("/layers/{id}").as_str()).expect("layer");
        layer.reference("source").unwrap().file.clone().unwrap()
    })
    .unwrap()
}

/// [`holding`] a depth map whose bytes are in.
fn holding_depth() -> (DocumentHost, PomHost) {
    let (host, transport) = holding("depth");
    host.hold_file("pending://depth/f1.png".into(), PNG.to_vec());
    (host, transport)
}

#[test]
fn a_held_file_that_cannot_be_written_stops_the_save_and_is_kept() {
    let dir = TestDir::new();
    let (app, heard) = app_hearing();
    let (host, _transport) = holding_depth();
    // a plain file where the folder has to go
    let blocker = dir.path().join("proj.oblique.depth");
    std::fs::write(&blocker, "in the way").unwrap();
    let file = dir.path().join("proj.oblique");
    let steps = host.undo_labels();

    let error = host.save(app.handle(), &file).unwrap_err();

    assert!(error.contains("Couldn't write the picture"), "{error}");
    assert!(!file.exists(), "no project naming a file that isn't there");
    assert_eq!(source_of(&host, "a"), "pending://depth/f1.png");
    assert!(host.is_unsaved());
    assert_eq!(host.path(), None);
    assert_eq!(host.undo_labels(), steps);
    assert!(!names(&heard).contains(&DOCUMENT_SAVED.to_string()));

    // the bytes are still there for the next try
    std::fs::remove_file(&blocker).unwrap();
    host.save(app.handle(), &file).unwrap();
    assert_eq!(std::fs::read(blocker.join("f1.png")).unwrap(), PNG);
}

#[test]
fn a_project_that_cannot_be_written_leaves_the_layers_and_the_history_as_they_were() {
    let dir = TestDir::new();
    let (app, _heard) = app_hearing();
    let (host, transport) = holding_depth();
    add_layer(&transport, "b");
    host.undo(app.handle()).unwrap();
    let (undo, redo) = (host.undo_labels(), host.redo_labels());
    // a folder where the project file has to go
    let file = dir.path().join("proj.oblique");
    std::fs::create_dir(&file).unwrap();

    host.save(app.handle(), &file).unwrap_err();

    assert_eq!(source_of(&host, "a"), "pending://depth/f1.png");
    assert_eq!(host.undo_labels(), undo);
    assert_eq!(host.redo_labels(), redo);
    assert!(host.is_unsaved());
    assert_eq!(host.path(), None);
}

#[test]
fn a_held_file_that_has_not_arrived_stops_the_save() {
    let dir = TestDir::new();
    let (app, _heard) = app_hearing();
    let (host, _transport) = holding("depth");
    let file = dir.path().join("proj.oblique");

    let error = host.save(app.handle(), &file).unwrap_err();

    assert!(error.contains("\u{201c}Layer\u{201d}"), "{error}");
    assert!(!file.exists());
    assert!(host.is_unsaved());

    host.hold_file("pending://depth/f1.png".into(), PNG.to_vec());
    host.save(app.handle(), &file).unwrap();
    assert!(!host.is_unsaved());
}

#[test]
fn a_file_saved_without_its_picture_before_can_still_be_saved() {
    let dir = TestDir::new();
    let file = dir.path().join("damaged.oblique");
    let (app, _heard) = app_hearing();
    let (host, _transport) = holding_depth();
    // as a save lost it: the file names the held path and there are no bytes
    let text = host.snapshot().unwrap().tree.serialise_for("oblique");
    std::fs::write(&file, text).unwrap();
    host.new_document(app.handle(), 2).unwrap();

    host.open(app.handle(), &file).unwrap();
    host.save(app.handle(), &file).unwrap();

    assert_eq!(source_of(&host, "a"), "pending://depth/f1.png");
    assert!(!dir.path().join("damaged.oblique.depth").exists());
}

#[test]
fn a_new_document_drops_the_last_ones_held_files() {
    let dir = TestDir::new();
    let (app, _heard) = app_hearing();
    let (host, transport) = holding_depth();
    host.new_document(app.handle(), 2).unwrap();
    add_pending_layer(&transport, "a", "pending://depth/f1.png");

    assert!(host
        .save(app.handle(), &dir.path().join("proj.oblique"))
        .is_err());
}

#[test]
fn undoing_the_save_s_repoint_and_saving_elsewhere_writes_the_held_file_again() {
    let dir = TestDir::new();
    let (app, heard) = app_hearing();
    let (host, _transport) = holding_depth();
    let steps = host.undo_labels().len();
    host.save(app.handle(), &dir.path().join("proj.oblique"))
        .unwrap();
    assert_eq!(
        payload(&heard, DOCUMENT_SAVED)["held"],
        json!(["proj.oblique.depth/f1.png"])
    );
    // one step, and the document is saved behind it
    assert_eq!(host.undo_labels().len(), steps + 1);
    assert_eq!(host.undo_label().as_deref(), Some("Replace Image"));

    host.undo(app.handle()).unwrap();
    assert_eq!(source_of(&host, "a"), "pending://depth/f1.png");
    assert!(host.is_unsaved());

    // Save As, into another folder under another name
    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let copy = other.join("copy.oblique");
    heard.lock().unwrap().clear();
    host.save(app.handle(), &copy).unwrap();

    assert_eq!(source_of(&host, "a"), "copy.oblique.depth/f1.png");
    assert_eq!(
        std::fs::read(other.join("copy.oblique.depth/f1.png")).unwrap(),
        PNG
    );
    assert_eq!(
        payload(&heard, DOCUMENT_SAVED)["held"],
        json!(["copy.oblique.depth/f1.png"])
    );
    assert!(!host.is_unsaved());
}

#[test]
fn a_second_save_writes_no_held_file_and_adds_no_step() {
    let dir = TestDir::new();
    let (app, _heard) = app_hearing();
    let (host, _transport) = holding_depth();
    // no extension: the folder is named after the file as it ends up
    host.save(app.handle(), &dir.path().join("proj")).unwrap();
    let png = dir.path().join("proj.oblique.depth/f1.png");
    assert_eq!(std::fs::read(&png).unwrap(), PNG);
    let steps = host.undo_labels();
    std::fs::remove_file(&png).unwrap();

    host.save(app.handle(), &dir.path().join("proj.oblique"))
        .unwrap();

    assert!(!png.exists());
    assert_eq!(host.undo_labels(), steps);
}

#[test]
fn shared_locked_and_other_kinds_of_held_files_all_go_in_one_step() {
    let dir = TestDir::new();
    let (app, _heard) = app_hearing();
    let (host, transport) = holding_depth();
    add_pending_layer(&transport, "same", "pending://depth/f1.png");
    add_pending_layer(&transport, "picture", "pending://images/p.png");
    host.hold_file("pending://images/p.png".into(), b"picture".to_vec());
    transport
        .host()
        .run(
            "layer.set_state",
            &json!({"at": "/layers/a", "state": "locked"}),
            None,
        )
        .unwrap();
    let steps = host.undo_labels().len();

    host.save(app.handle(), &dir.path().join("proj.oblique"))
        .unwrap();

    assert_eq!(source_of(&host, "a"), "proj.oblique.depth/f1.png");
    assert_eq!(source_of(&host, "same"), "proj.oblique.depth/f1.png");
    assert_eq!(source_of(&host, "picture"), "proj.oblique.images/p.png");
    assert_eq!(
        std::fs::read(dir.path().join("proj.oblique.images/p.png")).unwrap(),
        b"picture"
    );
    assert_eq!(host.undo_labels().len(), steps + 1);
}

#[test]
fn a_save_during_a_drag_leaves_the_gesture_open() {
    let dir = TestDir::new();
    let (app, _heard) = app_hearing();
    let (host, transport) = holding_depth();
    let (token, _) = transport.host().begin("Move").unwrap();

    host.save(app.handle(), &dir.path().join("proj.oblique"))
        .unwrap();

    transport.host().end(token).expect("the drag's own end");
    assert_eq!(source_of(&host, "a"), "proj.oblique.depth/f1.png");
}
