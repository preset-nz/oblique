//! The cook on small documents with known answers, through the real sidecar (uv; CI has it):
//! what is sent for a level, what comes back, and the failures that name their layer. Parity with
//! today's cook, on real documents, is `tests/parity.rs`.

mod common;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use common::*;
use oblique_cook::scene::read_scene;
use oblique_cook::sidecar::{Launch, Sidecar};
use oblique_cook::{
    js_json, resolve_source_path, CookError, Cooker, Level, Override, SourceFailure,
};
use oblique_model::{enabled_drivers_in, Catalogue, Op, OpDriver, OpParam};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Every request a cooker sends from now on, headers as sent (less `id`).
fn record(cooker: &mut Cooker) -> Rc<RefCell<Vec<Value>>> {
    let sent = Rc::new(RefCell::new(vec![]));
    let log = Rc::clone(&sent);
    cooker.set_tap(Some(Box::new(move |t| {
        log.borrow_mut().push(t.header.clone())
    })));
    sent
}

/// The catalogue the documents here are built with: a stand-in for the sidecar's, so the stored
/// params are exactly the ones a test names. Reading the real one is the cooker's own.
fn blur_and_invert() -> Catalogue {
    let blur = Op {
        name: "gaussian_blur".into(),
        label: None,
        description: None,
        category: None,
        params: vec![OpParam {
            name: "radius".into(),
            label: None,
            description: None,
            kind: "float".into(),
            default: json!(4.0),
            min: Some(0.0),
            max: Some(100.0),
            choices: vec![],
            choice_labels: Default::default(),
            scale: Some("spatial".into()),
            hard_max: false,
        }],
        drivers: vec![OpDriver {
            kind: "radius".into(),
            label: None,
            description: None,
        }],
        backend: "python".into(),
        histogram: false,
    };
    let invert = Op {
        drivers: vec![],
        name: "invert".into(),
        params: vec![],
        ..blur.clone()
    };
    Catalogue(vec![blur, invert])
}

fn open_and_cook(
    cooker: &mut Cooker,
    path: &Path,
    overrides: &[Override],
    level: Level,
) -> Result<oblique_cook::Cooked, CookError> {
    let doc = cooker.open(path, overrides)?;
    cooker.cook(doc.tree(), Some(path), level)
}

/// A page with one 16 x 16 picture and a stack on it.
fn one_picture(name: &str, modifiers: Value) -> std::path::PathBuf {
    let dir = scratch(name);
    write_png(&dir.join("pic.png"), &picture(16, 16));
    let layer = with(
        pixel_layer("pic", "pic.png", [16.0, 16.0]),
        "modifiers",
        modifiers,
    );
    let text = document(blur_and_invert(), [16.0, 16.0], &[layer], &[]);
    let path = dir.join(format!("{name}.oblique"));
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn a_blurred_picture_is_what_the_sidecar_makes_of_it_and_its_radius_scales_with_the_level() {
    let path = one_picture(
        "blurred",
        json!([modifier("b", "gaussian_blur", true, json!({"radius": 2.0}))]),
    );
    let mut cooker = cooker();
    let sent = record(&mut cooker);

    let baked = open_and_cook(&mut cooker, &path, &[], Level::Baked).unwrap();
    assert_eq!(baked.layers.len(), 1);
    let layer = &baked.layers[0];
    assert_eq!((layer.id.as_str(), layer.level), ("pic", Level::Baked));
    assert!(layer.rect.is_none(), "a pixel layer spans its source size");
    assert_eq!((layer.bitmap.width, layer.bitmap.height), (16, 16));

    // the same request by hand
    let mut sidecar = Sidecar::spawn(&Launch::locate().unwrap()).unwrap();
    let (_, expected) = sidecar
        .request(
            json!({"op": "cook", "width": 16, "height": 16,
                   "modifiers": [{"type": "gaussian_blur", "params": {"radius": 2}}]}),
            &picture(16, 16).data,
            Duration::from_secs(30),
            None,
        )
        .unwrap();
    assert_eq!(layer.bitmap.data, expected);
    assert_ne!(
        layer.bitmap.data,
        picture(16, 16).data,
        "the blur did something"
    );

    // at WORKING the picture is half size and the spatial radius is halved
    let working = open_and_cook(&mut cooker, &path, &[], Level::Working).unwrap();
    assert_eq!(
        (
            working.layers[0].bitmap.width,
            working.layers[0].bitmap.height
        ),
        (8, 8)
    );
    let sent = sent.borrow();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        js_json(&sent[0]["modifiers"][0]["params"]),
        json!({"radius": 2})
    );
    assert_eq!(
        js_json(&sent[1]["modifiers"][0]["params"]),
        json!({"radius": 1})
    );
    assert_eq!(
        (sent[1]["width"].clone(), sent[1]["height"].clone()),
        (json!(8), json!(8))
    );
    assert!(sent[0].get("masks").is_none() && sent[0].get("drivers").is_none());
    assert_eq!(cooker.sidecar_calls(), 2);
}

