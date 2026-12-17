//! A script layer's cook (sketchbook story 1): the run key, the level that only redraws, the
//! failures a layer is blanked by, and trust. Against a fake sidecar that answers `script.run`
//! with a hand-built geometry frame, so none of it needs uv; the last test runs the starter
//! through the real sidecar's worker.

mod common;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use oblique_cook::scene::{Generator, Kind, Layer, Scene, ScriptSource};
use oblique_cook::sidecar::SidecarLink;
use oblique_cook::{Caches, Cancel, CookError, Cooker, Level, TrustCheck};
use rhizome_core::NodeId;
use serde_json::{json, Value};

struct Fake {
    /// The `script.run` requests it was sent.
    runs: Rc<RefCell<Vec<Value>>>,
    /// What the next run answers with, when it isn't a dot.
    fail: Rc<Cell<bool>>,
}

fn f32_bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

impl SidecarLink for Fake {
    fn request(
        &mut self,
        header: Value,
        _payload: &[u8],
        _timeout: Duration,
        _cancel: Option<&Cancel>,
    ) -> Result<(Value, Vec<u8>), CookError> {
        if header["op"] == "list_ops" {
            return Ok((json!({"ok": true, "ops": []}), vec![]));
        }
        assert_eq!(
            header["op"], "script.run",
            "a script layer sends nothing else"
        );
        self.runs.borrow_mut().push(header.clone());
        if self.fail.get() {
            return Err(CookError::Script {
                file: String::new(),
                message: "NameError: name 'cnt' is not defined".into(),
                line: Some(12),
                code: "script".into(),
            });
        }
        // one dot, 4 page units across, at (5, 5); its position moves with the seed
        let seed = header["seed"].as_f64().unwrap() as f32;
        let xy = f32_bytes(&[5.0 + seed, 5.0]);
        let size = f32_bytes(&[4.0]);
        let reply = json!({"ok": true, "log": [["info", "1 dot"]], "warnings": 0, "imports": [],
        "sets": [{"kind": "points", "name": "dot", "count": 1, "columns": [
            {"name": "xy", "dtype": "f32", "shape": [1, 2], "offset": 0, "bytes": xy.len()},
            {"name": "size", "dtype": "f32", "shape": [1], "offset": xy.len(), "bytes": size.len()},
        ]}]});
        Ok((reply, [xy, size].concat()))
    }
}

struct Rig {
    cooker: Cooker,
    caches: Caches,
    runs: Rc<RefCell<Vec<Value>>>,
    fail: Rc<Cell<bool>>,
    dir: PathBuf,
}

fn rig(name: &str) -> Rig {
    let runs = Rc::new(RefCell::new(vec![]));
    let fail = Rc::new(Cell::new(false));
    let dir = common::scratch(&format!("script-{name}"));
    std::fs::write(dir.join("swirl.py"), "# a script\n").unwrap();
    Rig {
        cooker: Cooker::over(Fake {
            runs: Rc::clone(&runs),
            fail: Rc::clone(&fail),
        })
        .unwrap(),
        caches: Caches::default(),
        runs,
        fail,
        dir,
    }
}

fn scripted(file: &str, seed: i64) -> Scene {
    Scene {
        document_size: [64.0, 32.0],
        background: None,
        layers: vec![Layer {
            id: "art".into(),
            node: NodeId::from_u128(0),
            label: "Swirl".into(),
            kind: Kind::Pixel {
                source: String::new(),
                source_size: [64.0, 32.0],
                generator: Some(Generator::Script(ScriptSource {
                    id: "scr".into(),
                    file: file.into(),
                    params: json!([]),
                    seed,
                    units: "px".into(),
                    colour: [1.0, 0.0, 0.0, 1.0],
                    line_width: 1.0,
                    palette: oblique_cook::scene::DEFAULT_PALETTE.to_vec(),
                    sprites: vec![],
                })),
            },
            visible: true,
            locked: false,
            transform: None,
            modifiers: vec![],
            reads: vec![],
        }],
    }
}

impl Rig {
    fn cook(&mut self, scene: &Scene, level: Level) -> Result<Vec<u8>, CookError> {
        let layer = scene.layer("art").unwrap();
        let project = self.dir.join("doc.oblique");
        self.cooker
            .cook_layer(&mut self.caches, scene, layer, level, Some(&project), false)
            .map(|c| c.placed.bitmap.data.clone())
    }
}

/// The cause under the layer's name.
fn inner(e: &CookError) -> &CookError {
    match e {
        CookError::Layer { cause, .. } => cause,
        other => other,
    }
}

#[test]
fn working_twice_gives_identical_bytes_and_the_dot_is_drawn() {
    let mut r = rig("twice");
    let scene = scripted("swirl.py", 0);
    let a = r.cook(&scene, Level::Working).unwrap();
    let b = r.cook(&scene, Level::Working).unwrap();
    assert_eq!(a, b);
    assert_eq!(r.cooker.script_runs(), 1, "the second cook was a cache hit");
    // a red dot at (5, 5) at the WORKING factor, and nothing in the far corner
    assert!(a.chunks(4).any(|p| p[0] == 255 && p[3] > 0));
    assert_eq!(&a[a.len() - 4..], &[0, 0, 0, 0]);
}

