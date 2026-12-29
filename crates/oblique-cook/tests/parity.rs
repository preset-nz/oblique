//! Parity with today's cook (Epic 29 story 5a): every document the app dumped
//! (`tests/parity/<name>/` at BAKED, story 2's `oblique-render/tests/parity/<name>/` at WORKING),
//! cooked from the original file by this crate and held to what the app made of it. Four ways:
//!
//! 1. **Requests, exactly.** At BAKED, the distinct sidecar `cook` headers the crate sends equal the
//!    distinct ones the app sent. No tolerance: it is the plumbing (the catalogue, scaling, runs,
//!    packing, which layers and drivers get cooked), and it doesn't depend on the ops. One
//!    intended difference: the app sent a `spatial` param in the layer's picture pixels, the crate
//!    sends it in document pixels (Epic 32 story 1), so a scaled layer's params are multiplied by
//!    its scale again before the two are compared (`in_picture_pixels`). The pinned dumps stay as
//!    they were.
//! 2. **Layers, by tolerance.** Each layer at both levels: size and rect exactly, pixels by the mean
//!    channel difference and the share of pixels off by more than 16 of 255. Plus the exact cases.
//! 3. **End to end.** The cooked layers through `oblique_render::Renderer::composite` at the same
//!    level, against today's composite.
//! 4. **Timing**, one line per document: a sanity check, not a gate.
//!
//! The renders for a person to judge are `just cook-parity`.
//!
//! Documents whose text needs a font this machine lacks (Helvetica; Ubuntu has none) skip with the
//! reason printed, unless `OBLIQUE_REQUIRE_FONTS=1`. The sidecar needs uv, which CI has. Ops are
//! deterministic only on the same Mac (architecture.md, "Ops"), so the exact cases run on macOS only.

mod common;
#[path = "common/limits.rs"]
mod limits;
#[path = "common/shrunk.rs"]
mod shrunk;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

use common::dump::{self, Baked, Diff};
use common::{cooker, missing_fonts, renderer};
use limits::{composite_limit, lim, Limit};
use oblique_cook::scene::{read_scene, Kind};
use oblique_cook::{js_json, resolve_source_path, Cooked, Cooker, Level, Override};
use oblique_model::{enabled_drivers_in, Oblique};
use rhizome_pom::Document;
use serde_json::Value;

/// The JPEGs of `image-parity`; every other picture there is a PNG.
const JPEGS: &[&str] = &[
    "p3",
    "grey-icc",
    "progressive",
    "bad-profile",
    "texture-srgb",
    "orient-1",
    "orient-2",
    "orient-3",
    "orient-4",
    "orient-5",
    "orient-6",
    "orient-7",
    "orient-8",
];

/// One layer's limit, set from the first run (2026-12-02, Apple M5 Pro: 10 documents and 105 layers at
/// BAKED, 7 documents and 66 layers at WORKING) with room above what was seen, and written here so a change
/// that moves a number has to say so.
///
/// The residue, and where each limit comes from:
///
/// - **BAKED, the window fixtures, `render-parity` and `cook-parity`: nothing but the masks.** A
///   layer with no mask, driver or text is the same bytes as today's (mean 0.000, max 0; the exact
///   cases below), whatever its ops. The pixel masks and drivers are sampled by `tiny-skia`'s
///   bilinear draw, not Canvas's, which moves a plane by a level or two (`blur-radius`, 0.007 and
///   3 at most; `layer-as-driver`, 0.005); `cook-parity`'s text mask is the raster crate's glyph
///   coverage (0.008, 1). A text layer is the raster crate's residue after the coverage fix:
///   `text-overflow` 0.007 (a few edge pixels, 21 at most), `layers-left` 0.001.
/// - **BAKED, `raster-parity`**: the raster crate's thin-text and edge residue
///   (`oblique-raster`'s parity test): 0.048 and 0.084% over 16, a few edge pixels off by up to 158.
/// - **BAKED, `image-parity`: the image crate's decode.** There is no resize at BAKED, so a picture
///   is as far from today's as `oblique-image`'s own natural-size limit says (JPEG chroma, a wide
///   gamut profile: 0.86 for a JPEG, 2.06 for `p3`). These are that crate's limits, which a layer
///   inherits whole.
/// - **WORKING, a picture: the image crate's resize.** Every pixel layer is drawn at half size
///   through `oblique_image::resize`, which is bilinear on premultiplied bytes where Canvas's is
///   not quite: 0.1 to 0.2 on every one of them (max 3), under `oblique-image`'s own resized limit.
///   A mask or a driver adds nothing visible to that.
/// - **WORKING, `layers-left` and `text-overflow`**: vector and text, with the raster crate's
///   coverage residue, 0.007 at most.
fn limit(name: &str, level: Level, layer: &str) -> Limit {
    match (name, level) {
        ("image-parity", Level::Baked) if layer == "p3" => lim(4.5, 0.20),
        ("image-parity", Level::Baked) if JPEGS.contains(&layer) => lim(1.7, 0.01),
        ("image-parity", Level::Baked) => lim(0.5, 0.0025),
        ("raster-parity", Level::Baked) => lim(0.15, 0.0025),
        ("blur-radius" | "layer-as-driver" | "cook-parity", Level::Baked) => lim(0.05, 0.0005),
        ("text-overflow", Level::Baked) => lim(0.05, 0.0005),
        (_, Level::Baked) => lim(0.01, 0.0001),
        ("layers-left" | "text-overflow", _) => lim(0.05, 0.0005),
        (_, _) => lim(0.5, 0.001),
    }
}

