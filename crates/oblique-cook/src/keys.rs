//! The cook key: everything a layer's bitmap at a level is made from, a Rust port of
//! `sourceKeyFor` and `descriptorsFor` (`src/cook/prefixCache.ts`) with the mask and driver
//! inputs of `src/scene/maskInputs.ts`.
//!
//! Two equal keys give the same bytes. A layer is stale at a level when nothing is cached there,
//! or the cached key differs from [`cook_key`] now: that comparison replaces the webview's dirty
//! flags, `maskInputsKey`, `textCookKey`'s race guard and `prefixInputsUnchanged`.
//!
//! Correctness posture, as in the TypeScript: a stale hit paints wrong pixels silently, so every
//! input that can change a layer's bytes is folded in, and anything doubtful is simply included
//! (an extra field can only cause a miss, never a wrong hit).
//!
//! What stays out: a layer's own transform (unless one of its masks is document-pinned, or a step
//! has a `spatial` param, which takes the layer's scale: [`layer_scale`]), opacity, blend,
//! visibility and output. A layer drag or an opacity drag never recooks.
//!
//! The raster types the scene holds (`VectorPath`, the mask refs, a text layer) are `Deserialize`
//! only, so they are folded in through their `Debug` form: it names every field, and floats print
//! exactly. A step is canonical JSON: `serde_json::Map` keeps its keys sorted.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use oblique_model::{Catalogue, Level, Op};
use oblique_raster::{raster_rect_for, MaskSpace, RectNode};
use serde_json::{json, Map, Value as Json};

use crate::cook::{layer_scale, resolve_source_path, target_size};
use crate::scene::{
    Driver, Generator, Kind, Layer, Mask, Modifier, Scene, ScriptSource, SpriteSource,
};

/// Everything a layer's bitmap at a level is made from. Two equal keys give the same bytes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CookKey {
    pub source: SourceKey,
    /// The bitmap's size at the level. `(0, 0)` for a text layer, whose size follows from its
    /// shaped glyphs and so from [`SourceKey::Text`].
    pub size: (u32, u32),
    /// One per step of the layer's run: the generator, then every enabled modifier.
    pub steps: Vec<StepKey>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourceKey {
    /// The resolved path and what `stat` says (length and modified time): Replace Image or a
    /// relink changes the path, and a file overwritten in place changes the stamp. A path that
    /// can't be resolved (a relative one in an Untitled document) is the stored string with a
    /// zero stamp; nothing ever reads it.
    Picture { path: PathBuf, stamp: (u64, i128) },
    /// A `pending://` file. `version` counts the times its bytes were put under that name
    /// (`Caches::set_pending`): [`picture_key`] gives 0, and `Caches::key_for` fills it in, so a
    /// file put again under the same name is a different source.
    Pending { path: String, version: u64 },
    /// The generator is step 0.
    Generator,
    /// A script is a source, like a picture: its page is drawn in Rust, and the steps are only the
    /// modifiers. `stamp` is the file's length and modified time and `imports` the sibling files
    /// from the last describe; `colour` and `line_width` are canonical JSON.
    Script {
        path: PathBuf,
        stamp: (u64, i128),
        imports: Vec<(PathBuf, (u64, i128))>,
        params: String,
        seed: Option<i64>,
        units: Option<String>,
        colour: String,
        line_width: String,
        /// The palette as canonical JSON. A palette edit redraws and doesn't run the script, so
        /// it is here and not in the run key.
        palette: String,
        /// What each sprite's pixels come from, in set order. Out of the run key too.
        sprites: Vec<SpriteKey>,
        trusted: bool,
    },
    /// Paths, fill rule, document size.
    Vector { json: String },
    /// A text layer's fields and the document size.
    Text { json: String },
}

/// Where one of a script's sprites comes from: a layer's cooked bitmap, by the write it was read
/// at (so a repainted sprite layer is a different key), or an image file by path and stamp.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SpriteKey {
    Layer { id: String, generation: u64 },
    File { path: PathBuf, stamp: (u64, i128) },
}

/// One step of `stackOf`: the modifier (type, params, enabled, id), its resolved mask and driver
/// inputs, the mask frame when it has either, and the op's registry facts. Canonical JSON, as
/// `descriptorsFor` builds it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StepKey(pub String);

/// A step of a layer's run: the generator (a pixel layer's source when it has no file), or one of
/// its enabled modifiers.
pub(crate) struct Step<'a> {
    pub modifier: &'a Modifier,
    pub generator: bool,
}

/// `stackOf`: what a cook runs over the source, in order. The generator is the stack's first
/// step: transparent page in, drawn page out.
pub(crate) fn stack_of(layer: &Layer) -> Vec<Step<'_>> {
    let mut out = vec![];
    // a script isn't a step: its page is the source, and the steps are only the modifiers
    if let Kind::Pixel {
        generator: Some(Generator::Op(g)),
        ..
    } = &layer.kind
    {
        out.push(Step {
            modifier: g,
            generator: true,
        });
    }
    out.extend(
        layer
            .modifiers
            .iter()
            .filter(|m| m.enabled)
            .map(|modifier| Step {
                modifier,
                generator: false,
            }),
    );
    out
}

/// The cooked rasters a consumer may read, by layer and level: a per-layer, per-level counter
/// bumped on every write, which stands in for `cache.getSeq`. `None` when nothing is held there.
pub type Generations<'a> = dyn Fn(&str, Level) -> Option<u64> + 'a;

