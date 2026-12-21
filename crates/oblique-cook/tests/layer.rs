//! `Cooker::cook_layer` over `Caches` (story 5b, step 2): the prefix cache, cook keys and the
//! histograms, against a fake sidecar that needs no uv. Its one op, `mix`, is an order-sensitive
//! fold over every byte (`b = b * 3 + k`), so a prefix reused wrongly changes the bytes.
//! Not in the story's "Components touched": the story names the tests, not the file.

mod common;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use oblique_cook::scene::{Kind, Layer, Mask, Modifier, Scene};
use oblique_cook::sidecar::SidecarLink;
use oblique_cook::{Caches, Cancel, CookError, Cooker, LayerCook, Level, SourceFailure};
use oblique_image::resize;
use oblique_model::{Catalogue, Op, OpParam};
use oblique_raster::{Anchor, FillRule, PixelChannel, PixelMaskRef, Point, VectorPath};
use rhizome_core::NodeId;
use serde_json::{json, Value};

struct Fake {
    /// Run when a `cook` request arrives: what changes under a cook that is in flight.
    during: Rc<RefCell<Option<Box<dyn FnMut()>>>>,
    log: Rc<RefCell<Vec<Value>>>,
    fail_on_k: Rc<Cell<Option<i64>>>,
}

impl SidecarLink for Fake {
    fn request(
        &mut self,
        header: Value,
        payload: &[u8],
        _timeout: Duration,
        _cancel: Option<&Cancel>,
    ) -> Result<(Value, Vec<u8>), CookError> {
        if header["op"] == "list_ops" {
            return Ok((json!({"ok": true, "ops": []}), vec![]));
        }
        self.log.borrow_mut().push(header.clone());
        if let Some(f) = self.during.borrow_mut().as_mut() {
            f();
        }
        let n = header["width"].as_u64().unwrap() as usize
            * header["height"].as_u64().unwrap() as usize
            * 4;
        let mut img = payload[..n].to_vec();
        for m in header["modifiers"].as_array().unwrap() {
            let k = m["params"]["k"].as_i64().unwrap_or(0);
            if Some(k) == self.fail_on_k.get() {
                return Err(CookError::Sidecar {
                    error: "boom".into(),
                    code: None,
                });
            }
            for b in img.iter_mut() {
                *b = b.wrapping_mul(3).wrapping_add(k as u8);
            }
        }
        let mut reply = json!({"ok": true});
        if let Some(asked) = header.get("histograms").and_then(Value::as_array) {
            // each asked modifier answers with its own index in every count, so a mapping back
            // to the wrong modifier shows
            reply["histograms"] = asked
                .iter()
                .map(|i| {
                    let counts = vec![i.as_u64().unwrap() + 1; 256];
                    json!({"modifierIndex": i, "luma": counts, "r": counts, "g": counts, "b": counts})
                })
                .collect();
        }
        Ok((reply, img))
    }
}

struct Rig {
    during: Rc<RefCell<Option<Box<dyn FnMut()>>>>,
    cooker: Cooker,
    caches: Caches,
    log: Rc<RefCell<Vec<Value>>>,
    fail_on_k: Rc<Cell<Option<i64>>>,
    dir: PathBuf,
}

fn op(name: &str, histogram: bool) -> Op {
    Op {
        name: name.into(),
        label: None,
        description: None,
        category: None,
        params: vec![OpParam {
            name: "k".into(),
            label: None,
            description: None,
            kind: "int".into(),
            default: json!(0),
            min: None,
            max: None,
            choices: vec![],
            choice_labels: Default::default(),
            scale: None,
            hard_max: false,
        }],
        drivers: vec![],
        backend: "python".into(),
        histogram,
    }
}

fn rig(name: &str) -> Rig {
    let log = Rc::new(RefCell::new(vec![]));
    let fail_on_k = Rc::new(Cell::new(None));
    let during = Rc::new(RefCell::new(None));
    let cooker = Cooker::over(Fake {
        during: Rc::clone(&during),
        log: Rc::clone(&log),
        fail_on_k: Rc::clone(&fail_on_k),
    })
    .unwrap()
    .with_catalogue(Catalogue(vec![op("mix", false), op("levels", true)]));
    let dir = common::scratch(&format!("layer-{name}"));
    common::write_png(&dir.join("a.png"), &common::picture(64, 32));
    Rig {
        during,
        cooker,
        caches: Caches::default(),
        log,
        fail_on_k,
        dir,
    }
}

impl Rig {
    fn cook(&mut self, scene: &Scene, id: &str, level: Level) -> Result<LayerCook, CookError> {
        self.cook_with(scene, id, level, false)
    }

    fn cook_with(
        &mut self,
        scene: &Scene,
        id: &str,
        level: Level,
        histograms: bool,
    ) -> Result<LayerCook, CookError> {
        let layer = scene.layer(id).unwrap();
        self.cooker
            .cook_layer(&mut self.caches, scene, layer, level, None, histograms)
    }

    fn stale(&self, scene: &Scene, id: &str, level: Level) -> bool {
        self.caches.stale(
            scene,
            scene.layer(id).unwrap(),
            level,
            None,
            &self.cooker.catalogue(),
        )
    }