fn hide(ids: &[String]) -> Vec<Override> {
    ids.iter()
        .map(|id| Override {
            at: format!("/layers/{id}"),
            key: "visible".into(),
            value: Value::Bool(false),
        })
        .collect()
}

struct Cooking {
    doc: Document<Oblique>,
    cooked: Cooked,
    /// (layer, header) of every request sent, headers normalised as JavaScript writes numbers.
    requests: Vec<(String, Value)>,
    /// The same requests with the SHA-256 of what was sent and of what came back.
    hashes: Vec<(Value, String, String)>,
    ms: f64,
    calls: usize,
}

/// `sqrt(|sx * sy|)` of each layer's transform, as the cook divides a spatial param by it.
fn layer_scales(doc: &Document<Oblique>) -> HashMap<String, f64> {
    let scene = read_scene(doc.tree()).expect("the document reads");
    scene
        .layers
        .iter()
        .filter_map(|l| {
            let t = l.transform?;
            let s = (t.scale_x * t.scale_y).abs().sqrt();
            (s.is_finite() && s > 0.0).then(|| (l.id.clone(), s))
        })
        .collect()
}

/// A request header with each spatial param multiplied by the layer's scale `s`: the number the
/// app sent before spatial params were document pixels. Rounded to nine places, so what the
/// division left in the last bits doesn't read as a different request.
fn in_picture_pixels(header: &Value, s: f64, catalogue: &oblique_model::Catalogue) -> Value {
    if s == 1.0 {
        return header.clone();
    }
    let mut out = header.clone();
    let Some(mods) = out.get_mut("modifiers").and_then(Value::as_array_mut) else {
        return out;
    };
    for m in mods {
        let spatial: Vec<&str> = catalogue
            .0
            .iter()
            .find(|o| Some(o.name.as_str()) == m["type"].as_str())
            .map(|o| {
                o.params
                    .iter()
                    .filter(|p| p.scale.as_deref() == Some("spatial"))
                    .map(|p| p.name.as_str())
                    .collect()
            })
            .unwrap_or_default();
        let Some(params) = m.get_mut("params").and_then(Value::as_object_mut) else {
            continue;
        };
        for name in spatial {
            if let Some(n) = params.get(name).and_then(Value::as_f64) {
                params.insert(name.into(), serde_json::json!((n * s * 1e9).round() / 1e9));
            }
        }
    }
    js_json(&out)
}

