//! `oblique render` (Epic 29 story 8), run as the built binary on every document that has a cook
//! dump (the six window fixtures, `render-parity`, `raster-parity`, `image-parity` and
//! `cook-parity`). Held to:
//!
//! 1. **The CLI adds nothing.** Its PNG, decoded, equals `render_tree` run in this process on the
//!    same document with the same overrides, byte for byte.
//! 2. **Today's export, by tolerance.** The decoded PNG against `export.png` (what `convertToBlob`
//!    made of the export's canvas) by the cook parity test's composite limits at BAKED.
//! 3. **The colour chunks** of the PNG equal the export's.
//! 4. **`--set` changes the picture,** and equals the same `values.set` run in memory.
//! 5. **Refusals,** each with its exit code, a message naming the node or layer, the `.oblique`
//!    byte for byte unchanged and no output file.
//! 6. **The harness's write verbs keep the modifiers.**
//! 7. **Timing**, a line per document: a sanity check, not a gate.
//!
//! No GPU on CI (Ubuntu): 1 to 4 and the one refusal that cooks skip with the reason printed, unless
//! `OBLIQUE_REQUIRE_GPU=1`. Documents whose fonts are missing skip unless `OBLIQUE_REQUIRE_FONTS=1`.
//! The other refusals fail before the handler asks for a GPU, so they run everywhere. The sidecar
//! needs uv, which CI has.
#![allow(dead_code)]

#[path = "../../oblique-cook/tests/common/dump.rs"]
mod dump;
#[path = "../../oblique-cook/tests/common/handoff.rs"]
mod handoff;
#[path = "../../oblique-cook/tests/common/limits.rs"]
mod limits;
#[path = "../../oblique-cook/tests/common/shrunk.rs"]
mod shrunk;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use oblique_cook::sidecar::Launch;
use oblique_cook::{Cooker, Level, Override};
use oblique_render::render_tree;
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_oblique-cli");

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    run_env(args, &[])
}