    /// The `modifiers` of each request sent since the last call, as their `k`s.
    fn sent(&self) -> Vec<Vec<i64>> {
        let out = self
            .log
            .borrow()
            .iter()
            .map(|h| {
                h["modifiers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| m["params"]["k"].as_i64().unwrap_or(0))
                    .collect()
            })
            .collect();
        self.log.borrow_mut().clear();
        out
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

fn mix(id: &str, k: i64) -> Modifier {
    Modifier {
        id: id.into(),
        op: "mix".into(),
        enabled: true,
        params: vec![("k".into(), json!(k))],
        mask: None,
        driver: None,
    }
}

fn layer(id: &str, kind: Kind, modifiers: Vec<Modifier>) -> Layer {
    Layer {
        id: id.into(),
        node: NodeId::from_u128(0),
        label: id.into(),
        kind,
        visible: true,
        locked: false,
        transform: None,
        modifiers,
        reads: vec![],
    }
}

fn pixel(id: &str, source: &Path, modifiers: Vec<Modifier>) -> Layer {
    layer(
        id,
        Kind::Pixel {
            source: source.display().to_string(),
            source_size: [64.0, 32.0],
            generator: None,
        },
        modifiers,
    )
}

fn scene(layers: Vec<Layer>) -> Scene {
    Scene {
        document_size: [64.0, 32.0],
        background: None,
        layers,
    }
}

/// `p` with modifiers whose `k`s are `ks`, named `m1`, `m2`, ...
fn stack(rig: &Rig, ks: &[i64]) -> Scene {
    scene(vec![pixel(
        "p",
        &rig.path("a.png"),
        ks.iter()
            .enumerate()
            .map(|(i, k)| mix(&format!("m{}", i + 1), *k))
            .collect(),
    )])
}

/// What the fake makes of `source` through modifiers with these `k`s.
fn fold(mut bytes: Vec<u8>, ks: &[i64]) -> Vec<u8> {
    for k in ks {
        for b in bytes.iter_mut() {
            *b = b.wrapping_mul(3).wrapping_add(*k as u8);
        }
    }
    bytes
}

/// The picture at the DRAFT size (a 1/8 of 64 x 32).
fn draft_source() -> Vec<u8> {
    resize(&common::picture(64, 32), 8, 4).data
}

/// The picture at the BAKED size, which is its own (64 x 32).
fn baked_source() -> Vec<u8> {
    common::picture(64, 32).data
}

fn bytes(c: &LayerCook) -> &[u8] {
    &c.placed.bitmap.data
}

#[test]
fn a_first_cook_runs_the_whole_stack_in_one_request() {
    let mut r = rig("first");
    let s = stack(&r, &[1, 2, 3]);
    let c = r.cook(&s, "p", Level::Draft).unwrap();
    assert_eq!(r.sent(), vec![vec![1, 2, 3]]);
    assert_eq!(c.reused, 0);
    assert_eq!(bytes(&c), fold(draft_source(), &[1, 2, 3]));
}

#[test]
fn the_second_cook_after_an_edit_splits_and_the_third_reuses_the_prefix() {
    let mut r = rig("hit");
    r.cook(&stack(&r, &[1, 2, 3]), "p", Level::Draft).unwrap();
    r.sent();

    // the top modifier is being dragged: the stack first differs at step 2, which is worth keeping
    let second = r.cook(&stack(&r, &[1, 2, 9]), "p", Level::Draft).unwrap();
    assert_eq!(r.sent(), vec![vec![1, 2], vec![9]]);
    assert_eq!(second.reused, 0);
    assert_eq!(bytes(&second), fold(draft_source(), &[1, 2, 9]));
    assert_eq!(r.caches.prefix.held(), ["p"]);

    // from here the two steps below the drag are not sent again
    let third = r.cook(&stack(&r, &[1, 2, 10]), "p", Level::Draft).unwrap();
    assert_eq!(r.sent(), vec![vec![10]]);
    assert_eq!(third.reused, 2);
    assert_eq!(bytes(&third), fold(draft_source(), &[1, 2, 10]));
    // and the result is what a cook with nothing cached makes
    let mut fresh = rig("hit-fresh");
    let again = fresh
        .cook(&stack(&fresh, &[1, 2, 10]), "p", Level::Draft)
        .unwrap();
    assert_eq!(bytes(&third), bytes(&again));
}

#[test]
fn a_changed_step_inside_the_prefix_misses() {
    let mut r = rig("inside");
    r.cook(&stack(&r, &[1, 2, 3]), "p", Level::Draft).unwrap();
    r.cook(&stack(&r, &[1, 2, 9]), "p", Level::Draft).unwrap();
    r.sent();
    let c = r.cook(&stack(&r, &[1, 7, 9]), "p", Level::Draft).unwrap();
    assert_eq!(c.reused, 0);
    assert_eq!(bytes(&c), fold(draft_source(), &[1, 7, 9]));
    // a modifier toggled off inside the prefix is a different stack too
    r.cook(&stack(&r, &[1, 2, 9]), "p", Level::Draft).unwrap();
    r.cook(&stack(&r, &[1, 2, 5]), "p", Level::Draft).unwrap();
    r.sent();
    let mut s = stack(&r, &[1, 2, 5]);
    s.layers[0].modifiers[0].enabled = false;
    let c = r.cook(&s, "p", Level::Draft).unwrap();
    assert_eq!(c.reused, 0);
    assert_eq!(bytes(&c), fold(draft_source(), &[2, 5]));
}

#[test]
fn a_modifier_toggled_off_after_the_prefix_reuses_all_of_it_and_sends_nothing() {
    let mut r = rig("after");
    r.cook(&stack(&r, &[1, 2, 3]), "p", Level::Draft).unwrap();
    r.cook(&stack(&r, &[1, 2, 9]), "p", Level::Draft).unwrap();
    r.sent();
    let mut s = stack(&r, &[1, 2, 9]);
    s.layers[0].modifiers[2].enabled = false;
    let c = r.cook(&s, "p", Level::Draft).unwrap();
    assert!(r.sent().is_empty());
    assert_eq!(c.reused, 2);
    assert_eq!(bytes(&c), fold(draft_source(), &[1, 2]));
}

#[test]
fn a_stack_longer_than_the_prefix_sends_only_what_follows_it() {
    let mut r = rig("longer");
    r.cook(&stack(&r, &[1, 2, 3]), "p", Level::Draft).unwrap();
    r.cook(&stack(&r, &[1, 2, 9]), "p", Level::Draft).unwrap();
    r.sent();
    let c = r
        .cook(&stack(&r, &[1, 2, 9, 4]), "p", Level::Draft)
        .unwrap();
    // the last stack was [1, 2, 9], so the new one splits where it ends: the first step sent
    // after the prefix, and the one added after it
    assert_eq!(r.sent(), vec![vec![9], vec![4]]);
    assert_eq!(c.reused, 2);
    assert_eq!(bytes(&c), fold(draft_source(), &[1, 2, 9, 4]));
}

#[test]
fn every_level_keeps_a_prefix_of_its_own() {
    let mut r = rig("levels");
    for level in [Level::Draft, Level::Working, Level::Baked] {
        r.cook(&stack(&r, &[1, 2, 3]), "p", level).unwrap();
        r.cook(&stack(&r, &[1, 2, 9]), "p", level).unwrap();
    }
    r.sent();
    let draft = r.cook(&stack(&r, &[1, 2, 10]), "p", Level::Draft).unwrap();
    let working = r
        .cook(&stack(&r, &[1, 2, 10]), "p", Level::Working)
        .unwrap();
    let baked = r.cook(&stack(&r, &[1, 2, 10]), "p", Level::Baked).unwrap();
    assert_eq!((draft.reused, working.reused, baked.reused), (2, 2, 2));
    assert_eq!(r.sent(), vec![vec![10], vec![10], vec![10]]);
    assert_eq!(
        (working.placed.bitmap.width, working.placed.bitmap.height),
        (32, 16)
    );
}

#[test]
fn a_baked_cook_after_a_change_to_the_top_modifier_sends_only_it_and_equals_a_cold_one() {
    let mut r = rig("baked-top");
    r.cook(&stack(&r, &[1, 2, 3]), "p", Level::Baked).unwrap();
    // the first change of the top modifier writes the prefix, the second reads it
    r.cook(&stack(&r, &[1, 2, 9]), "p", Level::Baked).unwrap();
    r.sent();
    let warm = r.cook(&stack(&r, &[1, 2, 10]), "p", Level::Baked).unwrap();
    assert_eq!(r.sent(), vec![vec![10]]);
    assert_eq!(warm.reused, 2);
    // the same document cooked cold, in a rig that has never seen it
    let mut cold_rig = rig("baked-top-cold");
    let cold = cold_rig
        .cook(&stack(&cold_rig, &[1, 2, 10]), "p", Level::Baked)
        .unwrap();
    assert_eq!(cold.reused, 0);
    assert_eq!(cold_rig.sent(), vec![vec![1, 2, 10]]);
    assert_eq!(bytes(&warm), bytes(&cold));
    assert_eq!(bytes(&warm), fold(baked_source(), &[1, 2, 10]));
}

#[test]
fn a_full_size_cook_writes_no_baked_prefix_and_does_not_read_one() {
    let mut r = rig("full-baked-prefix");
    r.cook(&stack(&r, &[1, 2, 3]), "p", Level::Baked).unwrap();
    r.cook(&stack(&r, &[1, 2, 9]), "p", Level::Baked).unwrap();
    r.sent();
    let s = stack(&r, &[1, 2, 10]);
    let layer = s.layer("p").unwrap();
    let (placed, _) = r.cooker.cook_full(&mut r.caches, &s, layer, None).unwrap();
    // it ran the whole stack: it did not start from the scheduler's BAKED prefix
    assert_eq!(r.sent(), vec![vec![1, 2, 10]]);
    assert_eq!(placed.bitmap.data, fold(baked_source(), &[1, 2, 10]));
    // and it left the scheduler's entry as it was: the next BAKED cook still starts from [1, 2]
    let c = r.cook(&s, "p", Level::Baked).unwrap();
    assert_eq!(c.reused, 2);
    assert_eq!(r.sent(), vec![vec![10]]);
    // from nothing: a full-size cook alone leaves no prefix at all
    let mut fresh = rig("full-alone");
    let s = stack(&fresh, &[1, 2, 3]);
    let layer = s.layer("p").unwrap();
    fresh
        .cooker
        .cook_full(&mut fresh.caches, &s, layer, None)
        .unwrap();
    assert!(fresh.caches.prefix.get("p", Level::Baked).is_none());
    assert!(fresh.caches.prefix.last_stack("p", Level::Baked).is_none());
    assert!(fresh.caches.prefix.held().is_empty());
}

#[test]
fn a_different_source_misses_even_at_the_same_size() {
    let mut r = rig("source");
    r.cook(&stack(&r, &[1, 2, 3]), "p", Level::Draft).unwrap();
    r.cook(&stack(&r, &[1, 2, 9]), "p", Level::Draft).unwrap();
    // Replace Image: the layer reads another file
    common::write_png(&r.path("b.png"), &common::picture(48, 24));
    let mut s = stack(&r, &[1, 2, 10]);
    s.layers[0].kind = Kind::Pixel {
        source: r.path("b.png").display().to_string(),
        source_size: [64.0, 32.0],
        generator: None,
    };
    r.sent();
    let c = r.cook(&s, "p", Level::Draft).unwrap();
    assert_eq!(c.reused, 0);
    // the whole stack ran: the split is where the last stack first differed, not a reuse
    assert_eq!(r.sent(), vec![vec![1, 2], vec![10]]);
}

#[test]
fn a_file_overwritten_in_place_misses_and_is_decoded_again() {
    let mut r = rig("overwrite");
    r.cook(&stack(&r, &[1, 2, 3]), "p", Level::Draft).unwrap();
    r.cook(&stack(&r, &[1, 2, 9]), "p", Level::Draft).unwrap();
    assert_eq!(r.caches.sources.decodes(), 1);
    let before = oblique_cook::keys::stamp_of(&r.path("a.png"));
    // another picture of the same size, with a different length on disk
    let mut other = common::picture(64, 32);
    for (i, b) in other.data.iter_mut().enumerate() {
        *b = (i * i % 251) as u8;
    }
    common::write_png(&r.path("a.png"), &other);
    assert_ne!(oblique_cook::keys::stamp_of(&r.path("a.png")), before);
    let s = stack(&r, &[1, 2, 10]);
    assert!(r.stale(&s, "p", Level::Draft));
    let c = r.cook(&s, "p", Level::Draft).unwrap();
    assert_eq!(c.reused, 0);
    assert_eq!(r.caches.sources.decodes(), 2);
    assert_eq!(bytes(&c), fold(resize(&other, 8, 4).data, &[1, 2, 10]));
}

#[test]
fn a_failure_keeps_the_old_entry_and_the_cook_after_it_still_hits() {
    let mut r = rig("failure");
    r.cook(&stack(&r, &[1, 2, 3]), "p", Level::Draft).unwrap();
    r.cook(&stack(&r, &[1, 2, 9]), "p", Level::Draft).unwrap();
    r.sent();
    r.fail_on_k.set(Some(99));
    let err = r
        .cook(&stack(&r, &[1, 2, 99]), "p", Level::Draft)
        .err()
        .unwrap();
    assert!(err.to_string().contains("boom"), "{err}");
    r.fail_on_k.set(None);
    r.sent();
    let c = r.cook(&stack(&r, &[1, 2, 10]), "p", Level::Draft).unwrap();
    assert_eq!(c.reused, 2);
    assert_eq!(bytes(&c), fold(draft_source(), &[1, 2, 10]));
}

#[test]
fn a_failed_first_cook_files_nothing() {
    let mut r = rig("failed-first");
    r.fail_on_k.set(Some(99));
    let s = stack(&r, &[1, 99]);
    assert!(r.cook(&s, "p", Level::Draft).is_err());
    assert!(r.stale(&s, "p", Level::Draft));
    assert!(r.caches.prefix.held().is_empty());
}

#[test]
fn the_prefix_holds_two_layers_and_the_least_recently_used_goes() {
    let mut r = rig("cap");
    let a = r.path("a.png");
    let layers = |ks: &[i64]| {
        scene(
            ["p", "q", "r"]
                .iter()
                .map(|id| {
                    pixel(
                        id,
                        &a,
                        ks.iter()
                            .enumerate()
                            .map(|(i, k)| mix(&format!("{id}{i}"), *k))
                            .collect(),
                    )
                })
                .collect(),
        )
    };
    for id in ["p", "q", "r"] {
        r.cook(&layers(&[1, 2, 3]), id, Level::Draft).unwrap();
        r.cook(&layers(&[1, 2, 9]), id, Level::Draft).unwrap();
    }
    assert_eq!(r.caches.prefix.held(), ["q", "r"]);
    r.sent();
    // `p` was let go: it cooks whole, then holds a prefix again only after another edit
    let c = r.cook(&layers(&[1, 2, 10]), "p", Level::Draft).unwrap();
    assert_eq!(c.reused, 0);
}

#[test]
fn a_layer_nothing_reads_keeps_its_key_and_not_its_bytes() {
    let mut r = rig("keep");
    let s = stack(&r, &[1]);
    let c = r.cook(&s, "p", Level::Draft).unwrap();
    assert!(r.caches.raster("p", Level::Draft).is_none());
    assert_eq!(r.caches.generation_of("p", Level::Draft), None);
    assert_eq!(r.caches.key_of("p", Level::Draft), Some(&c.key));
    assert!(!r.stale(&s, "p", Level::Draft));
    assert!(r.stale(&s, "p", Level::Working));
}

/// `depth`, a pixel layer with a modifier, and `c`, which masks its second modifier by it.
fn depth_and_consumer(r: &Rig) -> Scene {
    let mut consumer = pixel("c", &r.path("a.png"), vec![mix("c1", 1), mix("c2", 2)]);
    consumer.modifiers[1].mask = Some(Mask::Pixel {
        layer: "depth".into(),
        reference: PixelMaskRef {
            channel: PixelChannel::Luminance,
            low: 0.0,
            high: 1.0,
            invert: false,
        },
    });
    consumer.reads = vec!["depth".into()];
    scene(vec![
        pixel("depth", &r.path("a.png"), vec![mix("d1", 3)]),
        consumer,
    ])
}

#[test]
fn a_layer_another_layer_reads_keeps_its_bytes_and_its_recook_stales_the_reader_at_that_level_only()
{
    let mut r = rig("driver");
    let s = depth_and_consumer(&r);
    for level in [Level::Draft, Level::Working] {
        r.cook(&s, "depth", level).unwrap();
        r.cook(&s, "c", level).unwrap();
        assert!(!r.stale(&s, "depth", level));
        assert!(!r.stale(&s, "c", level));
    }
    assert!(r.caches.raster("depth", Level::Draft).is_some());
    assert!(r.caches.raster("c", Level::Draft).is_none());

    // the driver recooks at DRAFT (same inputs, new write)
    let before = r.caches.generation_of("depth", Level::Draft).unwrap();
    r.cook(&s, "depth", Level::Draft).unwrap();
    assert!(r.caches.generation_of("depth", Level::Draft).unwrap() > before);
    assert!(r.stale(&s, "c", Level::Draft));
    assert!(!r.stale(&s, "c", Level::Working));
    r.cook(&s, "c", Level::Draft).unwrap();
    assert!(!r.stale(&s, "c", Level::Draft));
}

#[test]
fn a_reader_cooked_with_nothing_cooked_for_its_driver_reads_it_as_transparent() {
    let mut r = rig("no-driver");
    let s = depth_and_consumer(&r);
    let c = r.cook(&s, "c", Level::Draft).unwrap();
    assert_eq!(c.placed.bitmap.data.len(), 8 * 4 * 4);
    // cooking the driver afterwards is a change the reader sees
    r.cook(&s, "depth", Level::Draft).unwrap();
    assert!(r.stale(&s, "c", Level::Draft));
}

#[test]
fn a_driver_is_read_from_the_other_level_when_its_own_has_nothing() {
    let mut r = rig("fallback");
    let s = depth_and_consumer(&r);
    r.cook(&s, "depth", Level::Working).unwrap();
    let (found, _) = r.caches.driver_raster("depth", Level::Draft).unwrap();
    assert_eq!(found, Level::Working);
    assert!(r.caches.driver_raster("ghost", Level::Draft).is_none());
}

#[test]
fn a_transform_move_stales_neither_a_pixel_layer_nor_an_unmasked_reader() {
    let mut r = rig("move");
    let mut s = depth_and_consumer(&r);
    r.cook(&s, "depth", Level::Draft).unwrap();
    r.cook(&s, "c", Level::Draft).unwrap();
    s.layers[0].transform = Some(oblique_model::Transform2D {
        x: 5.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
    });
    // moving the driver is a change to what the consumer samples
    assert!(!r.stale(&s, "depth", Level::Draft));
    assert!(r.stale(&s, "c", Level::Draft));
}

#[test]
fn a_page_resize_stales_a_vector_layer_but_not_a_pixel_one() {
    let mut r = rig("page");
    let path = VectorPath {
        closed: true,
        anchors: [(0.0, 0.0), (20.0, 0.0), (20.0, 10.0)]
            .iter()
            .map(|(x, y)| Anchor {
                point: Point { x: *x, y: *y },
                handle_in: None,
                handle_out: None,
            })
            .collect(),
    };
    let mut s = scene(vec![
        pixel("p", &r.path("a.png"), vec![mix("m1", 1)]),
        layer(
            "v",
            Kind::Vector {
                paths: vec![path],
                fill_rule: FillRule::Nonzero,
            },
            vec![mix("v1", 1)],
        ),
    ]);
    r.cook(&s, "p", Level::Draft).unwrap();
    let v = r.cook(&s, "v", Level::Draft).unwrap();
    assert!(v.placed.rect.is_some());
    assert!(!r.stale(&s, "v", Level::Draft));
    s.document_size = [32.0, 64.0];
    assert!(r.stale(&s, "v", Level::Draft));
    assert!(!r.stale(&s, "p", Level::Draft));
}

#[test]
fn a_draft_cook_asks_for_histograms_and_files_them_under_the_modifier_that_counted() {
    let mut r = rig("histograms");
    let mut s = stack(&r, &[1, 2]);
    s.layers[0].modifiers.insert(
        1,
        Modifier {
            id: "lv".into(),
            op: "levels".into(),
            enabled: true,
            params: vec![],
            mask: None,
            driver: None,
        },
    );
    let c = r.cook_with(&s, "p", Level::Draft, true).unwrap();
    let asked = r.log.borrow()[0]["histograms"].clone();
    assert_eq!(asked, json!([1]));
    assert_eq!(c.histograms.len(), 1);
    assert_eq!(c.histograms[0].0, "lv");
    assert_eq!(c.histograms[0].1["luma"][0], json!(2));
    assert_eq!(c.histograms[0].1["luma"].as_array().unwrap().len(), 256);
    assert!(c.histograms[0].1.get("modifierIndex").is_none());
}

#[test]
fn histograms_are_asked_of_the_draft_cook_only_and_only_when_wanted() {
    let mut r = rig("histograms-off");
    let mut s = stack(&r, &[1]);
    s.layers[0].modifiers.push(Modifier {
        id: "lv".into(),
        op: "levels".into(),
        enabled: true,
        params: vec![],
        mask: None,
        driver: None,
    });
    for (level, wanted) in [
        (Level::Working, true),
        (Level::Baked, true),
        (Level::Draft, false),
    ] {
        let c = r.cook_with(&s, "p", level, wanted).unwrap();
        assert!(c.histograms.is_empty());
    }
    assert!(r.log.borrow().iter().all(|h| h.get("histograms").is_none()));
}

#[test]
fn histograms_cover_only_the_steps_that_ran_after_a_reused_prefix() {
    let mut r = rig("histograms-prefix");
    let a = r.path("a.png");
    let build = |top: i64, lv_at: usize| {
        let mut s = scene(vec![pixel(
            "p",
            &a,
            [1, 2, top]
                .iter()
                .enumerate()
                .map(|(i, k)| mix(&format!("m{}", i + 1), *k))
                .collect(),
        )]);
        s.layers[0].modifiers[lv_at] = Modifier {
            id: "lv".into(),
            op: "levels".into(),
            enabled: true,
            params: vec![],
            mask: None,
            driver: None,
        };
        s
    };
    r.cook_with(&build(3, 0), "p", Level::Draft, true).unwrap();
    let second = r.cook_with(&build(9, 0), "p", Level::Draft, true).unwrap();
    // `lv` ran in the first group of the split
    assert_eq!(second.histograms.len(), 1);
    let third = r.cook_with(&build(10, 0), "p", Level::Draft, true).unwrap();
    assert_eq!(third.reused, 2);
    assert!(third.histograms.is_empty());
}

#[test]
fn a_pending_file_is_held_in_memory_and_not_found_until_its_bytes_are_given() {
    let mut r = rig("pending");
    let s = scene(vec![layer(
        "p",
        Kind::Pixel {
            source: "pending://depth/a.png".into(),
            source_size: [64.0, 32.0],
            generator: None,
        },
        vec![mix("m1", 1)],
    )]);
    let err = r.cook(&s, "p", Level::Draft).err().unwrap();
    assert_eq!(
        err.to_string(),
        "\"p\": this layer's file is only in memory until the document is saved: save it first"
    );
    assert!(matches!(
        err,
        CookError::Source {
            reason: SourceFailure::NotFound,
            ..
        }
    ));
    let bytes = std::fs::read(r.path("a.png")).unwrap();
    r.caches
        .pending
        .insert("pending://depth/a.png".into(), std::sync::Arc::new(bytes));
    let c = r.cook(&s, "p", Level::Draft).unwrap();
    assert_eq!(bytes_of(&c), fold(draft_source(), &[1]));
}

fn bytes_of(c: &LayerCook) -> Vec<u8> {
    c.placed.bitmap.data.clone()
}

#[test]
fn the_pictures_of_a_scene_are_kept_and_those_no_layer_reads_are_let_go() {
    let mut r = rig("retain");
    common::write_png(&r.path("b.png"), &common::picture(64, 32));
    let both = scene(vec![
        pixel("p", &r.path("a.png"), vec![mix("m1", 1)]),
        pixel("q", &r.path("b.png"), vec![mix("q1", 1)]),
    ]);
    r.cook(&both, "p", Level::Draft).unwrap();
    r.cook(&both, "q", Level::Draft).unwrap();
    assert_eq!(r.caches.sources.len(), 2);
    let only_p = scene(vec![both.layers[0].clone()]);
    r.caches.retain_sources(&only_p, None);
    assert_eq!(r.caches.sources.len(), 1);
    // forgetting a layer takes its prefix and keys with it
    r.caches.forget_layer("p");
    assert!(r.stale(&both, "p", Level::Draft));
    r.caches.reset();
    assert!(r.caches.sources.is_empty());
}

#[test]
fn one_decode_serves_every_cook_of_a_picture() {
    let mut r = rig("decode-once");
    for k in [1, 2, 3, 4] {
        r.cook(&stack(&r, &[k]), "p", Level::Draft).unwrap();
    }
    r.cook(&stack(&r, &[1]), "p", Level::Working).unwrap();
    assert_eq!(r.caches.sources.decodes(), 1);
}

#[test]
fn a_cook_whose_inputs_changed_while_it_ran_files_no_prefix() {
    let mut r = rig("raced");
    r.cook(&stack(&r, &[1, 2, 3]), "p", Level::Draft).unwrap();
    let last = r
        .caches
        .prefix
        .last_stack("p", Level::Draft)
        .unwrap()
        .to_vec();
    r.sent();

    // the picture is overwritten while the second cook's first request is out
    let path = r.path("a.png");
    *r.during.borrow_mut() = Some(Box::new(move || {
        let mut other = common::picture(64, 32);
        other.data.iter_mut().for_each(|b| *b = b.wrapping_add(1));
        common::write_png(&path, &other);
    }));
    let c = r.cook(&stack(&r, &[1, 2, 9]), "p", Level::Draft).unwrap();
    assert_eq!(r.sent().len(), 2, "it was a split cook");
    *r.during.borrow_mut() = None;

    // the result is returned, but nothing was committed under inputs it wasn't made from
    assert_eq!(c.reused, 0);
    assert!(r.caches.prefix.get("p", Level::Draft).is_none());
    assert_eq!(
        r.caches.prefix.last_stack("p", Level::Draft),
        Some(&last[..])
    );
    // and what is stored reads as stale against the file as it is now
    assert!(r.stale(&stack(&r, &[1, 2, 9]), "p", Level::Draft));
}

#[test]
fn a_result_cooked_from_one_scene_reads_stale_against_the_next() {
    // the webview's "raced" cases: a cook began under one document and the document moved
    // on. The cook holds an immutable scene, so what is filed carries the key of that scene.
    let mut r = rig("snapshots");
    let before = stack(&r, &[1, 2, 3]);
    let after = stack(&r, &[1, 2, 4]);
    r.cook(&before, "p", Level::Draft).unwrap();
    assert!(!r.stale(&before, "p", Level::Draft));
    assert!(r.stale(&after, "p", Level::Draft));
    r.cook(&after, "p", Level::Draft).unwrap();
    assert!(!r.stale(&after, "p", Level::Draft));
}

// ---------------------------------------------------------------- what the cook loop needs of the caches

fn pending_scene() -> Scene {
    scene(vec![layer(
        "p",
        Kind::Pixel {
            source: "pending://depth/a.png".into(),
            source_size: [64.0, 32.0],
            generator: None,
        },
        vec![mix("m1", 1), mix("m2", 2)],
    )])
}

#[test]
fn bytes_put_again_under_a_pending_name_stale_its_layers_and_are_decoded_afresh() {
    let mut r = rig("pending-again");
    let s = pending_scene();
    let first = std::fs::read(r.path("a.png")).unwrap();
    r.caches.set_pending("pending://depth/a.png".into(), first);
    let a = r.cook(&s, "p", Level::Draft).unwrap();
    assert_eq!(bytes_of(&a), fold(draft_source(), &[1, 2]));
    // an edit makes the prefix worth having: this cook splits, the next one reuses it
    let mut edited = s.clone();
    edited.layers[0].modifiers[1] = mix("m2", 5);
    r.cook(&edited, "p", Level::Draft).unwrap();
    let c = r.cook(&s, "p", Level::Draft).unwrap();
    assert_eq!(c.reused, 1, "the prefix is in use");
    assert!(!r.stale(&s, "p", Level::Draft));
    assert_eq!(r.caches.sources.decodes(), 1);

    // the same name, other bytes: a picture with different pixels
    let other = {
        let mut inverted = common::picture(64, 32);
        for b in inverted.data.iter_mut() {
            *b = 255 - *b;
        }
        common::write_png(&r.path("b.png"), &inverted);
        (std::fs::read(r.path("b.png")).unwrap(), inverted)
    };
    r.caches
        .set_pending("pending://depth/a.png".into(), other.0);
    assert!(
        r.stale(&s, "p", Level::Draft),
        "the key moved with the bytes"
    );
    let d = r.cook(&s, "p", Level::Draft).unwrap();
    assert_eq!(d.reused, 0, "the prefix was made from the old bytes");
    assert_eq!(r.caches.sources.decodes(), 2, "decoded again");
    assert_eq!(
        bytes_of(&d),
        fold(resize(&other.1, 8, 4).data, &[1, 2]),
        "and made from the new bytes"
    );
    assert_ne!(bytes_of(&d), bytes_of(&a));
    assert!(!r.stale(&s, "p", Level::Draft));
}

#[test]
fn a_reload_forgets_the_layers_whose_bytes_went_to_the_webview_and_keeps_the_rest() {
    let mut r = rig("unkept");
    let s = depth_and_consumer(&r);
    r.cook(&s, "depth", Level::Draft).unwrap();
    r.cook(&s, "c", Level::Draft).unwrap();
    assert!(!r.stale(&s, "c", Level::Draft));
    assert_eq!(r.caches.kept().len(), 1);
    r.caches.drop_unkept();
    assert!(
        r.stale(&s, "c", Level::Draft),
        "no bytes held: cook it again"
    );
    assert!(!r.stale(&s, "depth", Level::Draft));
    let kept = r.caches.kept();
    assert_eq!(kept.len(), 1);
    assert_eq!((kept[0].0, kept[0].1), ("depth", Level::Draft));
}

#[test]
fn a_layer_that_has_gone_or_been_unlocked_leaves_nothing_a_reader_could_pick_up() {
    let mut r = rig("retain-layers");
    let mut s = depth_and_consumer(&r);
    r.cook(&s, "depth", Level::Working).unwrap();
    // a bake filed for it (it was locked), then unlocked: a Draft reader would read the bake
    // ahead of the other preview level
    let placed = r.caches.raster("depth", Level::Working).unwrap().clone();
    let key = r.caches.key_of("depth", Level::Working).unwrap().clone();
    r.caches.put("depth", Level::Baked, key, placed);
    assert_eq!(
        r.caches.driver_raster("depth", Level::Draft).unwrap().0,
        Level::Baked
    );
    r.caches.retain_layers(&s, None);
    assert_eq!(
        r.caches.driver_raster("depth", Level::Draft).unwrap().0,
        Level::Working
    );
    // locked, the bake stays
    s.layers[0].locked = true;
    let placed = r.caches.raster("depth", Level::Working).unwrap().clone();
    let key = r.caches.key_of("depth", Level::Working).unwrap().clone();
    r.caches.put("depth", Level::Baked, key, placed);
    r.caches.retain_layers(&s, None);
    assert_eq!(
        r.caches.driver_raster("depth", Level::Draft).unwrap().0,
        Level::Baked
    );
    // gone: its keys and prefix go with it
    let gone = scene(vec![s.layers[1].clone()]);
    r.caches.retain_layers(&gone, None);
    assert!(r.caches.driver_raster("depth", Level::Draft).is_none());
    assert!(r.caches.prefix.held().iter().all(|l| *l != "depth"));
}

#[test]
fn a_full_size_cook_makes_its_drivers_first_and_touches_no_layer_of_the_caches() {
    let mut r = rig("full");
    let s = depth_and_consumer(&r);
    let c = s.layer("c").unwrap();
    let (placed, key) = r.cooker.cook_full(&mut r.caches, &s, c, None).unwrap();
    // the driver's request, then the consumer's
    assert_eq!(r.sent(), vec![vec![3], vec![1, 2]]);
    assert_eq!((placed.bitmap.width, placed.bitmap.height), (64, 32));
    assert_eq!(key.size, (64, 32));
    for name in ["c", "depth"] {
        for level in [Level::Draft, Level::Working, Level::Baked] {
            assert!(r.caches.key_of(name, level).is_none());
        }
    }
    assert!(r.caches.prefix.held().is_empty());
    // the cache's own layers still read as they did: nothing cooked, so stale
    assert!(r.stale(&s, "c", Level::Draft));
    // the decoded picture is shared with the next one
    r.cooker.cook_full(&mut r.caches, &s, c, None).unwrap();
    assert_eq!(r.caches.sources.decodes(), 1);
}

#[test]
fn the_lenient_read_leaves_out_a_layer_of_a_kind_that_needs_the_app() {
    use oblique_cook::scene::{read_scene, read_scene_lenient};
    use oblique_model::Oblique;
    use rhizome_core::IdSource;
    use rhizome_pom::{Document, FileStore};
    let dir = common::scratch("lenient");
    common::write_png(&dir.join("pic.png"), &common::picture(8, 8));
    let text = common::document(
        Catalogue(vec![]),
        [8.0, 8.0],
        &[
            common::pixel_layer("keep", "pic.png", [8.0, 8.0]),
            common::pixel_layer("thing", "pic.png", [8.0, 8.0]),
        ],
        &[],
    );
    // a document from elsewhere with a layer kind this build doesn't have
    let at = text.find("\"/layers/thing\"").unwrap();
    let (head, tail) = text.split_at(at);
    let text = format!(
        "{head}{}",
        tail.replacen("\"type\": \"pixel\"", "\"type\": \"mesh\"", 1)
    );
    let path = dir.join("mesh.oblique");
    std::fs::write(&path, text).unwrap();
    let (doc, _) = Document::<Oblique>::open_in(
        std::sync::Arc::new(Catalogue(vec![])),
        FileStore,
        &path,
        IdSource::sequential(),
    )
    .unwrap();
    assert!(matches!(
        read_scene(doc.tree()),
        Err(CookError::Unsupported { .. })
    ));
    let scene = read_scene_lenient(doc.tree()).unwrap();
    assert_eq!(
        scene
            .layers
            .iter()
            .map(|l| l.id.as_str())
            .collect::<Vec<_>>(),
        ["keep"]
    );
}