fn cook(
    cooker: &mut Cooker,
    path: &Path,
    hidden: &[String],
    level: Level,
) -> Result<Cooking, String> {
    let sent: Rc<RefCell<Vec<(String, Value, String, String)>>> = Rc::default();
    let log = Rc::clone(&sent);
    cooker.set_tap(Some(Box::new(move |t| {
        log.borrow_mut().push((
            t.layer.to_string(),
            js_json(t.header),
            dump::sha256_hex(t.payload),
            dump::sha256_hex(t.response),
        ));
    })));
    let before = cooker.sidecar_calls();
    let doc = cooker
        .open(path, &hide(hidden))
        .map_err(|e| e.to_string())?;
    let t = Instant::now();
    let cooked = cooker
        .cook(doc.tree(), Some(path), level)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    cooker.set_tap(None);
    // the pinned requests are the app's, whose spatial params were in picture pixels; the crate's
    // are in document pixels (Epic 32 story 1), so the layer's scale goes back in before the two
    // are compared. A layer at scale 1 is untouched.
    let scales = layer_scales(&doc);
    let catalogue = cooker.catalogue();
    let sent: Vec<_> = sent
        .borrow()
        .iter()
        .map(|(l, h, p, r)| {
            let s = scales.get(l).copied().unwrap_or(1.0);
            (
                l.clone(),
                in_picture_pixels(h, s, &catalogue),
                p.clone(),
                r.clone(),
            )
        })
        .collect();
    let hashes = sent
        .iter()
        .map(|(_, h, p, r)| (h.clone(), p.clone(), r.clone()))
        .collect();
    let requests = sent
        .iter()
        .map(|(l, h, ..)| (l.clone(), h.clone()))
        .collect();
    Ok(Cooking {
        hashes,
        doc,
        cooked,
        requests,
        ms,
        calls: cooker.sidecar_calls() - before,
    })
}

/// A document to hold, or `None` with the reason printed.
fn documents() -> Vec<(String, std::path::PathBuf, Baked)> {
    let names = dump::names();
    assert!(!names.is_empty(), "no dumps in tests/parity/");
    let mut out = vec![];
    for name in names {
        let path = dump::document(&name).unwrap_or_else(|| panic!("no document {name}"));
        let missing = missing_fonts(&path);
        if !missing.is_empty() {
            eprintln!(
                "SKIPPED {name}: needs {} (not installed)",
                missing.join(", ")
            );
            continue;
        }
        let baked = dump::load_baked(&name).unwrap_or_else(|e| panic!("{name}: {e}"));
        let now = dump::sha256_hex(&std::fs::read(&path).unwrap());
        assert_eq!(
            baked.document_sha256, now,
            "{name}: the dump was made of another version of the document: run `just cook-parity-dump {name}`"
        );
        out.push((name, path, baked));
    }
    out
}

fn drivers_of_document(doc: &Document<Oblique>) -> BTreeSet<String> {
    let scene = read_scene(doc.tree()).unwrap();
    let mut out = BTreeSet::new();
    for l in &scene.layers {
        for id in enabled_drivers_in(doc.tree(), l.node) {
            if let Some(n) = doc.tree().get(id) {
                out.insert(n.name().to_string());
            }
        }
    }
    out
}

// ---------------------------------------------------------------- 1. requests