fn run_env(args: &[&str], env: &[(&str, &Path)]) -> Run {
    let mut command = Command::new(BIN);
    command.args(args);
    for (k, v) in env {
        command.env(k, v);
    }
    let out = command.output().expect("the binary runs");
    Run {
        code: out.status.code().expect("exited, not killed"),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cooker() -> Cooker {
    let launch = Launch::locate().expect("a debug build finds the repo's sidecar folder");
    Cooker::start(&launch).expect("the sidecar starts")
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

fn set_args(overrides: &[Override]) -> Vec<String> {
    overrides
        .iter()
        .flat_map(|o| {
            let value = o.value.to_string();
            ["--set".to_string(), format!("{}/{}={value}", o.at, o.key)]
        })
        .collect()
}

/// Runs the binary on `doc`, with `sets` as `--set`s, into `out`.
fn render(doc: &Path, out: &Path, sets: &[Override]) -> Run {
    let sets = set_args(sets);
    let mut args: Vec<&str> = vec!["render", doc.to_str().unwrap(), "-o", out.to_str().unwrap()];
    args.extend(sets.iter().map(String::as_str));
    run(&args)
}

/// The in-process render the CLI is held to: the same open (`Cooker::open` runs `values.set`) and
/// the same `render_tree`.
fn in_process(
    cooker: &mut Cooker,
    renderer: &mut oblique_render::Renderer,
    doc: &Path,
    sets: &[Override],
) -> oblique_cook::Rgba8 {
    let opened = cooker.open(doc, sets).expect("the document opens");
    render_tree(cooker, renderer, opened.tree(), Some(doc), Level::Baked).expect("the render works")
}

// ---------------------------------------------------------------- 1 to 3, and 7

#[test]
fn every_document_renders_as_the_in_process_render_and_within_todays_export() {
    let Some(mut renderer) = handoff::renderer() else {
        return;
    };
    let mut cooker = cooker();
    let dir = scratch("every");
    let (mut failures, mut ran) = (vec![], 0);
    eprintln!(
        "{:<16} {:>10} {:>9} {:>8} {:>9} {:>4}  {}",
        "document", "size", "mean", ">16 (%)", "max", "", "export.png / chunks"
    );
    for name in dump::names() {
        let path = fixture(&name);
        let missing_fonts = handoff::missing_fonts(&path);
        if !missing_fonts.is_empty() {
            eprintln!(
                "SKIPPED {name}: {} isn't installed",
                missing_fonts.join(", ")
            );
            continue;
        }
        let baked = dump::load_baked(&name).unwrap();
        let before = std::fs::read(&path).unwrap();
        let sets = visible_false(&baked.hidden_for_missing_picture);
        let out = dir.join(format!("{name}.png"));

        let wall = Instant::now();
        let r = render(&path, &out, &sets);
        let wall = wall.elapsed();
        if r.code != 0 {
            failures.push(format!("{name}: exit {}: {}", r.code, r.stderr));
            continue;
        }
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "{name}: the file changed"
        );
        let bytes = std::fs::read(&out).unwrap();
        let got = dump::decode_png(&bytes).unwrap();
        assert!(
            r.stdout.trim()
                == format!(
                    "wrote {} ({} \u{d7} {})",
                    out.display(),
                    got.width,
                    got.height
                ),
            "{name}: {}",
            r.stdout
        );

        // 1. the CLI adds nothing
        let calls = cooker.sidecar_calls();
        let cook = Instant::now();
        let again = in_process(&mut cooker, &mut renderer, &path, &sets);
        let cook = cook.elapsed();
        if (again.width, again.height, &again.data) != (got.width, got.height, &got.data) {
            failures.push(format!("{name}: the CLI's PNG isn't the in-process render"));
        }

        // 2. today's export, by the cook parity test's limits
        let export = dump::decode_png(&baked.export).unwrap();
        // the shrunk stripe layers of render-parity are left out (shrunk.rs); the cook parity test pins them
        let excluded = oblique_render::plan_from_file(&path)
            .map(|plan| shrunk::shrunk_stripes(&name, &plan, got.width, got.height))
            .unwrap_or_default();
        let Some(d) = dump::diff_outside(&got, &export, &excluded) else {
            failures.push(format!(
                "{name}: {}x{}, export.png {}x{}",
                got.width, got.height, export.width, export.height
            ));
            continue;
        };
        let l = limits::composite_limit(&name, Level::Baked);
        if d.mean > l.mean || d.over16 > l.over16 {
            failures.push(format!(
                "{name}: mean {:.3} (limit {}), {:.3}% over 16 (limit {}%)",
                d.mean,
                l.mean,
                d.over16 * 100.0,
                l.over16 * 100.0
            ));
        }

        // 3. the colour chunks
        let (mine, theirs) = (
            dump::colour_chunks(&bytes),
            dump::colour_chunks(&baked.export),
        );
        if mine != theirs {
            failures.push(format!(
                "{name}: colour chunks {mine:?}, the export's {theirs:?}"
            ));
        }
        eprintln!(
            "{name:<16} {:>10} {:>9.3} {:>8.3} {:>9} {:>4}  {} chunk(s) {}",
            format!("{}x{}", got.width, got.height),
            d.mean,
            d.over16 * 100.0,
            d.max,
            "",
            mine.len(),
            if mine == theirs { "same" } else { "DIFFERENT" }
        );
        // 7. timing
        eprintln!(
            "{name:<16} timing: CLI {:.0} ms wall (sidecar start included); in-process cook and composite {:.0} ms, {} sidecar calls",
            wall.as_secs_f64() * 1000.0,
            cook.as_secs_f64() * 1000.0,
            cooker.sidecar_calls() - calls
        );
        ran += 1;
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(ran > 0, "nothing was rendered");
}

// ---------------------------------------------------------------- 4

#[test]
fn a_set_on_a_modifier_param_changes_the_picture_as_the_same_set_in_memory_does() {
    let Some(mut renderer) = handoff::renderer() else {
        return;
    };
    let mut cooker = cooker();
    let dir = scratch("set");
    let path = fixture("blur-radius");
    let baked = dump::load_baked("blur-radius").unwrap();
    let hide = visible_false(&baked.hidden_for_missing_picture);
    let plain = dir.join("plain.png");
    let blurred = dir.join("blurred.png");
    let radius = Override {
        at: "/layers/photo-masked/blur-masked".into(),
        key: "params.radius".into(),
        value: json!(6),
    };
    assert_eq!(render(&path, &plain, &hide).code, 0);
    let mut sets = hide.clone();
    sets.push(radius);
    let r = render(&path, &blurred, &sets);
    assert_eq!(r.code, 0, "{}", r.stderr);

    let plain = dump::read_png(&plain).unwrap();
    let blurred = dump::read_png(&blurred).unwrap();
    let d = dump::diff(&plain, &blurred).unwrap();
    assert!(d.mean > 0.05, "a different radius changed nothing: {d:?}");
    let want = in_process(&mut cooker, &mut renderer, &path, &sets);
    assert_eq!(
        blurred.data, want.data,
        "not the same as values.set in memory"
    );
}

// ---------------------------------------------------------------- 5

/// A refusal: its code, a stderr line naming `names`, the file untouched, no output.
fn refused(args: &[&str], doc: &Path, out: &Path, code: i32, names: &[&str]) -> Run {
    let before = std::fs::read(doc).unwrap();
    let r = run(args);
    assert_eq!(r.code, code, "{args:?}: {}{}", r.stdout, r.stderr);
    for n in names {
        assert!(r.stderr.contains(n), "{args:?}: no `{n}` in: {}", r.stderr);
    }
    assert_eq!(
        std::fs::read(doc).unwrap(),
        before,
        "{args:?}: the file changed"
    );
    assert!(!out.exists(), "{args:?}: wrote {}", out.display());
    assert!(r.stdout.is_empty(), "{args:?}: {}", r.stdout);
    r
}

#[test]
fn a_set_the_document_refuses_exits_1_naming_the_node_and_changes_nothing() {
    let dir = scratch("refused");
    let doc = fixture("levels-curve");
    let (doc_s, out) = (doc.to_str().unwrap(), dir.join("out.png"));
    let out_s = out.to_str().unwrap();
    let case = |set: &str, names: &[&str]| {
        refused(
            &["render", doc_s, "-o", out_s, "--set", set],
            &doc,
            &out,
            1,
            names,
        );
    };
    // an unknown key
    case(
        "/layers/photo/levels/params.nothing=1",
        &[
            "/layers/photo/levels/params.nothing",
            "no value `params.nothing`",
        ],
    );
    // a value of the wrong kind
    case(
        "/layers/photo/levels/params.gamma=abc",
        &["/layers/photo/levels/params.gamma", "`abc` isn't a number"],
    );
    // a name instead of a path
    case(
        "Photo/levels/params.gamma=2",
        &["no node named Photo/levels; use a path like /"],
    );
    // a locked layer's modifier
    let locked = fixture("cook-parity");
    refused(
        &[
            "render",
            locked.to_str().unwrap(),
            "-o",
            out_s,
            "--set",
            "/layers/frozen/frozen-flip/enabled=false",
        ],
        &locked,
        &out,
        1,
        &[
            "/layers/frozen is locked",
            "nothing ran: a --set was refused",
        ],
    );
}

#[test]
fn a_command_line_that_cant_be_read_exits_2_without_starting_anything() {
    let dir = scratch("usage");
    let doc = fixture("levels-curve");
    let (doc_s, out) = (doc.to_str().unwrap(), dir.join("out.png"));
    let out_s = out.to_str().unwrap();
    // a malformed --set
    refused(
        &["render", doc_s, "-o", out_s, "--set", "nonsense"],
        &doc,
        &out,
        2,
        &["nonsense"],
    );
    // not a PNG
    let jpg = dir.join("x.jpg");
    refused(
        &["render", doc_s, "-o", jpg.to_str().unwrap()],
        &doc,
        &jpg,
        2,
        &["only PNG for now"],
    );
    // a folder that isn't there
    let lost = dir.join("nowhere").join("x.png");
    refused(
        &["render", doc_s, "-o", lost.to_str().unwrap()],
        &doc,
        &lost,
        2,
        &["the folder", "doesn't exist"],
    );
    // a file that won't open
    let gone = dir.join("not-there.oblique");
    refused(
        &["render", gone.to_str().unwrap(), "-o", out_s],
        &doc,
        &out,
        2,
        &["not-there.oblique"],
    );
    // missing -o is clap's
    let r = run(&["render", doc_s]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("--output"), "{}", r.stderr);
}

#[test]
fn a_sidecar_that_isnt_there_exits_3() {
    let dir = scratch("nosidecar");
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let doc = fixture("levels-curve");
    let out = dir.join("out.png");
    let r = run_env(
        &["render", doc.to_str().unwrap(), "-o", out.to_str().unwrap()],
        &[("OBLIQUE_SIDECAR_DIR", &empty)],
    );
    assert_eq!(r.code, 3, "{}", r.stderr);
    assert!(r.stderr.contains("the sidecar"), "{}", r.stderr);
    assert!(!out.exists());
    // a malformed --set is still 2 with no sidecar: it is read first
    let r = run_env(
        &[
            "render",
            doc.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "--set",
            "nonsense",
        ],
        &[("OBLIQUE_SIDECAR_DIR", &empty)],
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
}

#[test]
fn a_document_whose_picture_is_gone_exits_1_naming_the_layer() {
    if handoff::renderer().is_none() {
        return;
    }
    let dir = scratch("gone");
    let src = fixture("levels-curve");
    let doc = dir.join("levels-curve.oblique");
    std::fs::copy(&src, &doc).unwrap();
    // its picture isn't copied: the layer is `photo`, "Photo" in the panel
    let out = dir.join("out.png");
    let r = refused(
        &["render", doc.to_str().unwrap(), "-o", out.to_str().unwrap()],
        &doc,
        &out,
        1,
        &["\"Photo\"", "not found"],
    );
    assert!(!r.stderr.contains("panicked"));
}

// ---------------------------------------------------------------- 6

/// `read`'s row of the node at `path`, or the JSON file's node.
fn nodes_of(file: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
}

#[test]
fn the_harnesss_write_verbs_keep_every_modifier() {
    let dir = scratch("write");
    let src = fixture("levels-curve");
    let copy = dir.join("levels-curve.oblique");
    std::fs::copy(&src, &copy).unwrap();
    let r = run(&["set", copy.to_str().unwrap(), "/layers/photo/opacity=0.5"]);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);

    let (mut before, mut after) = (nodes_of(&src), nodes_of(&copy));
    // the one change: the layer's opacity
    let strip = |doc: &mut Value, expect_it: bool| {
        let mut found = false;
        for n in doc["nodes"].as_array_mut().unwrap() {
            if n["path"] == "/layers/photo" {
                found = n["values"]
                    .as_object_mut()
                    .unwrap()
                    .remove("opacity")
                    .is_some();
            }
        }
        assert_eq!(found, expect_it);
    };
    strip(&mut before, true);
    strip(&mut after, true);
    // the original has a modifier under the layer, with values, and the copy still has them
    let modifiers = |doc: &Value| {
        doc["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["path"].as_str().unwrap().starts_with("/layers/photo/"))
            .count()
    };
    assert!(modifiers(&before) >= 2);
    assert_eq!(
        before, after,
        "a modifier, its values or its bindings changed"
    );
}

// ---------------------------------------------------------------- where it is run from

/// A copy of `levels-curve` and its pictures in a folder whose name has a space in it.
fn spaced_copy(name: &str) -> PathBuf {
    let dir = scratch(name).join("a folder with spaces");
    std::fs::create_dir_all(&dir).unwrap();
    let src = fixture("levels-curve");
    std::fs::copy(&src, dir.join("levels-curve.oblique")).unwrap();
    let assets = dir.join("levels-curve.assets");
    std::fs::create_dir_all(&assets).unwrap();
    for e in std::fs::read_dir(src.with_extension("assets"))
        .unwrap()
        .flatten()
    {
        std::fs::copy(e.path(), assets.join(e.file_name())).unwrap();
    }
    dir
}

#[test]
fn a_relative_path_resolves_its_pictures_beside_the_document() {
    let Some(mut renderer) = handoff::renderer() else {
        return;
    };
    let dir = spaced_copy("relative");
    let out = Command::new(BIN)
        .current_dir(&dir)
        .args(["render", "levels-curve.oblique", "-o", "out.png"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let got = dump::read_png(&dir.join("out.png")).unwrap();
    let want = in_process(
        &mut cooker(),
        &mut renderer,
        &dir.join("levels-curve.oblique"),
        &[],
    );
    assert_eq!(got.data, want.data);
}

#[test]
fn just_render_passes_each_argument_as_given_from_another_folder() {
    if handoff::renderer().is_none() {
        return;
    }
    if Command::new("just").arg("--version").output().is_err() {
        eprintln!("SKIPPED: no `just` on the PATH");
        return;
    }
    let dir = spaced_copy("just");
    let justfile = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../justfile");
    let out = Command::new("just")
        .current_dir(&dir)
        .arg("--justfile")
        .arg(&justfile)
        .args(["render", "levels-curve.oblique", "-o", "an output.png"])
        .args(["--set", "/layers/photo/levels/params.gamma=1.2"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("wrote an output.png (640 \u{d7} 480)"));
    // written beside where it was run, and the document untouched
    assert!(dir.join("an output.png").is_file());
}

// ---------------------------------------------------------------- script layers (sketchbook story 1)

/// A document of one script layer, "Swirl", reading `scripts/sketch.py` beside it.
fn script_document(dir: &Path) -> PathBuf {
    script_document_sized(dir, [200.0, 100.0])
}

fn script_document_sized(dir: &Path, size: [f64; 2]) -> PathBuf {
    use std::sync::Arc;
    let mut d = rhizome_pom::Document::<oblique_model::Oblique>::new_in(
        Arc::new(oblique_model::Catalogue(vec![])),
        rhizome_pom::MemoryStore::default(),
        rhizome_core::IdSource::sequential(),
    )
    .unwrap();
    d.run("document.set_size", &json!({ "size": size }))
        .unwrap();
    let node = json!({
        "id": "swirl", "type": "pixel", "label": "Swirl", "state": "active", "output": "image",
        "visible": true, "blendMode": "normal", "opacity": 1.0, "modifiers": [],
        "sourcePath": "", "sourceSize": size,
        "generator": {"id": "scr", "kind": "script", "file": "scripts/sketch.py"},
    });
    d.run("layer.add", &json!({"node": node})).unwrap();
    let doc = dir.join("swirl.oblique");
    std::fs::write(&doc, d.tree().serialise()).unwrap();
    doc
}

fn write_script(dir: &Path, body: &str) {
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(dir.join("scripts/sketch.py"), body).unwrap();
}

#[test]
fn a_script_layer_renders_without_asking_and_a_broken_one_exits_1_naming_layer_file_and_line() {
    if handoff::renderer().is_none() {
        return;
    }
    let dir = scratch("script");
    let doc = script_document(&dir);
    write_script(
        &dir,
        "from oblique_sketch import Sketch, Points, Lines, param\nclass S(Sketch):\n    units = param.units(\"px\")\n    line_width = param.line_width(4.0)\n    def generate(self):\n        return Lines.polylines([[[10, 10], [190, 90]]])\n",
    );
    let out = dir.join("out.png");
    // `oblique render` has no trust list: the person named the document on the command line
    let r = render(&doc, &out, &[]);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&out).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (200, 100));
    let dark = buf[..info.buffer_size()]
        .chunks(4)
        .filter(|p| p[0] < 128 && p[1] < 128 && p[2] < 128 && p[3] > 0)
        .count();
    assert!(dark > 100, "the line was drawn ({dark} dark pixels)");

    // a broken script
    write_script(
        &dir,
        "from oblique_sketch import Sketch, Points\nclass S(Sketch):\n    def generate(self):\n        return Points([[cnt, 0]])\n",
    );
    let out = dir.join("broken.png");
    let r = refused(
        &["render", doc.to_str().unwrap(), "-o", out.to_str().unwrap()],
        &doc,
        &out,
        1,
        &["\"Swirl\": sketch.py, line 4: NameError: name 'cnt' is not defined"],
    );
    assert!(!r.stderr.contains("panicked"));
}

// ---------------------------------------------------------------- script shapes (sketchbook shapes, story 1)

const ARCS: &str = r#"from oblique_sketch import Sketch, param, Shapes, Stroke, Geometry, np

class Arcs(Sketch):
    units = param.units("px")
    line_width = param.line_width(4.0)
    count  = param.int(14, min=1, max=100, label="Arcs")
    tint_a = param.colour((0.85, 0.35, 0.55), label="First tint")
    tint_b = param.colour((0.25, 0.55, 0.75), label="Second tint")

    def generate(self):
        rng = self.rng.child("arcs")
        w, h = self.page.size
        n = self.count
        at = rng.uniform((0.2 * w, 0.2 * h), (0.8 * w, 0.8 * h), (n, 2))
        r = rng.uniform(10, 60, n)
        bands = Shapes.rings(at, r, r + rng.uniform(2, 12, n),
                             start=rng.choice([0, 90, 180, 270], n), sweep=180)
        bands["fill"] = np.where(rng.random((n, 1)) < 0.5, self.tint_a, self.tint_b)
        bands["opacity"] = 0.6
        dots = Shapes.circles(at, r * 1.3).outline()
        dots.strokes = [Stroke(width=0.5, dash=(0, 1.5), cap="round")]
        return Geometry(shapes=bands, lines=dots)
"#;

const CHORDS_CONNECT: &str = r#"from oblique_sketch import Sketch, param, Shapes, Lines, Points, Geometry, np

class Chords(Sketch):
    units = param.units("px")
    line_width = param.line_width(4.0)
    count = param.int(5, min=1, max=40, label="Points")

    def generate(self):
        w, h = self.page.size
        rect = Shapes.rect(0.1 * w, 0.1 * h, 0.8 * w, 0.8 * h)
        rng = self.rng.child("chords")
        sides = rect.edges()
        s = rng.integers(0, 4)
        a = sides[sides["side"] == s].along(np.sort(rng.random(self.count)))
        b = sides[sides["side"] == (s + 2) % 4].along(rng.random(self.count))
        chords = Lines.segments(a, b)
        rect["fill_opacity"] = 0
        rect["stroke"] = 0
        return Geometry(shapes=rect, lines=chords, points=Points.concat([a, b]))
"#;

const SHEET: &str = r#"from oblique_sketch import Sketch, param, Shapes, Stroke, Geometry, np

class Sheet(Sketch):
    units = param.units("px")
    line_width = param.line_width(4.0)
    def generate(self):
        w, h = self.page.size
        cx, cy = w * np.array([1, 3, 5]) / 6, h * np.array([1, 3]) / 4
        c = lambda i, j: [[cx[i], cy[j]]]
        r = 0.13 * w
        parts = [
            Shapes.rect(cx[0] - r, cy[0] - 0.8 * r, 2 * r, 1.6 * r),
            Shapes.circles(c(1, 0), r),
            Shapes.regular(c(2, 0), r, 6),
            Shapes.wedges(c(0, 1), r, 30, 270),
            Shapes.rings(c(1, 1), 0.5 * r, r),
            Shapes.polygon(np.array([cx[2], cy[1]]) + r * np.array([[-1, 0.8], [-0.3, -0.2], [0, -1], [0.3, -0.2], [1, 0.8], [0, 0.4]])),
        ]
        s = Shapes.concat(parts)
        s["fill"] = np.array([[0.9, 0.4, 0.3], [0.3, 0.6, 0.9], [0.4, 0.8, 0.5], [0.95, 0.75, 0.2], [0.6, 0.4, 0.8], [0.2, 0.7, 0.7]])
        s["stroke_colour"] = np.zeros((6, 3))
        s.strokes = [Stroke(width=3), Stroke(width=2, dash=(6, 4)), Stroke(width=3, dash=(0, 7), cap="round"),
                     Stroke(width=5, join="bevel"), Stroke(width=1)]
        s["stroke"] = [0, 1, 2, 4, 3, -1]
        s["fill_opacity"] = [1, 1, 0.5, 1, 0, 1]
        s["opacity"] = [1, 1, 1, 0.6, 1, 0.8]
        return s
"#;

const LINES_SHEET: &str = r#"from oblique_sketch import Sketch, param, Shapes, Lines, Points, Geometry, falloff, vec, np

class LinesSheet(Sketch):
    units = param.units("px")
    line_width = param.line_width(4.0)
    def generate(self):
        w, h = self.page.size
        discs = Shapes.circles([[0.3 * w, 0.55 * h], [0.7 * w, 0.52 * h]], [0.2 * h, 0.17 * h])
        discs["fill"] = np.array([[0.93, 0.88, 0.78], [0.78, 0.88, 0.93]])
        # rays fan down from the top edge; extend(to=) runs the ones that point at a disc on to its outline
        n = 22
        top = np.stack([np.linspace(0.06 * w, 0.94 * w, n), np.full(n, 0.06 * h)], 1)
        ang = 270 + np.linspace(-26, 26, n) + self.rng.normal(0, 3, n)
        rays = Lines.segments(top, top + vec.from_angle(ang, 0.07 * h))
        rays = rays.extend(to=discs)
        rays["width"] = 1.4
        rays["colour"] = np.tile([0.15, 0.15, 0.2], (n, 1))
        # a wandering tree: links draws each point to its parent, width and strength fall off with distance to the discs
        m = 40
        x = np.linspace(0.05 * w, 0.95 * w, m)
        y = 0.9 * h + 0.05 * h * np.sin(x / w * 17) + self.rng.normal(0, 0.012 * h, m)
        tree = Points(np.stack([x, y], 1))
        tree["parent"] = np.arange(m) - 1
        near = falloff(np.abs(discs.distance(tree.xy)), 0.35 * h, "smooth")
        tree["width"] = 0.8 + 4.0 * near
        tree["opacity"] = 0.35 + 0.65 * near
        tree["colour"] = np.tile([0.75, 0.2, 0.25], (m, 1))
        web = tree.links()
        # the shortest line from each tree point to the rays
        hit = rays.nearest(tree.xy[::4])
        reach = Lines.segments(tree.xy[::4], hit).trim(0, 0.01 * h)
        reach["width"] = 0.7
        reach["colour"] = np.tile([0.2, 0.45, 0.8], (len(reach), 1))
        return Geometry(shapes=discs, lines={"rays": rays, "web": web, "reach": reach})
"#;

fn render_script(name: &str, size: [f64; 2], script: &str) -> Vec<u8> {
    let dir = scratch(name);
    let doc = script_document_sized(&dir, size);
    write_script(&dir, script);
    let out = dir.join("out.png");
    let r = render(&doc, &out, &[]);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    // `OBLIQUE_SHAPES_OUT=dir` keeps the renders for a look
    if let Some(to) = std::env::var_os("OBLIQUE_SHAPES_OUT") {
        std::fs::create_dir_all(&to).unwrap();
        std::fs::copy(&out, Path::new(&to).join(format!("{name}.png"))).unwrap();
    }
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&out).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (size[0] as u32, size[1] as u32));
    buf[..info.buffer_size()].to_vec()
}

#[test]
fn shapes_cook_headless_arcs_chords_connect_and_one_of_each_maker() {
    if handoff::renderer().is_none() {
        return;
    }
    let count = |buf: &[u8], f: &dyn Fn(&[u8]) -> bool| buf.chunks(4).filter(|p| f(p)).count();
    let arcs = render_script("shapes-arcs", [400.0, 300.0], ARCS);
    assert!(
        count(&arcs, &|p| p[0] as i32 > p[2] as i32 + 40) > 300,
        "pink bands"
    );
    assert!(
        count(&arcs, &|p| p[2] as i32 > p[0] as i32 + 40) > 300,
        "blue bands"
    );
    let chords = render_script("shapes-chords", [400.0, 300.0], CHORDS_CONNECT);
    assert!(
        count(&chords, &|p| p[0] < 128 && p[3] > 0) > 500,
        "outline and chords"
    );
    let sheet = render_script("shapes-sheet", [450.0, 300.0], SHEET);
    for (name, f) in [
        (
            "red rect",
            &(|p: &[u8]| p[0] > 200 && p[1] < 120 && p[2] < 100) as &dyn Fn(&[u8]) -> bool,
        ),
        ("blue circle", &|p| p[2] > 200 && p[0] < 100),
        ("teal polygon", &|p| p[1] > 150 && p[2] > 150 && p[0] < 100),
        ("yellow wedge", &|p| p[0] > 200 && p[1] > 150 && p[2] < 90),
    ] {
        assert!(count(&sheet, f) > 200, "{name}");
    }
}

#[test]
fn lines_cook_headless_sheet_of_links_extend_to_and_falloff() {
    if handoff::renderer().is_none() {
        return;
    }
    let sheet = render_script("lines-sheet", [600.0, 400.0], LINES_SHEET);
    let count = |f: &dyn Fn(&[u8]) -> bool| sheet.chunks(4).filter(|p| f(p)).count();
    assert!(
        count(&|p| p[0] > 150 && p[1] < 100 && p[2] < 100) > 100,
        "red tree"
    );
    assert!(
        count(&|p| p[0] < 80 && p[1] < 80 && p[2] < 100) > 100,
        "dark rays"
    );
    assert!(
        count(&|p| p[0] > 225 && p[1] > 215 && p[2] < 210 && p[2] + 20 < p[0]) > 1000,
        "sand disc"
    );
}

// ---------------------------------------------------------------- cutting and combining (sketchbook shapes, story 3)

const CUTS: &str = r#"from oblique_sketch import Sketch, param, Shapes, Lines, Stroke, Geometry, np


class Cuts(Sketch):
    units = param.units("px")
    line_width = param.line_width(4.0)
    """The page cut again and again into smaller pieces, some lifted, some hatched, one accent."""

    depth    = param.int(6, min=1, max=12, label="Depth")
    again    = param.float(0.8, min=0, max=1, label="How often a piece is cut again")
    smallest = param.length(8, min=1, max=100, label="Smallest piece")
    margin   = param.length(15, min=0, max=60, label="Margin")
    gap      = param.length(0.8, min=0, max=5, label="Gap")
    hatched  = param.float(0.15, min=0, max=1, label="Hatched")
    accent   = param.colour((0.0, 0.68, 0.75), label="Accent")

    def generate(self):
        rng = self.rng.child("cuts")
        w, h = self.page.size
        m = self.margin
        pieces = Shapes.rect(m, m, w - 2 * m, h - 2 * m)

        for _ in range(self.depth):                         # a loop over levels, not over pieces
            n = len(pieces)
            x0, y0, x1, y1 = pieces.bounds().T
            wide = (x1 - x0) > (y1 - y0)
            go = (np.minimum(x1 - x0, y1 - y0) > 2 * self.smallest) & (rng.random(n) < self.again)

            side = np.where(wide, 0, 1)                     # wide pieces are cut top to bottom
            a = pieces.edge_point(side,     rng.uniform(0.3, 0.7, n))
            b = pieces.edge_point(side + 2, rng.uniform(0.3, 0.7, n))
            pieces = pieces.split(Lines.segments(a, b)[go])

        pieces = pieces.inset(self.gap / 2)
        k = len(pieces)
        grey = rng.uniform(0.72, 0.95, k)
        pieces["fill"] = np.stack([grey, grey, grey], axis=1)
        pieces["fill"][rng.integers(k)] = self.accent
        pieces["lift"] = rng.uniform(0, 2, k)
        pieces.strokes = [Stroke(width=0.15)]
        pieces["stroke"] = 0
        pieces["stroke_colour"] = (0.25, 0.25, 0.25)

        stripes = pieces[rng.random(k) < self.hatched].inset(1).hatch(spacing=1.2, angle=45, width=0.12)
        return Geometry(shapes=pieces, lines=stripes)
"#;

const CHORDS: &str = r#"from oblique_sketch import Sketch, param, Shapes, Lines, Points, Geometry, np


class Chords(Sketch):
    units = param.units("px")
    line_width = param.line_width(4.0)
    """A rectangle, points on one side, lines from them across, and the pieces they cut."""

    count = param.int(5, min=1, max=40, label="Points")
    then  = param.choice("cut", ["cut", "connect"], label="Then")

    def generate(self):
        w, h = self.page.size
        rect = Shapes.rect(0.1 * w, 0.1 * h, 0.8 * w, 0.8 * h)
        rng = self.rng.child("chords")

        sides = rect.edges()                                   # 4 lines, with a side column
        s = rng.integers(0, 4)                                 # a random side
        a = sides[sides["side"] == s].along(np.sort(rng.random(self.count)))
        b = sides[sides["side"] == (s + 2) % 4].along(rng.random(self.count))   # the opposite side

        chords = Lines.segments(a, b)                          # a line from each point to its partner
        if self.then == "connect":
            rect["fill_opacity"] = 0                            # outline only, or the rect hides the chords
            rect["stroke"] = 0
            return Geometry(shapes=rect, lines=chords, points=Points.concat([a, b]))

        pieces = rect.split(chords)                            # crossing chords make more pieces
        pieces["fill"] = np.repeat(rng.uniform(0.7, 0.95, (len(pieces), 1)), 3, axis=1)
        return pieces
"#;

const CUTTING_SHEET: &str = r#"from oblique_sketch import Sketch, param, Shapes, Lines, Stroke, Geometry, np


class Sheet(Sketch):
    units = param.units("px")
    line_width = param.line_width(4.0)
    """One cell per call: offset, inset, or, and, minus, and lines clipped to a ring."""

    def generate(self):
        w, h = self.page.size
        r = 0.12 * h
        at = lambda i, j: np.array([(i + 0.5) * w / 3, (j + 0.5) * h / 2])
        pair = lambda c: (Shapes.circles([c - [0.6 * r, 0]], r), Shapes.circles([c + [0.6 * r, 0]], r))
        star = lambda c: Shapes.polygon(c + r * np.array([[-1, 0.8], [-0.3, -0.2], [0, -1], [0.3, -0.2], [1, 0.8], [0, 0.4]]))
        a, b = pair(at(2, 0))
        c, d = pair(at(0, 1))
        e, f = pair(at(1, 1))
        ring = Shapes.rings([at(2, 1)], 0.6 * r, 1.4 * r)
        parts = [star(at(0, 0)).offset(0.15 * r), star(at(1, 0)).inset(0.15 * r), a | b, c & d, e - f, ring]
        s = Shapes.concat(parts)
        s["fill"] = (0.85, 0.85, 0.85)
        s["stroke"] = 0
        s.strokes = [Stroke(width=1.0)]
        y = np.linspace(-1.5 * r, 1.5 * r, 13)
        x, cy = at(2, 1)
        rows = Lines.segments(np.stack([np.full(13, x - 2 * r), cy + y], 1), np.stack([np.full(13, x + 2 * r), cy + y], 1))
        return Geometry(shapes=s, lines=rows.clip(ring))
"#;

#[test]
fn cutting_cooks_headless_cuts_chords_and_one_of_each_call() {
    if handoff::renderer().is_none() {
        return;
    }
    let count = |buf: &[u8], f: &dyn Fn(&[u8]) -> bool| buf.chunks(4).filter(|p| f(p)).count();
    let grey = |p: &[u8]| p[0] == p[1] && p[1] == p[2] && (170..250).contains(&p[0]);

    let cuts = render_script("cutting-cuts", [200.0, 200.0], CUTS);
    // the pieces fill most of the 170 square inside the margin, one of them in the accent
    assert!(count(&cuts, &grey) > 15_000, "grey pieces");
    assert!(
        count(&cuts, &|p| p[0] < 60 && p[1] > 140 && p[2] > 150) > 30,
        "accent piece"
    );
    let again = render_script("cutting-cuts-again", [200.0, 200.0], CUTS);
    assert!(cuts == again, "the same pieces on every run");

    // the pieces of a cut rectangle cover it: 320 by 240
    let chords = render_script("cutting-chords", [400.0, 300.0], CHORDS);
    assert!(count(&chords, &grey) > 70_000, "pieces of the rectangle");
    let mut greys: Vec<u8> = chords.chunks(4).filter(|p| grey(p)).map(|p| p[0]).collect();
    greys.sort_unstable();
    greys.dedup();
    assert!(greys.len() >= 6, "five chords make at least six pieces");

    let sheet = render_script("cutting-sheet", [600.0, 400.0], CUTTING_SHEET);
    for i in 0..6 {
        let (x0, y0) = (i % 3 * 200, i / 3 * 200);
        let cell: Vec<u8> = (y0..y0 + 200)
            .flat_map(|y| &sheet[(y * 600 + x0) * 4..(y * 600 + x0 + 200) * 4])
            .copied()
            .collect();
        assert!(count(&cell, &grey) > 300, "cell {i}");
    }
}
