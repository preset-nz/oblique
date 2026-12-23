//! A script layer's sprites and palette (sketchbook story 2): what is read from the document, what
//! only redraws, what the scheduler is told a script layer reads, and a missing file. Against a
//! fake sidecar that answers `script.run` with a hand-built frame; the last test runs a real
//! script through the real worker.

mod common;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use oblique_cook::scene::{
    read_scene, Generator, Kind, Layer, Modifier, Scene, ScriptSource, SpriteSource,
    DEFAULT_PALETTE,
};
use oblique_cook::sidecar::SidecarLink;
use oblique_cook::{Caches, Cancel, CookError, Cooker, Level};
use oblique_model::{Catalogue, Oblique, Rgba8};
use rhizome_core::{IdSource, NodeId};
use rhizome_pom::{Document, MemoryStore};
use serde_json::{json, Value};

struct Fake {
    runs: Rc<RefCell<Vec<Value>>>,
    declares: Rc<RefCell<Value>>,
}

/// A run reply's `controls` for a script declaring this palette default, or none, and the sprite
/// list or not.
fn declaring(palette: Option<&[(f64, [f64; 3])]>, sprites: bool) -> Value {
    json!({"units": "px", "ink": null, "line_width": null, "palette": palette, "sprites": sprites})
}

fn f32_bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn u32_bytes(v: &[u32]) -> Vec<u8> {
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
        if header["op"] == "cook" {
            // a modifier hands the page back unchanged
            let n = header["width"].as_u64().unwrap() as usize
                * header["height"].as_u64().unwrap() as usize
                * 4;
            return Ok((json!({"ok": true}), _payload[..n].to_vec()));
        }
        self.runs.borrow_mut().push(header);
        // three specks across the middle: sprites 4 (the layer), 4 and 5 (the file), by value
        let xy = f32_bytes(&[12.0, 16.0, 32.0, 16.0, 52.0, 16.0]);
        let size = f32_bytes(&[10.0, 10.0, 10.0]);
        let sprite = u32_bytes(&[4, 4, 5]);
        let value = f32_bytes(&[0.0, 0.5, 1.0]);
        let col = |name: &str, dtype: &str, shape: Value, off: usize, bytes: usize| json!({"name": name, "dtype": dtype, "shape": shape, "offset": off, "bytes": bytes});
        let (a, b, c) = (
            xy.len(),
            xy.len() + size.len(),
            xy.len() + size.len() + sprite.len(),
        );
        let reply = json!({"ok": true, "log": [], "warnings": 0, "imports": [],
        "controls": *self.declares.borrow(),
        "sets": [{"kind": "points", "name": "specks", "count": 3, "columns": [
            col("xy", "f32", json!([3, 2]), 0, xy.len()),
            col("size", "f32", json!([3]), a, size.len()),
            col("sprite", "u32", json!([3]), b, sprite.len()),
            col("value", "f32", json!([3]), c, value.len()),
        ]}]});
        Ok((reply, [xy, size, sprite, value].concat()))
    }
}

struct Rig {
    cooker: Cooker,
    caches: Caches,
    runs: Rc<RefCell<Vec<Value>>>,
    /// The `controls` the next run's reply carries: both declared, until a test says otherwise.
    declares: Rc<RefCell<Value>>,
    dir: PathBuf,
    /// The sprite layer is cooked again (as the scheduler does after a repaint), not every time.
    repainted: bool,
}

fn rig(name: &str) -> Rig {
    let runs = Rc::new(RefCell::new(vec![]));
    let declares = Rc::new(RefCell::new(declaring(Some(&DEFAULT_PALETTE), true)));
    let dir = common::scratch(&format!("script-sprites-{name}"));
    std::fs::write(dir.join("swirl.py"), "# a script\n").unwrap();
    // the layer sprite, and the file sprite
    common::write_png(&dir.join("mark.png"), &common::picture(8, 8));
    common::write_png(&dir.join("extra.png"), &common::picture(6, 6));
    Rig {
        cooker: Cooker::over(Fake {
            runs: Rc::clone(&runs),
            declares: Rc::clone(&declares),
        })
        .unwrap(),
        caches: Caches::default(),
        runs,
        declares,
        dir,
        repainted: true,
    }
}