/// `OTHER_LEVEL` (`cook.ts`): the preview level a cook at `level` may fall back to.
fn other_level(level: Level) -> Option<Level> {
    match level {
        Level::Draft => Some(Level::Working),
        Level::Working => Some(Level::Draft),
        Level::Baked => None,
    }
}

/// `cachedDriverRaster`'s order: the raster a consumer cooking at `level` reads for the driver
/// layer `name`. That level, else the bake, else the other level. Returns the level read and its
/// generation: the cook reads the same one.
pub fn driver_raster_level(
    name: &str,
    level: Level,
    generations: &Generations<'_>,
) -> Option<(Level, u64)> {
    [Some(level), Some(Level::Baked), other_level(level)]
        .into_iter()
        .flatten()
        .find_map(|l| generations(name, l).map(|g| (l, g)))
}

/// What `stat` says of a file: its length and modified time in nanoseconds since the epoch.
/// `(0, 0)` when it can't be read, which the read then fails on by name.
pub fn stamp_of(path: &Path) -> (u64, i128) {
    let Ok(meta) = std::fs::metadata(path) else {
        return (0, 0);
    };
    let modified = meta
        .modified()
        .ok()
        .map_or(0, |t| match t.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i128,
            Err(e) => -(e.duration().as_nanos() as i128),
        });
    (meta.len(), modified)
}

/// A stored source path as a key: a `pending://` file by its name, anything else resolved
/// against the project's folder and stamped.
pub fn picture_key(stored: &str, project: Option<&Path>) -> SourceKey {
    if stored.starts_with("pending://") {
        return SourceKey::Pending {
            path: stored.to_string(),
            version: 0,
        };
    }
    match resolve_source_path(stored, project) {
        Ok(path) => {
            let stamp = stamp_of(&path);
            SourceKey::Picture { path, stamp }
        }
        Err(_) => SourceKey::Picture {
            path: PathBuf::from(stored),
            stamp: (0, 0),
        },
    }
}

/// A script layer's source key: the file's path and stamp, and the values a run depends on. A file
/// that can't be resolved or read is its stored string with a zero stamp, as a picture's is. The
/// sibling `imports` and `trusted` are filled in by the cache (`Caches::key_for`), which holds the
/// last describe and the trust check.
pub fn script_key(s: &ScriptSource, project: Option<&Path>) -> SourceKey {
    let (path, stamp) = match resolve_source_path(&s.file, project) {
        Ok(path) => {
            let stamp = stamp_of(&path);
            (path, stamp)
        }
        Err(_) => (PathBuf::from(&s.file), (0, 0)),
    };
    SourceKey::Script {
        path,
        stamp,
        imports: vec![],
        params: s.params.to_string(),
        seed: s.seed,
        units: s.units.clone(),
        colour: json!(s.colour).to_string(),
        line_width: json!(s.line_width).to_string(),
        palette: json!(s.palette).to_string(),
        sprites: s
            .sprites
            .iter()
            .map(|sprite| match sprite {
                // the generation is the cache's to say: `cook_key` fills it in
                SpriteSource::Layer { id, .. } => SpriteKey::Layer {
                    id: id.clone(),
                    generation: 0,
                },
                SpriteSource::File { path, .. } => match resolve_source_path(path, project) {
                    Ok(resolved) => {
                        let stamp = stamp_of(&resolved);
                        SpriteKey::File {
                            path: resolved,
                            stamp,
                        }
                    }
                    Err(_) => SpriteKey::File {
                        path: PathBuf::from(path),
                        stamp: (0, 0),
                    },
                },
            })
            .collect(),
        trusted: true,
    }
}

/// A layer sprite is keyed by the raster this level reads for it, as a driver is: the write's
/// generation, so a repainted sprite layer is a different key. `0` when nothing is held yet.
fn read_generations(sprites: &mut [SpriteKey], level: Level, generations: &Generations<'_>) {
    for sprite in sprites {
        if let SpriteKey::Layer { id, generation } = sprite {
            *generation = driver_raster_level(id, level, generations).map_or(0, |(_, g)| g);
        }
    }
}

/// What each of a script's sprites is read from at `level`, in set order: what
/// [`script_key`] says with the layer sprites' generations filled in.
pub fn sprite_keys(
    s: &ScriptSource,
    project: Option<&Path>,
    level: Level,
    generations: &Generations<'_>,
) -> Vec<SpriteKey> {
    let SourceKey::Script { mut sprites, .. } = script_key(s, project) else {
        return vec![];
    };
    read_generations(&mut sprites, level, generations);
    sprites
}

/// `sourceKeyFor`: the identity of a layer's source pixels, before any modifier. The document
/// size is in a vector's or text's key because its raster rect starts from the page
/// (layer-overflow.md). A pixel layer's rect doesn't, and a generator layer's page follows the
/// document through its own `sourceSize`.
pub fn source_key(scene: &Scene, layer: &Layer, project: Option<&Path>) -> SourceKey {
    let document = scene.document_size;
    match &layer.kind {
        Kind::Pixel {
            generator: Some(Generator::Script(s)),
            ..
        } => script_key(s, project),
        Kind::Pixel {
            generator: Some(_), ..
        } => SourceKey::Generator,
        Kind::Pixel { source, .. } => picture_key(source, project),
        Kind::Vector { paths, fill_rule } => SourceKey::Vector {
            json: json!({
                "paths": debug(paths),
                "fillRule": debug(fill_rule),
                "documentSize": document,
            })
            .to_string(),
        },
        Kind::Text(t) => SourceKey::Text {
            json: json!({"text": debug(t), "documentSize": document}).to_string(),
        },
    }
}