#[test]
fn a_disabled_modifier_is_not_sent_and_a_layer_with_none_sends_nothing() {
    let path = one_picture(
        "disabled",
        json!([
            modifier("a", "invert", true, json!({})),
            modifier("b", "gaussian_blur", false, json!({"radius": 3.0})),
            modifier("c", "invert", true, json!({})),
        ]),
    );
    let mut cooker = cooker();
    let sent = record(&mut cooker);
    let cooked = open_and_cook(&mut cooker, &path, &[], Level::Baked).unwrap();
    let sent = sent.borrow();
    assert_eq!(sent.len(), 1, "one run, one request");
    let types: Vec<_> = sent[0]["modifiers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["type"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(types, ["invert", "invert"]);
    // two inverts are the identity
    assert_eq!(cooked.layers[0].bitmap.data, picture(16, 16).data);

    let bare = one_picture("bare", json!([]));
    let mut other = common::cooker();
    let none = record(&mut other);
    let cooked = open_and_cook(&mut other, &bare, &[], Level::Baked).unwrap();
    assert!(none.borrow().is_empty());
    assert_eq!(cooked.layers[0].bitmap.data, picture(16, 16).data);
}

#[test]
fn an_override_changes_the_copy_in_memory_as_one_batch_and_the_file_stays_as_it_was() {
    let path = one_picture(
        "override",
        json!([modifier("b", "gaussian_blur", true, json!({"radius": 2.0}))]),
    );
    let before = std::fs::read_to_string(&path).unwrap();
    let mut cooker = common::cooker();
    let sent = record(&mut cooker);
    let set = |at: &str, key: &str, value: Value| Override {
        at: at.into(),
        key: key.into(),
        value,
    };
    open_and_cook(
        &mut cooker,
        &path,
        &[set("/layers/pic/b", "params.radius", json!(6))],
        Level::Baked,
    )
    .unwrap();
    assert_eq!(
        js_json(&sent.borrow()[0]["modifiers"][0]["params"]),
        json!({"radius": 6})
    );

    // a batch with one bad change applies none of it
    let bad = [
        set("/layers/pic/b", "params.radius", json!(9)),
        set("/layers/pic/b", "params.nothing", json!(1)),
    ];
    let refused = cooker.open(&path, &bad).err().expect("refused");
    assert!(matches!(refused, CookError::Override(_)), "{refused}");
    // a layer hidden by an override is not cooked
    let cooked = open_and_cook(
        &mut cooker,
        &path,
        &[set("/layers/pic", "visible", json!(false))],
        Level::Baked,
    )
    .unwrap();
    assert!(cooked.layers.is_empty());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        before,
        "never written"
    );
}

#[test]
fn a_missing_source_names_the_layer_and_the_path() {
    let dir = scratch("missing");
    let layer = pixel_layer("gone", "not-there.png", [8.0, 8.0]);
    let path = dir.join("missing.oblique");
    std::fs::write(
        &path,
        document(blur_and_invert(), [8.0, 8.0], &[layer], &[]),
    )
    .unwrap();
    let mut cooker = cooker();
    let err = open_and_cook(&mut cooker, &path, &[], Level::Baked)
        .err()
        .unwrap();
    let text = err.to_string();
    assert!(text.starts_with("\"gone\": "), "{text}");
    assert!(text.ends_with("not-there.png not found"), "{text}");
    assert!(matches!(
        err,
        CookError::Source {
            reason: SourceFailure::NotFound,
            ..
        }
    ));
}

#[test]
fn a_picture_that_cant_be_decoded_names_the_layer_and_says_why() {
    let dir = scratch("undecodable");
    std::fs::write(dir.join("bad.png"), b"definitely not a picture").unwrap();
    let layer = pixel_layer("bad", "bad.png", [8.0, 8.0]);
    let path = dir.join("undecodable.oblique");
    std::fs::write(
        &path,
        document(blur_and_invert(), [8.0, 8.0], &[layer], &[]),
    )
    .unwrap();
    let mut cooker = cooker();
    let text = open_and_cook(&mut cooker, &path, &[], Level::Baked)
        .err()
        .unwrap()
        .to_string();
    assert!(text.starts_with("\"bad\": "), "{text}");
    assert!(text.contains("not a PNG or JPEG"), "{text}");
}

#[test]
fn a_layer_of_a_kind_that_needs_the_app_is_refused_by_name() {
    let dir = scratch("mesh");
    write_png(&dir.join("pic.png"), &picture(8, 8));
    let layer = pixel_layer("thing", "pic.png", [8.0, 8.0]);
    let text = document(blur_and_invert(), [8.0, 8.0], &[layer], &[]);
    // a document from elsewhere with a layer kind this build doesn't have
    let text = text.replace("\"type\": \"pixel\"", "\"type\": \"mesh\"");
    let path = dir.join("mesh.oblique");
    std::fs::write(&path, text).unwrap();
    let mut cooker = cooker();
    let err = open_and_cook(&mut cooker, &path, &[], Level::Baked)
        .err()
        .unwrap();
    assert_eq!(
        err.to_string(),
        "layer \"thing\" (thing) is a mesh, which can't be cooked without the app"
    );
}

#[test]
fn an_op_of_the_rust_backend_fails_naming_the_layer_and_the_op() {
    let dir = scratch("rust-op");
    write_png(&dir.join("pic.png"), &picture(8, 8));
    let mut native = blur_and_invert().0.remove(1);
    native.name = "native_thing".into();
    native.backend = "rust".into();
    let layer = with(
        pixel_layer("pic", "pic.png", [8.0, 8.0]),
        "modifiers",
        json!([modifier("m", "native_thing", true, json!({}))]),
    );
    let path = dir.join("rust-op.oblique");
    std::fs::write(
        &path,
        document(Catalogue(vec![native.clone()]), [8.0, 8.0], &[layer], &[]),
    )
    .unwrap();
    // no sidecar op reports `rust`: the catalogue is the seam
    let mut cooker = cooker().with_catalogue(Catalogue(vec![native]));
    let err = open_and_cook(&mut cooker, &path, &[], Level::Baked)
        .err()
        .unwrap();
    assert_eq!(
        err.to_string(),
        "\"pic\": rust op backend not yet implemented (native_thing)"
    );
    assert_eq!(cooker.sidecar_calls(), 0);
}

