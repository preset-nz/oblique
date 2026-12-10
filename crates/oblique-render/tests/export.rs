//! Export PNG (Epic 29 story 7), on the path the app takes: the cook goes through [`Shared`], the
//! app's one sidecar, with a clone of its handle (`Cooker::over`), not a sidecar of its own.
//! Held to:
//!
//! 1. **The app path adds nothing.** The file `export_document` writes on a `Shared` cooker is, byte
//!    for byte, `encode_png(render_tree(..))` on a one-shot sidecar, for every document that has a
//!    cook dump. (Those are held to today's export, by tolerance, in `oblique-cli`'s render test,
//!    whose path is the same `render_tree`.) The progress it reports is each visible layer, once,
//!    in order.
//! 2. **`use_bakes`.** A locked layer's bake is read by default and cooked fresh when bakes are off
//!    (an export of unsaved changes), on a copy of `cook-parity` whose bake is made different.
//! 3. **Cancel,** from the progress callback: nothing is written, an existing file is untouched, and
//!    the same shared sidecar then exports the next document to the same bytes as before (the
//!    abandoned request's late answer is dropped, not taken for the next one's).
//! 4. **A failure writes nothing** and leaves an existing file as it was.
//! 5. **A proof is the plain export in a margin.** `Output::Proof` on `levels-curve`,
//!    `text-overflow` and `render-parity`, for the sets recorded from today's proof (the options come
//!    from their `meta.json`): the sheet is the recorded size, its work region is the plain export's
//!    pixels exactly, and the whole sheet is `paint_proof` of that export. (The sheet against
//!    today's, by set, is `tests/proof.rs`, which needs no GPU.)
//! 6. **Timing**, a line per document, with what the app pays on the first click: `Cooker::over`
//!    asks the sidecar for its op list.
//!
//! No GPU on CI (Ubuntu): these skip with the reason printed, unless `OBLIQUE_REQUIRE_GPU=1`.
//! Documents whose fonts are missing skip unless `OBLIQUE_REQUIRE_FONTS=1`. The sidecar needs uv,
//! which CI has.
#![allow(dead_code)]

#[path = "../../oblique-cook/tests/common/dump.rs"]
mod dump;
#[path = "../../oblique-cook/tests/common/handoff.rs"]
mod handoff;

use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use oblique_cook::shared::Shared;
use oblique_cook::sidecar::{spawn_child, spawn_stderr_reader, Launch, SharedTail};
use oblique_cook::{Cancel, Cooker, Level, Override};
use oblique_render::{
    encode_png, export_document, paint_proof, proof_layout, render_tree, ExportError, ExportOutput,
    ProofOptions, Renderer,
};
use serde_json::json;

/// The app's sidecar as the supervisor holds it: a child attached to a [`Shared`]. Dropping it
/// kills and reaps the child.
struct App {
    shared: Shared,
    child: Child,
}

impl App {
    fn start() -> App {
        let launch = Launch::locate().expect("a debug build finds the repo's sidecar folder");
        let mut child = spawn_child(&launch).expect("the sidecar starts");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let tail = SharedTail::default();
        spawn_stderr_reader(stderr, Arc::clone(&tail));
        let shared = Shared::new();
        shared.attach(stdin, stdout, tail);
        App { shared, child }
    }

