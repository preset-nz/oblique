//! The cook: every layer a composite at a level draws, cooked from a [`Scene`] read from the document's tree. The model
//! is `renderFullRes` with `cookNodeFullRes` (`src/project/export.ts`, `src/cook/cook.ts`),
//! generalised to a level: one-shot, no cache, drivers cooked first and a failure stops the run
//! rather than being replaced by something else. Where it differs from them, on purpose:
//!
//! - a driver layer is cooked once per run, not again for each layer that reads it (ops are
//!   deterministic, so the bytes are the same);
//! - a locked layer is read from its bake and given back as [`Level::Baked`] whatever level was
//!   asked, and a locked layer with no bake is cooked at full size.
//!
//! Not ported, because they exist only for a document that changes while a cook is in flight: the
//! prefix cache, `lastStack` splitting, the race guards, `clearDirty`, histograms, the last-cook
//! readout and the toast burst.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use oblique_image::{decode, resize};
use oblique_model::{Catalogue, Level, Oblique, Op, Rgba8};
use oblique_raster::{
    raster_rect_for, rasterize_pixel_mask, rasterize_text, rasterize_vector, rasterize_vector_mask,
    PixelMask, Point, RasterRect, RectNode, TextRaster, TextStyle, VectorMask, VectorPath,
    VectorRaster,
};
use oblique_text::{effective_font, widen, TextSpec};
use rhizome_core::{IdSource, Tree};
use rhizome_pom::{Document, FileStore};
use serde_json::{json, Map, Value as Json};

use crate::scene::{read_scene, Background, Driver, Kind, Layer, Mask, Modifier, Scene, TextLayer};
use crate::sidecar::{is_cancelled, Launch, Sidecar, SidecarLink, REQUEST_TIMEOUT};
use crate::{Cancel, CookError, Progress, SourceFailure};

/// How long a request may take at [`Level::Baked`], where a full-size Hatch can take a while.
/// Below it a request has `REQUEST_TIMEOUT`, as the app gives one.
pub const BAKED_TIMEOUT: Duration = Duration::from_secs(300);

/// One change to a document in memory, path-addressed: the node's `at`, the value's `key` (a
/// layer prop, a transform, `enabled` or `params.<name>`) and its `value` as JSON.
#[derive(Clone, Debug, PartialEq)]
pub struct Override {
    pub at: String,
    pub key: String,
    pub value: Json,
}

/// What a cook makes: every layer the composite draws at `level`, bottom-up.
#[derive(Debug)]
pub struct Cooked {
    pub level: Level,
    /// The plan's order: the visible layers, bottom first.
    pub layers: Vec<CookedLayer>,
    /// The decoded background picture, at its natural size. A colour background needs nothing.
    pub background: Option<Rgba8>,
}

#[derive(Debug)]
pub struct CookedLayer {
    /// The layer's tree name: what `oblique_render::Layers` is keyed by.
    pub id: String,
    /// `Baked` for a locked layer, whatever level was asked.
    pub level: Level,
    pub bitmap: Rgba8,
    /// Where the bitmap sits in document px; `None` for a pixel layer, which spans its
    /// `sourceSize`.
    pub rect: Option<RasterRect>,
}

/// One request the cook sent the sidecar and its answer, shown to a [`Tap`].
pub struct Tapped<'a> {
    /// The layer (its tree name) the request cooks.
    pub layer: &'a str,
    /// The request header less its `id`.
    pub header: &'a Json,
    pub payload: &'a [u8],
    pub response: &'a [u8],
    pub elapsed: Duration,
}