#[test]
fn the_sidecars_own_refusal_comes_back_naming_the_layer() {
    let dir = scratch("unknown-op");
    write_png(&dir.join("pic.png"), &picture(8, 8));
    let layer = with(
        pixel_layer("pic", "pic.png", [8.0, 8.0]),
        "modifiers",
        json!([modifier("m", "no_such_op", true, json!({}))]),
    );
    // the stand-in catalogue knows it, the sidecar doesn't
    let mut ghost = blur_and_invert().0.remove(1);
    ghost.name = "no_such_op".into();
    let path = dir.join("unknown-op.oblique");
    std::fs::write(
        &path,
        document(Catalogue(vec![ghost.clone()]), [8.0, 8.0], &[layer], &[]),
    )
    .unwrap();
    let mut cooker = cooker().with_catalogue(Catalogue(vec![ghost]));
    let text = open_and_cook(&mut cooker, &path, &[], Level::Baked)
        .err()
        .unwrap()
        .to_string();
    assert!(text.starts_with("\"pic\": "), "{text}");
    assert!(text.contains("no_such_op"), "{text}");
}

fn text_layer(font: Value) -> Value {
    json!({
        "id": "words", "type": "text", "label": "Words", "state": "active", "output": "image",
        "visible": true, "blendMode": "normal", "opacity": 1.0, "modifiers": [],
        "content": "Hamburgefonstiv", "font": font, "fontSize": 40.0, "tracking": 0.0,
        "kerning": 100.0, "lineHeight": 1.2, "align": "left", "fill": "#ffffff", "stroke": null,
        "position": {"x": 8.0, "y": 60.0},
    })
}

#[test]
fn text_in_a_font_that_isnt_installed_is_shaped_with_the_substitute_the_app_picks() {
    let faces = oblique_text::catalogue();
    if faces.is_empty() {
        eprintln!("skipped: this machine has no fonts to substitute with");
        return;
    }
    let missing = oblique_text::FontRef {
        family: "Nonexistent Sans".into(),
        style: "Regular".into(),
        postscript_name: "NonexistentSans-Regular".into(),
        weight: 400,
        italic: false,
        category: "sans".into(),
    };
    assert!(!faces
        .iter()
        .any(|f| f.postscript_name == missing.postscript_name));
    let picked = oblique_text::effective_font(&missing, faces);
    assert_ne!(picked.postscript_name, missing.postscript_name);

    let font = |f: &oblique_text::FontRef| {
        json!({"family": f.family, "style": f.style, "postscriptName": f.postscript_name,
               "weight": f.weight as f64, "italic": f.italic, "category": f.category})
    };
    let dir = scratch("substitute");
    let cook_with = |name: &str, f: &oblique_text::FontRef| {
        let text = document(
            Catalogue(vec![]),
            [320.0, 100.0],
            &[text_layer(font(f))],
            &[],
        );
        let path = dir.join(format!("{name}.oblique"));
        std::fs::write(&path, text).unwrap();
        let mut cooker = cooker();
        open_and_cook(&mut cooker, &path, &[], Level::Baked).unwrap()
    };
    let asked = cook_with("asked", &missing);
    let direct = cook_with("direct", &picked);
    assert_eq!(asked.layers[0].bitmap, direct.layers[0].bitmap);
    assert!(
        asked.layers[0].bitmap.data.iter().any(|b| *b != 0),
        "something was drawn"
    );
}

#[test]
fn a_locked_layer_is_its_bake_at_baked_whatever_level_was_asked() {
    let dir = scratch("locked");
    write_png(&dir.join("pic.png"), &picture(16, 16));
    let layer = with(
        pixel_layer("pic", "pic.png", [16.0, 16.0]),
        "state",
        json!("locked"),
    );
    let path = dir.join("locked.oblique");
    std::fs::write(
        &path,
        document(blur_and_invert(), [16.0, 16.0], &[layer], &[]),
    )
    .unwrap();
    let mut bake = picture(16, 16);
    bake.data[0] = 99; // not what the picture gives, so it is the bake that is read
    write_png(&dir.join("locked.oblique.baked/pic.png"), &bake);

    let mut cooker = cooker();
    let cooked = open_and_cook(&mut cooker, &path, &[], Level::Working).unwrap();
    assert_eq!(cooked.layers[0].level, Level::Baked);
    assert_eq!(cooked.layers[0].bitmap, bake);

    // its bake deleted, it is cooked at full size
    std::fs::remove_dir_all(dir.join("locked.oblique.baked")).unwrap();
    let cooked = open_and_cook(&mut cooker, &path, &[], Level::Working).unwrap();
    assert_eq!(cooked.layers[0].level, Level::Baked);
    assert_eq!(cooked.layers[0].bitmap, picture(16, 16));
}

#[test]
fn source_paths_resolve_as_the_app_resolves_them() {
    let project = Path::new("/art/work/piece.oblique");
    let ok = |s: &str| resolve_source_path(s, Some(project)).unwrap();
    assert_eq!(ok("/abs/pic.png"), Path::new("/abs/pic.png"));
    assert_eq!(ok("pic.png"), Path::new("/art/work/pic.png"));
    assert_eq!(ok("./sub/../pic.png"), Path::new("/art/work/pic.png"));
    assert_eq!(ok("../shared/pic.png"), Path::new("/art/shared/pic.png"));
    assert_eq!(ok("../../../../x.png"), Path::new("/x.png"));
    assert_eq!(
        resolve_source_path("strata://asset/12", Some(project)),
        Err(SourceFailure::Scheme)
    );
    assert_eq!(
        resolve_source_path("https://example.com/a.png", Some(project)),
        Err(SourceFailure::Scheme)
    );
}

#[test]
fn numbers_are_written_as_javascript_writes_them() {
    assert_eq!(
        js_json(&json!({"a": 8.0, "b": [1.0, 2.5], "c": "x", "d": -0.0, "e": 7})),
        json!({"a": 8, "b": [1, 2.5], "c": "x", "d": 0, "e": 7})
    );
    assert_eq!(js_json(&json!(8.0)).to_string(), "8");
}