fn debug(value: &impl std::fmt::Debug) -> Json {
    Json::String(format!("{value:?}"))
}

/// The bitmap's size at `level`: the raster rect's size times the level's factor. A text
/// layer's rect needs its glyphs shaped, so it has no size here (see [`CookKey::size`]).
pub fn size_at(scene: &Scene, layer: &Layer, level: Level) -> (u32, u32) {
    let rect = match &layer.kind {
        Kind::Pixel { source_size, .. } => raster_rect_for(
            &RectNode::Pixel {
                source_size: *source_size,
            },
            scene.document_size,
        ),
        Kind::Vector { paths, .. } => {
            raster_rect_for(&RectNode::Vector { paths }, scene.document_size)
        }
        Kind::Text(_) => return (0, 0),
    };
    target_size(rect.w, rect.h, level.factor())
}

/// The key `layer`'s bitmap at `level` would be cooked from, now. `generations` says which
/// writes the pixel layers it reads hold at each level (`DriverRasterKey`). `project` is the
/// document's file, which pictures resolve beside.
pub fn cook_key(
    scene: &Scene,
    layer: &Layer,
    level: Level,
    project: Option<&Path>,
    ops: &Catalogue,
    generations: &Generations<'_>,
) -> CookKey {
    let cx = Cx {
        scene,
        project,
        level,
        ops,
        generations,
    };
    let mut source = source_key(scene, layer, project);
    if let SourceKey::Script { sprites, .. } = &mut source {
        read_generations(sprites, level, generations);
    }
    CookKey {
        source,
        size: size_at(scene, layer, level),
        steps: stack_of(layer)
            .iter()
            .map(|s| cx.step_key(layer, s))
            .collect(),
    }
}

struct Cx<'a> {
    scene: &'a Scene,
    project: Option<&'a Path>,
    level: Level,
    ops: &'a Catalogue,
    generations: &'a Generations<'a>,
}

fn modifier_json(m: &Modifier, enabled: bool) -> Json {
    json!({
        "id": m.id,
        "type": m.op,
        "enabled": enabled,
        "params": Json::Object(m.params.iter().cloned().collect::<Map<_, _>>()),
    })
}

/// `hasDocumentPinnedMask([m])`: whether the modifier's mask or driver is sampled through the
/// consumer's current transform. A node-pinned shape mask reads `attachTransform`, which is
/// already inside its ref; every pixel layer is sampled where it sits on the page.
pub(crate) fn document_pinned(m: &Modifier) -> bool {
    if m.driver.is_some() {
        return true;
    }
    match &m.mask {
        None => false,
        Some(Mask::Pixel { .. }) => true,
        Some(Mask::Shape { reference, .. }) => reference.space != Some(MaskSpace::Node),
    }
}