fn pixel(
    id: &str,
    source: &str,
    size: [f64; 2],
    reads: &[&str],
    gen: Option<ScriptSource>,
) -> Layer {
    Layer {
        id: id.into(),
        node: NodeId::from_u128(0),
        label: id.into(),
        kind: Kind::Pixel {
            source: source.into(),
            source_size: size,
            generator: gen.map(Generator::Script),
        },
        visible: true,
        locked: false,
        transform: None,
        modifiers: vec![],
        reads: reads.iter().map(|s| s.to_string()).collect(),
    }
}

fn script(sprites: Vec<SpriteSource>) -> ScriptSource {
    ScriptSource {
        id: "scr".into(),
        file: "swirl.py".into(),
        params: json!([]),
        seed: Some(0),
        units: Some("px".into()),
        colour: Some([0.0, 0.0, 0.0, 1.0]),
        line_width: Some(1.0),
        palette: Some(DEFAULT_PALETTE.to_vec()),
        sprites,
    }
}

/// `mark` (a picture, the layer sprite) under `art` (a script layer using `mark` and a file).
fn scene(mark_size: f64, palette: Vec<(f64, [f64; 3])>, file: &str) -> Scene {
    let mut s = script(vec![
        SpriteSource::Layer {
            id: "mark".into(),
            name: "Mark".into(),
        },
        SpriteSource::File {
            path: file.into(),
            name: "extra".into(),
        },
    ]);
    s.palette = Some(palette);
    Scene {
        document_size: [64.0, 32.0],
        background: None,
        layers: vec![
            pixel("mark", "mark.png", [mark_size, mark_size], &[], None),
            pixel("art", "", [64.0, 32.0], &["mark"], Some(s)),
        ],
    }
}

fn warm() -> Vec<(f64, [f64; 3])> {
    vec![(0.0, [1.0, 0.0, 0.0]), (1.0, [0.0, 0.0, 1.0])]
}

impl Rig {
    /// The sprite layer first, as the scheduler cooks it, then the script layer.
    fn cook(&mut self, scene: &Scene, level: Level) -> Vec<u8> {
        let project = self.dir.join("doc.oblique");
        for id in ["mark", "art"] {
            if id == "mark" && !self.repainted && self.caches.raster("mark", level).is_some() {
                continue;
            }
            let layer = scene.layer(id).unwrap();
            let done = self
                .cooker
                .cook_layer(&mut self.caches, scene, layer, level, Some(&project), true)
                .unwrap();
            if id == "art" {
                return done.placed.bitmap.data.clone();
            }
        }
        unreachable!()
    }
}

fn drawn(bytes: &[u8]) -> usize {
    bytes.chunks(4).filter(|p| p[3] > 0).count()
}

#[test]
fn a_script_layer_draws_its_sprites_and_working_twice_gives_identical_bytes() {
    let mut r = rig("draws");
    let s = scene(8.0, DEFAULT_PALETTE.to_vec(), "extra.png");
    let a = r.cook(&s, Level::Working);
    r.repainted = false;
    assert!(drawn(&a) > 90, "three sprites drew {}", drawn(&a));
    let b = r.cook(&s, Level::Working);
    assert_eq!(a, b);
    assert_eq!(r.cooker.script_runs(), 1);
    assert_eq!(r.cooker.sprites_decoded(), 2, "one per sprite, once");
}

#[test]
fn a_palette_edit_redraws_without_running_the_script_or_making_a_sprite() {
    let mut r = rig("palette");
    let a = r.cook(
        &scene(8.0, DEFAULT_PALETTE.to_vec(), "extra.png"),
        Level::Working,
    );
    r.repainted = false;
    let b = r.cook(&scene(8.0, warm(), "extra.png"), Level::Working);
    assert_ne!(a, b, "the colours changed");
    assert_eq!(r.cooker.script_runs(), 1);
    assert_eq!(r.runs.borrow().len(), 1);
    assert_eq!(r.cooker.sprites_decoded(), 2);
}