#[test]
fn a_hidden_driver_is_cooked_first_once_and_its_planes_ride_the_request() {
    let dir = scratch("driven");
    write_png(&dir.join("photo.png"), &picture(16, 16));
    write_png(&dir.join("depth.png"), &picture(16, 16));
    let photo = with(
        pixel_layer("photo", "photo.png", [16.0, 16.0]),
        "modifiers",
        json!([
            modifier("blur", "gaussian_blur", true, json!({"radius": 4.0})),
            modifier("flip", "invert", true, json!({})),
        ]),
    );
    let depth = with(
        pixel_layer("depth", "depth.png", [16.0, 16.0]),
        "visible",
        json!(false),
    );
    let text = document(
        blur_and_invert(),
        [16.0, 16.0],
        &[photo, depth],
        &[
            (
                "driver.attach",
                json!({"at": "/layers/photo/blur", "kind": "radius", "source": "/layers/depth",
                       "channel": "luminance", "low": 0.0, "high": 1.0, "invert": false}),
            ),
            (
                "mask.attach_layer",
                json!({"at": "/layers/photo/flip", "source": "/layers/depth",
                       "channel": "alpha", "low": 0.0, "high": 1.0, "invert": false}),
            ),
        ],
    );
    let path = dir.join("driven.oblique");
    std::fs::write(&path, text).unwrap();

    let mut cooker = cooker();
    let payloads = Rc::new(RefCell::new(vec![]));
    let log = Rc::clone(&payloads);
    cooker.set_tap(Some(Box::new(move |t| {
        log.borrow_mut().push((t.header.clone(), t.payload.len()));
    })));
    let cooked = open_and_cook(&mut cooker, &path, &[], Level::Baked).unwrap();
    let ids: Vec<_> = cooked.layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(
        ids,
        ["photo"],
        "the hidden driver isn't a layer of the composite"
    );
    let sent = payloads.borrow();
    assert_eq!(
        sent.len(),
        1,
        "one run; the driver has no modifiers, so it sends nothing"
    );
    let (header, bytes) = &sent[0];
    assert_eq!(
        header["masks"],
        json!([{"modifierIndex": 1, "mask_bytes": 256}])
    );
    assert_eq!(
        header["drivers"],
        json!([{"modifierIndex": 0, "kind": "radius", "driver_bytes": 256}])
    );
    assert_eq!(*bytes, 16 * 16 * 4 + 256 + 256);
}

