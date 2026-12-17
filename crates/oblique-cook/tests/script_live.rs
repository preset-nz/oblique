//! The cook loop and a script layer (sketchbook story 1), against the real sidecar through uv:
//! a failing script blanks its layer, reports once and isn't tried again until something changes;
//! an untrusted one doesn't run until it is trusted. Neither goes to the toast (`Out::Failed`).
#![cfg(unix)]

mod common;

use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use oblique_cook::live::{CookLoop, Out, ScriptStatus};
use oblique_cook::scene::{Generator, Kind, Layer, Scene, ScriptSource};
use oblique_cook::shared::Shared;
use oblique_cook::sidecar::{spawn_child, spawn_stderr_reader, Launch, SharedTail};
use oblique_cook::TrustCheck;
use rhizome_core::NodeId;
use serde_json::json;

const SOON: Duration = Duration::from_secs(60);

struct Running {
    child: Child,
    _drain: JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Rig {
    _child: Running,
    cook: CookLoop,
    rx: Receiver<Out>,
    dir: std::path::PathBuf,
}

const GOOD: &str = "from oblique_sketch import Sketch, Points\nclass S(Sketch):\n    def generate(self):\n        self.log.info('hello')\n        return Points([[10, 10], [20, 20]], size=[8, 8])\n";
const BAD: &str = "from oblique_sketch import Sketch, Points\nclass S(Sketch):\n    def generate(self):\n        return Points([[cnt, 0]])\n";

fn scene() -> Scene {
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
                    file: "sketch.py".into(),
                    params: json!([]),
                    seed: 0,
                    units: "px".into(),
                    colour: [1.0, 0.0, 0.0, 1.0],
                    line_width: 1.0,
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

fn rig(name: &str, script: &str, trust: Option<TrustCheck>) -> Rig {
    let dir = common::scratch(name);
    std::fs::write(dir.join("sketch.py"), script).unwrap();
    let shared = Shared::new();
    let launch = Launch::locate().expect("a debug build finds the repo's sidecar folder");
    let mut child = spawn_child(&launch).expect("the sidecar starts");
    let (stdin, stdout, stderr) = (
        child.stdin.take().unwrap(),
        child.stdout.take().unwrap(),
        child.stderr.take().unwrap(),
    );
    let tail = SharedTail::default();
    let drain = spawn_stderr_reader(stderr, Arc::clone(&tail));
    shared.attach(stdin, stdout, tail);
    let scene = Arc::new(Mutex::new(scene()));
    let project = dir.join("doc.oblique");
    let (tx, rx) = mpsc::channel();
    let cook = CookLoop::start(
        shared,
        move || Some((scene.lock().unwrap().clone(), Some(project.clone()))),
        move |out| {
            let _ = tx.send(out);
        },
        trust,
    );
    cook.sidecar_up();
    cook.subscribe(true);
    Rig {
        _child: Running {
            child,
            _drain: drain,
        },
        cook,
        rx,
        dir,
    }
}

impl Rig {
    fn settle(&self) -> Vec<Out> {
        self.cook
            .when_idle()
            .recv_timeout(SOON)
            .expect("the loop went idle");
        self.rx.try_iter().collect()
    }
}

fn statuses(outs: &[Out]) -> Vec<&ScriptStatus> {
    outs.iter()
        .filter_map(|o| match o {
            Out::Script { layer, status } if layer == "art" => Some(status),
            _ => None,
        })
        .collect()
}

#[test]
fn a_failing_script_blanks_its_layer_reports_once_and_is_not_retried() {
    let r = rig("script-live-fail", BAD, None);
    let outs = r.settle();
    let says = statuses(&outs);
    assert_eq!(says.len(), 1, "draft and working say it once");
    match says[0] {
        ScriptStatus::Failed {
            code,
            message,
            line,
            file,
        } => {
            assert_eq!(code, "script");
            assert_eq!(message, "NameError: name 'cnt' is not defined");
            assert_eq!(*line, Some(4));
            assert!(file.ends_with("sketch.py"));
        }
        other => panic!("{other:?}"),
    }
    assert!(
        !outs.iter().any(|o| matches!(o, Out::Failed(_))),
        "no toast"
    );
    let blank = outs.iter().find_map(|o| match o {
        Out::Layer { id, placed, .. } if id == "art" => Some(placed),
        _ => None,
    });
    assert!(blank.unwrap().bitmap.data.iter().all(|&b| b == 0));
    // tried again only when the file changes
    r.cook.changed();
    assert!(
        statuses(&r.settle()).is_empty(),
        "the failure is held until something changes"
    );
    std::fs::write(r.dir.join("sketch.py"), GOOD).unwrap();
    r.cook.changed();
    let outs = r.settle();
    match statuses(&outs).as_slice() {
        [ScriptStatus::Ran { log, warnings }] => {
            assert_eq!(log, &vec![("info".to_string(), "hello".to_string())]);
            assert_eq!(*warnings, 0);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_untrusted_script_waits_until_it_is_trusted() {
    let allowed = Arc::new(AtomicBool::new(false));
    let check: TrustCheck = {
        let allowed = Arc::clone(&allowed);
        Arc::new(move |_| allowed.load(Ordering::SeqCst))
    };
    let r = rig("script-live-trust", GOOD, Some(check));
    let outs = r.settle();
    assert!(matches!(
        statuses(&outs).as_slice(),
        [ScriptStatus::Failed { code, .. }] if code == "untrusted"
    ));
    allowed.store(true, Ordering::SeqCst);
    r.cook.changed();
    let outs = r.settle();
    assert!(
        matches!(statuses(&outs).as_slice(), [ScriptStatus::Ran { .. }]),
        "{outs:?}"
    );
}