#[test]
fn repainting_the_sprite_layer_redraws_the_script_layer_and_runs_nothing() {
    let mut r = rig("repaint");
    let a = r.cook(&scene(8.0, warm(), "extra.png"), Level::Working);
    r.repainted = true;
    // the layer is repainted: a different picture at a different size
    common::write_png(&r.dir.join("mark.png"), &common::picture(10, 10));
    let b = r.cook(&scene(10.0, warm(), "extra.png"), Level::Working);
    assert_ne!(a, b);
    assert_eq!(r.cooker.script_runs(), 1);
    assert_eq!(
        r.cooker.sprites_decoded(),
        3,
        "the layer's sprite again, and the file's kept"
    );
}

#[test]
fn a_modifier_change_above_a_script_layer_reuses_its_drawn_page() {
    let mut r = rig("modifier");
    let with = |k: i64| {
        let mut s = scene(8.0, warm(), "extra.png");
        s.layers[1].modifiers.push(Modifier {
            id: "m".into(),
            op: "mix".into(),
            enabled: true,
            params: vec![("k".into(), json!(k))],
            mask: None,
            driver: None,
        });
        s
    };
    r.cook(&with(1), Level::Working);
    r.repainted = false;
    r.cook(&with(2), Level::Working);
    assert_eq!(r.cooker.script_runs(), 1);
    assert_eq!(
        r.cooker.script_draws_reused(),
        1,
        "the page wasn't drawn again"
    );
    // a palette edit still draws
    let mut s = with(2);
    if let Kind::Pixel {
        generator: Some(Generator::Script(g)),
        ..
    } = &mut s.layers[1].kind
    {
        g.palette = Some(DEFAULT_PALETTE.to_vec());
    }
    r.cook(&s, Level::Working);
    assert_eq!(r.cooker.script_draws_reused(), 1);
}

#[test]
fn a_file_sprite_swapped_in_place_redraws() {
    let mut r = rig("swap");
    let s = scene(8.0, warm(), "extra.png");
    let a = r.cook(&s, Level::Working);
    r.repainted = false;
    common::write_png(&r.dir.join("extra.png"), &common::picture(9, 9));
    let b = r.cook(&s, Level::Working);
    assert_ne!(a, b);
    assert_eq!(r.cooker.script_runs(), 1);
    assert_eq!(r.cooker.sprites_decoded(), 3);
}

#[test]
fn a_missing_file_sprite_warns_and_the_layer_is_still_drawn() {
    let mut r = rig("gone");
    let bytes = r.cook(&scene(8.0, warm(), "nothing.png"), Level::Working);
    assert!(drawn(&bytes) > 50, "the other sprites drew");
    let (log, warnings) = r.caches.script_said("art").unwrap();
    assert_eq!(warnings, 1);
    assert!(
        log.iter()
            .any(|(l, t)| l == "warn" && t == "sprite 'extra' is missing"),
        "{log:?}"
    );
    // mended, the warning goes
    r.cook(&scene(8.0, warm(), "extra.png"), Level::Working);
    assert_eq!(r.caches.script_said("art").unwrap().1, 0);
}

#[test]
fn draft_and_working_are_separate_frames_and_a_level_change_runs_nothing() {
    let mut r = rig("levels");
    let s = scene(8.0, warm(), "extra.png");
    let w = r.cook(&s, Level::Working);
    r.repainted = false;
    let d = r.cook(&s, Level::Draft);
    assert!(d.len() < w.len());
    assert_eq!(r.cook(&s, Level::Working), w, "the full frame is the same");
    assert_eq!(r.cooker.script_runs(), 1);
}

#[test]
fn a_cycle_in_a_hand_edited_document_does_not_hang_the_cook() {
    let mut r = rig("cycle");
    // `mark` is hand-edited to read `art`, which reads `mark`
    let mut s = scene(8.0, warm(), "extra.png");
    s.layers[0].reads = vec!["art".into()];
    let mut seen = 0;
    let cooked = r
        .cooker
        .cook_scene(
            &s,
            Some(&r.dir.join("doc.oblique")),
            Level::Working,
            &mut |_| seen += 1,
        )
        .unwrap();
    assert_eq!(cooked.layers.len(), 2);
}