#[test]
fn a_locked_shapes_bake_carries_the_rect_it_was_made_over_or_the_page() {
    let dir = scratch("locked-rect");
    let vector = |id: &str| {
        json!({
            "id": id, "type": "vector", "label": id, "state": "locked", "output": "image",
            "visible": true, "blendMode": "normal", "opacity": 1.0, "modifiers": [],
            "paths": [{"anchors": [{"point": {"x": 1.0, "y": 1.0}}, {"point": {"x": 9.0, "y": 1.0}},
                                   {"point": {"x": 9.0, "y": 9.0}}], "closed": true}],
            "fillRule": "nonzero",
        })
    };
    let path = dir.join("locked-rect.oblique");
    std::fs::write(
        &path,
        document(
            blur_and_invert(),
            [16.0, 16.0],
            &[vector("grown"), vector("plain"), vector("broken")],
            &[],
        ),
    )
    .unwrap();
    let baked = dir.join("locked-rect.oblique.baked");
    write_png(&baked.join("grown.png"), &picture(24, 16));
    std::fs::write(baked.join("grown.json"), r#"{"x":-8,"y":0,"w":24,"h":16}"#).unwrap();
    write_png(&baked.join("plain.png"), &picture(16, 16));
    // a rect that can't be one is the page, as the app reads it
    write_png(&baked.join("broken.png"), &picture(16, 16));
    std::fs::write(baked.join("broken.json"), r#"{"x":0,"y":0,"w":0,"h":16}"#).unwrap();

    let mut cooker = cooker();
    let cooked = open_and_cook(&mut cooker, &path, &[], Level::Working).unwrap();
    let rect = |id: &str| {
        cooked
            .layers
            .iter()
            .find(|l| l.id == id)
            .unwrap()
            .rect
            .unwrap()
    };
    assert_eq!(
        (rect("grown").x, rect("grown").w, rect("grown").h),
        (-8.0, 24.0, 16.0)
    );
    for id in ["plain", "broken"] {
        let r = rect(id);
        assert_eq!((r.x, r.y, r.w, r.h), (0.0, 0.0, 16.0, 16.0), "{id}");
    }
    assert!(cooked.layers.iter().all(|l| l.level == Level::Baked));
}

/// A generator layer (Epic 30 story 1): the page's size, a generator and no file behind it.
fn solid_layer(id: &str, size: [f64; 2], colour: &str, opacity: f64, modifiers: Value) -> Value {
    with(
        with(
            with(pixel_layer(id, "", size), "modifiers", modifiers),
            "generator",
            json!({"id": format!("{id}-gen"), "op": "solid",
                   "params": {"colour": colour, "opacity": opacity}}),
        ),
        "label",
        json!(id),
    )
}

fn with_solid() -> Catalogue {
    let solid = Op {
        name: "solid".into(),
        label: Some("Solid Colour".into()),
        description: None,
        category: Some("generate".into()),
        params: vec![
            OpParam {
                name: "colour".into(),
                label: None,
                description: None,
                kind: "color".into(),
                default: json!("#000000"),
                min: None,
                max: None,
                choices: vec![],
                choice_labels: Default::default(),
                scale: None,
                hard_max: false,
            },
            OpParam {
                name: "opacity".into(),
                label: None,
                description: None,
                kind: "float".into(),
                default: json!(1.0),
                min: Some(0.0),
                max: Some(1.0),
                choices: vec![],
                choice_labels: Default::default(),
                scale: None,
                hard_max: false,
            },
        ],
        drivers: vec![],
        backend: "python".into(),
        histogram: false,
    };
    let mut ops = blur_and_invert().0;
    ops.push(solid);
    Catalogue(ops)
}

#[test]
fn a_generator_layer_is_cooked_from_a_transparent_page_with_its_stack_after_it() {
    let dir = scratch("solid");
    let layer = solid_layer(
        "fill",
        [16.0, 16.0],
        "#ff0000",
        0.5,
        json!([modifier("inv", "invert", true, json!({}))]),
    );
    let path = dir.join("solid.oblique");
    std::fs::write(&path, document(with_solid(), [16.0, 16.0], &[layer], &[])).unwrap();
    let mut cooker = cooker();
    let sent = record(&mut cooker);

    let baked = open_and_cook(&mut cooker, &path, &[], Level::Baked).unwrap();
    let out = &baked.layers[0];
    assert!(
        out.rect.is_none(),
        "a generator layer is a pixel layer: no rect"
    );
    assert_eq!((out.bitmap.width, out.bitmap.height), (16, 16));
    // red at half opacity, then inverted (alpha untouched): cyan at alpha 128
    assert!(
        out.bitmap.data.chunks(4).all(|p| p == [0, 255, 255, 128]),
        "every pixel is the generated one, then inverted"
    );

    // one run: the generator draws on a transparent page as step 0 (`stackOf`), then the stack
    {
        let sent = sent.borrow();
        assert_eq!(sent.len(), 1);
        let types: Vec<&Value> = sent[0]["modifiers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| &m["type"])
            .collect();
        assert_eq!(types, [&json!("solid"), &json!("invert")]);
    }
    let working = open_and_cook(&mut cooker, &path, &[], Level::Working).unwrap();
    assert_eq!(
        (
            working.layers[0].bitmap.width,
            working.layers[0].bitmap.height
        ),
        (8, 8),
        "the generator draws at the level's size"
    );
}

#[test]
fn a_generator_layer_with_no_modifiers_is_the_generated_page_alone() {
    let dir = scratch("solid-alone");
    let layer = solid_layer("fill", [8.0, 4.0], "#336699", 1.0, json!([]));
    let path = dir.join("alone.oblique");
    std::fs::write(&path, document(with_solid(), [8.0, 4.0], &[layer], &[])).unwrap();
    let mut cooker = cooker();
    let baked = open_and_cook(&mut cooker, &path, &[], Level::Baked).unwrap();
    assert_eq!(
        (baked.layers[0].bitmap.width, baked.layers[0].bitmap.height),
        (8, 4)
    );
    assert!(baked.layers[0]
        .bitmap
        .data
        .chunks(4)
        .all(|p| p == [0x33, 0x66, 0x99, 255]));
}

#[test]
fn a_generator_layers_masks_ride_the_run_one_step_later() {
    let dir = scratch("solid-masked");
    write_png(&dir.join("matte.png"), &picture(16, 16));
    let fill = solid_layer(
        "fill",
        [16.0, 16.0],
        "#ff0000",
        1.0,
        json!([modifier("inv", "invert", true, json!({}))]),
    );
    let matte = with(
        pixel_layer("matte", "matte.png", [16.0, 16.0]),
        "visible",
        json!(false),
    );
    let text = document(
        with_solid(),
        [16.0, 16.0],
        &[matte, fill],
        &[(
            "mask.attach_layer",
            json!({"at": "/layers/fill/inv", "source": "/layers/matte",
                   "channel": "alpha", "low": 0.0, "high": 1.0, "invert": false}),
        )],
    );
    let path = dir.join("solid-masked.oblique");
    std::fs::write(&path, text).unwrap();
    let mut cooker = cooker();
    let sent = record(&mut cooker);
    open_and_cook(&mut cooker, &path, &[], Level::Baked).unwrap();
    let sent = sent.borrow();
    assert_eq!(
        sent.len(),
        1,
        "the generator and the masked invert are one run"
    );
    assert_eq!(sent[0]["modifiers"].as_array().unwrap().len(), 2);
    assert_eq!(
        sent[0]["masks"],
        json!([{"modifierIndex": 1, "mask_bytes": 256}]),
        "the generator is step 0, so the invert is index 1"
    );
}

#[test]
fn the_solid_colour_fixture_cooks_each_generator_layer_in_one_run() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/window/fixtures/solid-colour.oblique");
    let mut cooker = cooker();
    let sent = record(&mut cooker);
    // Blue wash (a Solid Colour with an Invert) is hidden in the fixture; Photo has no stack
    let show = [Override {
        at: "/layers/blue-wash".into(),
        key: "visible".into(),
        value: json!(true),
    }];
    let cooked = open_and_cook(&mut cooker, &path, &show, Level::Draft).unwrap();
    assert_eq!(cooked.layers.len(), 2);
    let sent = sent.borrow();
    assert_eq!(sent.len(), 1, "one request for the one generator layer");
    let types: Vec<&Value> = sent[0]["modifiers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["type"])
        .collect();
    assert_eq!(types, [&json!("solid"), &json!("invert")]);
}

// ---------------------------------------------------------------- the scene carries what the cook reads

/// Every document the repo holds: the window fixtures, the parity documents and the generated one.
fn every_document() -> Vec<std::path::PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = vec![];
    for dir in [
        "../../tests/window/fixtures",
        "../oblique-render/tests/docs",
        "../oblique-raster/tests/docs",
        "../oblique-image/tests/docs",
        "tests/docs",
    ] {
        let Ok(entries) = std::fs::read_dir(root.join(dir)) else {
            continue;
        };
        out.extend(
            entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "oblique")),
        );
    }
    out.sort();
    out
}