#[test]
fn the_requests_at_baked_are_the_ones_the_app_sent() {
    let mut cooker = cooker();
    let mut failures = vec![];
    let mut held = 0;
    for (name, path, baked) in documents() {
        let got = match cook(
            &mut cooker,
            &path,
            &baked.hidden_for_missing_picture,
            Level::Baked,
        ) {
            Ok(g) => g,
            Err(e) => {
                failures.push(format!("{name}: {e}"));
                continue;
            }
        };
        let recorded: Vec<Value> = baked.requests.iter().map(|r| js_json(&r.header)).collect();
        let sent: BTreeMap<String, Vec<&str>> = {
            let mut m: BTreeMap<String, Vec<&str>> = BTreeMap::new();
            for (layer, h) in &got.requests {
                m.entry(h.to_string()).or_default().push(layer);
            }
            m
        };
        let recorded_set: BTreeSet<String> = recorded.iter().map(Value::to_string).collect();
        let sent_set: BTreeSet<String> = sent.keys().cloned().collect();
        for h in recorded_set.difference(&sent_set) {
            failures.push(format!("{name}: the app sent, and the crate didn't: {h}"));
        }
        for h in sent_set.difference(&recorded_set) {
            failures.push(format!(
                "{name}: the crate sent, and the app didn't ({}): {h}",
                sent[h].join(", ")
            ));
        }
        // Every layer the crate cooked is cooked once; the app cooks a driver again for each
        // reader (and once more when it is a layer of its own). So a header the app sent more often
        // than the crate has layers sending it must be a driver's.
        let drivers = drivers_of_document(&got.doc);
        let mut times: BTreeMap<String, usize> = BTreeMap::new();
        for h in &recorded {
            *times.entry(h.to_string()).or_default() += 1;
        }
        for (h, n) in &times {
            let Some(layers) = sent.get(h) else {
                continue;
            };
            if *n < layers.len() {
                failures.push(format!(
                    "{name}: the app sent a header {n} times, and the crate sent it for {} layers: {h}",
                    layers.len()
                ));
            }
            if *n > layers.len() && !layers.iter().any(|l| drivers.contains(*l)) {
                failures.push(format!(
                    "{name}: the app sent a header {n} times, the crate for {} layers ({}), and none is a driver: {h}",
                    layers.len(),
                    layers.join(", ")
                ));
            }
        }
        // the crate memoises: no layer sends the same header twice
        for (h, layers) in &sent {
            if layers.iter().collect::<BTreeSet<_>>().len() < layers.len() {
                failures.push(format!("{name}: the crate sent {h} twice for one layer"));
            }
        }
        // Where the crate sent the very bytes the app did, the sidecar answered with the very
        // bytes it did: the ops are deterministic. On the same Mac only (architecture.md, "Ops").
        let mut same_input = 0;
        for (h, payload, response) in &got.hashes {
            let twin = baked
                .requests
                .iter()
                .find(|r| js_json(&r.header) == *h && r.payload_sha256 == *payload);
            if let Some(r) = twin {
                same_input += 1;
                if cfg!(target_os = "macos") && r.response_sha256 != *response {
                    failures.push(format!(
                        "{name}: the same request as the app's, and a different answer: {h}"
                    ));
                }
            }
        }
        held += 1;
        eprintln!(
            "{name}: {} distinct requests ({} by the app, {} by the crate); {same_input} of the crate's carried the app's very bytes",
            recorded_set.len(),
            recorded.len(),
            got.requests.len()
        );
    }
    assert!(held > 0, "no document was held");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---------------------------------------------------------------- 2. layers

/// A pixel layer whose cook reads no mask, driver or text, and whose source decodes exactly in
/// `oblique-image`'s own parity dumps (found by the file's SHA-256). At BAKED its resize is the
/// identity and its ops are deterministic: it is held exactly, on the same Mac.
fn exact_sources() -> HashMap<String, bool> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../oblique-image/tests/parity");
    let mut out: HashMap<String, bool> = HashMap::new();
    let Ok(dir) = std::fs::read_dir(&root) else {
        return out;
    };
    for entry in dir.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path().join("index.json")) else {
            continue;
        };
        let index: Value = serde_json::from_str(&text).unwrap();
        for s in index["sources"].as_array().into_iter().flatten() {
            let (Some(file), Some(expected)) = (s["file"].as_str(), s["expected"].as_str()) else {
                continue;
            };
            let Ok(bytes) = std::fs::read(entry.path().join(file)) else {
                continue;
            };
            let Ok(want) = dump::read_png(&entry.path().join(expected)) else {
                continue;
            };
            let exact = oblique_image::decode(&bytes).is_ok_and(|got| got == want);
            let sha = dump::sha256_hex(&bytes);
            let e = out.entry(sha).or_insert(true);
            *e &= exact;
        }
    }
    out
}

/// The layers of `doc` that are held exactly, by id, with why.
fn exact_cases(
    doc: &Document<Oblique>,
    path: &Path,
    sources: &HashMap<String, bool>,
) -> BTreeSet<String> {
    let scene = read_scene(doc.tree()).unwrap();
    let mut out = BTreeSet::new();
    for l in &scene.layers {
        let Kind::Pixel { source, .. } = &l.kind else {
            continue;
        };
        if l.locked
            || l.modifiers
                .iter()
                .any(|m| m.enabled && (m.mask.is_some() || m.driver.is_some()))
        {
            continue;
        }
        let Ok(file) = resolve_source_path(source, Some(path)) else {
            continue;
        };
        let Ok(bytes) = std::fs::read(file) else {
            continue;
        };
        if sources.get(&dump::sha256_hex(&bytes)) == Some(&true) {
            out.insert(l.id.clone());
        }
    }
    out
}