    /// What the export command builds on its blocking thread.
    fn cooker(&self) -> Cooker {
        Cooker::over(self.shared.clone()).expect("the shared sidecar lists its ops")
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("export")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fixture(name: &str) -> PathBuf {
    dump::document(name).unwrap_or_else(|| panic!("no document {name}"))
}

fn visible_false(ids: &[String]) -> Vec<Override> {
    ids.iter()
        .map(|id| Override {
            at: format!("/layers/{id}"),
            key: "visible".into(),
            value: json!(false),
        })
        .collect()
}

/// What `export_document` was told as it went: (done, total, label).
type Told = Vec<(usize, usize, String)>;

fn export(
    cooker: &mut Cooker,
    renderer: &mut Renderer,
    doc: &Path,
    sets: &[Override],
    dest: &Path,
    told: &mut Told,
) -> Result<oblique_render::Exported, ExportError> {
    let opened = cooker.open(doc, sets).expect("the document opens");
    export_document(
        cooker,
        renderer,
        opened.tree(),
        Some(doc),
        &ExportOutput::Png,
        dest,
        &mut |p| told.push((p.done, p.total, p.label.to_string())),
    )
}

/// 1 and 5.
#[test]
fn the_app_path_writes_what_render_tree_renders_and_reports_each_layer_in_order() {
    let Some(mut renderer) = handoff::renderer() else {
        return;
    };
    let app = App::start();
    let over = Instant::now();
    let mut cooker = app.cooker();
    let over = over.elapsed();
    eprintln!(
        "Cooker::over a shared sidecar (list_ops included): {:.1} ms",
        over.as_secs_f64() * 1000.0
    );
    let mut one_shot = Cooker::start(&Launch::locate().unwrap()).expect("the sidecar starts");
    let dir = scratch("every");
    let (mut failures, mut ran) = (vec![], 0);
    for name in dump::names() {
        let path = fixture(&name);
        let missing = handoff::missing_fonts(&path);
        if !missing.is_empty() {
            eprintln!("SKIPPED {name}: {} isn't installed", missing.join(", "));
            continue;
        }
        let sets = visible_false(&dump::load_baked(&name).unwrap().hidden_for_missing_picture);
        let dest = dir.join(format!("{name}.png"));
        let mut told = Told::new();

        let t = Instant::now();
        let done = match export(&mut cooker, &mut renderer, &path, &sets, &dest, &mut told) {
            Ok(done) => done,
            Err(e) => {
                failures.push(format!("{name}: {e}"));
                continue;
            }
        };
        let wall = t.elapsed();

        let opened = one_shot.open(&path, &sets).unwrap();
        let want = encode_png(
            &render_tree(
                &mut one_shot,
                &mut renderer,
                opened.tree(),
                Some(&path),
                Level::Baked,
            )
            .expect("the render works"),
        );
        let got = std::fs::read(&dest).unwrap();
        if got != want {
            failures.push(format!("{name}: the exported file isn't render_tree's PNG"));
        }
        let decoded = dump::decode_png(&got).unwrap();
        assert_eq!((done.width, done.height), (decoded.width, decoded.height));

        // each visible layer once, in order, `done` counting up to `total`
        let total = told.first().map_or(0, |t| t.1);
        let ordered = told
            .iter()
            .enumerate()
            .all(|(i, (done, t, _))| *done == i && *t == total);
        if !ordered || told.len() != total {
            failures.push(format!("{name}: progress was {told:?}"));
        }
        eprintln!(
            "{name:<16} {:>10}  export {:>6.0} ms on the shared sidecar, {} layer(s) told",
            format!("{}x{}", decoded.width, decoded.height),
            wall.as_secs_f64() * 1000.0,
            told.len()
        );
        ran += 1;
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(ran > 0, "nothing was exported");
}

/// A copy of `cook-parity` (its document, pictures and bakes) in a folder of its own.
fn copy_of_cook_parity(name: &str) -> PathBuf {
    let dir = scratch(name);
    let from = fixture("cook-parity");
    let folder = from.parent().unwrap();
    let copy = dir.join("cook-parity.oblique");
    std::fs::copy(&from, &copy).unwrap();
    for sub in ["cook-parity.assets", "cook-parity.oblique.baked"] {
        let to = dir.join(sub);
        std::fs::create_dir_all(&to).unwrap();
        for entry in std::fs::read_dir(folder.join(sub)).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
    copy
}

/// 2.
#[test]
fn bakes_are_read_by_default_and_cooked_fresh_when_the_document_has_unsaved_changes() {
    let Some(mut renderer) = handoff::renderer() else {
        return;
    };
    let app = App::start();
    let mut cooker = app.cooker();
    let doc = copy_of_cook_parity("bakes");
    if !handoff::missing_fonts(&doc).is_empty() {
        eprintln!("SKIPPED cook-parity: a font isn't installed");
        return;
    }
    let sets = visible_false(
        &dump::load_baked("cook-parity")
            .unwrap()
            .hidden_for_missing_picture,
    );
    let at = |name: &str| doc.parent().unwrap().join(name);
    let render = |cooker: &mut Cooker, renderer: &mut Renderer, out: &str| {
        export(cooker, renderer, &doc, &sets, &at(out), &mut vec![]).expect("exports");
        dump::decode_png(&std::fs::read(at(out)).unwrap()).unwrap()
    };

    let as_saved = render(&mut cooker, &mut renderer, "as-saved.png");

    // the bake on disk is changed: the default export is the new bake ...
    let bake = at("cook-parity.oblique.baked/frozen.png");
    let mut changed = dump::read_png(&bake).unwrap();
    for px in changed.data.chunks_mut(4) {
        px[0] = 255 - px[0];
        px[1] = 255 - px[1];
    }
    dump::write_png(&bake, &changed).unwrap();
    let reads_bake = render(&mut cooker, &mut renderer, "reads-bake.png");
    assert_ne!(
        reads_bake.data, as_saved.data,
        "the changed bake isn't in the export"
    );

    // ... and with bakes off it is cooked again, so the stale bake isn't in it. Compare against
    // the same document with no bake file at all: a locked layer with none is cooked too.
    cooker.use_bakes(false);
    let fresh = render(&mut cooker, &mut renderer, "fresh.png");
    std::fs::remove_file(&bake).unwrap();
    let no_bake = render(&mut cooker, &mut renderer, "no-bake.png");
    assert_eq!(fresh.data, no_bake.data);
    assert_ne!(fresh.data, reads_bake.data);
}

/// 3.
#[test]
fn a_cancel_writes_nothing_and_the_shared_sidecar_goes_on_to_the_next_export() {
    let Some(mut renderer) = handoff::renderer() else {
        return;
    };
    let app = App::start();
    let mut cooker = app.cooker();
    let name = "render-parity";
    let path = fixture(name);
    if !handoff::missing_fonts(&path).is_empty() {
        eprintln!("SKIPPED {name}: a font isn't installed");
        return;
    }
    let sets = visible_false(&dump::load_baked(name).unwrap().hidden_for_missing_picture);
    let dir = scratch("cancel");
    let dest = dir.join("out.png");

    let first = export(
        &mut cooker,
        &mut renderer,
        &path,
        &sets,
        &dir.join("whole.png"),
        &mut vec![],
    )
    .expect("an uncancelled export works");
    let whole = std::fs::read(dir.join("whole.png")).unwrap();

    // an earlier file is what a cancelled export must leave alone
    std::fs::write(&dest, b"an earlier export").unwrap();
    let cancel = Cancel::default();
    cooker.set_cancel(Some(Arc::clone(&cancel)));
    let opened = cooker.open(&path, &sets).unwrap();
    let mut seen = 0;
    let err = export_document(
        &mut cooker,
        &mut renderer,
        opened.tree(),
        Some(&path),
        &ExportOutput::Png,
        &dest,
        &mut |p| {
            seen += 1;
            if p.done == 2 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    )
    .unwrap_err();
    assert!(err.is_cancelled(), "{err}");
    assert_eq!(seen, 3, "it went on after the flag was set");
    assert_eq!(std::fs::read(&dest).unwrap(), b"an earlier export");
    let stray: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(stray.is_empty(), "left {stray:?}");

    // the sidecar is the same one, and still answers the right requests
    cooker.set_cancel(None);
    let again = export(&mut cooker, &mut renderer, &path, &sets, &dest, &mut vec![])
        .expect("the export after a cancel works");
    assert_eq!(again, first);
    assert_eq!(std::fs::read(&dest).unwrap(), whole);
}

/// 4.
#[test]
fn a_failed_cook_writes_nothing_and_leaves_an_existing_file_as_it_was() {
    let Some(mut renderer) = handoff::renderer() else {
        return;
    };
    let app = App::start();
    let mut cooker = app.cooker();
    // `image-parity` copied without its pictures: the first layer that needs one fails
    let name = "image-parity";
    let from = fixture(name);
    let dir = scratch("failed");
    let doc = dir.join(format!("{name}.oblique"));
    std::fs::copy(&from, &doc).unwrap();
    let dest = dir.join("out.png");
    std::fs::write(&dest, b"an earlier export").unwrap();

    let err = export(&mut cooker, &mut renderer, &doc, &[], &dest, &mut vec![]).unwrap_err();
    assert!(!err.is_cancelled());
    let message = err.to_string();
    assert!(message.starts_with('"'), "names the layer first: {message}");
    assert_eq!(std::fs::read(&dest).unwrap(), b"an earlier export");
}

/// 5.
#[test]
fn a_proof_is_the_plain_export_in_a_margin() {
    let Some(mut renderer) = handoff::renderer() else {
        return;
    };
    let app = App::start();
    let mut cooker = app.cooker();
    let dir = scratch("proof");
    let mut ran = 0;
    for name in ["levels-curve", "text-overflow", "render-parity"] {
        let path = fixture(name);
        if !handoff::missing_fonts(&path).is_empty() {
            eprintln!("SKIPPED {name}: a font isn't installed");
            continue;
        }
        let baked = dump::load_baked(name).unwrap();
        let sets = visible_false(&baked.hidden_for_missing_picture);
        let plain = dir.join(format!("{name}.png"));
        export(
            &mut cooker,
            &mut renderer,
            &path,
            &sets,
            &plain,
            &mut vec![],
        )
        .expect("exports");
        let plain = dump::decode_png(&std::fs::read(&plain).unwrap()).unwrap();

        let meta: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dump::parity_dir().join(name).join("meta.json")).unwrap(),
        )
        .unwrap();
        for recorded in meta["proofs"].as_array().expect("the proofs were recorded") {
            let set = recorded["set"].as_str().unwrap();
            if !["defaults", "transparent", "edge-bars-right", "tight"].contains(&set) {
                continue;
            }
            let opts: ProofOptions = serde_json::from_value(recorded["options"].clone()).unwrap();
            // the dialog's null margin is the default one: the same sheet as the resolved number
            let unresolved = ProofOptions {
                margin: None,
                ..opts.clone()
            };
            let layout = proof_layout(plain.width, plain.height, &opts).unwrap();
            let dest = dir.join(format!("{name}-{set}.png"));
            let mut told = Told::new();
            let opened = cooker.open(&path, &sets).unwrap();
            let done = export_document(
                &mut cooker,
                &mut renderer,
                opened.tree(),
                Some(&path),
                &ExportOutput::Proof(if set == "defaults" {
                    unresolved
                } else {
                    opts.clone()
                }),
                &dest,
                &mut |p| told.push((p.done, p.total, p.label.to_string())),
            )
            .unwrap_or_else(|e| panic!("{name} {set}: {e}"));
            let sheet = dump::decode_png(&std::fs::read(&dest).unwrap()).unwrap();
            assert_eq!((done.width, done.height), (layout.width, layout.height));
            assert_eq!((sheet.width, sheet.height), (layout.width, layout.height));
            assert!(!told.is_empty(), "{name} {set}: no progress");

            // the work region is the plain export, byte for byte
            let (wx, wy) = (layout.work.x as usize, layout.work.y as usize);
            let row = plain.width as usize * 4;
            for y in 0..plain.height as usize {
                let at = ((wy + y) * sheet.width as usize + wx) * 4;
                assert_eq!(
                    sheet.data[at..at + row],
                    plain.data[y * row..(y + 1) * row],
                    "{name} {set}: row {y} of the work"
                );
            }
            // and the sheet is the painter's, whole
            let want = paint_proof(&plain, &layout, &opts);
            assert!(
                sheet == want,
                "{name} {set}: not paint_proof of the plain export"
            );
            ran += 1;
        }
    }
    assert!(ran > 0, "nothing was exported");
}