#[test]
fn a_layers_reads_are_the_pixel_layers_its_enabled_modifiers_take_a_mask_or_driver_from() {
    let cooker = cooker();
    let docs = every_document();
    assert!(docs.len() >= 8, "found only {docs:?}");
    let mut with_reads = 0;
    for path in docs {
        let doc = cooker.open(&path, &[]).unwrap_or_else(|e| panic!("{e}"));
        let scene = read_scene(doc.tree()).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        for layer in &scene.layers {
            let expected: Vec<String> = enabled_drivers_in(doc.tree(), layer.node)
                .into_iter()
                .filter_map(|id| doc.tree().get(id).map(|n| n.name().to_string()))
                .collect();
            assert_eq!(
                layer.reads,
                expected,
                "{}: layer {}",
                path.display(),
                layer.id
            );
            with_reads += usize::from(!layer.reads.is_empty());
        }
    }
    assert!(with_reads > 0, "no document had a layer that reads another");
}

#[test]
fn a_disabled_modifiers_source_is_not_read() {
    let dir = scratch("reads-disabled");
    write_png(&dir.join("pic.png"), &picture(16, 16));
    let layer =
        |id: &str, mods: Value| with(pixel_layer(id, "pic.png", [16.0, 16.0]), "modifiers", mods);
    let text = document(
        blur_and_invert(),
        [16.0, 16.0],
        &[
            layer("a", json!([])),
            layer("b", json!([])),
            layer(
                "c",
                json!([
                    modifier("off", "invert", false, json!({})),
                    modifier("on", "invert", true, json!({})),
                    modifier("on2", "invert", true, json!({})),
                ]),
            ),
        ],
        &[
            (
                "mask.attach_layer",
                json!({"at": "/layers/c/off", "source": "/layers/a",
                "channel": "alpha", "low": 0.0, "high": 1.0, "invert": false}),
            ),
            (
                "mask.attach_layer",
                json!({"at": "/layers/c/on", "source": "/layers/b",
                "channel": "alpha", "low": 0.0, "high": 1.0, "invert": false}),
            ),
            (
                "mask.attach_layer",
                json!({"at": "/layers/c/on2", "source": "/layers/b",
                "channel": "alpha", "low": 0.0, "high": 1.0, "invert": false}),
            ),
        ],
    );
    let path = dir.join("reads.oblique");
    std::fs::write(&path, text).unwrap();
    let doc = cooker().open(&path, &[]).unwrap();
    let scene = read_scene(doc.tree()).unwrap();
    assert_eq!(scene.layer("c").unwrap().reads, ["b"]);
    assert!(scene.layer("a").unwrap().reads.is_empty());
}

// ---------------------------------------------------------------- story 7: progress, cancel, bakes

/// Three pictures with an invert on each, labelled `bottom`, `middle` and `top`, one of them hidden.
fn three_pictures(name: &str) -> std::path::PathBuf {
    let dir = scratch(name);
    write_png(&dir.join("pic.png"), &picture(16, 16));
    let layer = |id: &str, visible: bool| {
        let l = with(
            pixel_layer(id, "pic.png", [16.0, 16.0]),
            "modifiers",
            json!([modifier(&format!("{id}-m"), "invert", true, json!({}))]),
        );
        with(l, "visible", json!(visible))
    };
    let text = document(
        blur_and_invert(),
        [16.0, 16.0],
        &[
            layer("bottom", true),
            layer("hidden", false),
            layer("middle", true),
            layer("top", true),
        ],
        &[],
    );
    let path = dir.join(format!("{name}.oblique"));
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn the_progress_callback_sees_each_visible_layer_in_plan_order() {
    let path = three_pictures("progress");
    let mut cooker = cooker();
    let doc = cooker.open(&path, &[]).unwrap();
    let mut seen: Vec<(usize, usize, String)> = vec![];
    let cooked = cooker
        .cook_with(doc.tree(), Some(&path), Level::Draft, &mut |p| {
            seen.push((p.done, p.total, p.label.to_string()))
        })
        .unwrap();
    // `done` runs 0 to total - 1, the hidden layer isn't counted, and the order is the plan's
    assert_eq!(
        seen,
        vec![
            (0, 3, "bottom".to_string()),
            (1, 3, "middle".to_string()),
            (2, 3, "top".to_string())
        ]
    );
    let ids: Vec<_> = cooked.layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["bottom", "middle", "top"]);
}

#[test]
fn a_flag_set_before_the_cook_cancels_it_with_no_request_sent() {
    let path = three_pictures("cancel-before");
    let mut cooker = cooker();
    let doc = cooker.open(&path, &[]).unwrap();
    let sent = record(&mut cooker);
    let flag = Arc::new(AtomicBool::new(true));
    cooker.set_cancel(Some(Arc::clone(&flag)));
    let mut told = 0;
    let err = cooker
        .cook_with(doc.tree(), Some(&path), Level::Baked, &mut |_| told += 1)
        .unwrap_err();
    assert!(matches!(err, CookError::Cancelled), "{err:?}");
    assert!(err.is_cancelled());
    assert_eq!(err.to_string(), "cancelled");
    assert_eq!(
        (cooker.sidecar_calls(), sent.borrow().len(), told),
        (0, 0, 0)
    );

    // and clearing the flag lets the same cooker cook
    flag.store(false, Ordering::Relaxed);
    let cooked = cooker.cook(doc.tree(), Some(&path), Level::Draft).unwrap();
    assert_eq!(cooked.layers.len(), 3);
}