struct Row {
    doc: String,
    level: Level,
    layer: String,
    size: String,
    diff: Diff,
    exact_case: bool,
}

fn compare_layers<'a>(
    name: &str,
    level: Level,
    cooked: &Cooked,
    today: impl Iterator<
        Item = (
            &'a str,
            &'a oblique_cook::Rgba8,
            Option<oblique_cook::RasterRect>,
        ),
    >,
    exact: &BTreeSet<String>,
    rows: &mut Vec<Row>,
    failures: &mut Vec<String>,
) {
    let mine: BTreeMap<&str, &oblique_cook::CookedLayer> =
        cooked.layers.iter().map(|l| (l.id.as_str(), l)).collect();
    for (id, bitmap, rect) in today {
        let Some(got) = mine.get(id) else {
            failures.push(format!(
                "{name} {level:?} {id}: the app drew it, the crate gave no layer"
            ));
            continue;
        };
        if got.rect != rect {
            failures.push(format!(
                "{name} {level:?} {id}: rect {:?}, today's {:?}",
                got.rect, rect
            ));
        }
        let Some(d) = dump::diff(&got.bitmap, bitmap) else {
            failures.push(format!(
                "{name} {level:?} {id}: {} x {}, today's {} x {}",
                got.bitmap.width, got.bitmap.height, bitmap.width, bitmap.height
            ));
            continue;
        };
        let is_exact = level == Level::Baked && exact.contains(id) && cfg!(target_os = "macos");
        rows.push(Row {
            doc: name.to_string(),
            level,
            layer: id.to_string(),
            size: format!("{}x{}", bitmap.width, bitmap.height),
            diff: d,
            exact_case: is_exact,
        });
        if is_exact && (d.max != 0) {
            failures.push(format!(
                "{name} {level:?} {id}: held exactly (an exact decode, no mask, driver or text), and it is off by up to {} (mean {:.4})",
                d.max, d.mean
            ));
        }
        let l = limit(name, level, id);
        if d.mean > l.mean || d.over16 > l.over16 {
            failures.push(format!(
                "{name} {level:?} {id}: mean {:.3} (limit {}), {:.3}% over 16 (limit {}%)",
                d.mean,
                l.mean,
                d.over16 * 100.0,
                l.over16 * 100.0
            ));
        }
    }
}