impl Cx<'_> {
    /// `descriptorsFor`, one step.
    fn step_key(&self, layer: &Layer, step: &Step<'_>) -> StepKey {
        let m = step.modifier;
        // the generator draws on a transparent page: no mask, no driver
        let (mask, driver) = if step.generator {
            (None, None)
        } else {
            (m.mask.as_ref(), m.driver.as_ref())
        };
        let resolved_mask = mask.map_or(Json::Null, |mask| self.resolved_mask(mask, &mut vec![]));
        let resolved_driver = driver.map_or(Json::Null, |d| self.resolved_driver(d, &mut vec![]));
        let frame = if mask.is_none() && driver.is_none() {
            Json::Null
        } else {
            let mut frame = json!({
                "documentSize": self.scene.document_size,
                "extent": layer.extent(self.scene.document_size),
            });
            if document_pinned(m) {
                frame["consumerTransform2d"] = layer
                    .transform
                    .and_then(|t| serde_json::to_value(t).ok())
                    .unwrap_or(Json::Null);
            }
            frame
        };
        let mut key = Map::new();
        key.insert("modifier".into(), modifier_json(m, true));
        key.insert("mask".into(), resolved_mask);
        key.insert("driver".into(), resolved_driver);
        if !frame.is_null() {
            key.insert("maskFrame".into(), frame);
        }
        key.insert("op".into(), self.op_facts(&m.op));
        // a spatial param is sent over the layer's scale (`spatial_factor`), so a rescaled layer
        // is a different request. Only at a scale other than 1, so no other key changes.
        let scale = layer_scale(layer.transform.as_ref());
        if scale != 1.0 && self.has_spatial(&m.op) {
            key.insert("layerScale".into(), json!(scale));
        }
        StepKey(Json::Object(key).to_string())
    }

    /// Whether the op has a `spatial` param. An op the catalogue lacks is sent unscaled.
    fn has_spatial(&self, name: &str) -> bool {
        self.ops.0.iter().find(|o| o.name == name).is_some_and(|o| {
            o.params
                .iter()
                .any(|p| p.scale.as_deref() == Some("spatial"))
        })
    }

    /// The op's registry facts: what changes how params are prepared or whether a plane or a
    /// histogram is asked for. `null` for an op the catalogue lacks: a cook that ran before
    /// `list_ops` answered passed params through unscaled, and its bytes must not match once the
    /// registry is known.
    fn op_facts(&self, name: &str) -> Json {
        let Some(op) = self.ops.0.iter().find(|o| o.name == name) else {
            return Json::Null;
        };
        op_facts_of(op)
    }

    /// `resolvedMaskInput`.
    fn resolved_mask(&self, mask: &Mask, seen: &mut Vec<String>) -> Json {
        match mask {
            Mask::Pixel { layer, reference } => json!({
                "ref": {"layer": layer, "ref": debug(reference)},
                "driver": self.driver_inputs(self.scene.layer(layer), seen),
            }),
            Mask::Shape { layer, reference } => {
                let target = self.scene.layer(layer);
                let transform = |t: &Layer| {
                    t.transform
                        .and_then(|t| serde_json::to_value(t).ok())
                        .unwrap_or(Json::Null)
                };
                let geometry = match target.map(|t| (t, &t.kind)) {
                    Some((t, Kind::Vector { paths, fill_rule })) => json!({
                        "paths": debug(paths), "fillRule": debug(fill_rule),
                        "transform2d": transform(t),
                    }),
                    // what shapes the glyph mask: the spec fields and position; the fill and
                    // stroke colours don't (the mask is glyph fill only)
                    Some((t, Kind::Text(text))) => json!({
                        "text": {
                            "content": text.content, "font": debug(&text.font),
                            "fontSize": text.font_size, "tracking": text.tracking,
                            "kerning": text.kerning, "lineHeight": text.line_height,
                            "align": debug(&text.align), "position": debug(&text.position),
                        },
                        "transform2d": transform(t),
                    }),
                    _ => Json::Null,
                };
                json!({"ref": {"layer": layer, "ref": debug(reference)}, "geometry": geometry})
            }
        }
    }

    /// `resolvedDriverInput`: a driver's numbers plus everything its layer's raster comes from.
    fn resolved_driver(&self, driver: &Driver, seen: &mut Vec<String>) -> Json {
        json!({
            "driver": debug(driver),
            "layer": self.driver_inputs(self.scene.layer(&driver.layer), seen),
        })
    }

    /// `driverInputs`: a pixel driver is keyed by everything its cooked raster comes from: its
    /// source, its own modifiers and their masks and drivers (followed through other layers, a
    /// cycle cut where it closes), its lock state (a locked driver is read from its bake), where
    /// it sits (it is sampled through `transform` and `sourceSize`) and the raster this level
    /// reads, so a driver's recook always reads as a change.
    fn driver_inputs(&self, driver: Option<&Layer>, seen: &mut Vec<String>) -> Json {
        let Some(driver) = driver else {
            return Json::Null;
        };
        let Kind::Pixel {
            source_size,
            generator,
            ..
        } = &driver.kind
        else {
            return Json::Null;
        };
        if seen.contains(&driver.id) {
            return json!({"cycle": driver.id});
        }
        seen.push(driver.id.clone());
        let masks: Vec<Json> = driver
            .modifiers
            .iter()
            .map(|m| {
                m.mask
                    .as_ref()
                    .map_or(Json::Null, |k| self.resolved_mask(k, seen))
            })
            .collect();
        let drivers: Vec<Json> = driver
            .modifiers
            .iter()
            .map(|m| {
                m.driver
                    .as_ref()
                    .map_or(Json::Null, |d| self.resolved_driver(d, seen))
            })
            .collect();
        seen.pop();
        let raster = driver_raster_level(&driver.id, self.level, self.generations)
            .map_or(Json::Null, |(l, g)| {
                Json::String(format!("{}:{g}", l.name()))
            });
        json!({
            "source": debug(&source_key(self.scene, driver, self.project)),
            "sourceSize": source_size,
            "generator": match generator {
                Some(Generator::Op(g)) => modifier_json(g, true),
                // a script's own source key (above) carries it; nothing more is in the driver's key
                _ => Json::Null,
            },
            "transform2d": driver.transform.and_then(|t| serde_json::to_value(t).ok()),
            "locked": driver.locked,
            "modifiers": driver.modifiers.iter().map(|m| modifier_json(m, m.enabled)).collect::<Vec<_>>(),
            "masks": masks,
            "drivers": drivers,
            "raster": raster,
        })
    }
}