#[test]
fn a_flag_set_between_layers_stops_at_the_next_one_and_is_not_named_after_a_layer() {
    let path = three_pictures("cancel-between");
    let mut cooker = cooker();
    let doc = cooker.open(&path, &[]).unwrap();
    let flag = Arc::new(AtomicBool::new(false));
    cooker.set_cancel(Some(Arc::clone(&flag)));
    let mut told = vec![];
    let err = cooker
        .cook_with(doc.tree(), Some(&path), Level::Draft, &mut |p| {
            told.push(p.label.to_string());
            if p.done == 1 {
                flag.store(true, Ordering::Relaxed);
            }
        })
        .unwrap_err();
    // the layer being cooked when the flag was set is the one that stops, and the error is the
    // bare cancel, not `"middle": cancelled`
    assert!(matches!(err, CookError::Cancelled), "{err:?}");
    assert_eq!(told, ["bottom", "middle"]);
}

#[test]
fn use_bakes_false_cooks_a_locked_layer_that_has_a_bake_on_disk() {
    let dir = scratch("use-bakes");
    write_png(&dir.join("pic.png"), &picture(16, 16));
    let layer = with(
        with(
            pixel_layer("pic", "pic.png", [16.0, 16.0]),
            "state",
            json!("locked"),
        ),
        "modifiers",
        json!([modifier("m", "invert", true, json!({}))]),
    );
    let path = dir.join("locked.oblique");
    std::fs::write(
        &path,
        document(blur_and_invert(), [16.0, 16.0], &[layer], &[]),
    )
    .unwrap();
    let mut bake = picture(16, 16);
    bake.data[0] = 99; // not what a cook gives, so it is the bake that is read
    write_png(&dir.join("locked.oblique.baked/pic.png"), &bake);

    let mut cooker = cooker();
    let sent = record(&mut cooker);
    let doc = cooker.open(&path, &[]).unwrap();

    // by default the bake is read: nothing is sent
    let read = cooker.cook(doc.tree(), Some(&path), Level::Baked).unwrap();
    assert_eq!(read.layers[0].bitmap, bake);
    assert!(sent.borrow().is_empty());

    // with bakes off the layer is cooked: the invert is requested, at full size
    cooker.use_bakes(false);
    let fresh = cooker.cook(doc.tree(), Some(&path), Level::Baked).unwrap();
    assert_eq!(sent.borrow().len(), 1);
    assert_eq!(sent.borrow()[0]["modifiers"][0]["type"], "invert");
    assert_eq!(fresh.layers[0].level, Level::Baked);
    let want: Vec<u8> = picture(16, 16)
        .data
        .chunks(4)
        .flat_map(|p| [255 - p[0], 255 - p[1], 255 - p[2], p[3]])
        .collect();
    assert_eq!(fresh.layers[0].bitmap.data, want);
}

#[test]
fn an_untitled_document_resolves_what_needs_no_folder_and_says_why_for_the_rest() {
    let dir = scratch("untitled");
    write_png(&dir.join("pic.png"), &picture(16, 16));
    let absolute = dir.join("pic.png").to_string_lossy().into_owned();
    let page = |layer: Value| document(blur_and_invert(), [16.0, 16.0], &[layer], &[]);
    let cook_none = |cooker: &mut Cooker, text: String| {
        let path = dir.join("scratch.oblique");
        std::fs::write(&path, text).unwrap();
        let doc = cooker.open(&path, &[]).unwrap();
        cooker.cook(doc.tree(), None, Level::Draft)
    };
    let mut cooker = cooker();

    // an absolute source needs no folder
    let cooked = cook_none(
        &mut cooker,
        page(pixel_layer("pic", &absolute, [16.0, 16.0])),
    )
    .unwrap();
    assert_eq!(cooked.layers.len(), 1);

    // a relative one has none to be relative to
    let err = cook_none(
        &mut cooker,
        page(pixel_layer("pic", "pic.png", [16.0, 16.0])),
    )
    .unwrap_err();
    assert!(
        matches!(
            &err,
            CookError::Source { reason: SourceFailure::Unsaved, label, .. } if label == "pic"
        ),
        "{err:?}"
    );
    assert_eq!(
        err.to_string(),
        "\"pic\": pic.png is relative to the document's folder, and the document isn't saved yet: save it first"
    );

    // a depth map made before the first Save is only in memory
    let err = cook_none(
        &mut cooker,
        page(pixel_layer("depth", "pending://depth/a.png", [16.0, 16.0])),
    )
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        "\"depth\": this layer's file is only in memory until the document is saved: save it first"
    );

    // every other scheme keeps its message
    let err = cook_none(
        &mut cooker,
        page(pixel_layer("pic", "strata://asset/12", [16.0, 16.0])),
    )
    .unwrap_err();
    assert!(err.to_string().contains("a link the app resolves"), "{err}");
}

#[test]
fn source_paths_with_no_project_file_are_unsaved_unless_absolute() {
    assert_eq!(
        resolve_source_path("/abs/pic.png", None),
        Ok(std::path::PathBuf::from("/abs/pic.png"))
    );
    assert_eq!(
        resolve_source_path("pic.png", None),
        Err(SourceFailure::Unsaved)
    );
    assert_eq!(
        resolve_source_path("pending://depth/a.png", None),
        Err(SourceFailure::Scheme)
    );
}

/// A 16 x 16 picture on a 32 x 32 page, placed with `scale`, under a blur of radius 8.
fn scaled_blur(name: &str, scale: [f64; 2]) -> std::path::PathBuf {
    let dir = scratch(name);
    write_png(&dir.join("pic.png"), &picture(16, 16));
    let layer = with(
        with(
            pixel_layer("pic", "pic.png", [16.0, 16.0]),
            "modifiers",
            json!([modifier("b", "gaussian_blur", true, json!({"radius": 8.0}))]),
        ),
        "transform2d",
        json!({"x": 8.0, "y": 8.0, "scaleX": scale[0], "scaleY": scale[1], "rotation": 0.0}),
    );
    let path = dir.join(format!("{name}.oblique"));
    std::fs::write(
        &path,
        document(blur_and_invert(), [32.0, 32.0], &[layer], &[]),
    )
    .unwrap();
    path
}