#[test]
fn every_layer_at_both_levels_is_within_its_limits() {
    let sources = exact_sources();
    let mut cooker = cooker();
    let mut rows = vec![];
    let mut failures = vec![];
    let mut timing = vec![];
    for (name, path, baked) in documents() {
        // BAKED
        let got = match cook(
            &mut cooker,
            &path,
            &baked.hidden_for_missing_picture,
            Level::Baked,
        ) {
            Ok(g) => g,
            Err(e) => {
                failures.push(format!("{name}: {e}"));
                continue;
            }
        };
        let exact = exact_cases(&got.doc, &path, &sources);
        let ids: Vec<&str> = got.cooked.layers.iter().map(|l| l.id.as_str()).collect();
        // the app lists the top first; the crate, bottom up
        let today_ids: Vec<&str> = baked.layers.iter().rev().map(|l| l.id.as_str()).collect();
        if ids != today_ids {
            failures.push(format!(
                "{name} Baked: layers {ids:?}, today's {today_ids:?}"
            ));
        }
        compare_layers(
            &name,
            Level::Baked,
            &got.cooked,
            baked
                .layers
                .iter()
                .map(|l| (l.id.as_str(), &l.bitmap, l.rect)),
            &exact,
            &mut rows,
            &mut failures,
        );
        if let (Some(a), Some(b)) = (&got.cooked.background, &baked.background) {
            if a.width != b.width || a.height != b.height {
                failures.push(format!(
                    "{name}: background {}x{}, today's {}x{}",
                    a.width, a.height, b.width, b.height
                ));
            }
        } else if got.cooked.background.is_some() != baked.background.is_some() {
            failures.push(format!(
                "{name}: the background is there for one and not the other"
            ));
        }
        let baked_ms = got.ms;
        let baked_calls = got.calls;

        // WORKING, where story 2 dumped the document
        match dump::load_working(&name) {
            Ok(Some(working)) => {
                let now = dump::sha256_hex(&std::fs::read(&path).unwrap());
                assert_eq!(
                    working.document_sha256, now,
                    "{name}: story 2's dump was made of another version of the document"
                );
                let got = match cook(&mut cooker, &path, &working.missing, Level::Working) {
                    Ok(g) => g,
                    Err(e) => {
                        failures.push(format!("{name}: {e}"));
                        continue;
                    }
                };
                // layers today's compositor didn't draw: only visible ones whose output isn't an
                // image or a mask
                let drawn: BTreeSet<&str> = working.layers.iter().map(|l| l.id.as_str()).collect();
                for l in &got.cooked.layers {
                    let output = got
                        .doc
                        .tree()
                        .at(format!("/layers/{}", l.id).as_str())
                        .and_then(|n| n.value("output"));
                    let drawn_kind = matches!(
                        output,
                        Some(rhizome_core::Value::Choice(ref o)) if o == "image" || o == "mask"
                    );
                    if !drawn.contains(l.id.as_str()) && drawn_kind {
                        failures.push(format!(
                            "{name} Working {}: the crate cooked it, and today's compositor didn't draw it",
                            l.id
                        ));
                    }
                }
                compare_layers(
                    &name,
                    Level::Working,
                    &got.cooked,
                    working
                        .layers
                        .iter()
                        .map(|l| (l.id.as_str(), &l.bitmap, l.rect)),
                    &BTreeSet::new(),
                    &mut rows,
                    &mut failures,
                );
                timing.push((
                    name.clone(),
                    Some((got.ms, got.calls)),
                    baked_ms,
                    baked_calls,
                ));
            }
            Ok(None) => timing.push((name.clone(), None, baked_ms, baked_calls)),
            Err(e) => failures.push(format!("{name}: {e}")),
        }
    }
    eprintln!(
        "{:<16} {:<8} {:<18} {:>9} {:>8} {:>9} {:>4}  held",
        "document", "level", "layer", "size", "mean", ">16 (%)", "max"
    );
    for r in &rows {
        eprintln!(
            "{:<16} {:<8} {:<18} {:>9} {:>8.3} {:>9.3} {:>4}  {}",
            r.doc,
            format!("{:?}", r.level),
            r.layer,
            r.size,
            r.diff.mean,
            r.diff.over16 * 100.0,
            r.diff.max,
            if r.exact_case { "exactly" } else { "" }
        );
    }
    eprintln!(
        "{:<16} {:>22} {:>22}",
        "timing", "WORKING ms (calls)", "BAKED ms (calls)"
    );
    for (name, working, ms, calls) in &timing {
        let w = working.map_or("-".to_string(), |(ms, calls)| format!("{ms:.0} ({calls})"));
        eprintln!("{name:<16} {w:>22} {:>22}", format!("{ms:.0} ({calls})"));
    }
    assert!(!rows.is_empty(), "nothing was compared");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---------------------------------------------------------------- 3. end to end

#[test]
fn the_cooked_layers_composite_to_todays_picture() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    eprintln!("renderer: {}", renderer.adapter());
    let mut cooker = cooker();
    let mut failures = vec![];
    eprintln!(
        "{:<16} {:<8} {:>9} {:>8} {:>9} {:>4}",
        "document", "level", "buffer", "mean", ">16 (%)", "max"
    );
    for (name, path, baked) in documents() {
        let mut one =
            |level: Level, hidden: &[String], missing: &[String], today: &oblique_cook::Rgba8| {
                let got = match cook(&mut cooker, &path, hidden, level) {
                    Ok(g) => g,
                    Err(e) => {
                        failures.push(format!("{name}: {e}"));
                        return;
                    }
                };
                // the plan of the document as the app drew it: a layer hidden here only because its
                // picture is missing is still in the plan, and draws as the striped placeholder
                let plan = if level == Level::Baked {
                    oblique_render::plan_from(got.doc.tree())
                } else {
                    // WORKING: today's composite had the document as it was
                    oblique_render::plan_from_file(&path)
                }
                .unwrap();
                let mut layers = oblique_render::Layers::from_cooked(&got.cooked);
                for id in missing {
                    layers.set_source_missing(id, true);
                }
                let image = match renderer.composite(&plan, &layers, level) {
                    Ok(i) => i,
                    Err(e) => {
                        failures.push(format!("{name} {level:?}: the composite failed: {e}"));
                        return;
                    }
                };
                // the shrunk stripe layers of render-parity are left out (shrunk.rs) and pinned instead
                let excluded = shrunk::shrunk_stripes(&name, &plan, image.width, image.height);
                if name == "render-parity" {
                    match shrunk::pins_the_average(&mut renderer, &plan, &layers, level) {
                        Ok(line) => eprintln!("{line}"),
                        Err(e) => failures.push(format!("{name} {level:?}: {e}")),
                    }
                }
                let Some(d) = dump::diff_outside(&image, today, &excluded) else {
                    failures.push(format!(
                        "{name} {level:?}: composite {}x{}, today's {}x{}",
                        image.width, image.height, today.width, today.height
                    ));
                    return;
                };
                eprintln!(
                    "{:<16} {:<8} {:>9} {:>8.3} {:>9.3} {:>4}",
                    name,
                    format!("{level:?}"),
                    format!("{}x{}", image.width, image.height),
                    d.mean,
                    d.over16 * 100.0,
                    d.max
                );
                let l = composite_limit(&name, level);
                if d.mean > l.mean || d.over16 > l.over16 {
                    failures.push(format!(
                        "{name} {level:?}: mean {:.3} (limit {}), {:.3}% over 16 (limit {}%)",
                        d.mean,
                        l.mean,
                        d.over16 * 100.0,
                        l.over16 * 100.0
                    ));
                }
            };
        one(
            Level::Baked,
            &baked.hidden_for_missing_picture,
            &[],
            &baked.composite,
        );
        if let Ok(Some(working)) = dump::load_working(&name) {
            one(
                Level::Working,
                &working.missing,
                &working.missing,
                &working.composite,
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---------------------------------------------------------------- today's export file

/// `export.png` is what `convertToBlob` made of the export's canvas, the file the render command is
/// held to. It should be the canvas's own pixels: if WebKit's encoder changed colour, the window
/// and the export would differ today.
#[test]
fn todays_export_file_holds_the_pixels_of_the_canvas_it_was_made_from() {
    let mut rows = vec![];
    for name in dump::names() {
        let baked = dump::load_baked(&name).unwrap();
        let export = dump::decode_png(&baked.export).unwrap();
        let d = dump::diff(&export, &baked.composite)
            .unwrap_or_else(|| panic!("{name}: export.png and composite.png differ in size"));
        eprintln!(
            "{name:<16} export.png against composite.png: mean {:.3}, {:.3}% over 16, max {}  {}",
            d.mean,
            d.over16 * 100.0,
            d.max,
            if d.max == 0 { "exactly" } else { "" }
        );
        rows.push((name, d));
    }
    assert!(!rows.is_empty(), "no dumps");
    for (name, d) in rows {
        assert!(
            d.max <= 1,
            "{name}: export.png moved a channel by {}",
            d.max
        );
    }
}

// ---------------------------------------------------------------- the failures

#[test]
fn a_document_whose_picture_is_missing_fails_naming_the_layer_unless_it_is_hidden() {
    // render-parity has a layer, `gone`, whose picture isn't there: today's export refuses it
    let path = dump::document("render-parity").unwrap();
    let mut cooker = cooker();
    let err = cook(&mut cooker, &path, &[], Level::Working).err().unwrap();
    assert!(err.contains("\"gone\": "), "{err}");
    assert!(err.contains("not-there.png not found"), "{err}");
    // hidden by an override, the rest of the document cooks
    let ok = cook(&mut cooker, &path, &["gone".to_string()], Level::Working).unwrap();
    assert!(ok.cooked.layers.iter().all(|l| l.id != "gone"));
}