/// Called after every sidecar `cook` request. Tests hold the requests to what the app sent.
pub type Tap = Box<dyn FnMut(&Tapped<'_>)>;

pub struct Cooker {
    link: Box<dyn SidecarLink>,
    ops: Arc<Catalogue>,
    tap: Option<Tap>,
    calls: usize,
    cancel: Option<Cancel>,
    /// Whether a locked layer's bake on disk is read (the default) or the layer is cooked.
    use_bakes: bool,
}

impl Cooker {
    /// Spawns a sidecar of its own (the CLI's) and asks it for `list_ops`.
    pub fn start(launch: &Launch) -> Result<Cooker, CookError> {
        Cooker::over(Sidecar::spawn(launch)?)
    }

    /// Cooks over `link` (the app's [`crate::shared::Shared`], say) and asks it for `list_ops`.
    /// A `Cooker` isn't `Send`; build it on the thread that uses it, with a clone of the link.
    pub fn over(link: impl SidecarLink + 'static) -> Result<Cooker, CookError> {
        let mut link = link;
        let (ops, _raw) = link.list_ops()?;
        Ok(Cooker {
            link: Box::new(link),
            ops: Arc::new(ops),
            tap: None,
            calls: 0,
            cancel: None,
            use_bakes: true,
        })
    }

    /// Replaces the op catalogue the cook reads `backend`, `scale` and `drivers` from, and opens
    /// documents with. The sidecar still runs what it is sent. A seam for a test of what the
    /// sidecar has no op for (the `rust` backend).
    pub fn with_catalogue(mut self, ops: Catalogue) -> Cooker {
        self.ops = Arc::new(ops);
        self
    }

    /// The catalogue to open a document with: without it, modifiers load as unknown nodes.
    pub fn catalogue(&self) -> Arc<Catalogue> {
        Arc::clone(&self.ops)
    }

    /// Sees every sidecar `cook` request from now on.
    pub fn set_tap(&mut self, tap: Option<Tap>) {
        self.tap = tap;
    }

    /// The flag that stops a cook: looked at before each layer and while a sidecar request is
    /// waited on (`CookError::Cancelled`). A request in flight on a shared sidecar is abandoned,
    /// not killed.
    pub fn set_cancel(&mut self, cancel: Option<Cancel>) {
        self.cancel = cancel;
    }

    /// Whether a locked layer reads its bake from `<project>.baked/` (the default). With `false`
    /// every locked layer is cooked fresh at BAKED: what an export of a document with unsaved
    /// changes wants, since a bake on disk may be older than the lock.
    pub fn use_bakes(&mut self, yes: bool) {
        self.use_bakes = yes;
    }

    /// How many `cook` requests the sidecar has been sent.
    pub fn sidecar_calls(&self) -> usize {
        self.calls
    }

    /// Opens `path` with the live catalogue, applies `overrides` to the copy in memory as one
    /// `values.set` (the whole batch applies or none of it does), and never writes the file.
    pub fn open(
        &self,
        path: &Path,
        overrides: &[Override],
    ) -> Result<Document<Oblique>, CookError> {
        let (mut doc, _report) =
            Document::<Oblique>::open_in(self.catalogue(), FileStore, path, IdSource::sequential())
                .map_err(|e| CookError::Document(format!("{}: {e}", path.display())))?;
        if !overrides.is_empty() {
            // Oblique's own `values.set`: one edit, so a refusal anywhere leaves the document as it
            // was, under the app's rules (a locked layer refuses its transform and its modifiers,
            // a value is checked against its schema). Nothing writes around the object model.
            let changes: Vec<Json> = overrides
                .iter()
                .map(|o| json!({"at": o.at, "key": o.key, "value": o.value}))
                .collect();
            doc.run("values.set", &json!({ "changes": changes }))
                .map_err(|e| CookError::Override(e.to_string()))?;
        }
        Ok(doc)
    }

    /// Every layer the composite at `level` draws, cooked. `project_path` is the document's file:
    /// pictures resolve beside it, and locked layers read `<project>.baked/<id>.png`; `None` is a
    /// document with no file yet (Untitled), whose relative sources can't be resolved. The first
    /// failure stops the cook, naming the layer; there is no partial result.
    pub fn cook(
        &mut self,
        tree: &Tree,
        project_path: Option<&Path>,
        level: Level,
    ) -> Result<Cooked, CookError> {
        self.cook_with(tree, project_path, level, &mut |_| {})
    }

    /// [`cook`](Cooker::cook), told before each visible layer's cook: `done` of `total` (the
    /// plan's layers, not the drivers cooked on their behalf) and its label.
    pub fn cook_with(
        &mut self,
        tree: &Tree,
        project_path: Option<&Path>,
        level: Level,
        on_layer: &mut dyn FnMut(Progress<'_>),
    ) -> Result<Cooked, CookError> {
        let scene = read_scene(tree)?;
        self.cook_scene(&scene, project_path, level, on_layer)
    }

    /// [`cook_with`](Cooker::cook_with) on a scene already read: the cook needs no tree. A caller
    /// that can't hold the document while it cooks (the app's scheduler) reads a [`Scene`] under
    /// a short lock and cooks that.
    pub fn cook_scene(
        &mut self,
        scene: &Scene,
        project_path: Option<&Path>,
        level: Level,
        on_layer: &mut dyn FnMut(Progress<'_>),
    ) -> Result<Cooked, CookError> {
        let mut run = Run {
            cooker: self,
            scene,
            project: project_path,
            pictures: HashMap::new(),
            shaped: HashMap::new(),
            cooked: HashMap::new(),
        };
        let mut placed: Vec<(String, Level, Arc<Placed>)> = vec![];
        let total = scene.layers.iter().filter(|l| l.visible).count();
        for (done, layer) in scene.layers.iter().filter(|l| l.visible).enumerate() {
            run.check_cancel()?;
            on_layer(Progress {
                done,
                total,
                label: &layer.label,
            });
            // a locked layer is frozen: its bake, whatever level was asked
            if layer.locked {
                if let Some(bake) = run.read_bake(layer) {
                    placed.push((layer.id.clone(), Level::Baked, Arc::new(bake)));
                    continue;
                }
                let p = run.cook_layer(layer, Level::Baked, &HashSet::new())?;
                placed.push((layer.id.clone(), Level::Baked, p));
                continue;
            }
            let p = run.cook_layer(layer, level, &HashSet::new())?;
            placed.push((layer.id.clone(), level, p));
        }
        let background = match &scene.background {
            Some(Background::Image { source }) => {
                Some(run.picture("background", source)?.as_ref().clone())
            }
            _ => None,
        };
        // the memos hold the other references to each bitmap
        run.cooked.clear();
        drop(run);
        let layers = placed
            .into_iter()
            .map(|(id, level, p)| {
                let p = Arc::try_unwrap(p).unwrap_or_else(|shared| (*shared).clone());
                CookedLayer {
                    id,
                    level,
                    bitmap: p.bitmap,
                    rect: p.rect,
                }
            })
            .collect();
        Ok(Cooked {
            level,
            layers,
            background,
        })
    }
}

/// A cooked layer's bitmap, and the rect it was cooked over.
#[derive(Clone, Debug)]
struct Placed {
    bitmap: Rgba8,
    rect: Option<RasterRect>,
}

/// A text layer's shaped geometry, in anchor space.
struct Shaped {
    paths: Vec<VectorPath>,
    bounds: Option<RasterRect>,
}

struct Run<'a> {
    cooker: &'a mut Cooker,
    scene: &'a Scene,
    project: Option<&'a Path>,
    /// Decoded pictures by resolved path: a picture used twice is read once.
    pictures: HashMap<PathBuf, Arc<Rgba8>>,
    /// Shaped text by layer id.
    shaped: HashMap<String, Arc<Shaped>>,
    /// Freshly cooked layers by id and level: a driver read by two layers is cooked once.
    cooked: HashMap<(String, Level), Arc<Placed>>,
}

/// A modifier's stored params for the request: a `spatial` param is multiplied by the level's
/// factor (`buildCookModifiers`). An op the catalogue lacks is sent unscaled.
fn scaled_params(
    descriptor: Option<&Op>,
    params: &[(String, Json)],
    factor: f64,
) -> Map<String, Json> {
    let mut out = Map::new();
    for (k, v) in params {
        let spatial = descriptor.is_some_and(|d| {
            d.params
                .iter()
                .any(|p| p.name == *k && p.scale.as_deref() == Some("spatial"))
        });
        let v = match (spatial, v.as_f64()) {
            (true, Some(n)) if v.is_number() => js_number(n * factor),
            _ => v.clone(),
        };
        out.insert(k.clone(), v);
    }
    out
}

/// Source size x factor, rounded half up, at least 1 px a side (`computeTargetSize`).
fn target_size(w: f64, h: f64, factor: f64) -> (u32, u32) {
    let side = |v: f64| (v * factor + 0.5).floor().max(1.0) as u32;
    (side(w), side(h))
}

/// A number as JavaScript writes it into JSON: a whole one with no fraction. `serde_json`
/// keeps `8.0` and `8` apart, the sidecar's Python does too, and the app only ever sends the
/// second.
fn js_number(f: f64) -> Json {
    if f.is_finite() && f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
        Json::from(f as i64)
    } else {
        serde_json::Number::from_f64(f).map_or(Json::Null, Json::Number)
    }
}

/// `value` with every whole number written without a fraction, as `JSON.stringify` would. What
/// the cook sends, and what a test compares a recorded request with.
pub fn js_json(value: &Json) -> Json {
    match value {
        Json::Number(n) => n.as_f64().map_or_else(|| value.clone(), js_number),
        Json::Array(a) => Json::Array(a.iter().map(js_json).collect()),
        Json::Object(o) => Json::Object(o.iter().map(|(k, v)| (k.clone(), js_json(v))).collect()),
        other => other.clone(),
    }
}

/// `resolveSourcePath` (`src/project/resolvePath.ts`): an absolute path as it is, a
/// `scheme://` link refused, anything else relative to the folder of the project file, with `.`
/// and `..` collapsed (`..` above the root stays at the root). With no project file (`None`, an
/// Untitled document) a relative path has no folder to be relative to: `Unsaved`.
pub fn resolve_source_path(stored: &str, project: Option<&Path>) -> Result<PathBuf, SourceFailure> {
    if stored.starts_with('/') {
        return Ok(PathBuf::from(stored));
    }
    let scheme = stored.split_once("://").is_some_and(|(s, _)| {
        s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    if scheme {
        return Err(SourceFailure::Scheme);
    }
    let project = project.ok_or(SourceFailure::Unsaved)?.to_string_lossy();
    let dir = match project.rfind('/') {
        Some(cut) if cut > 0 => &project[..cut],
        _ => "/",
    };
    let joined = format!("{dir}/{stored}");
    let mut out: Vec<&str> = vec![];
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            p => out.push(p),
        }
    }
    Ok(PathBuf::from(format!("/{}", out.join("/"))))
}

/// A modifier as the request wants it.
struct CookMod {
    op: String,
    backend: String,
    params: Map<String, Json>,
    mask: Option<Vec<u8>>,
    driver: Option<(String, Vec<u8>)>,
}

impl CookError {
    /// Names `label` unless the error already names a layer.
    fn in_layer(self, label: &str) -> CookError {
        match self {
            CookError::Layer { .. }
            | CookError::Cancelled
            | CookError::Source { .. }
            | CookError::RustOp { .. }
            | CookError::Unsupported { .. } => self,
            other => CookError::Layer {
                label: label.to_string(),
                cause: Box::new(other),
            },
        }
    }
}

impl Run<'_> {
    /// `Cancelled` if the cooker's flag is set: looked at between layers and before each request.
    fn check_cancel(&self) -> Result<(), CookError> {
        if is_cancelled(self.cooker.cancel.as_ref()) {
            Err(CookError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn op(&self, name: &str) -> Option<&Op> {
        self.cooker.ops.0.iter().find(|o| o.name == name)
    }

    fn picture(&mut self, label: &str, stored: &str) -> Result<Arc<Rgba8>, CookError> {
        let fail = |path: &str, reason| CookError::Source {
            label: label.to_string(),
            path: path.to_string(),
            reason,
        };
        let path = resolve_source_path(stored, self.project).map_err(|r| fail(stored, r))?;
        if let Some(p) = self.pictures.get(&path) {
            return Ok(Arc::clone(p));
        }
        let shown = path.display().to_string();
        let bytes = std::fs::read(&path).map_err(|e| {
            fail(
                &shown,
                if e.kind() == std::io::ErrorKind::NotFound {
                    SourceFailure::NotFound
                } else {
                    SourceFailure::Unreadable(e.to_string())
                },
            )
        })?;
        let image =
            decode(&bytes).map_err(|e| fail(&shown, SourceFailure::Decode(e.to_string())))?;
        let image = Arc::new(image);
        self.pictures.insert(path, Arc::clone(&image));
        Ok(image)
    }

    /// A locked layer's bake, `<project>.baked/<id>.png` with its rect from `<id>.json` (else the
    /// logical frame). `None` when it is missing or unreadable: the layer is cooked, as the app
    /// rehydrates one.
    fn read_bake(&self, layer: &Layer) -> Option<Placed> {
        // with no file (Untitled) there is no folder of bakes, and `use_bakes(false)` skips them
        let project = self.project.filter(|_| self.cooker.use_bakes)?;
        let dir = PathBuf::from(format!("{}.baked", project.display()));
        let bitmap = decode(&std::fs::read(dir.join(format!("{}.png", layer.id))).ok()?).ok()?;
        let rect = match &layer.kind {
            Kind::Pixel { .. } => None,
            _ => {
                let [w, h] = self.scene.document_size;
                let frame = RasterRect {
                    x: 0.0,
                    y: 0.0,
                    w,
                    h,
                };
                let stored = std::fs::read(dir.join(format!("{}.json", layer.id)))
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Json>(&b).ok())
                    .and_then(|j| {
                        let n = |k: &str| j.get(k).and_then(Json::as_f64).filter(|v| v.is_finite());
                        let r = RasterRect {
                            x: n("x")?,
                            y: n("y")?,
                            w: n("w")?,
                            h: n("h")?,
                        };
                        (r.w > 0.0 && r.h > 0.0).then_some(r)
                    });
                Some(stored.unwrap_or(frame))
            }
        };
        Some(Placed { bitmap, rect })
    }

    /// A text layer's glyph outlines, shaped with the font the app would use: the layer's own
    /// when it is installed, else the closest installed face (`effectiveFontFor`).
    fn shape(&mut self, layer: &Layer, t: &TextLayer) -> Result<Arc<Shaped>, CookError> {
        if let Some(s) = self.shaped.get(&layer.id) {
            return Ok(Arc::clone(s));
        }
        let font = effective_font(&t.font, oblique_text::catalogue());
        let spec = TextSpec {
            content: t.content.clone(),
            postscript_name: font.postscript_name,
            font_size: t.font_size as f32,
            tracking: t.tracking as f32,
            kerning: t.kerning as f32,
            line_height: t.line_height as f32,
            align: t.align,
        };
        let g = oblique_text::layout(oblique_text::database(), &spec).map_err(|e| {
            CookError::Layer {
                label: layer.label.clone(),
                cause: Box::new(CookError::Text(e.to_string())),
            }
        })?;
        let shaped = Arc::new(Shaped {
            paths: g.paths.iter().map(VectorPath::from).collect(),
            bounds: g.bounds.map(|b| RasterRect {
                x: widen(b.x),
                y: widen(b.y),
                w: widen(b.w),
                h: widen(b.h),
            }),
        });
        self.shaped.insert(layer.id.clone(), Arc::clone(&shaped));
        Ok(shaped)
    }

    /// One layer cooked at `level`, with the layers it reads cooked first. Memoised per run.
    fn cook_layer(
        &mut self,
        layer: &Layer,
        level: Level,
        visiting: &HashSet<String>,
    ) -> Result<Arc<Placed>, CookError> {
        let key = (layer.id.clone(), level);
        if let Some(p) = self.cooked.get(&key) {
            return Ok(Arc::clone(p));
        }
        self.check_cancel()?;
        let placed = self
            .cook_fresh(layer, level, visiting)
            .map_err(|e| e.in_layer(&layer.label))?;
        let placed = Arc::new(placed);
        self.cooked.insert(key, Arc::clone(&placed));
        Ok(placed)
    }

    fn cook_fresh(
        &mut self,
        layer: &Layer,
        level: Level,
        visiting: &HashSet<String>,
    ) -> Result<Placed, CookError> {
        let factor = level.factor();
        let doc = self.scene.document_size;
        let extent = layer.extent(doc);
        let shaped = match &layer.kind {
            Kind::Text(t) => Some(self.shape(layer, t)?),
            _ => None,
        };

        // the raster rect, and the bitmap's size at this level
        let rect = match &layer.kind {
            Kind::Pixel { source_size, .. } => raster_rect_for(
                &RectNode::Pixel {
                    source_size: *source_size,
                },
                doc,
            ),
            Kind::Vector { paths, .. } => raster_rect_for(&RectNode::Vector { paths }, doc),
            Kind::Text(t) => raster_rect_for(
                &RectNode::Text {
                    glyph_bounds: shaped.as_ref().and_then(|s| s.bounds),
                    position: t.position,
                    stroke_width: t.stroke.as_ref().map_or(0.0, |s| s.width),
                },
                doc,
            ),
        };
        let (width, height) = target_size(rect.w, rect.h, factor);

        // source pixels
        let mut bytes = match &layer.kind {
            // a generator layer: a transparent page for the generator, the stack's first step,
            // to draw on
            Kind::Pixel {
                generator: Some(_), ..
            } => vec![0u8; width as usize * height as usize * 4],
            Kind::Pixel { source, .. } => {
                let picture = self.picture(&layer.label, source)?;
                resize(&picture, width, height).data
            }
            Kind::Vector { paths, fill_rule } => {
                rasterize_vector(&VectorRaster {
                    paths: paths.clone(),
                    fill_rule: *fill_rule,
                    rect,
                    width,
                    height,
                    factor,
                })
                .map_err(|e| CookError::Raster(e.to_string()))?
                .data
            }
            Kind::Text(t) => {
                rasterize_text(&TextRaster {
                    node: TextStyle {
                        fill: t.fill.clone(),
                        stroke: t.stroke.as_ref().map(|s| oblique_raster::TextStroke {
                            color: s.color.clone(),
                            width: s.width,
                        }),
                        position: t.position,
                    },
                    paths: shaped.as_ref().map(|s| s.paths.clone()).unwrap_or_default(),
                    rect,
                    width,
                    height,
                    factor,
                })
                .map_err(|e| CookError::Raster(e.to_string()))?
                .data
            }
        };

        // the steps (`stackOf`): the generator, then every enabled modifier, in one run
        let generator = match &layer.kind {
            Kind::Pixel {
                generator: Some(g), ..
            } => Some(g),
            _ => None,
        };
        let enabled: Vec<&Modifier> = layer.modifiers.iter().filter(|m| m.enabled).collect();
        if enabled.is_empty() && generator.is_none() {
            return Ok(Placed {
                bitmap: Rgba8 {
                    width,
                    height,
                    data: bytes,
                },
                rect: (!matches!(layer.kind, Kind::Pixel { .. })).then_some(rect),
            });
        }

        // the pixel layers this one's enabled modifiers read, cooked first, at this level; one
        // already waiting further up (a cycle in a document from elsewhere) reads as transparent
        let mut inner = visiting.clone();
        inner.insert(layer.id.clone());
        let mut drivers: HashMap<String, Option<Arc<Placed>>> = HashMap::new();
        let scene = self.scene;
        for name in &layer.reads {
            let Some(target) = scene.layer(name) else {
                continue;
            };
            if inner.contains(name) {
                drivers.insert(name.clone(), None);
                continue;
            }
            let cooked = self.cook_layer(target, level, &inner)?;
            drivers.insert(name.clone(), Some(cooked));
        }

        let origin = Point {
            x: rect.x,
            y: rect.y,
        };
        let mut mods: Vec<CookMod> = vec![];
        if let Some(g) = generator {
            // it draws on the transparent page: no mask, no driver
            let descriptor = self.op(&g.op).cloned();
            mods.push(CookMod {
                op: g.op.clone(),
                backend: descriptor
                    .as_ref()
                    .map_or_else(|| "python".to_string(), |d| d.backend.clone()),
                params: scaled_params(descriptor.as_ref(), &g.params, factor),
                mask: None,
                driver: None,
            });
        }
        for m in &enabled {
            let descriptor = self.op(&m.op).cloned();
            let mask = match &m.mask {
                Some(mask) => {
                    self.mask_plane(layer, mask, &drivers, extent, origin, width, height, factor)?
                }
                None => None,
            };
            let backend = descriptor
                .as_ref()
                .map_or_else(|| "python".to_string(), |d| d.backend.clone());
            let Some(d) = descriptor else {
                // not in the catalogue: unscaled and undriven; the sidecar refuses it by name
                mods.push(CookMod {
                    op: m.op.clone(),
                    backend,
                    params: m.params.iter().cloned().collect(),
                    mask,
                    driver: None,
                });
                continue;
            };
            // a driver the op doesn't offer cooks undriven
            let driver = match &m.driver {
                Some(drv) if d.drivers.iter().any(|o| o.kind == drv.kind) => self
                    .driver_plane(layer, drv, &drivers, extent, origin, width, height, factor)?
                    .map(|plane| (drv.kind.clone(), plane)),
                _ => None,
            };
            mods.push(CookMod {
                op: m.op.clone(),
                backend,
                params: scaled_params(Some(&d), &m.params, factor),
                mask,
                driver,
            });
        }

        // same-backend runs; a Rust run fails before anything is sent
        let mut runs: Vec<Vec<CookMod>> = vec![];
        for m in mods {
            match runs.last_mut() {
                Some(last) if last[0].backend == m.backend => last.push(m),
                _ => runs.push(vec![m]),
            }
        }
        for run in &runs {
            if run[0].backend == "rust" {
                return Err(CookError::RustOp {
                    label: layer.label.clone(),
                    op: run[0].op.clone(),
                });
            }
        }
        let timeout = if level == Level::Baked {
            BAKED_TIMEOUT
        } else {
            REQUEST_TIMEOUT
        };
        for run in runs {
            bytes = self.send_run(&layer.id, width, height, run, bytes, timeout)?;
        }
        Ok(Placed {
            bitmap: Rgba8 {
                width,
                height,
                data: bytes,
            },
            rect: (!matches!(layer.kind, Kind::Pixel { .. })).then_some(rect),
        })
    }

    /// One `cook` request for a run: the image, then the mask planes in modifier order, then the
    /// driver planes (`packMaskedPayload`). `masks` and `drivers` are left out when empty.
    fn send_run(
        &mut self,
        layer: &str,
        width: u32,
        height: u32,
        run: Vec<CookMod>,
        image: Vec<u8>,
        timeout: Duration,
    ) -> Result<Vec<u8>, CookError> {
        let mut payload = image;
        let mut masks = vec![];
        let mut drivers = vec![];
        for (i, m) in run.iter().enumerate() {
            if let Some(plane) = &m.mask {
                masks.push(json!({"modifierIndex": i, "mask_bytes": plane.len()}));
                payload.extend_from_slice(plane);
            }
        }
        for (i, m) in run.iter().enumerate() {
            if let Some((kind, plane)) = &m.driver {
                drivers
                    .push(json!({"modifierIndex": i, "kind": kind, "driver_bytes": plane.len()}));
                payload.extend_from_slice(plane);
            }
        }
        let mut header = json!({
            "op": "cook",
            "width": width,
            "height": height,
            "modifiers": run.iter().map(|m| json!({"type": m.op, "params": js_json(&Json::Object(m.params.clone()))})).collect::<Vec<_>>(),
        });
        if !masks.is_empty() {
            header["masks"] = Json::Array(masks);
        }
        if !drivers.is_empty() {
            header["drivers"] = Json::Array(drivers);
        }
        self.check_cancel()?;
        let started = Instant::now();
        let cancel = self.cooker.cancel.clone();
        let (_reply, out) =
            self.cooker
                .link
                .request(header.clone(), &payload, timeout, cancel.as_ref())?;
        self.cooker.calls += 1;
        if let Some(tap) = self.cooker.tap.as_mut() {
            tap(&Tapped {
                layer,
                header: &header,
                payload: &payload,
                response: &out,
                elapsed: started.elapsed(),
            });
        }
        if out.len() != width as usize * height as usize * 4 {
            return Err(CookError::Protocol(format!(
                "the sidecar gave {} bytes for a {width} x {height} picture",
                out.len()
            )));
        }
        Ok(out)
    }

    /// A modifier's mask as a plane at the cook size (`makeRasterizeFor`). A reference whose
    /// target is gone, or of a kind that can't mask, gives no plane.
    #[allow(clippy::too_many_arguments)]
    fn mask_plane(
        &mut self,
        consumer: &Layer,
        mask: &Mask,
        drivers: &HashMap<String, Option<Arc<Placed>>>,
        extent: [f64; 2],
        origin: Point,
        width: u32,
        height: u32,
        factor: f64,
    ) -> Result<Option<Vec<u8>>, CookError> {
        let doc = self.scene.document_size;
        let scene = self.scene;
        let raster_err = |e: oblique_raster::RasterError| CookError::Raster(e.to_string());
        match mask {
            Mask::Pixel { layer, reference } => {
                let Some(target) = scene.layer(layer) else {
                    return Ok(None);
                };
                let Kind::Pixel { source_size, .. } = &target.kind else {
                    return Ok(None);
                };
                let raster = drivers.get(layer).and_then(|p| p.as_ref());
                let plane = rasterize_pixel_mask(
                    raster.map(|p| &p.bitmap),
                    &PixelMask {
                        reference: *reference,
                        driver_transform2d: target.transform_or_identity(),
                        driver_source_size: *source_size,
                        consumer_transform2d: consumer.transform_or_identity(),
                        consumer_source_size: extent,
                        width,
                        height,
                        factor,
                        consumer_origin: origin,
                    },
                )
                .map_err(raster_err)?;
                Ok(Some(plane.data))
            }
            Mask::Shape { layer, reference } => {
                let Some(target) = scene.layer(layer) else {
                    return Ok(None);
                };
                let (paths, fill_rule) = match &target.kind {
                    Kind::Vector { paths, fill_rule } => (paths.clone(), *fill_rule),
                    Kind::Text(t) => {
                        let shaped = self.shape(target, t)?;
                        // the glyph outlines moved by `position`, into document space
                        let moved = shaped.paths.iter().map(|p| shift(p, t.position)).collect();
                        (moved, oblique_raster::FillRule::Nonzero)
                    }
                    Kind::Pixel { .. } => return Ok(None),
                };
                let plane = rasterize_vector_mask(&VectorMask {
                    paths,
                    fill_rule,
                    reference: *reference,
                    vector_transform2d: target.transform_or_identity(),
                    document_size: doc,
                    consumer_transform2d: consumer.transform_or_identity(),
                    consumer_source_size: extent,
                    width,
                    height,
                    factor,
                    consumer_origin: origin,
                })
                .map_err(raster_err)?;
                Ok(Some(plane.data))
            }
        }
    }

    /// A modifier's driver as a plane at the cook size (`makeRasterizeDriverFor`): the driver
    /// layer's raster read as a pixel mask is. A layer that's gone or isn't a pixel layer gives
    /// no plane.
    #[allow(clippy::too_many_arguments)]
    fn driver_plane(
        &mut self,
        consumer: &Layer,
        driver: &Driver,
        drivers: &HashMap<String, Option<Arc<Placed>>>,
        extent: [f64; 2],
        origin: Point,
        width: u32,
        height: u32,
        factor: f64,
    ) -> Result<Option<Vec<u8>>, CookError> {
        let Some(target) = self.scene.layer(&driver.layer) else {
            return Ok(None);
        };
        let Kind::Pixel { source_size, .. } = &target.kind else {
            return Ok(None);
        };
        let raster = drivers.get(&driver.layer).and_then(|p| p.as_ref());
        let plane = rasterize_pixel_mask(
            raster.map(|p| &p.bitmap),
            &PixelMask {
                reference: driver.reference,
                driver_transform2d: target.transform_or_identity(),
                driver_source_size: *source_size,
                consumer_transform2d: consumer.transform_or_identity(),
                consumer_source_size: extent,
                width,
                height,
                factor,
                consumer_origin: origin,
            },
        )
        .map_err(|e| CookError::Raster(e.to_string()))?;
        Ok(Some(plane.data))
    }
}

/// `documentPathsFor`: every anchor point and handle translated by `by`.
fn shift(path: &VectorPath, by: Point) -> VectorPath {
    let m = |p: Point| Point {
        x: p.x + by.x,
        y: p.y + by.y,
    };
    VectorPath {
        closed: path.closed,
        anchors: path
            .anchors
            .iter()
            .map(|a| oblique_raster::Anchor {
                point: m(a.point),
                handle_in: a.handle_in.map(m),
                handle_out: a.handle_out.map(m),
            })
            .collect(),
    }
}