/// The radius the sidecar is sent for a layer at `scale`, at each level in turn.
fn radii_sent(name: &str, scale: [f64; 2], levels: &[Level]) -> Vec<Value> {
    let path = scaled_blur(name, scale);
    let mut cooker = cooker();
    let sent = record(&mut cooker);
    for level in levels {
        open_and_cook(&mut cooker, &path, &[], *level).unwrap();
    }
    let sent = sent.borrow();
    sent.iter()
        .map(|h| js_json(&h["modifiers"][0]["params"]["radius"]))
        .collect()
}

#[test]
fn a_spatial_param_is_document_pixels_whatever_the_layers_scale() {
    let both = [Level::Baked, Level::Working];
    // enlarged twice: the picture is cooked with half the radius, so the page shows 8
    assert_eq!(
        radii_sent("doc-px-2", [2.0, 2.0], &both),
        [json!(4), json!(2)]
    );
    // at scale 1 nothing is different from before
    assert_eq!(
        radii_sent("doc-px-1", [1.0, 1.0], &both),
        [json!(8), json!(4)]
    );
    // squashed: sqrt(2 * 0.5) = 1
    assert_eq!(
        radii_sent("doc-px-sq", [2.0, 0.5], &both),
        [json!(8), json!(4)]
    );
    // a scale that can't divide sends what it did before
    assert_eq!(
        radii_sent("doc-px-0", [0.0, 0.0], &both),
        [json!(8), json!(4)]
    );
}

#[test]
fn a_rescale_recooks_a_layer_with_a_spatial_step_instead_of_reusing_its_bitmap() {
    let one = scaled_blur("rescale-1", [1.0, 1.0]);
    let two = scaled_blur("rescale-2", [2.0, 2.0]);
    let mut cooker = cooker();
    let sent = record(&mut cooker);
    // a different document, the same cooker: the layer's key must differ with the scale alone
    let first = cooker.open(&one, &[]).unwrap();
    let before = cooker.cook(first.tree(), Some(&one), Level::Baked).unwrap();
    let second = cooker.open(&two, &[]).unwrap();
    let after = cooker
        .cook(second.tree(), Some(&two), Level::Baked)
        .unwrap();
    assert_ne!(before.layers[0].bitmap.data, after.layers[0].bitmap.data);
    let radii: Vec<_> = sent
        .borrow()
        .iter()
        .map(|h| js_json(&h["modifiers"][0]["params"]["radius"]))
        .collect();
    assert_eq!(
        radii,
        [json!(8), json!(4)],
        "the second cook was not served from the first"
    );
}

/// A feathered shape mask on a picture enlarged twice: the plane is what the rasteriser makes
/// of the feather at the level's factor, unaffected by the layer's scale folded into spatial
/// params.
#[test]
fn a_scaled_layers_mask_feather_is_not_divided_by_its_scale() {
    use oblique_raster::{rasterize_vector_mask, VectorMask};
    let dir = scratch("doc-px-feather");
    write_png(&dir.join("pic.png"), &picture(16, 16));
    let transform = json!({"x": 8.0, "y": 8.0, "scaleX": 2.0, "scaleY": 2.0, "rotation": 0.0});
    let shape = json!([{"anchors": [{"point": {"x": 6.0, "y": 6.0}}, {"point": {"x": 26.0, "y": 6.0}},
                                    {"point": {"x": 26.0, "y": 26.0}}], "closed": true}]);
    let vector = json!({
        "id": "cut", "type": "vector", "label": "cut", "state": "active", "output": "image",
        "visible": false, "blendMode": "normal", "opacity": 1.0, "modifiers": [],
        "paths": shape, "fillRule": "nonzero",
    });
    let pic = with(
        with(
            pixel_layer("pic", "pic.png", [16.0, 16.0]),
            "modifiers",
            json!([modifier("b", "gaussian_blur", true, json!({"radius": 2.0}))]),
        ),
        "transform2d",
        transform.clone(),
    );
    let text = document(
        blur_and_invert(),
        [32.0, 32.0],
        &[pic, vector],
        &[(
            "mask.attach",
            json!({"at": "/layers/pic/b", "source": "/layers/cut",
                   "featherPx": 3.0, "expand": 0.0, "invert": false}),
        )],
    );
    let path = dir.join("feather.oblique");
    std::fs::write(&path, text).unwrap();

    let mut cooker = cooker();
    let payloads = Rc::new(RefCell::new(vec![]));
    let log = Rc::clone(&payloads);
    cooker.set_tap(Some(Box::new(move |t| {
        log.borrow_mut().push(t.payload.to_vec());
    })));
    open_and_cook(&mut cooker, &path, &[], Level::Baked).unwrap();
    let payload = payloads.borrow()[0].clone();
    let sent = &payload[16 * 16 * 4..];

    let want = rasterize_vector_mask(
        &serde_json::from_value::<VectorMask>(json!({
            "paths": shape, "fillRule": "nonzero",
            "ref": {"featherPx": 3.0, "expand": 0.0, "invert": false},
            "vectorTransform2d": {"x": 0.0, "y": 0.0, "scaleX": 1.0, "scaleY": 1.0, "rotation": 0.0},
            "documentSize": [32.0, 32.0],
            "consumerTransform2d": transform,
            "consumerSourceSize": [16.0, 16.0],
            "width": 16, "height": 16, "factor": 1.0,
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        sent,
        &want.data[..],
        "the feather is 3 x the level's factor, as before"
    );
}