fn doc_with_sprites() -> Document<Oblique> {
    let mut d = Document::<Oblique>::new_in(
        std::sync::Arc::new(Catalogue(vec![])),
        MemoryStore::default(),
        IdSource::sequential(),
    )
    .unwrap();
    d.run("document.set_size", &json!({"size": [64.0, 32.0]}))
        .unwrap();
    d.run(
        "layer.add",
        &json!({"node": common::pixel_layer("mark", "mark.png", [8.0, 8.0])}),
    )
    .unwrap();
    let art = common::with(
        common::pixel_layer("art", "", [64.0, 32.0]),
        "generator",
        json!({"id": "scr", "kind": "script", "file": "swirl.py", "seed": 0}),
    );
    d.run("layer.add", &json!({"node": art})).unwrap();
    d
}

#[test]
fn the_scene_reads_the_sprite_set_the_palette_and_what_the_layer_reads() {
    let mut d = doc_with_sprites();
    d.run(
        "layer.add_sprite",
        &json!({"at": "/layers/art", "layer": "/layers/mark"}),
    )
    .unwrap();
    d.run(
        "layer.add_sprite",
        &json!({"at": "/layers/art", "file": "marks/b.png"}),
    )
    .unwrap();
    d.run(
        "values.set",
        &json!({"changes": [{"at": "/layers/art/scr", "key": "palette",
            "value": [{"at": 0.0, "colour": [1.0, 0.0, 0.0, 1.0]},
                      {"at": 1.0, "colour": [0.0, 0.0, 1.0, 1.0]}]}]}),
    )
    .unwrap();
    let scene = read_scene(d.tree()).unwrap();
    let art = scene.layer("art").unwrap();
    let Kind::Pixel {
        generator: Some(Generator::Script(s)),
        ..
    } = &art.kind
    else {
        panic!("a script layer");
    };
    assert_eq!(
        s.sprites,
        [
            SpriteSource::Layer {
                id: "mark".into(),
                name: "mark".into()
            },
            SpriteSource::File {
                path: "marks/b.png".into(),
                name: "b.png".into()
            }
        ]
    );
    assert_eq!(s.palette, Some(warm()));
    // the scheduler's one list: the sprite layer, so it is cooked first
    assert_eq!(art.reads, ["mark"]);
    assert!(scene.layer("mark").unwrap().reads.is_empty());
}

#[test]
fn undeclared_sprites_draw_as_dots_and_warn_nothing() {
    let mut r = rig("undeclared");
    let gone = scene(8.0, warm(), "nothing.png");
    r.cook(&gone, Level::Working);
    r.repainted = false;
    assert_eq!(r.caches.script_said("art").unwrap().1, 1);
    // the declaration is taken out of the file: it runs again, and the set isn't read
    std::fs::write(r.dir.join("swirl.py"), "# no sprites\n").unwrap();
    *r.declares.borrow_mut() = declaring(Some(&DEFAULT_PALETTE), false);
    let kept = r.cook(&gone, Level::Working);
    assert_eq!(r.caches.script_said("art").unwrap().1, 0, "no warning");
    assert!(drawn(&kept) > 50, "the specks are dots");
    // the same picture as a layer with no sprites of its own
    let mut bare = gone.clone();
    if let Kind::Pixel {
        generator: Some(Generator::Script(g)),
        ..
    } = &mut bare.layers[1].kind
    {
        g.sprites = vec![];
    }
    assert_eq!(r.cook(&bare, Level::Working), kept);
    assert_eq!(r.cooker.script_runs(), 2);
    assert_eq!(
        r.cooker.sprites_decoded(),
        1,
        "the layer's, the first time only"
    );
    // declared again, the set is where it was
    std::fs::write(r.dir.join("swirl.py"), "# sprites\n").unwrap();
    *r.declares.borrow_mut() = declaring(Some(&DEFAULT_PALETTE), true);
    assert_ne!(r.cook(&gone, Level::Working), kept);
    assert_eq!(r.caches.script_said("art").unwrap().1, 1);
}