/// An op's registry facts for a step key.
fn op_facts_of(op: &Op) -> Json {
    let mut facts = Map::new();
    facts.insert("backend".into(), json!(op.backend));
    facts.insert(
        "spatial".into(),
        json!(op
            .params
            .iter()
            .filter(|p| p.scale.as_deref() == Some("spatial"))
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()),
    );
    // which drivers the op offers decides whether a driver's plane is sent at all
    if !op.drivers.is_empty() {
        facts.insert(
            "drivers".into(),
            json!(op
                .drivers
                .iter()
                .map(|d| d.kind.as_str())
                .collect::<Vec<_>>()),
        );
    }
    // an op that draws a histogram of its input: a stored prefix past it was built without
    // asking (registry not answered yet), so it must not stand in for a cook
    if op.histogram {
        facts.insert("histogram".into(), json!(true));
    }
    Json::Object(facts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oblique_model::{OpDriver, OpParam, Transform2D};
    use oblique_raster::{
        Anchor, FillRule, PixelChannel, PixelMaskRef, Point, VectorMaskRef, VectorPath,
    };
    use oblique_text::{Align, FontRef};
    use rhizome_core::NodeId;
    use std::collections::HashMap;

    use crate::scene::TextLayer;

    pub(crate) fn op(name: &str, spatial: bool, histogram: bool, drivers: &[&str]) -> Op {
        Op {
            name: name.into(),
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
                scale: spatial.then(|| "spatial".to_string()),
                hard_max: false,
            }],
            drivers: drivers
                .iter()
                .map(|k| OpDriver {
                    kind: (*k).into(),
                    label: None,
                    description: None,
                })
                .collect(),
            backend: "python".into(),
            histogram,
        }
    }

    fn ops() -> Catalogue {
        Catalogue(vec![
            op("gaussian_blur", true, false, &["radius"]),
            op("levels", false, true, &[]),
        ])
    }

    const T1: Transform2D = Transform2D {
        x: 0.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
    };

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

    fn layer(id: &str, kind: Kind, modifiers: Vec<Modifier>) -> Layer {
        Layer {
            id: id.into(),
            node: NodeId::from_u128(0),
            label: id.into(),
            kind,
            visible: true,
            locked: false,
            transform: Some(T1),
            modifiers,
            reads: vec![],
        }
    }

    fn pixel(id: &str, modifiers: Vec<Modifier>) -> Layer {
        layer(
            id,
            Kind::Pixel {
                source: format!("/{id}.png"),
                source_size: [800.0, 400.0],
                generator: None,
            },
            modifiers,
        )
    }

    fn scene(layers: Vec<Layer>) -> Scene {
        Scene {
            document_size: [800.0, 400.0],
            background: None,
            layers,
        }
    }

    fn no_generations(_: &str, _: Level) -> Option<u64> {
        None
    }

    fn steps(scene: &Scene, id: &str, level: Level, gens: &Generations<'_>) -> Vec<StepKey> {
        key_of(scene, id, level, gens, &ops()).steps
    }

    fn key_of(
        scene: &Scene,
        id: &str,
        level: Level,
        gens: &Generations<'_>,
        ops: &Catalogue,
    ) -> CookKey {
        cook_key(scene, scene.layer(id).unwrap(), level, None, ops, gens)
    }

    fn step_json(k: &StepKey) -> Json {
        serde_json::from_str(&k.0).unwrap()
    }

    // ---- descriptorsFor

    #[test]
    fn a_step_per_enabled_modifier_in_stack_order() {
        let mut off = blur("b", 2.0);
        off.enabled = false;
        let s = scene(vec![pixel("n1", vec![blur("a", 1.0), off, blur("c", 3.0)])]);
        let k = steps(&s, "n1", Level::Draft, &no_generations);
        assert_eq!(k.len(), 2);
        assert!(k[0].0.contains("\"id\":\"a\""));
        assert!(k[1].0.contains("\"id\":\"c\""));
    }

    #[test]
    fn params_are_document_space_so_a_step_is_the_same_at_every_level() {
        let s = scene(vec![pixel("n1", vec![blur("a", 8.0)])]);
        let draft = steps(&s, "n1", Level::Draft, &no_generations);
        let working = steps(&s, "n1", Level::Working, &no_generations);
        assert_eq!(draft, working);
        assert_eq!(
            step_json(&draft[0])["modifier"]["params"],
            json!({"radius": 8.0})
        );
    }

    #[test]
    fn a_step_changes_with_a_param_the_order_or_the_enabled_set() {
        let key = |mods: Vec<Modifier>| {
            steps(
                &scene(vec![pixel("n1", mods)]),
                "n1",
                Level::Draft,
                &no_generations,
            )
        };
        let base = key(vec![blur("a", 1.0), blur("b", 2.0)]);
        assert_ne!(key(vec![blur("a", 9.0), blur("b", 2.0)])[0], base[0]);
        assert_ne!(key(vec![blur("b", 2.0), blur("a", 1.0)]), base);
        let mut off = blur("b", 2.0);
        off.enabled = false;
        assert_eq!(key(vec![blur("a", 1.0), off]), vec![base[0].clone()]);
    }

    #[test]
    fn a_step_is_sensitive_to_the_op_registry() {
        // an op unknown at cook time passed its params through unscaled
        let s = scene(vec![pixel("n1", vec![blur("a", 8.0)])]);
        let known = key_of(&s, "n1", Level::Draft, &no_generations, &ops()).steps;
        let unknown = key_of(
            &s,
            "n1",
            Level::Draft,
            &no_generations,
            &Catalogue::default(),
        )
        .steps;
        assert_ne!(known, unknown);
        assert_eq!(step_json(&unknown[0])["op"], Json::Null);
        assert_eq!(
            step_json(&known[0])["op"],
            json!({"backend": "python", "spatial": ["radius"], "drivers": ["radius"]})
        );
    }

    #[test]
    fn a_histogram_op_says_so_and_a_registry_that_gained_it_misses() {
        let levels = Modifier {
            id: "l".into(),
            op: "levels".into(),
            enabled: true,
            params: vec![],
            mask: None,
            driver: None,
        };
        let s = scene(vec![pixel("n1", vec![levels])]);
        let with = key_of(&s, "n1", Level::Draft, &no_generations, &ops()).steps;
        let without = key_of(
            &s,
            "n1",
            Level::Draft,
            &no_generations,
            &Catalogue(vec![op("levels", false, false, &[])]),
        )
        .steps;
        assert_eq!(step_json(&with[0])["op"]["histogram"], json!(true));
        assert!(step_json(&without[0])["op"].get("histogram").is_none());
        assert_ne!(with, without);
    }

    // ---- masks

    fn path(x: f64) -> Vec<VectorPath> {
        vec![VectorPath {
            closed: true,
            anchors: vec![
                Anchor {
                    point: Point { x, y: 0.0 },
                    handle_in: None,
                    handle_out: None,
                },
                Anchor {
                    point: Point { x: 10.0, y: 10.0 },
                    handle_in: None,
                    handle_out: None,
                },
            ],
        }]
    }

    fn vector(id: &str, paths: Vec<VectorPath>) -> Layer {
        layer(
            id,
            Kind::Vector {
                paths,
                fill_rule: FillRule::Nonzero,
            },
            vec![],
        )
    }

    fn shape_ref(feather: f64, node_pinned: bool) -> VectorMaskRef {
        VectorMaskRef {
            feather_px: feather,
            expand: 0.0,
            invert: false,
            space: node_pinned.then_some(MaskSpace::Node),
            attach_transform: node_pinned.then_some(T1),
        }
    }

    fn masked(mods: Vec<Modifier>, mask_on: &[usize], reference: VectorMaskRef) -> Layer {
        let mods = mods
            .into_iter()
            .enumerate()
            .map(|(i, mut m)| {
                if mask_on.contains(&i) {
                    m.mask = Some(Mask::Shape {
                        layer: "v1".into(),
                        reference,
                    });
                }
                m
            })
            .collect();
        pixel("n1", mods)
    }

    fn with_transform(mut l: Layer, x: f64) -> Layer {
        l.transform = Some(Transform2D { x, ..T1 });
        l
    }

    #[test]
    fn a_mask_folds_in_its_ref_and_the_target_geometry() {
        let key = |reference, target: Layer| {
            steps(
                &scene(vec![masked(vec![blur("a", 1.0)], &[0], reference), target]),
                "n1",
                Level::Draft,
                &no_generations,
            )
        };
        let base = key(shape_ref(0.0, false), vector("v1", path(0.0)));
        assert_ne!(key(shape_ref(3.0, false), vector("v1", path(0.0))), base);
        assert_ne!(key(shape_ref(0.0, false), vector("v1", path(5.0))), base);
    }

    #[test]
    fn a_document_pinned_mask_takes_the_consumers_transform() {
        let key = |x| {
            steps(
                &scene(vec![
                    with_transform(masked(vec![blur("a", 1.0)], &[0], shape_ref(0.0, false)), x),
                    vector("v1", path(0.0)),
                ]),
                "n1",
                Level::Draft,
                &no_generations,
            )
        };
        assert_ne!(key(0.0), key(5.0));
    }

    #[test]
    fn a_node_pinned_mask_leaves_the_consumers_transform_out() {
        let key = |x| {
            steps(
                &scene(vec![
                    with_transform(masked(vec![blur("a", 1.0)], &[0], shape_ref(0.0, true)), x),
                    vector("v1", path(0.0)),
                ]),
                "n1",
                Level::Draft,
                &no_generations,
            )
        };
        assert_eq!(key(0.0), key(5.0));
    }

    #[test]
    fn pinning_is_decided_per_modifier() {
        // an unmasked prefix modifier ignores the consumer move
        let key = |x| {
            steps(
                &scene(vec![
                    with_transform(
                        masked(
                            vec![blur("a", 1.0), blur("b", 2.0)],
                            &[1],
                            shape_ref(0.0, false),
                        ),
                        x,
                    ),
                    vector("v1", path(0.0)),
                ]),
                "n1",
                Level::Draft,
                &no_generations,
            )
        };
        let (a, b) = (key(0.0), key(9.0));
        assert_eq!(a[0], b[0]);
        assert_ne!(a[1], b[1]);
    }

    #[test]
    fn a_mask_whose_target_is_gone_is_no_geometry_as_the_cook_reads_it() {
        let s = scene(vec![masked(
            vec![blur("a", 1.0)],
            &[0],
            shape_ref(0.0, false),
        )]);
        let k = steps(&s, "n1", Level::Draft, &no_generations);
        assert_eq!(step_json(&k[0])["mask"]["geometry"], Json::Null);
    }

    // ---- sourceKeyFor

    fn doc_size(mut s: Scene, size: [f64; 2]) -> Scene {
        s.document_size = size;
        s
    }

    fn text_layer(id: &str, content: &str, x: f64) -> Layer {
        layer(
            id,
            Kind::Text(Box::new(TextLayer {
                content: content.into(),
                font: FontRef {
                    family: "F".into(),
                    style: "R".into(),
                    postscript_name: "F".into(),
                    weight: 400,
                    italic: false,
                    category: "unknown".into(),
                },
                font_size: 10.0,
                tracking: 0.0,
                kerning: 100.0,
                line_height: 1.0,
                align: Align::Left,
                fill: Some("#fff".into()),
                stroke: None,
                position: Point { x, y: 0.0 },
            })),
            vec![],
        )
    }

    fn source_of(s: &Scene, id: &str) -> SourceKey {
        source_key(s, s.layer(id).unwrap(), None)
    }

    #[test]
    fn a_vector_source_is_its_content_so_an_anchor_move_changes_it() {
        let v = |x| source_of(&scene(vec![vector("v", path(x))]), "v");
        assert_eq!(v(0.0), v(0.0));
        assert_ne!(v(0.0), v(1.0));
    }

    #[test]
    fn a_vector_or_text_source_has_the_document_size_in_it_and_a_pixel_one_does_not() {
        let layers = || {
            vec![
                vector("v", path(0.0)),
                text_layer("t", "HI", 0.0),
                pixel("p", vec![]),
            ]
        };
        let a = scene(layers());
        let b = doc_size(scene(layers()), [400.0, 800.0]);
        assert_ne!(source_of(&a, "v"), source_of(&b, "v"));
        assert_ne!(source_of(&a, "t"), source_of(&b, "t"));
        assert_eq!(source_of(&a, "p"), source_of(&b, "p"));
    }

    #[test]
    fn a_text_source_follows_content_and_position_and_ignores_transform() {
        let t = |content: &str, x: f64, tx: f64| {
            let l = with_transform(text_layer("t", content, x), tx);
            source_of(&scene(vec![l]), "t")
        };
        let base = t("HI", 0.0, 0.0);
        assert_ne!(t("BYE", 0.0, 0.0), base);
        assert_ne!(t("HI", 1.0, 0.0), base);
        assert_eq!(t("HI", 0.0, 9.0), base);
    }

    #[test]
    fn a_generator_source_is_the_generator_and_the_size_is_its_pages() {
        let mut g = pixel("g", vec![]);
        g.kind = Kind::Pixel {
            source: String::new(),
            source_size: [800.0, 400.0],
            generator: Some(Generator::Op(blur("gen", 1.0))),
        };
        let s = scene(vec![g]);
        let k = key_of(&s, "g", Level::Draft, &no_generations, &ops());
        assert_eq!(k.source, SourceKey::Generator);
        assert_eq!(k.size, (100, 50));
        // the generator is step 0
        assert_eq!(k.steps.len(), 1);
        assert!(k.steps[0].0.contains("\"id\":\"gen\""));
    }

    #[test]
    fn a_pending_path_is_a_source_of_its_own_and_an_unresolvable_one_has_no_stamp() {
        assert_eq!(
            picture_key("pending://depth/a.png", None),
            SourceKey::Pending {
                path: "pending://depth/a.png".into(),
                version: 0
            }
        );
        assert_eq!(
            picture_key("pic.png", None),
            SourceKey::Picture {
                path: PathBuf::from("pic.png"),
                stamp: (0, 0)
            }
        );
        // resolved beside the project, a missing file stamps as nothing
        assert_eq!(
            picture_key("pic.png", Some(Path::new("/nowhere/doc.oblique"))),
            SourceKey::Picture {
                path: PathBuf::from("/nowhere/pic.png"),
                stamp: (0, 0)
            }
        );
    }

    // ---- the size at a level

    #[test]
    fn the_size_follows_the_level_and_the_pixel_layers_source_size() {
        let s = scene(vec![pixel("p", vec![])]);
        let at = |level| key_of(&s, "p", level, &no_generations, &ops()).size;
        assert_eq!(at(Level::Draft), (100, 50));
        assert_eq!(at(Level::Working), (400, 200));
        assert_eq!(at(Level::Baked), (800, 400));
        let t = scene(vec![text_layer("t", "HI", 0.0)]);
        assert_eq!(
            key_of(&t, "t", Level::Draft, &no_generations, &ops()).size,
            (0, 0)
        );
    }

    // ---- what moves a layer's key

    #[test]
    fn a_transform_move_leaves_a_pixel_layers_key_alone() {
        let key = |x| {
            let s = scene(vec![with_transform(pixel("p", vec![blur("a", 1.0)]), x)]);
            key_of(&s, "p", Level::Draft, &no_generations, &ops())
        };
        assert_eq!(key(0.0), key(40.0));
    }

    #[test]
    fn a_rescale_stales_a_spatial_step_and_nothing_else() {
        let rescaled = |sx: f64, sy: f64, rotation: f64, x: f64| {
            let mut flat = blur("l", 0.0);
            flat.op = "levels".into();
            let mut l = pixel("p", vec![blur("a", 1.0), flat]);
            l.transform = Some(Transform2D {
                x,
                scale_x: sx,
                scale_y: sy,
                rotation,
                ..T1
            });
            let s = scene(vec![l]);
            key_of(&s, "p", Level::Draft, &no_generations, &ops()).steps
        };
        let base = rescaled(1.0, 1.0, 0.0, 0.0);
        let big = rescaled(2.0, 2.0, 0.0, 0.0);
        assert_ne!(big[0], base[0], "the blur's radius is sent over the scale");
        assert_eq!(big[1], base[1], "levels has no spatial param");
        // sqrt(|sx * sy|): the same scale however it is split, and a move or a turn leaves it
        assert_eq!(rescaled(4.0, 1.0, 0.0, 0.0), big);
        assert_eq!(rescaled(-2.0, 2.0, 0.5, 30.0)[0], big[0]);
        // a scale that can't divide is the scale 1
        assert_eq!(rescaled(0.0, 2.0, 0.0, 0.0), base);
    }

    #[test]
    fn a_transform_move_stales_a_consumer_with_a_document_pinned_mask() {
        let key = |x| {
            let s = scene(vec![
                with_transform(masked(vec![blur("a", 1.0)], &[0], shape_ref(0.0, false)), x),
                vector("v1", path(0.0)),
            ]);
            key_of(&s, "n1", Level::Draft, &no_generations, &ops())
        };
        assert_ne!(key(0.0), key(40.0));
    }

    fn driven_by_pixel() -> Scene {
        let mut consumer = pixel("c", vec![blur("a", 1.0), blur("m", 4.0)]);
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
        scene(vec![pixel("depth", vec![blur("d1", 2.0)]), consumer])
    }

    #[test]
    fn a_drivers_recook_stales_its_consumer_at_that_level_only_and_from_the_masked_step_on() {
        let s = scene_clone(&driven_by_pixel());
        let writes: HashMap<(&str, Level), u64> =
            [(("depth", Level::Draft), 1), (("depth", Level::Working), 2)].into();
        let gens = |writes: HashMap<(&'static str, Level), u64>| {
            move |n: &str, l: Level| {
                writes
                    .iter()
                    .find(|((name, level), _)| *name == n && *level == l)
                    .map(|(_, g)| *g)
            }
        };
        let before = gens(writes.clone());
        let mut again = writes.clone();
        again.insert(("depth", Level::Draft), 7); // the driver recooked at DRAFT
        let after = gens(again);

        let draft_before = key_of(&s, "c", Level::Draft, &before, &ops());
        let draft_after = key_of(&s, "c", Level::Draft, &after, &ops());
        assert_ne!(draft_before, draft_after);
        // the unmasked step before the driver's read stays reusable
        assert_eq!(draft_before.steps[0], draft_after.steps[0]);
        assert_ne!(draft_before.steps[1], draft_after.steps[1]);
        // WORKING read its own write, which didn't move
        assert_eq!(
            key_of(&s, "c", Level::Working, &before, &ops()),
            key_of(&s, "c", Level::Working, &after, &ops())
        );
    }

    #[test]
    fn a_driver_is_read_from_the_bake_and_then_the_other_level_when_its_own_level_has_nothing() {
        let gens = |n: &str, l: Level| match (n, l) {
            ("depth", Level::Baked) => Some(5),
            ("only-working", Level::Working) => Some(3),
            _ => None,
        };
        assert_eq!(
            driver_raster_level("depth", Level::Draft, &gens),
            Some((Level::Baked, 5))
        );
        assert_eq!(
            driver_raster_level("only-working", Level::Draft, &gens),
            Some((Level::Working, 3))
        );
        assert_eq!(
            driver_raster_level("only-working", Level::Baked, &gens),
            None
        );
        assert_eq!(driver_raster_level("ghost", Level::Draft, &gens), None);
    }

    #[test]
    fn a_drivers_own_stack_and_place_are_in_the_consumers_step() {
        let base = {
            let s = driven_by_pixel();
            key_of(&s, "c", Level::Draft, &no_generations, &ops()).steps
        };
        let mut restacked = driven_by_pixel();
        restacked.layers[0].modifiers = vec![blur("d1", 3.0)];
        assert_ne!(
            key_of(&restacked, "c", Level::Draft, &no_generations, &ops()).steps[1],
            base[1]
        );
        let mut moved = driven_by_pixel();
        moved.layers[0].transform = Some(Transform2D { x: 4.0, ..T1 });
        assert_ne!(
            key_of(&moved, "c", Level::Draft, &no_generations, &ops()).steps[1],
            base[1]
        );
        // and the unmasked step before it doesn't care
        assert_eq!(
            key_of(&moved, "c", Level::Draft, &no_generations, &ops()).steps[0],
            base[0]
        );
    }

    #[test]
    fn two_layers_that_drive_each_other_cut_the_cycle_instead_of_looping() {
        let mut s = driven_by_pixel();
        s.layers[0].modifiers[0].mask = Some(Mask::Pixel {
            layer: "c".into(),
            reference: PixelMaskRef {
                channel: PixelChannel::Alpha,
                low: 0.0,
                high: 1.0,
                invert: false,
            },
        });
        let k = key_of(&s, "c", Level::Draft, &no_generations, &ops());
        assert!(k.steps[1].0.contains("cycle"));
    }

    #[test]
    fn a_page_resize_stales_vector_text_and_generator_layers_but_not_a_pixel_one() {
        let mut generator = pixel("g", vec![]);
        generator.kind = Kind::Pixel {
            source: String::new(),
            source_size: [800.0, 400.0],
            generator: Some(Generator::Op(blur("gen", 1.0))),
        };
        let layers = |generator_page: [f64; 2]| {
            let mut g = generator.clone();
            if let Kind::Pixel { source_size, .. } = &mut g.kind {
                *source_size = generator_page;
            }
            vec![
                pixel("p", vec![blur("a", 1.0)]),
                vector("v", path(0.0)),
                text_layer("t", "HI", 0.0),
                g,
            ]
        };
        // `document.set_size` moves a generator layer's `sourceSize` with the page
        let before = scene(layers([800.0, 400.0]));
        let after = doc_size(scene(layers([400.0, 800.0])), [400.0, 800.0]);
        let key = |s: &Scene, id: &str| key_of(s, id, Level::Draft, &no_generations, &ops());
        assert_eq!(key(&before, "p"), key(&after, "p"));
        for id in ["v", "t", "g"] {
            assert_ne!(key(&before, id), key(&after, id), "{id}");
        }
    }

    fn scene_clone(s: &Scene) -> Scene {
        s.clone()
    }
}