#[test]
fn a_level_change_only_redraws_and_a_new_seed_runs_again() {
    let mut r = rig("levels");
    r.cook(&scripted("swirl.py", 0), Level::Working).unwrap();
    r.cook(&scripted("swirl.py", 0), Level::Draft).unwrap();
    assert_eq!(r.cooker.script_runs(), 1);
    assert_eq!(r.runs.borrow().len(), 1);
    r.cook(&scripted("swirl.py", 3), Level::Working).unwrap();
    assert_eq!(r.cooker.script_runs(), 2);
    r.cook(&scripted("swirl.py", 0), Level::Working).unwrap();
    assert_eq!(
        r.cooker.script_runs(),
        3,
        "one entry per layer: the old key was replaced"
    );
}

#[test]
fn an_edited_file_runs_again() {
    let mut r = rig("edit");
    r.cook(&scripted("swirl.py", 0), Level::Working).unwrap();
    std::fs::write(r.dir.join("swirl.py"), "# edited\n").unwrap();
    r.cook(&scripted("swirl.py", 0), Level::Working).unwrap();
    assert_eq!(r.cooker.script_runs(), 2);
}

#[test]
fn a_broken_script_is_a_script_error_with_its_line_and_the_files_name() {
    let mut r = rig("broken");
    r.fail.set(true);
    let e = r
        .cook(&scripted("swirl.py", 0), Level::Working)
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "\"Swirl\": swirl.py, line 12: NameError: name 'cnt' is not defined"
    );
    assert!(
        matches!(inner(&e), CookError::Script { line: Some(12), code, .. } if code == "script")
    );
}

#[test]
fn a_missing_file_is_a_source_error() {
    let mut r = rig("missing");
    let e = r.cook(&scripted("gone.py", 0), Level::Working).unwrap_err();
    assert!(matches!(inner(&e), CookError::Source { .. }), "{e}");
    assert_eq!(r.cooker.script_runs(), 0);
}

#[test]
fn an_untrusted_hash_fails_with_untrusted_and_sends_nothing() {
    let mut r = rig("trust");
    let no: TrustCheck = Arc::new(|_| false);
    r.caches.set_trust(Some(no));
    let e = r
        .cook(&scripted("swirl.py", 0), Level::Working)
        .unwrap_err();
    assert!(
        matches!(inner(&e), CookError::Script { code, .. } if code == "untrusted"),
        "{e}"
    );
    assert!(e.to_string().contains("hasn't run on this Mac"));
    assert_eq!(r.cooker.script_runs(), 0);
    // the key says so too, so the layer is stale again once it is trusted
    let yes: TrustCheck = Arc::new(|_| true);
    r.caches.set_trust(Some(yes));
    r.cook(&scripted("swirl.py", 0), Level::Working).unwrap();
    assert_eq!(r.cooker.script_runs(), 1);
}

#[test]
fn the_starter_cooks_through_the_real_workers() {
    let dir = common::scratch("script-real");
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../sidecar/script/starter.py"
        ),
        dir.join("sketch.py"),
    )
    .unwrap();
    let mut scene = scripted("sketch.py", 1);
    if let Kind::Pixel {
        generator: Some(Generator::Script(s)),
        source_size,
        ..
    } = &mut scene.layers[0].kind
    {
        s.units = "mm".into();
        s.params = json!([{"name": "count", "number": 300.0}, {"name": "steps", "number": 10.0}]);
        *source_size = [400.0, 300.0];
    }
    scene.document_size = [400.0, 300.0];
    let mut cooker = common::cooker();
    let mut caches = Caches::default();
    let project = dir.join("doc.oblique");
    let layer = scene.layer("art").unwrap();
    let a = cooker
        .cook_layer(
            &mut caches,
            &scene,
            layer,
            Level::Working,
            Some(&project),
            false,
        )
        .unwrap();
    let bytes = a.placed.bitmap.data.clone();
    assert!(
        bytes.chunks(4).filter(|p| p[3] > 0).count() > 100,
        "the swirl drew something"
    );
    let b = cooker
        .cook_layer(
            &mut caches,
            &scene,
            layer,
            Level::Draft,
            Some(&project),
            false,
        )
        .unwrap();
    assert!(b.placed.bitmap.data.len() < bytes.len());
    assert_eq!(cooker.script_runs(), 1);
    // a broken one names its line
    std::fs::write(
        dir.join("sketch.py"),
        "from oblique_sketch import Sketch, Points\nclass S(Sketch):\n    def generate(self):\n        return Points([[cnt, 0]])\n",
    )
    .unwrap();
    let e = cooker
        .cook_layer(
            &mut caches,
            &scene,
            layer,
            Level::Working,
            Some(&project),
            false,
        )
        .err()
        .expect("a broken script fails");
    assert_eq!(
        e.to_string(),
        "\"Swirl\": sketch.py, line 4: NameError: name 'cnt' is not defined"
    );
}