#[test]
fn a_declared_palette_applies_until_one_is_stored() {
    let mut r = rig("declared");
    let unset = {
        let mut s = scene(8.0, warm(), "extra.png");
        if let Kind::Pixel {
            generator: Some(Generator::Script(g)),
            ..
        } = &mut s.layers[1].kind
        {
            g.palette = None;
        }
        s
    };
    let black_to_white = scene(8.0, DEFAULT_PALETTE.to_vec(), "extra.png");
    let stored_warm = scene(8.0, warm(), "extra.png");

    *r.declares.borrow_mut() = declaring(Some(&warm()), true);
    let declared = r.cook(&unset, Level::Working);
    r.repainted = false;
    assert_eq!(r.cook(&stored_warm, Level::Working), declared);
    assert_ne!(
        r.cook(&black_to_white, Level::Working),
        declared,
        "a stored palette wins over the declared default"
    );
    assert_eq!(r.cooker.script_runs(), 1);

    // no `param.palette`: black to white, and the stored one is ignored
    std::fs::write(r.dir.join("swirl.py"), "# no palette\n").unwrap();
    *r.declares.borrow_mut() = declaring(None, true);
    let ignored = r.cook(&stored_warm, Level::Working);
    assert_eq!(r.cook(&black_to_white, Level::Working), ignored);
    assert_eq!(r.cook(&unset, Level::Working), ignored);
    assert_ne!(ignored, declared);
}

#[test]
fn a_script_made_before_palettes_reads_black_to_white() {
    let d = doc_with_sprites();
    // an older document has no palette stored: the scene says none, and the cook picks
    let scene = read_scene(d.tree()).unwrap();
    let Kind::Pixel {
        generator: Some(Generator::Script(s)),
        ..
    } = &scene.layer("art").unwrap().kind
    else {
        panic!()
    };
    assert_eq!(s.palette, None);
    let mut r = rig("before-palettes");
    let mut unset = self::scene(8.0, warm(), "extra.png");
    if let Kind::Pixel {
        generator: Some(Generator::Script(g)),
        ..
    } = &mut unset.layers[1].kind
    {
        g.palette = None;
    }
    let a = r.cook(&unset, Level::Working);
    r.repainted = false;
    let stored = self::scene(8.0, DEFAULT_PALETTE.to_vec(), "extra.png");
    assert_eq!(r.cook(&stored, Level::Working), a);
}

#[test]
fn the_sprites_script_cooks_through_the_real_workers_and_renders_the_same_twice() {
    let dir = common::scratch("script-sprites-real");
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/script/sprites.py"
        ),
        dir.join("sprites.py"),
    )
    .unwrap();
    common::write_png(&dir.join("mark.png"), &common::picture(16, 16));
    common::write_png(&dir.join("extra.png"), &common::picture(12, 12));
    let mut s = script(vec![
        SpriteSource::Layer {
            id: "mark".into(),
            name: "Mark".into(),
        },
        SpriteSource::File {
            path: "extra.png".into(),
            name: "extra".into(),
        },
    ]);
    s.file = "sprites.py".into();
    s.palette = Some(warm());
    let scene = Scene {
        document_size: [200.0, 100.0],
        background: None,
        layers: vec![
            pixel("mark", "mark.png", [16.0, 16.0], &[], None),
            pixel("art", "", [200.0, 100.0], &["mark"], Some(s)),
        ],
    };
    let project = dir.join("doc.oblique");
    let render = |level| {
        let mut cooker = common::cooker();
        let mut caches = Caches::default();
        let mut out = vec![];
        for id in ["mark", "art"] {
            let layer = scene.layer(id).unwrap();
            let done = cooker
                .cook_layer(&mut caches, &scene, layer, level, Some(&project), true)
                .unwrap();
            out = done.placed.bitmap.data.clone();
        }
        out
    };
    let a = render(Level::Working);
    assert!(drawn(&a) > 500, "the specks drew {}", drawn(&a));
    assert_eq!(a, render(Level::Working), "twice gives the same bytes");
    let _ = Rgba8 {
        width: 0,
        height: 0,
        data: vec![],
    };
}
