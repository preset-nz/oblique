//! The cook loop (`live.rs`) against the real sidecar, through uv (CI has it, as
//! `tests/sidecar.rs` does): seven tests the story names, and the rules the loop adds round them
//! (nothing cooks before `subscribe`, a reset drops a cook in flight).
//!
//! Each test builds its own `Shared` and child, as the app's `supervise` does, and reads the
//! document through a closure over a scene the test edits. The one-shot cook it is held to is a
//! `Cooker` of the test's own over the same child.
#![cfg(unix)]

mod common;

use std::path::PathBuf;
use std::process::Child;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use oblique_cook::live::{CookLoop, Options, Out};
use oblique_cook::scene::{read_scene_lenient, Background, Kind, Layer, Modifier, Scene};
use oblique_cook::shared::Shared;
use oblique_cook::sidecar::{spawn_child, spawn_stderr_reader, Launch, SharedTail};
use oblique_cook::{Cooker, Level, Placed};
use rhizome_core::NodeId;
use serde_json::{json, Value};

const SOON: Duration = Duration::from_secs(60);

/// A child attached to a [`Shared`], as the supervisor leaves it. Dropping it kills and reaps it.
struct Running {
    child: Child,
    _drain: JoinHandle<()>,
}

impl Running {
    fn start(shared: &Shared) -> Running {
        let launch = Launch::locate().expect("a debug build finds the repo's sidecar folder");
        let mut child = spawn_child(&launch).expect("the sidecar starts");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let tail = SharedTail::default();
        let drain = spawn_stderr_reader(stderr, Arc::clone(&tail));
        shared.attach(stdin, stdout, tail);
        Running {
            child,
            _drain: drain,
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

type Hook = Box<dyn FnMut(&str) + Send>;

/// The loop, its sidecar, the scene it reads, and everything it said and sent.
struct Rig {
    shared: Shared,
    _child: Running,
    cook: CookLoop,
    rx: Receiver<(Instant, Out)>,
    scene: Arc<Mutex<Scene>>,
    project: Option<PathBuf>,
    /// (layer, request header) of every sidecar `cook` the loop sent.
    requests: Arc<Mutex<Vec<(String, Value)>>>,
    /// Run on the loop's thread when a request has been answered: what happens during a cook.
    hook: Arc<Mutex<Option<Hook>>>,
    /// The test's own cooker, over the same child.
    oneshot: Cooker,
}

impl Rig {
    /// The loop over `scene`, with the sidecar up and the webview listening.
    fn start(scene: Scene, project: Option<PathBuf>) -> Rig {
        let rig = Rig::quiet(scene, project);
        rig.cook.subscribe(true);
        rig
    }

    /// The loop over `scene` with the sidecar up and nobody listening yet.
    fn quiet(scene: Scene, project: Option<PathBuf>) -> Rig {
        let shared = Shared::new();
        let child = Running::start(&shared);
        let scene = Arc::new(Mutex::new(scene));
        let requests: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let hook: Arc<Mutex<Option<Hook>>> = Arc::default();
        let (tx, rx) = mpsc::channel();
        let options = Options {
            trust: None,
            tap: Some({
                let (requests, hook) = (Arc::clone(&requests), Arc::clone(&hook));
                Arc::new(move |t| {
                    requests
                        .lock()
                        .unwrap()
                        .push((t.layer.to_string(), t.header.clone()));
                    if let Some(h) = hook.lock().unwrap().as_mut() {
                        h(t.layer);
                    }
                })
            }),
        };
        let cook = CookLoop::start_with(
            shared.clone(),
            {
                let (scene, project) = (Arc::clone(&scene), project.clone());
                move || Some((scene.lock().unwrap().clone(), project.clone()))
            },
            move |out| {
                let _ = tx.send((Instant::now(), out));
            },
            options,
        );
        cook.sidecar_up();
        let oneshot = Cooker::over(shared.clone()).expect("a cooker over the same sidecar");
        Rig {
            shared,
            _child: child,
            cook,
            rx,
            scene,
            project,
            requests,
            hook,
            oneshot,
        }
    }

    /// Waits until the loop has nothing armed, queued or running, and takes what it said.
    fn settle(&self) -> Vec<(Instant, Out)> {
        self.cook
            .when_idle()
            .recv_timeout(SOON)
            .expect("the loop went idle");
        self.rx.try_iter().collect()
    }

    /// Changes the scene as a commit does, and tells the loop.
    fn edit(&self, f: impl FnOnce(&mut Scene)) {
        f(&mut self.scene.lock().unwrap());
        self.cook.changed();
    }

    /// The requests sent since the last call.
    fn sent(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.requests.lock().unwrap())
    }

    /// What `Cooker::cook_scene` makes of the scene as it is now at `level`: the layers by id.
    fn one_shot(&mut self, level: Level) -> Vec<(String, Level, Placed)> {
        let scene = self.scene.lock().unwrap().clone();
        self.one_shot_of(&scene, level)
    }

    /// The same of another scene.
    fn one_shot_of(&mut self, scene: &Scene, level: Level) -> Vec<(String, Level, Placed)> {
        let cooked = self
            .oneshot
            .cook_scene(scene, self.project.as_deref(), level, &mut |_| {})
            .expect("the one-shot cook");
        cooked
            .layers
            .into_iter()
            .map(|l| {
                (
                    l.id,
                    l.level,
                    Placed {
                        bitmap: l.bitmap,
                        rect: l.rect,
                    },
                )
            })
            .collect()
    }
}

/// The last layer result of `id` at `level`.
fn last_layer(outs: &[(Instant, Out)], id: &str, level: Level) -> Option<Arc<Placed>> {
    outs.iter().rev().find_map(|(_, o)| match o {
        Out::Layer {
            id: i,
            level: l,
            placed,
        } if i == id && *l == level => Some(Arc::clone(placed)),
        _ => None,
    })
}

fn layers_at(outs: &[(Instant, Out)], id: &str, level: Level) -> Vec<Instant> {
    outs.iter()
        .filter_map(|(at, o)| match o {
            Out::Layer {
                id: i, level: l, ..
            } if i == id && *l == level => Some(*at),
            _ => None,
        })
        .collect()
}

/// What the loop said of `id`'s picture being unreadable, in order.
fn source_missing(outs: &[(Instant, Out)], id: &str) -> Vec<bool> {
    outs.iter()
        .filter_map(|(_, o)| match o {
            Out::SourceMissing { id: i, missing } if i == id => Some(*missing),
            _ => None,
        })
        .collect()
}

fn failures(outs: &[(Instant, Out)]) -> Vec<&str> {
    outs.iter()
        .filter_map(|(_, o)| match o {
            Out::Failed(why) => Some(why.as_str()),
            _ => None,
        })
        .collect()
}

fn blur(id: &str, radius: f64) -> Modifier {
    Modifier {
        id: id.into(),
        op: "gaussian_blur".into(),
        enabled: true,
        params: vec![("radius".into(), json!(radius))],
        mask: None,
        driver: None,
    }
}

fn set_radius(scene: &mut Scene, layer: &str, modifier: &str, radius: f64) {
    let l = scene.layers.iter_mut().find(|l| l.id == layer).unwrap();
    let m = l.modifiers.iter_mut().find(|m| m.id == modifier).unwrap();
    m.params = vec![("radius".into(), json!(radius))];
}

fn pixel(id: &str, source: &str, modifiers: Vec<Modifier>) -> Layer {
    Layer {
        id: id.into(),
        node: NodeId::from_u128(0),
        label: id.into(),
        kind: Kind::Pixel {
            source: source.into(),
            source_size: [64.0, 32.0],
            generator: None,
        },
        visible: true,
        locked: false,
        transform: None,
        modifiers,
        reads: vec![],
    }
}

fn scene(layers: Vec<Layer>) -> Scene {
    Scene {
        document_size: [64.0, 32.0],
        background: None,
        layers,
    }
}

/// A folder with `a.png` in it, 64 x 32.
fn folder(name: &str) -> PathBuf {
    let dir = common::scratch(&format!("live-{name}"));
    common::write_png(&dir.join("a.png"), &common::picture(64, 32));
    dir
}

fn modifier_count(header: &Value) -> usize {
    header["modifiers"].as_array().map_or(0, Vec::len)
}

/// Test 1: every document the cook is held to today's on, run through the loop.
#[test]
fn the_loop_makes_what_the_one_shot_cook_makes() {
    let names = common::dump::names();
    assert!(!names.is_empty(), "no dumps in tests/parity/");
    let probe = Shared::new();
    let _probe_child = Running::start(&probe);
    let opener = Cooker::over(probe.clone()).unwrap();
    let mut held = 0;
    for name in names {
        let path = common::dump::document(&name).unwrap_or_else(|| panic!("no document {name}"));
        let missing = common::missing_fonts(&path);
        if !missing.is_empty() {
            eprintln!(
                "SKIPPED {name}: needs {} (not installed)",
                missing.join(", ")
            );
            continue;
        }
        let doc = opener.open(&path, &[]).unwrap();
        let scene = read_scene_lenient(doc.tree()).unwrap();
        let mut rig = Rig::start(scene, Some(path.clone()));
        let outs = rig.settle();
        assert!(
            failures(&outs).is_empty(),
            "{name}: the loop failed: {:?}",
            failures(&outs)
        );
        // a layer whose picture is missing stops the one-shot cook (no partial result): hide it,
        // as the parity test does. The loop cooked it to no raster, and said nothing.
        let mut shown = rig.scene.lock().unwrap().clone();
        let expect = loop {
            match rig.oneshot.cook_scene(
                &shown,
                rig.project.as_deref(),
                Level::Working,
                &mut |_| {},
            ) {
                Ok(c) => break c,
                Err(oblique_cook::CookError::Source { label, .. }) => {
                    let l = shown
                        .layers
                        .iter_mut()
                        .find(|l| l.label == label && l.visible)
                        .unwrap_or_else(|| panic!("{name}: no visible layer {label}"));
                    l.visible = false;
                }
                Err(e) => panic!("{name}: the one-shot cook: {e}"),
            }
        };
        let expect: Vec<_> = expect
            .layers
            .into_iter()
            .map(|l| {
                (
                    l.id,
                    l.level,
                    Placed {
                        bitmap: l.bitmap,
                        rect: l.rect,
                    },
                )
            })
            .collect();
        assert!(!expect.is_empty(), "{name}: the one-shot cook made nothing");
        for (id, level, placed) in &expect {
            let got = last_layer(&outs, id, *level)
                .unwrap_or_else(|| panic!("{name}: the loop made no {id} at {level:?}"));
            assert_eq!(
                (got.bitmap.width, got.bitmap.height),
                (placed.bitmap.width, placed.bitmap.height),
                "{name}/{id}: size"
            );
            assert!(
                got.bitmap.data == placed.bitmap.data,
                "{name}/{id}: the loop's {level:?} bitmap differs from the one-shot cook's"
            );
            assert_eq!(got.rect, placed.rect, "{name}/{id}: rect");
        }
        // only the layers with no picture are left stale, at both levels
        let original = rig.scene.lock().unwrap().clone();
        let mut missing: Vec<String> = original
            .layers
            .iter()
            .zip(&shown.layers)
            .filter(|(was, now)| was.visible && !now.visible)
            .map(|(was, _)| was.id.clone())
            .collect();
        missing.sort();
        let stale = outs.iter().rev().find_map(|(_, o)| match o {
            Out::Stale(s) => Some(s.iter().map(|(l, _)| l.clone()).collect::<Vec<_>>()),
            _ => None,
        });
        assert_eq!(stale, Some(missing), "{name}: the layers left stale");
        held += 1;
    }
    assert!(held > 0, "every document was skipped");
}

/// Test 2: a drag.
#[test]
fn a_drag_cooks_at_draft_about_every_80_ms_and_once_at_working_after_it() {
    let dir = folder("drag");
    let s = scene(vec![pixel(
        "p",
        &dir.join("a.png").display().to_string(),
        vec![blur("b1", 1.0)],
    )]);
    let mut rig = Rig::start(s, Some(dir.join("doc.oblique")));
    let first = rig.settle();
    assert_eq!(layers_at(&first, "p", Level::Draft).len(), 1);
    assert_eq!(layers_at(&first, "p", Level::Working).len(), 1);
    rig.sent();

    let began = Instant::now();
    let mut last_edit = Instant::now();
    for i in 0..40 {
        rig.edit(|s| set_radius(s, "p", "b1", 2.0 + f64::from(i) * 0.25));
        last_edit = Instant::now();
        thread::sleep(Duration::from_millis(10));
    }
    let outs = rig.settle();
    let drafts = layers_at(&outs, "p", Level::Draft);
    let workings = layers_at(&outs, "p", Level::Working);
    // the story's 4 to 7 for a drag of about 400 ms; a loaded machine stretches the sleeps, so
    // hold the count to the drag's measured length (one draft per 80 ms, and one after it)
    let drag = last_edit.duration_since(began).as_secs_f64() * 1000.0;
    let expected = (drag / 80.0).floor() as usize + 1;
    if drag < 480.0 {
        assert!(
            (4..=7).contains(&drafts.len()),
            "{} draft cooks for a drag of {drag:.0} ms",
            drafts.len()
        );
    }
    assert!(
        drafts.len().abs_diff(expected) <= 1,
        "{} draft cooks for a drag of {drag:.0} ms: about {expected} expected",
        drafts.len()
    );
    assert_eq!(workings.len(), 1, "one WORKING cook follows");
    let after = workings[0].duration_since(last_edit);
    assert!(
        after >= Duration::from_millis(380) && after < Duration::from_millis(1500),
        "the WORKING cook came {after:?} after the last edit"
    );
    // the drafts are throttled, not debounced: one went out while the drag was still going
    assert!(drafts[0] < last_edit);
    assert!(failures(&outs).is_empty());
    let made = last_layer(&outs, "p", Level::Working).unwrap();
    let expect = rig.one_shot(Level::Working);
    assert_eq!(made.bitmap.data, expect[0].2.bitmap.data);
    let draft = last_layer(&outs, "p", Level::Draft).unwrap();
    let expect = rig.one_shot(Level::Draft);
    assert_eq!(draft.bitmap.data, expect[0].2.bitmap.data);
}

/// Test 3: the prefix, seen from the sidecar.
#[test]
fn editing_the_top_modifier_sends_only_that_modifier_after_the_first_split() {
    let dir = folder("prefix");
    let s = scene(vec![pixel(
        "p",
        &dir.join("a.png").display().to_string(),
        vec![blur("b1", 1.0), blur("b2", 2.0), blur("b3", 3.0)],
    )]);
    let rig = Rig::start(s, Some(dir.join("doc.oblique")));
    rig.settle();
    // the first cook of each level is one request, with the whole stack
    let sent = rig.sent();
    assert_eq!(
        sent.iter()
            .map(|(_, h)| modifier_count(h))
            .collect::<Vec<_>>(),
        [3, 3, 3]
    );

    // the first edit of the top modifier splits the stack at it: the prefix, then the top
    rig.edit(|s| set_radius(s, "p", "b3", 4.0));
    rig.settle();
    let counts: Vec<usize> = rig.sent().iter().map(|(_, h)| modifier_count(h)).collect();
    assert_eq!(
        counts,
        [2, 1, 2, 1, 2, 1],
        "DRAFT split, then WORKING split, then BAKED split"
    );

    // from the second on, the prefix is held: one request, with the top modifier alone
    for radius in [5.0, 6.0] {
        rig.edit(|s| set_radius(s, "p", "b3", radius));
        let outs = rig.settle();
        let counts: Vec<usize> = rig.sent().iter().map(|(_, h)| modifier_count(h)).collect();
        assert_eq!(
            counts,
            [1, 1, 1],
            "one request per level, the top modifier only"
        );
        assert_eq!(layers_at(&outs, "p", Level::Draft).len(), 1);
    }
}

/// The settle pass: one param change on one layer cooks that layer at DRAFT, WORKING and BAKED,
/// once each, in that order, and the other layer not at all.
#[test]
fn one_param_change_cooks_that_layer_at_every_level_once_and_no_other_layer() {
    let dir = folder("settle");
    let source = dir.join("a.png").display().to_string();
    let s = scene(vec![
        pixel("p", &source, vec![blur("b1", 1.0)]),
        pixel("q", &source, vec![blur("c1", 2.0)]),
    ]);
    let mut rig = Rig::start(s, Some(dir.join("doc.oblique")));
    let first = rig.settle();
    for level in [Level::Draft, Level::Working, Level::Baked] {
        assert_eq!(layers_at(&first, "p", level).len(), 1, "{level:?}");
        assert_eq!(layers_at(&first, "q", level).len(), 1, "{level:?}");
    }
    rig.sent();

    rig.edit(|s| set_radius(s, "p", "b1", 3.0));
    let outs = rig.settle();
    let cooked: Vec<(String, Level)> = outs
        .iter()
        .filter_map(|(_, o)| match o {
            Out::Layer { id, level, .. } => Some((id.clone(), *level)),
            _ => None,
        })
        .collect();
    assert_eq!(
        cooked,
        [
            ("p".to_string(), Level::Draft),
            ("p".to_string(), Level::Working),
            ("p".to_string(), Level::Baked)
        ]
    );
    let sent = rig.sent();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(sent.iter().all(|(layer, _)| layer == "p"), "{sent:?}");
    assert!(failures(&outs).is_empty());
    // nothing is left stale at any level, BAKED included
    assert!(
        matches!(outs.iter().rev().find(|(_, o)| matches!(o, Out::Stale(_))), Some((_, Out::Stale(s))) if s.is_empty())
    );
    // and what the settle pass made is the full-size cook the export makes
    let made = last_layer(&outs, "p", Level::Baked).unwrap();
    let expect = rig.one_shot(Level::Baked);
    let (_, _, want) = expect.iter().find(|(id, ..)| id == "p").unwrap();
    assert_eq!(made.bitmap.data, want.bitmap.data);
}

/// Test 4: an edit lands while a cook is in flight.
#[test]
fn a_result_an_edit_overtook_arrives_stale_and_is_cooked_again() {
    let dir = folder("overtaken");
    let s = scene(vec![pixel(
        "p",
        &dir.join("a.png").display().to_string(),
        vec![blur("b1", 1.0)],
    )]);
    let mut rig = Rig::start(s, Some(dir.join("doc.oblique")));
    rig.settle();
    rig.sent();

    // the second edit lands when the first one's DRAFT request has been answered
    let (landed_tx, landed) = mpsc::channel();
    let scene_handle = Arc::clone(&rig.scene);
    let mut once = Some(landed_tx);
    *rig.hook.lock().unwrap() = Some(Box::new(move |_| {
        if let Some(tx) = once.take() {
            set_radius(&mut scene_handle.lock().unwrap(), "p", "b1", 7.0);
            let _ = tx.send(());
        }
    }));
    rig.edit(|s| set_radius(s, "p", "b1", 3.0));
    landed
        .recv_timeout(SOON)
        .expect("the edit landed in a cook");
    rig.cook.changed();
    let outs = rig.settle();

    let mut seen = vec![];
    for (_, o) in &outs {
        match o {
            Out::Layer { id, level, .. } => seen.push(format!("layer {id} {level:?}")),
            Out::Stale(s) => seen.push(format!(
                "stale {}",
                s.iter()
                    .map(|(l, lv)| format!("{l}:{}", lv.len()))
                    .collect::<Vec<_>>()
                    .join(",")
            )),
            _ => {}
        }
    }
    // the overtaken draft is followed by a stale report that names the layer
    assert_eq!(seen[0], "layer p Draft");
    assert!(
        seen[1].starts_with("stale p:"),
        "the overtaken cook is listed as stale: {seen:?}"
    );
    assert!(failures(&outs).is_empty());
    // and the next tick cooks it again, to the value that landed
    assert!(layers_at(&outs, "p", Level::Draft).len() >= 2, "{seen:?}");
    assert_eq!(seen.last().unwrap(), "stale ", "nothing is left stale");
    let made = last_layer(&outs, "p", Level::Working).unwrap();
    assert_eq!(
        made.bitmap.data,
        rig.one_shot(Level::Working)[0].2.bitmap.data
    );
}

/// Test 5: the sidecar dies mid-cook.
#[test]
fn a_sidecar_that_dies_mid_cook_is_one_failure_and_the_layer_cooks_when_it_is_back() {
    let dir = folder("crash");
    let path = dir.join("a.png").display().to_string();
    let s = scene(vec![
        pixel("a", &path, vec![blur("a1", 1.0)]),
        pixel("b", &path, vec![blur("b1", 2.0)]),
    ]);
    let mut rig = Rig::quiet(s, Some(dir.join("doc.oblique")));
    // the child dies once `a` has been answered, as if it were killed there
    let pid = rig._child.child.id();
    let shared = rig.shared.clone();
    let mut done = false;
    *rig.hook.lock().unwrap() = Some(Box::new(move |layer| {
        if layer == "a" && !done {
            done = true;
            let _ = std::process::Command::new("kill")
                .args(["-9", &pid.to_string()])
                .status();
            shared.detach("killed".into());
        }
    }));
    rig.cook.subscribe(true);
    let outs = rig.settle();
    assert_eq!(
        failures(&outs).len(),
        1,
        "one failure for the burst: {:?}",
        failures(&outs)
    );
    assert_eq!(layers_at(&outs, "a", Level::Draft).len(), 1);
    assert!(last_layer(&outs, "b", Level::Draft).is_none());
    assert!(last_layer(&outs, "b", Level::Working).is_none());
    let stale = outs.iter().rev().find_map(|(_, o)| match o {
        Out::Stale(s) => Some(s.clone()),
        _ => None,
    });
    assert!(
        stale.unwrap().iter().any(|(l, _)| l == "b"),
        "b stays stale"
    );

    // the supervisor starts another child; with no edit, the layers cook
    *rig.hook.lock().unwrap() = None;
    let _ = rig._child.child.wait();
    let again = Running::start(&rig.shared);
    rig.cook.sidecar_up();
    let outs = rig.settle();
    assert!(failures(&outs).is_empty(), "{:?}", failures(&outs));
    let mut expect = rig.one_shot(Level::Working);
    expect.sort_by(|a, b| a.0.cmp(&b.0));
    for (id, level, placed) in expect {
        let got = last_layer(&outs, &id, level).unwrap_or_else(|| panic!("no {id} after restart"));
        assert_eq!(got.bitmap.data, placed.bitmap.data, "{id}");
    }
    assert!(last_layer(&outs, "b", Level::Draft).is_some());
    drop(again);
}

/// Test 6: a layer whose picture is only in memory.
#[test]
fn a_pending_file_gives_no_failure_before_its_bytes_and_cooks_once_they_arrive() {
    let dir = folder("pending");
    let s = scene(vec![pixel(
        "p",
        "pending://depth/x.png",
        vec![blur("b1", 1.0)],
    )]);
    let mut rig = Rig::start(s, None);
    let outs = rig.settle();
    assert!(failures(&outs).is_empty(), "{:?}", failures(&outs));
    assert!(layers_at(&outs, "p", Level::Draft).is_empty());
    assert!(layers_at(&outs, "p", Level::Working).is_empty());
    assert!(rig.sent().is_empty());
    // no failure, but a compositor is told the picture isn't there (once, not at every tick)
    assert_eq!(source_missing(&outs, "p"), vec![true]);

    let bytes = std::fs::read(dir.join("a.png")).unwrap();
    rig.cook.put_pending("pending://depth/x.png".into(), bytes);
    let outs = rig.settle();
    assert!(failures(&outs).is_empty());
    assert_eq!(layers_at(&outs, "p", Level::Draft).len(), 1);
    assert_eq!(
        source_missing(&outs, "p"),
        vec![false],
        "the picture is there now"
    );
    let made = last_layer(&outs, "p", Level::Working).expect("cooked at WORKING");
    // the one-shot cook reads files: the same layer over the file the bytes came from
    let scene_handle = Arc::clone(&rig.scene);
    let as_file = |name: &str| {
        let mut s = scene_handle.lock().unwrap().clone();
        if let Kind::Pixel { source, .. } = &mut s.layers[0].kind {
            *source = dir.join(name).display().to_string();
        }
        s
    };
    let a = as_file("a.png");
    assert_eq!(
        made.bitmap.data,
        rig.one_shot_of(&a, Level::Working)[0].2.bitmap.data
    );

    // the same name with other bytes is another picture
    let mut inverted = common::picture(64, 32);
    for b in inverted.data.chunks_mut(4) {
        b[0] = 255 - b[0];
    }
    common::write_png(&dir.join("b.png"), &inverted);
    rig.cook.put_pending(
        "pending://depth/x.png".into(),
        std::fs::read(dir.join("b.png")).unwrap(),
    );
    let outs = rig.settle();
    let again = last_layer(&outs, "p", Level::Working).expect("cooked again");
    assert_ne!(again.bitmap.data, made.bitmap.data);
    let b = as_file("b.png");
    assert_eq!(
        again.bitmap.data,
        rig.one_shot_of(&b, Level::Working)[0].2.bitmap.data
    );
}

/// Test 7: a generator is one run.
#[test]
fn a_generator_layer_cooks_in_one_request_per_level_and_equals_the_one_shot_cook() {
    let path = common::dump::document("solid-colour").expect("the solid-colour fixture");
    let probe = Shared::new();
    let _probe_child = Running::start(&probe);
    let opener = Cooker::over(probe).unwrap();
    let doc = opener.open(&path, &[]).unwrap();
    let mut s = read_scene_lenient(doc.tree()).unwrap();
    // Blue wash is hidden in the fixture: show it
    s.layers
        .iter_mut()
        .find(|l| l.id == "blue-wash")
        .unwrap()
        .visible = true;
    let mut rig = Rig::start(s, Some(path));
    let outs = rig.settle();
    assert!(failures(&outs).is_empty(), "{:?}", failures(&outs));
    let sent = rig.sent();
    let wash: Vec<_> = sent.iter().filter(|(l, _)| l == "blue-wash").collect();
    assert_eq!(
        wash.len(),
        3,
        "one request per level for the layer with the generator: {sent:?}"
    );
    for (_, header) in &wash {
        // the generator and the Invert modifier travel in one request
        assert!(modifier_count(header) >= 2, "{header}");
    }
    for (id, level, placed) in rig.one_shot(Level::Working) {
        let got = last_layer(&outs, &id, level).unwrap_or_else(|| panic!("no {id}"));
        assert_eq!(got.bitmap.data, placed.bitmap.data, "{id}");
    }
}

/// Not a numbered test: the loop is quiet until someone listens, and a listener that comes back
/// is sent what the loop holds.
#[test]
fn nothing_cooks_before_subscribe_and_a_new_listener_is_sent_what_is_held() {
    let dir = folder("subscribe");
    let path = dir.join("a.png").display().to_string();
    let mut reader = pixel("reader", &path, vec![blur("r1", 1.0), blur("r2", 2.0)]);
    reader.reads = vec!["driver".into()];
    let s = scene(vec![pixel("driver", &path, vec![blur("d1", 1.0)]), reader]);
    let rig = Rig::quiet(s, Some(dir.join("doc.oblique")));
    rig.edit(|_| {});
    assert!(rig.settle().is_empty());
    assert!(rig.sent().is_empty());

    rig.cook.subscribe(true);
    let outs = rig.settle();
    assert!(layers_at(&outs, "driver", Level::Draft).len() == 1);
    assert!(layers_at(&outs, "reader", Level::Working).len() == 1);

    // a webview that reloaded: the layer something reads is held and sent again, and the other,
    // whose bytes went to the old webview, is cooked again
    rig.sent();
    rig.cook.subscribe(false);
    rig.cook.subscribe(true);
    let outs = rig.settle();
    assert_eq!(layers_at(&outs, "driver", Level::Draft).len(), 1);
    assert_eq!(layers_at(&outs, "driver", Level::Working).len(), 1);
    assert_eq!(layers_at(&outs, "reader", Level::Draft).len(), 1);
    assert_eq!(layers_at(&outs, "reader", Level::Working).len(), 1);
    // the held one was not cooked again; the one whose bytes went to the old webview was
    let sent = rig.sent();
    assert!(sent.iter().all(|(l, _)| l == "reader"), "{sent:?}");
    assert!(!sent.is_empty());
}

/// Not a numbered test: a full-size cook is answered ahead of the previews, and a reset answers
/// nothing from a cook it overtook.
#[test]
fn a_full_size_cook_is_answered_and_a_reset_drops_what_it_overtook() {
    let dir = folder("full");
    let path = dir.join("a.png").display().to_string();
    let s = scene(vec![pixel("p", &path, vec![blur("b1", 1.0)])]);
    let mut rig = Rig::start(s, Some(dir.join("doc.oblique")));
    rig.settle();

    let answer = rig
        .cook
        .cook_full("p".into())
        .recv_timeout(SOON)
        .unwrap()
        .expect("a full-size cook");
    assert_eq!(answer.layer, "p");
    assert_eq!(
        (answer.placed.bitmap.width, answer.placed.bitmap.height),
        (64, 32)
    );
    let expect = rig.one_shot(Level::Baked);
    assert_eq!(answer.placed.bitmap.data, expect[0].2.bitmap.data);
    // it left the previews as they were
    assert!(rig.settle().is_empty());

    let missing = rig
        .cook
        .cook_full("ghost".into())
        .recv_timeout(SOON)
        .unwrap();
    assert!(missing.unwrap_err().contains("ghost"));

    // a reset with a cook in flight: nothing it makes is sent
    let scene_handle = Arc::clone(&rig.scene);
    let cook = rig.cook.clone();
    let mut once = true;
    *rig.hook.lock().unwrap() = Some(Box::new(move |_| {
        if once {
            once = false;
            *scene_handle.lock().unwrap() = Scene {
                document_size: [64.0, 32.0],
                background: None,
                layers: vec![],
            };
            cook.reset();
        }
    }));
    rig.edit(|s| set_radius(s, "p", "b1", 5.0));
    let outs = rig.settle();
    assert!(
        layers_at(&outs, "p", Level::Draft).is_empty(),
        "the cook the reset overtook was sent"
    );
    assert!(failures(&outs).is_empty());

    // the new document's first failure is reported: the burst of the old one ended with it
    *rig.hook.lock().unwrap() = None;
    let mut bad = Modifier {
        op: "no_such_op".into(),
        ..blur("x1", 1.0)
    };
    bad.params = vec![];
    rig.edit(|s| s.layers = vec![pixel("q", &path, vec![bad])]);
    let outs = rig.settle();
    assert_eq!(
        failures(&outs),
        ["\"q\": unknown op 'no_such_op'"],
        "one failure, in the new document"
    );
}

/// What the loop said of the background picture, in order.
fn backgrounds(outs: &[(Instant, Out)]) -> Vec<Option<Arc<oblique_cook::Rgba8>>> {
    outs.iter()
        .filter_map(|(_, o)| match o {
            Out::Background(b) => Some(b.clone()),
            _ => None,
        })
        .collect()
}

/// Not a numbered test: an image background has a producer. The loop sends the picture the
/// one-shot cook decodes (`Cooked::background`), once, again only when what it is read from
/// changes, and `None` when it goes back to a colour or can't be read; a reset sends it again.
#[test]
fn an_image_background_is_sent_as_the_one_shot_cook_decodes_it() {
    let dir = folder("background");
    common::write_png(&dir.join("bg.png"), &common::picture(24, 16));
    let mut s = scene(vec![pixel("a", "a.png", vec![])]);
    s.background = Some(Background::Image {
        source: "bg.png".into(),
    });
    let mut rig = Rig::start(s.clone(), Some(dir.join("doc.oblique")));
    let outs = rig.settle();
    let sent = backgrounds(&outs);
    assert_eq!(sent.len(), 1, "once, however many cooks follow");
    let want = rig
        .oneshot
        .cook_scene(&s, rig.project.as_deref(), Level::Draft, &mut |_| {})
        .unwrap()
        .background
        .expect("the one-shot cook decodes the background");
    assert_eq!(
        sent[0].as_deref(),
        Some(&want),
        "the picture at its own size, byte for byte"
    );

    // an edit that leaves the background alone sends nothing
    rig.edit(|s| s.layers[0].visible = false);
    assert!(backgrounds(&rig.settle()).is_empty());

    // a new picture under the same name (the file was overwritten) is sent again
    std::thread::sleep(Duration::from_millis(1100));
    common::write_png(&dir.join("bg.png"), &common::picture(10, 6));
    rig.edit(|_| {});
    let sent = backgrounds(&rig.settle());
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].as_ref().map(|b| (b.width, b.height)), Some((10, 6)));

    // a reset (open, new) forgets what was sent: the new document's picture is sent again
    rig.cook.reset();
    let sent = backgrounds(&rig.settle());
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].as_ref().map(|b| (b.width, b.height)), Some((10, 6)));

    // a colour sends None once, and a picture that isn't there is a background of nothing
    rig.edit(|s| s.background = Some(Background::Colour("#ff0000".into())));
    assert_eq!(backgrounds(&rig.settle()), vec![None]);
    rig.edit(|s| {
        s.background = Some(Background::Image {
            source: "gone.png".into(),
        })
    });
    let outs = rig.settle();
    assert_eq!(backgrounds(&outs), vec![None]);
    assert!(
        failures(&outs).is_empty(),
        "no failure for a missing picture"
    );
}
