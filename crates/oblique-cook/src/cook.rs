//! The cook: a layer's bitmap at a level, cooked from a [`Scene`] read from the document's tree.
//! The model is `renderFullRes` with `cookNodeFullRes` (`src/project/export.ts`,
//! `src/cook/cook.ts`), generalised to a level.
//!
//! Two ways in. [`Cooker::cook_layer`] cooks one layer over [`Caches`], which last between calls:
//! the decoded pictures, the prefix cache, and every cooked layer's key. The scheduler (story
//! 5b's step 3) drives it a layer at a time, drivers first. [`Cooker::cook_scene`] is the
//! one-shot path over a throwaway `Caches`: every layer the composite draws, drivers cooked
//! first, and a failure stops the run rather than being replaced by something else. Where the
//! one-shot path differs from the app's cook, on purpose:
//!
//! - a driver layer is cooked once per run, not again for each layer that reads it (ops are
//!   deterministic, so the bytes are the same);
//! - a locked layer is read from its bake and given back as [`Level::Baked`] whatever level was
//!   asked, and a locked layer with no bake is cooked at full size.
//!
//! Cooks are keyed, not flagged: a [`CookKey`] holds everything a bitmap is made from, and a
//! layer is stale when nothing is cached at the level or the cached key differs from the key
//! now. What isn't ported is what a key makes unnecessary (the dirty flags, `clearDirty`, the
//! race guards of a cook that awaits while the document changes), and the webview's last-cook
//! readout and toast burst.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use oblique_image::decode;
use oblique_model::{Catalogue, Level, Oblique, Op, Rgba8, Transform2D};
use oblique_raster::{
    raster_rect_for, rasterize_pixel_mask, rasterize_text, rasterize_vector, rasterize_vector_mask,
    PixelMask, Point, RasterRect, RectNode, TextRaster, TextStyle, VectorMask, VectorPath,
    VectorRaster,
};
use oblique_text::{effective_font, widen, TextSpec};
use preset_geometry::{draw, Canvas, Geometry, Palette, Sprite};
use rhizome_core::{IdSource, Tree};
use rhizome_pom::{Document, FileStore};
use serde_json::{json, Map, Value as Json};
use sha2::{Digest, Sha256};

use crate::keys::{
    cook_key, driver_raster_level, picture_key, sprite_keys, stack_of, stamp_of, CookKey,
    SourceKey, SpriteKey,
};
use crate::prefix::{first_diff, is_prefix, Prefix, PrefixEntry};
use crate::scene::{
    read_scene, Background, Driver, Generator, Kind, Layer, Mask, Scene, ScriptSource,
    SpriteSource, TextLayer, DEFAULT_PALETTE,
};
use crate::script;
use crate::sidecar::{is_cancelled, Launch, Sidecar, SidecarLink, REQUEST_TIMEOUT};
use crate::sources::{Pending, Sources};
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
    /// How many `script.run` requests the sidecar has been sent: a level change, a pan or a zoom
    /// only redraws, so a test shows one sends nothing.
    script_runs: usize,
    /// How many sprites have been made from pixels (a layer's bitmap copied, a file decoded): a
    /// palette edit, a repaint of another layer or a level change makes none.
    sprites_decoded: usize,
    /// How many times a script layer's drawn page was reused rather than drawn again: a modifier
    /// change above the layer draws nothing.
    script_draws_reused: usize,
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
            script_runs: 0,
            sprites_decoded: 0,
            script_draws_reused: 0,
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

    /// How many `script.run` requests the sidecar has been sent.
    pub fn script_runs(&self) -> usize {
        self.script_runs
    }

    /// How many sprites have been made from a layer's bitmap or a decoded file.
    pub fn sprites_decoded(&self) -> usize {
        self.sprites_decoded
    }

    /// How many times a script layer's drawn page was reused instead of drawn.
    pub fn script_draws_reused(&self) -> usize {
        self.script_draws_reused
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
        let mut caches = Caches::default();
        let mut run = Run {
            cooker: self,
            caches: &mut caches,
            scene,
            project: project_path,
            shaped: HashMap::new(),
            keep_prefix: false,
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
                if let Some(bake) = run.cooker.read_bake(scene, layer, project_path) {
                    placed.push((layer.id.clone(), Level::Baked, Arc::new(bake)));
                    continue;
                }
                let p = run.cook_deep(layer, Level::Baked, &HashSet::new())?;
                placed.push((layer.id.clone(), Level::Baked, p));
                continue;
            }
            let p = run.cook_deep(layer, level, &HashSet::new())?;
            placed.push((layer.id.clone(), level, p));
        }
        let background = run.background()?.map(|b| b.as_ref().clone());
        drop(run);
        // the caches hold the other references to each bitmap
        caches.cooked.clear();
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

    /// The scene's background picture as the one-shot cook ([`cook_scene`](Cooker::cook_scene))
    /// decodes it, from `caches`' sources: `None` for a colour (or no) background. The cook loop
    /// sends it to the compositor (`Layers::set_background`), so a preview frame draws an image
    /// background as the export does.
    pub fn background_picture(
        &mut self,
        caches: &mut Caches,
        scene: &Scene,
        project_path: Option<&Path>,
    ) -> Result<Option<Arc<Rgba8>>, CookError> {
        Run {
            cooker: self,
            caches,
            scene,
            project: project_path,
            shaped: HashMap::new(),
            keep_prefix: false,
        }
        .background()
    }

    /// One layer's bitmap at `level`, cooked and filed in `caches`: the story-5b cook. The layers
    /// it reads are not cooked here: their rasters are read from `caches` as they stand (the
    /// level's, else the bake, else the other level's), so cook them first. A layer nothing else
    /// reads, and that isn't locked, keeps only its key and generation in `caches`, not its bytes.
    /// `histograms` asks the ops that draw one for it, at [`Level::Draft`] only.
    ///
    /// A failure leaves `caches` as it was, except that the pictures decoded on the way stay.
    pub fn cook_layer(
        &mut self,
        caches: &mut Caches,
        scene: &Scene,
        layer: &Layer,
        level: Level,
        project_path: Option<&Path>,
        histograms: bool,
    ) -> Result<LayerCook, CookError> {
        let keep = needs_bytes(scene, layer);
        let mut run = Run {
            cooker: self,
            caches,
            scene,
            project: project_path,
            shaped: HashMap::new(),
            keep_prefix: true,
        };
        run.cook_layer(layer, level, histograms, keep)
    }

    /// One layer at full size, cooked fresh with the layers it reads cooked first at full size
    /// too, depth first (`cookNodeFullRes`): what Lock & Bake, Create Depth Map and a locked
    /// layer with no bake need. It reads and writes none of `caches`' layers or prefix (a
    /// full-size cook never takes a draft's place), only the decoded pictures and `pending://`
    /// files, which are shared. Returns the bitmap and the key it was cooked from.
    pub fn cook_full(
        &mut self,
        caches: &mut Caches,
        scene: &Scene,
        layer: &Layer,
        project_path: Option<&Path>,
    ) -> Result<(Arc<Placed>, CookKey), CookError> {
        let mut own = caches.borrow_sources();
        let result = {
            let mut run = Run {
                cooker: self,
                caches: &mut own,
                scene,
                project: project_path,
                shaped: HashMap::new(),
                keep_prefix: false,
            };
            run.cook_deep(layer, Level::Baked, &HashSet::new())
        };
        let key = own.key_of(&layer.id, Level::Baked).cloned();
        caches.absorb(own);
        let placed = result?;
        Ok((placed, key.expect("a layer just cooked has its key")))
    }

    /// A locked layer's bake, `<project>.baked/<id>.png` with its rect from `<id>.json` (else the
    /// logical frame). `None` when it is missing or unreadable: the layer is cooked, as the app
    /// rehydrates one.
    pub fn read_bake(
        &self,
        scene: &Scene,
        layer: &Layer,
        project: Option<&Path>,
    ) -> Option<Placed> {
        // with no file (Untitled) there is no folder of bakes, and `use_bakes(false)` skips them
        let project = project.filter(|_| self.use_bakes)?;
        let dir = PathBuf::from(format!("{}.baked", project.display()));
        let bitmap = decode(&std::fs::read(dir.join(format!("{}.png", layer.id))).ok()?).ok()?;
        let rect = match &layer.kind {
            Kind::Pixel { .. } => None,
            _ => {
                let [w, h] = scene.document_size;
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
}

/// What lasts between cooks: the decoded pictures, the prefix cache, the `pending://` files held
/// in memory, and for every cooked layer and level the key it was cooked from and a generation.
/// The bytes are kept only for a layer another layer reads, or a locked one (see
/// [`Cooker::cook_layer`]).
#[derive(Default)]
pub struct Caches {
    pub sources: Sources,
    pub prefix: Prefix,
    /// `pending://` path to the bytes of a file not yet written (Create Depth Map in an Untitled
    /// document).
    pub pending: Pending,
    /// How many times each `pending://` name has had bytes put under it ([`Caches::set_pending`]):
    /// part of a layer's key, so replaced bytes make it stale.
    pending_versions: HashMap<String, u64>,
    cooked: HashMap<(String, Level), Stored>,
    /// Bumped on every write, never reset: the stand-in for `cache.getSeq`. A consumer's key
    /// holds the generation of each driver raster it was cooked from, so a driver's recook
    /// always reads as a change.
    generation: u64,
    /// Per script layer, the last run's geometry and the key it was run from. One entry per layer,
    /// so a new key replaces the old one. Here and not on `Cooker` because the live loop builds a
    /// new `Cooker` on every `sidecar_up`.
    pub scripts: HashMap<String, ScriptEntry>,
    /// The sibling files each script layer's last describe said it imported.
    script_imports: HashMap<String, Vec<PathBuf>>,
    /// Per script layer, the sprites its last draw held, by where they came from: a slider drag,
    /// a palette edit or a level change reuses them and copies nothing.
    sprites: HashMap<String, Vec<(SpriteKey, Arc<Sprite>)>>,
    /// Per script layer, a warning for each of its sprites the last draw couldn't read.
    sprite_warnings: HashMap<String, Vec<String>>,
    /// Per script layer and level, the last drawn page and everything it was drawn from, so a
    /// modifier change above the layer reuses the page, as an image layer reuses its decoded
    /// picture. Drawing tens of thousands of lines takes seconds.
    script_pages: HashMap<(String, Level), (String, Arc<Vec<u8>>)>,
    /// Whether a script with this content hash may run. `None` trusts everything (the CLI).
    trust: Option<TrustCheck>,
    /// Told when a `script.run` goes to the sidecar and when its answer (or failure) comes back.
    run_watch: Option<RunWatch>,
}

/// `(layer, running)`: called with `true` as a `script.run` for the layer is sent and with `false`
/// when it answers, fails or is superseded. The live loop turns it into [`crate::live::Out::ScriptRunning`].
pub type RunWatch = Arc<dyn Fn(&str, bool) + Send + Sync>;

/// Whether the script with this SHA-256 has been run on this machine before, or was written by
/// Oblique. The app's list is `trusted-scripts.json`.
pub type TrustCheck = Arc<dyn Fn(&[u8; 32]) -> bool + Send + Sync>;

/// One script layer's last run: what it was run from, what it placed, and what it said.
#[derive(Clone, Debug)]
pub struct ScriptEntry {
    pub run_key: String,
    pub geometry: Arc<Geometry>,
    /// What the run said the script declares.
    pub controls: script::Controls,
    pub log: Vec<(String, String)>,
    pub warnings: u32,
    /// The sibling files the run imported.
    pub imports: Vec<PathBuf>,
}

struct Stored {
    /// What the bitmap was cooked from, taken when the cook began.
    key: CookKey,
    generation: u64,
    placed: Option<Arc<Placed>>,
    /// A locked layer's bake ([`Caches::put`]), as against a cook that landed at BAKED (the
    /// settle pass).
    bake: bool,
}

impl Caches {
    /// Files a cooked layer at a level: its key, the bitmap if it is kept, and a fresh
    /// generation, which is returned.
    fn file(
        &mut self,
        layer: &str,
        level: Level,
        key: CookKey,
        placed: Option<Arc<Placed>>,
        bake: bool,
    ) -> u64 {
        self.generation += 1;
        let generation = self.generation;
        self.cooked.insert(
            (layer.to_string(), level),
            Stored {
                key,
                generation,
                placed,
                bake,
            },
        );
        generation
    }

    /// Files a bitmap made elsewhere (a locked layer's bake read from disk) so consumers read it
    /// as a driver. Returns its generation.
    pub fn put(&mut self, layer: &str, level: Level, key: CookKey, placed: Arc<Placed>) -> u64 {
        self.file(layer, level, key, Some(placed), true)
    }

    /// Files a bitmap the cook made itself without the sidecar (a script layer's blank, after its
    /// run failed) as a cook at `level`: it is not a bake, whatever the level.
    pub fn put_cooked(
        &mut self,
        layer: &str,
        level: Level,
        key: CookKey,
        placed: Arc<Placed>,
    ) -> u64 {
        self.file(layer, level, key, Some(placed), false)
    }

    /// Whether a bake was put for the layer ([`put`](Caches::put)): a bitmap cooked at BAKED
    /// by the settle pass is not one, and a layer locked after it still needs its own.
    pub fn has_bake(&self, layer: &str) -> bool {
        self.cooked
            .get(&(layer.to_string(), Level::Baked))
            .is_some_and(|s| s.bake && s.placed.is_some())
    }

    /// The generation of the bitmap held for a layer at a level: `None` when there is none
    /// (nothing cooked, or cooked without keeping its bytes), so a consumer's key says "no
    /// raster" there.
    pub fn generation_of(&self, layer: &str, level: Level) -> Option<u64> {
        let s = self.cooked.get(&(layer.to_string(), level))?;
        s.placed.as_ref().map(|_| s.generation)
    }

    /// The bitmap held for a layer at a level.
    pub fn raster(&self, layer: &str, level: Level) -> Option<&Arc<Placed>> {
        self.cooked
            .get(&(layer.to_string(), level))?
            .placed
            .as_ref()
    }

    /// `cachedDriverRaster`: the raster a consumer cooking at `level` reads for `layer`, and the
    /// level it was found at. That level's, else the bake's, else the other preview level's.
    pub fn driver_raster(&self, layer: &str, level: Level) -> Option<(Level, Arc<Placed>)> {
        let (found, _) = driver_raster_level(layer, level, &|n, l| self.generation_of(n, l))?;
        self.raster(layer, found).map(|p| (found, Arc::clone(p)))
    }

    /// Whether `layer` must be cooked for `level`: nothing is cached there, or what is was cooked
    /// from a key that differs from the one now, or it is a layer that must hold its bytes and
    /// doesn't.
    pub fn stale(
        &self,
        scene: &Scene,
        layer: &Layer,
        level: Level,
        project: Option<&Path>,
        ops: &Catalogue,
    ) -> bool {
        let Some(stored) = self.cooked.get(&(layer.id.clone(), level)) else {
            return true;
        };
        if stored.placed.is_none() && needs_bytes(scene, layer) {
            return true;
        }
        stored.key != self.key_for(scene, layer, level, project, ops)
    }

    /// The key a layer's bitmap at `level` would be cooked from, now: [`cook_key`] with this
    /// cache's generations and `pending://` versions.
    pub fn key_for(
        &self,
        scene: &Scene,
        layer: &Layer,
        level: Level,
        project: Option<&Path>,
        ops: &Catalogue,
    ) -> CookKey {
        let mut key = cook_key(scene, layer, level, project, ops, &|n, l| {
            self.generation_of(n, l)
        });
        if let SourceKey::Pending { path, version } = &mut key.source {
            *version = self.pending_versions.get(path).copied().unwrap_or(0);
        }
        if let SourceKey::Script {
            path,
            imports,
            trusted,
            ..
        } = &mut key.source
        {
            *imports = self
                .script_imports
                .get(&layer.id)
                .into_iter()
                .flatten()
                .map(|p| (p.clone(), stamp_of(p)))
                .collect();
            *trusted = self
                .trust
                .as_ref()
                .is_none_or(|t| std::fs::read(&*path).is_ok_and(|b| t(&Sha256::digest(b).into())));
        }
        key
    }

    /// What a script's last run is keyed on: the file's hash, its imports' hashes, the params,
    /// the seed, the units and the page size. Not the level: that only redraws.
    fn run_key(&self, layer: &str, hash: &[u8; 32], s: &ScriptSource, page: [f64; 2]) -> String {
        let imports: Vec<String> = self
            .script_imports
            .get(layer)
            .into_iter()
            .flatten()
            .map(|p| {
                let h =
                    std::fs::read(p).map_or_else(|_| "gone".into(), |b| hex(&Sha256::digest(b)));
                format!("{}={h}", p.display())
            })
            .collect();
        format!(
            "{}|{}|{}|{:?}|{:?}|{}x{}",
            hex(hash),
            imports.join(","),
            s.params,
            s.seed,
            s.units,
            page[0],
            page[1]
        )
    }

    /// Hands the cook the check a script must pass before it runs (`None`: everything runs).
    pub fn set_trust(&mut self, trust: Option<TrustCheck>) {
        self.trust = trust;
    }

    /// Hands the cook the watcher told when a script run starts and ends (`None`: nobody is).
    pub fn set_run_watch(&mut self, watch: Option<RunWatch>) {
        self.run_watch = watch;
    }

    /// The sibling files a layer's script imported, from its last describe: part of the layer's
    /// key and of its run key. A changed list changes the key.
    pub fn set_script_imports(&mut self, layer: &str, imports: Vec<PathBuf>) {
        self.script_imports.insert(layer.to_string(), imports);
    }

    /// The last run of a script layer, if one is held.
    pub fn script(&self, layer: &str) -> Option<&ScriptEntry> {
        self.scripts.get(layer)
    }

    /// What a script layer's last cook said: its run's log, then a warning for each sprite that
    /// couldn't be read, and how many of those were warnings.
    pub fn script_said(&self, layer: &str) -> Option<(Vec<(String, String)>, u32)> {
        let run = self.scripts.get(layer)?;
        let mut log = run.log.clone();
        let mut warnings = run.warnings;
        for w in self.sprite_warnings.get(layer).into_iter().flatten() {
            log.push(("warn".to_string(), w.clone()));
            warnings += 1;
        }
        Some((log, warnings))
    }

    /// What the scene's background picture is read from, as it stands: `None` for a colour (or no)
    /// background. Like [`key_for`](Caches::key_for), a `pending://` file carries its version, so
    /// a picture whose bytes were replaced is a different source.
    pub fn background_key(&self, scene: &Scene, project: Option<&Path>) -> Option<SourceKey> {
        let Some(Background::Image { source }) = &scene.background else {
            return None;
        };
        let mut key = picture_key(source, project);
        if let SourceKey::Pending { path, version } = &mut key {
            *version = self.pending_versions.get(path).copied().unwrap_or(0);
        }
        Some(key)
    }

    /// Holds the bytes of a `pending://` file (Create Depth Map in an Untitled document). Putting
    /// bytes under a name already held replaces them for real: the decode held for it is
    /// dropped, and the name's version moves, so every layer that reads it is stale and the
    /// prefix cache, whose entries are filed under the source, no longer matches.
    pub fn set_pending(&mut self, path: String, bytes: Vec<u8>) {
        self.sources.forget(Path::new(&path));
        *self.pending_versions.entry(path.clone()).or_insert(0) += 1;
        self.pending.insert(path, Arc::new(bytes));
    }

    /// Drops what is held for a layer at a level.
    pub fn forget(&mut self, layer: &str, level: Level) {
        self.cooked.remove(&(layer.to_string(), level));
    }

    /// Every layer and level whose bitmap is held, in no order.
    pub fn kept(&self) -> Vec<(&str, Level, &Arc<Placed>)> {
        self.cooked
            .iter()
            .filter_map(|((name, level), s)| Some((name.as_str(), *level, s.placed.as_ref()?)))
            .collect()
    }

    /// Forgets every layer cooked without its bytes being kept: their bitmaps went to the
    /// webview, and a webview that came back (a reload) has none, so they must be cooked again.
    /// What is held stays, and so does the prefix cache.
    pub fn drop_unkept(&mut self) {
        self.cooked.retain(|_, s| s.placed.is_some());
    }

    /// Lets go of what a document that has changed no longer needs: layers that have gone, the
    /// bake of a layer that isn't locked (an unlock leaves it behind, and it would be read ahead
    /// of the other preview level; a BAKED the settle pass cooked stays, its key says if it is
    /// stale), and the pictures no layer reads.
    pub fn retain_layers(&mut self, scene: &Scene, project: Option<&Path>) {
        let gone: Vec<String> = self
            .cooked
            .keys()
            .map(|(name, _)| name.clone())
            .filter(|name| scene.layer(name).is_none())
            .collect();
        for name in gone {
            self.forget_layer(&name);
        }
        let held: Vec<String> = self.prefix.held().iter().map(|l| l.to_string()).collect();
        for name in held {
            if scene.layer(&name).is_none() {
                self.prefix.clear_layer(&name);
            }
        }
        for layer in scene.layers.iter().filter(|l| !l.locked) {
            if self.has_bake(&layer.id) {
                self.forget(&layer.id, Level::Baked);
            }
        }
        self.retain_sources(scene, project);
    }

    /// A cache of its own for one cook that must not touch this one's layers (a full-size cook
    /// drivers and all), but shares what only costs time to remake: the decoded pictures and
    /// the `pending://` files. Give it back with [`absorb`](Caches::absorb).
    fn borrow_sources(&mut self) -> Caches {
        Caches {
            sources: std::mem::take(&mut self.sources),
            pending: std::mem::take(&mut self.pending),
            pending_versions: std::mem::take(&mut self.pending_versions),
            ..Caches::default()
        }
    }

    fn absorb(&mut self, borrowed: Caches) {
        self.sources = borrowed.sources;
        self.pending = borrowed.pending;
        self.pending_versions = borrowed.pending_versions;
    }

    /// The key a layer was last cooked from at a level.
    pub fn key_of(&self, layer: &str, level: Level) -> Option<&CookKey> {
        self.cooked.get(&(layer.to_string(), level)).map(|s| &s.key)
    }

    /// Drops everything held for a layer (it was deleted).
    pub fn forget_layer(&mut self, layer: &str) {
        self.cooked.retain(|(name, _), _| name != layer);
        self.prefix.clear_layer(layer);
        self.sprites.remove(layer);
        self.sprite_warnings.remove(layer);
        self.script_pages.retain(|(name, _), _| name != layer);
    }

    /// Drops everything (a document was opened or made).
    pub fn reset(&mut self) {
        self.cooked.clear();
        self.prefix.clear_all();
        self.sources.clear();
        self.pending.clear();
        self.pending_versions.clear();
        self.scripts.clear();
        self.script_imports.clear();
        self.sprites.clear();
        self.sprite_warnings.clear();
        self.script_pages.clear();
    }

    /// Lets go of the decoded pictures no layer of `scene` reads any more.
    pub fn retain_sources(&mut self, scene: &Scene, project: Option<&Path>) {
        let mut used: HashSet<PathBuf> = HashSet::new();
        let mut note = |stored: &str| match picture_key(stored, project) {
            SourceKey::Picture { path, .. } => {
                used.insert(path);
            }
            SourceKey::Pending { path, .. } => {
                used.insert(PathBuf::from(path));
            }
            _ => {}
        };
        for layer in &scene.layers {
            if let Kind::Pixel {
                source,
                generator: None,
                ..
            } = &layer.kind
            {
                note(source);
            }
            if let Kind::Pixel {
                generator: Some(Generator::Script(s)),
                ..
            } = &layer.kind
            {
                for sprite in &s.sprites {
                    if let SpriteSource::File { path, .. } = sprite {
                        note(path);
                    }
                }
            }
        }
        if let Some(Background::Image { source }) = &scene.background {
            note(source);
        }
        self.sources.retain(&used);
    }
}

/// How wide a line with no width of its own is, in the script's units, when the script declares
/// no line width.
const LINE_WIDTH: f64 = 0.3;

/// How many points of a script's geometry a Draft draw aims for: rough while dragging (sketchbook
/// story 2). A piece with fewer is drawn whole.
const DRAFT_POINTS: usize = 20_000;

/// Every nth point, for the level: 1 at Working and Baked, and at Draft just enough to bring the
/// layer's points under [`DRAFT_POINTS`]. A function of the geometry and the level alone, so a
/// rough frame is the same every time. A drag cooks at Draft (each commit arms the Draft timer);
/// the release cooks at Working.
fn draft_stride(level: Level, geometry: &Geometry) -> u32 {
    if level != Level::Draft {
        return 1;
    }
    let total: usize = geometry.points.iter().map(|(_, p)| p.len()).sum();
    total.div_ceil(DRAFT_POINTS).max(1) as u32
}

/// Whether a layer's bytes are kept: another layer reads it, or it is locked (and so read back
/// as a bake).
fn needs_bytes(scene: &Scene, layer: &Layer) -> bool {
    layer.locked || scene.layers.iter().any(|l| l.reads.contains(&layer.id))
}

/// A cooked layer, and what the cook learned.
pub struct LayerCook {
    pub placed: Arc<Placed>,
    /// What the bitmap was cooked from.
    pub key: CookKey,
    /// The write's generation in [`Caches`].
    pub generation: u64,
    /// The histograms the draft cook asked for, by the id of the modifier whose input was
    /// counted: `{luma, r, g, b}`, 256 counts each. Only for the steps this cook ran: a step
    /// inside a reused prefix is not counted again.
    pub histograms: Vec<(String, Json)>,
    /// How many steps of the stack came from the prefix cache.
    pub reused: usize,
}

/// A cook's result before it is filed.
struct Fresh {
    placed: Placed,
    key: CookKey,
    histograms: Vec<(String, Json)>,
    reused: usize,
}

/// A cooked layer's bitmap, and the rect it was cooked over.
#[derive(Clone, Debug)]
pub struct Placed {
    pub bitmap: Rgba8,
    pub rect: Option<RasterRect>,
}

/// A text layer's shaped geometry, in anchor space.
struct Shaped {
    paths: Vec<VectorPath>,
    bounds: Option<RasterRect>,
}

struct Run<'a> {
    cooker: &'a mut Cooker,
    caches: &'a mut Caches,
    scene: &'a Scene,
    project: Option<&'a Path>,
    /// Shaped text by layer id.
    shaped: HashMap<String, Arc<Shaped>>,
    /// Whether a cook reads and writes the prefix cache, at any level. The scheduler's cooks
    /// ([`Cooker::cook_layer`]) keep one; the one-shot paths (`cook_scene`, `cook_full`: Lock &
    /// Bake, Create Depth Map, rehydrate, the headless render and export) cook a stack once and
    /// must not leave a picture-sized copy per layer behind.
    keep_prefix: bool,
}

/// A modifier's stored params for the request: a `spatial` param is multiplied by `factor`, the
/// level's factor with the layer's scale folded in (`spatial_factor`), so it means document
/// pixels on the page. An op the catalogue lacks is sent unscaled.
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

/// The factor a `spatial` param is multiplied by: the level's factor over the layer's scale, so
/// the param means document pixels on the page whatever the layer's scale (Epic 32 story 1). The
/// scale is `sqrt(|sx * sy|)`: one number can't carry a non-uniform stretch, and a squashed
/// layer's marks squash with its pixels. No transform, or a zero or non-finite scale, divides by
/// 1: the level's factor alone.
pub(crate) fn spatial_factor(level_factor: f64, transform: Option<&Transform2D>) -> f64 {
    level_factor / layer_scale(transform)
}

/// `sqrt(|sx * sy|)` of a layer's transform; 1 when there is none or it isn't a usable number.
pub(crate) fn layer_scale(transform: Option<&Transform2D>) -> f64 {
    transform
        .map(|t| (t.scale_x * t.scale_y).abs().sqrt())
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(1.0)
}

/// Source size x factor, rounded half up, at least 1 px a side (`computeTargetSize`).
pub(crate) fn target_size(w: f64, h: f64, factor: f64) -> (u32, u32) {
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
    /// The modifier's id: a histogram in the reply is filed under it.
    id: String,
    /// Whether the op draws a histogram of its input.
    histogram: bool,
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

    /// The page's background picture, decoded at its own size: `None` for a colour (or no)
    /// background. The one-shot cook and the live loop both take it from here.
    fn background(&mut self) -> Result<Option<Arc<Rgba8>>, CookError> {
        match &self.scene.background {
            Some(Background::Image { source }) => {
                self.source_picture("background", source, None).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// A layer's picture (`label` names it in an error) from the caches' sources: at `size`, or
    /// as decoded.
    fn source_picture(
        &mut self,
        label: &str,
        stored: &str,
        size: Option<(u32, u32)>,
    ) -> Result<Arc<Rgba8>, CookError> {
        let fail = |path: &str, reason| CookError::Source {
            label: label.to_string(),
            path: path.to_string(),
            reason,
        };
        // a `pending://` file is held in memory, never on disk: it has no path to resolve
        if !stored.starts_with("pending://") {
            resolve_source_path(stored, self.project).map_err(|r| fail(stored, r))?;
        }
        let key = picture_key(stored, self.project);
        let shown = match &key {
            SourceKey::Picture { path, .. } => path.display().to_string(),
            _ => stored.to_string(),
        };
        let Caches {
            sources, pending, ..
        } = &mut *self.caches;
        match size {
            Some((w, h)) => sources.resized(&key, pending, w, h),
            None => sources.full(&key, pending),
        }
        .map_err(|reason| fail(&shown, reason))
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

    /// One layer cooked at `level` and filed in the caches (`keep` holds its bytes there). The
    /// layers it reads are not cooked here: their rasters are read from the caches as they stand.
    fn cook_layer(
        &mut self,
        layer: &Layer,
        level: Level,
        histograms: bool,
        keep: bool,
    ) -> Result<LayerCook, CookError> {
        self.check_cancel()?;
        let done = self
            .cook_fresh(layer, level, histograms)
            .map_err(|e| e.in_layer(&layer.label))?;
        let placed = Arc::new(done.placed);
        let generation = self.caches.file(
            &layer.id,
            level,
            done.key.clone(),
            keep.then(|| Arc::clone(&placed)),
            false,
        );
        Ok(LayerCook {
            placed,
            key: done.key,
            generation,
            histograms: done.histograms,
            reused: done.reused,
        })
    }

    /// The one-shot path: a layer cooked with the layers it reads cooked first, depth first, each
    /// at `level` (a locked driver too: it is cooked, not read from its bake). A layer already
    /// cooked at the level in this run is read from the caches; one already waiting further up (a
    /// cycle, in a document from elsewhere) is skipped, and reads as transparent.
    fn cook_deep(
        &mut self,
        layer: &Layer,
        level: Level,
        visiting: &HashSet<String>,
    ) -> Result<Arc<Placed>, CookError> {
        if let Some(p) = self.caches.raster(&layer.id, level) {
            return Ok(Arc::clone(p));
        }
        self.check_cancel()?;
        let mut inner = visiting.clone();
        inner.insert(layer.id.clone());
        let scene = self.scene;
        for name in &layer.reads {
            let Some(target) = scene.layer(name) else {
                continue;
            };
            if !inner.contains(name) {
                self.cook_deep(target, level, &inner)?;
            }
        }
        Ok(self.cook_layer(layer, level, false, true)?.placed)
    }

    /// The key the layer's bitmap at `level` would be cooked from, now.
    fn key_of(&self, layer: &Layer, level: Level) -> CookKey {
        self.caches
            .key_for(self.scene, layer, level, self.project, &self.cooker.ops)
    }

    /// A script layer's page at `width` x `height` (sketchbook story 1): the file is resolved,
    /// read and hashed, checked for trust, run when the run key has changed, and drawn in Rust.
    /// The level isn't in the run key: a level change, a pan or a zoom only redraws.
    fn script_page(
        &mut self,
        layer: &Layer,
        s: &ScriptSource,
        width: u32,
        height: u32,
        factor: f64,
        level: Level,
    ) -> Result<Vec<u8>, CookError> {
        let missing = |reason| CookError::Source {
            label: layer.label.clone(),
            path: s.file.clone(),
            reason,
        };
        let path = resolve_source_path(&s.file, self.project).map_err(missing)?;
        let bytes =
            std::fs::read(&path).map_err(|e| missing(SourceFailure::Unreadable(e.to_string())))?;
        let hash: [u8; 32] = Sha256::digest(&bytes).into();
        let script_error = |code: &str, message: String| CookError::Script {
            file: path.display().to_string(),
            message,
            line: None,
            code: code.into(),
        };
        if let Some(trust) = &self.caches.trust {
            if !trust(&hash) {
                let name = path
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                return Err(script_error(
                    "untrusted",
                    format!("Run this script? {name} hasn't run on this Mac."),
                ));
            }
        }
        let doc = self.scene.document_size;
        let page_px = layer.extent(doc);
        let run_key = self.caches.run_key(&layer.id, &hash, s, page_px);
        let held = self
            .caches
            .scripts
            .get(&layer.id)
            .filter(|e| e.run_key == run_key)
            .map(|e| (Arc::clone(&e.geometry), e.controls.clone()));
        let (geometry, controls) = match held {
            Some(held) => held,
            None => {
                self.check_cancel()?;
                let header = script::run_request(
                    &layer.id,
                    &path.display().to_string(),
                    &s.params,
                    s.seed,
                    s.units.as_deref(),
                    page_px,
                );
                let cancel = self.cooker.cancel.clone();
                let timeout = Duration::from_secs_f64(script::RUN_TIMEOUT_S + 5.0);
                self.cooker.script_runs += 1;
                let watch = self.caches.run_watch.clone();
                if let Some(w) = &watch {
                    w(&layer.id, true);
                }
                let answered = self
                    .cooker
                    .link
                    .request(header, &[], timeout, cancel.as_ref());
                if let Some(w) = &watch {
                    w(&layer.id, false);
                }
                let (reply, payload) = answered.map_err(|e| match e {
                    CookError::Script {
                        file,
                        message,
                        line,
                        code,
                    } if file.is_empty() => CookError::Script {
                        file: path.display().to_string(),
                        message,
                        line,
                        code,
                    },
                    other => other,
                })?;
                let geometry = Arc::new(script::decode_geometry(&reply, &payload)?);
                let controls = script::decode_controls(&reply);
                let imports: Vec<PathBuf> = reply
                    .get("imports")
                    .and_then(Json::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|p| p.as_str().map(PathBuf::from))
                    .collect();
                let log = reply
                    .get("log")
                    .and_then(Json::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|l| {
                        Some((
                            l.get(0)?.as_str()?.to_string(),
                            l.get(1)?.as_str()?.to_string(),
                        ))
                    })
                    .collect();
                // what it imported is part of what the next run is keyed on
                self.caches
                    .script_imports
                    .insert(layer.id.clone(), imports.clone());
                let run_key = self.caches.run_key(&layer.id, &hash, s, page_px);
                self.caches.scripts.insert(
                    layer.id.clone(),
                    ScriptEntry {
                        run_key,
                        geometry: Arc::clone(&geometry),
                        controls: controls.clone(),
                        log,
                        warnings: reply.get("warnings").and_then(Json::as_u64).unwrap_or(0) as u32,
                        imports,
                    },
                );
                (geometry, controls)
            }
        };
        // a stored value counts only for a control the script declares; else the built-in one
        let colour = controls.ink.map_or([0.0; 3], |default| {
            s.colour.map_or(default, |c| [c[0], c[1], c[2]])
        });
        let line_width = controls
            .line_width
            .map_or(LINE_WIDTH, |default| s.line_width.unwrap_or(default));
        let palette = controls
            .palette
            .as_deref()
            .map_or(&DEFAULT_PALETTE[..], |default| {
                s.palette.as_deref().unwrap_or(default)
            });
        // everything the drawing reads besides the geometry: the run, the size, the level (which
        // sets the stride), the layer's look and each sprite's source
        let run_key = self.caches.run_key(&layer.id, &hash, s, page_px);
        // an undeclared sprite list isn't drawn, so nothing about it is part of the drawing
        let sprite_keys = controls.sprites.then(|| {
            sprite_keys(s, self.project, level, &|n, l| {
                self.caches.generation_of(n, l)
            })
        });
        let draw_key = format!(
            "{run_key}|{width}x{height}|{factor}|{:?}|{:?}|{}|{:?}|{:?}",
            level, colour, line_width, palette, sprite_keys
        );
        let slot = (layer.id.clone(), level);
        if let Some((key, page)) = self.caches.script_pages.get(&slot) {
            if *key == draw_key {
                self.cooker.script_draws_reused += 1;
                return Ok(page.as_ref().clone());
            }
        }
        let (per_unit, _) = script::page_in(&controls.units, doc);
        let mut canvas = Canvas::new(width, height);
        canvas.scale = (per_unit * factor) as f32;
        canvas.colour = colour.map(|c| c as f32);
        canvas.line_width = line_width as f32;
        canvas.palette = Palette::new(
            palette
                .iter()
                .map(|(at, c)| (*at as f32, [c[0] as f32, c[1] as f32, c[2] as f32]))
                .collect(),
        )
        .ok();
        if controls.sprites {
            canvas.sprites = self.script_sprites(layer, s, level);
        } else {
            self.caches.sprites.remove(&layer.id);
            self.caches.sprite_warnings.remove(&layer.id);
        }
        canvas.stride = draft_stride(level, &geometry);
        let page = draw(&geometry, &canvas);
        self.caches
            .script_pages
            .insert(slot, (draw_key, Arc::new(page.clone())));
        Ok(page)
    }

    /// A script layer's own sprites, in set order. A sprite already made from the same source (a
    /// layer's write, a file's stamp) is reused, so only a repaint or a swapped file makes one
    /// again. One that can't be read (a file that's gone, a layer with nothing cooked) is a
    /// transparent pixel in its place, so the ones after it keep their numbers; a missing file
    /// also leaves a warning for the layer's status.
    fn script_sprites(
        &mut self,
        layer: &Layer,
        s: &ScriptSource,
        level: Level,
    ) -> Vec<Arc<Sprite>> {
        let keys = sprite_keys(s, self.project, level, &|n, l| {
            self.caches.generation_of(n, l)
        });
        let mut held = self.caches.sprites.remove(&layer.id).unwrap_or_default();
        let mut now: Vec<(SpriteKey, Arc<Sprite>)> = vec![];
        let mut warnings = vec![];
        for (source, key) in s.sprites.iter().zip(keys) {
            let reused = held
                .iter()
                .position(|(k, _)| *k == key)
                .map(|i| held.swap_remove(i).1);
            let sprite = match reused {
                Some(sprite) => Some(sprite),
                None => match source {
                    SpriteSource::Layer { id, .. } => {
                        self.caches.driver_raster(id, level).and_then(|(_, p)| {
                            let b = &p.bitmap;
                            Sprite::new(b.width, b.height, b.data.clone()).ok()
                        })
                    }
                    SpriteSource::File { path, .. } => self
                        .source_picture(&layer.label, path, None)
                        .ok()
                        .and_then(|b| Sprite::new(b.width, b.height, b.data.clone()).ok()),
                }
                .map(|sprite| {
                    self.cooker.sprites_decoded += 1;
                    Arc::new(sprite)
                }),
            };
            let sprite = sprite.unwrap_or_else(|| {
                if matches!(source, SpriteSource::File { .. }) {
                    warnings.push(format!("sprite '{}' is missing", source.name()));
                }
                Arc::new(Sprite::new(1, 1, vec![0; 4]).expect("one transparent pixel"))
            });
            now.push((key, sprite));
        }
        let sprites = now.iter().map(|(_, sprite)| Arc::clone(sprite)).collect();
        self.caches.sprites.insert(layer.id.clone(), now);
        if warnings.is_empty() {
            self.caches.sprite_warnings.remove(&layer.id);
        } else {
            self.caches
                .sprite_warnings
                .insert(layer.id.clone(), warnings);
        }
        sprites
    }

    /// The layer's source pixels at `width` x `height`, before any step.
    #[allow(clippy::too_many_arguments)]
    fn source_bytes(
        &mut self,
        layer: &Layer,
        shaped: Option<&Arc<Shaped>>,
        rect: RasterRect,
        width: u32,
        height: u32,
        factor: f64,
        level: Level,
    ) -> Result<Vec<u8>, CookError> {
        Ok(match &layer.kind {
            // a generator layer: a transparent page for the generator, the stack's first step,
            // to draw on
            // a script's page is drawn in Rust from what the script placed
            Kind::Pixel {
                generator: Some(Generator::Script(s)),
                ..
            } => self.script_page(layer, s, width, height, factor, level)?,
            Kind::Pixel {
                generator: Some(_), ..
            } => vec![0u8; width as usize * height as usize * 4],
            Kind::Pixel { source, .. } => self
                .source_picture(&layer.label, source, Some((width, height)))?
                .data
                .clone(),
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
                    paths: shaped.map(|s| s.paths.clone()).unwrap_or_default(),
                    rect,
                    width,
                    height,
                    factor,
                })
                .map_err(|e| CookError::Raster(e.to_string()))?
                .data
            }
        })
    }

    fn cook_fresh(
        &mut self,
        layer: &Layer,
        level: Level,
        want_histograms: bool,
    ) -> Result<Fresh, CookError> {
        let factor = level.factor();
        // what a spatial param is multiplied by: the level's factor over the layer's scale
        let spatial = spatial_factor(factor, layer.transform.as_ref());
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
        let rect_out = (!matches!(layer.kind, Kind::Pixel { .. })).then_some(rect);

        // what this cook is made from, taken before anything is read: the prefix is filed under
        // it, and only if it still reads the same when the cook is done
        let key = self.key_of(layer, level);
        let stack = stack_of(layer);
        let stack_len = stack.len();
        if stack.is_empty() {
            let data =
                self.source_bytes(layer, shaped.as_ref(), rect, width, height, factor, level)?;
            return Ok(Fresh {
                placed: Placed {
                    bitmap: Rgba8 {
                        width,
                        height,
                        data,
                    },
                    rect: rect_out,
                },
                key,
                histograms: vec![],
                reused: 0,
            });
        }

        // a stored intermediate is only a hit when it was built from exactly this source, at
        // exactly this size, by an exact prefix of this stack
        let hit = self
            .keep_prefix
            .then(|| self.caches.prefix.get(&layer.id, level))
            .flatten()
            .filter(|e| {
                !e.steps.is_empty()
                    && e.source == key.source
                    && e.size == (width, height)
                    && e.bytes.len() == width as usize * height as usize * 4
                    && is_prefix(&e.steps, &key.steps)
            })
            .map(|e| (e.steps.len(), e.bytes.clone()));
        let (start, mut bytes) = match hit {
            Some(hit) => hit,
            None => (
                0,
                self.source_bytes(layer, shaped.as_ref(), rect, width, height, factor, level)?,
            ),
        };

        // the pixel layers this one's enabled modifiers read, as the caches hold them: the
        // caller cooked them first. One with nothing cooked (a cycle) reads as transparent.
        let mut drivers: HashMap<String, Option<Arc<Placed>>> = HashMap::new();
        for name in &layer.reads {
            if self.scene.layer(name).is_none() {
                continue;
            }
            drivers.insert(
                name.clone(),
                self.caches.driver_raster(name, level).map(|(_, p)| p),
            );
        }

        // only the steps the prefix hasn't applied are built, and so only their masks drawn
        let origin = Point {
            x: rect.x,
            y: rect.y,
        };
        let mut mods: Vec<CookMod> = vec![];
        for step in &stack[start..] {
            let m = step.modifier;
            let descriptor = self.op(&m.op).cloned();
            let backend = descriptor
                .as_ref()
                .map_or_else(|| "python".to_string(), |d| d.backend.clone());
            let histogram = descriptor.as_ref().is_some_and(|d| d.histogram);
            if step.generator {
                // it draws on the transparent page: no mask, no driver
                mods.push(CookMod {
                    id: m.id.clone(),
                    op: m.op.clone(),
                    backend,
                    params: scaled_params(descriptor.as_ref(), &m.params, spatial),
                    mask: None,
                    driver: None,
                    histogram,
                });
                continue;
            }
            let mask = match &m.mask {
                Some(mask) => {
                    self.mask_plane(layer, mask, &drivers, extent, origin, width, height, factor)?
                }
                None => None,
            };
            let Some(d) = descriptor else {
                // not in the catalogue: unscaled and undriven; the sidecar refuses it by name
                mods.push(CookMod {
                    id: m.id.clone(),
                    op: m.op.clone(),
                    backend,
                    params: m.params.iter().cloned().collect(),
                    mask,
                    driver: None,
                    histogram,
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
                id: m.id.clone(),
                op: m.op.clone(),
                backend,
                params: scaled_params(Some(&d), &m.params, spatial),
                mask,
                driver,
                histogram,
            });
        }

        // a Rust op fails before anything is sent
        if let Some(m) = mods.iter().find(|m| m.backend == "rust") {
            return Err(CookError::RustOp {
                label: layer.label.clone(),
                op: m.op.clone(),
            });
        }

        // where this stack first differs from the last one cooked is where an edit is
        // happening; everything before it is worth keeping as the next prefix. Split only
        // strictly inside the steps not yet applied.
        let diff = self
            .caches
            .prefix
            .last_stack(&layer.id, level)
            .filter(|_| self.keep_prefix)
            .map_or(0, |last| first_diff(last, &key.steps));
        let split = diff > start && diff < stack_len;

        let timeout = if level == Level::Baked {
            BAKED_TIMEOUT
        } else {
            REQUEST_TIMEOUT
        };
        // the draft cook asks the ops that draw a histogram for it
        let ask = want_histograms && level == Level::Draft;
        let mut histograms = vec![];
        let mut new_prefix = None;
        if split {
            let tail = mods.split_off(diff - start);
            bytes = self.run_mods(
                &layer.id,
                width,
                height,
                mods,
                bytes,
                timeout,
                ask,
                &mut histograms,
            )?;
            new_prefix = Some(PrefixEntry {
                source: key.source.clone(),
                size: (width, height),
                steps: key.steps[..diff].to_vec(),
                // copied: the run below must not be able to touch what we keep
                bytes: bytes.clone(),
            });
            bytes = self.run_mods(
                &layer.id,
                width,
                height,
                tail,
                bytes,
                timeout,
                ask,
                &mut histograms,
            )?;
        } else {
            bytes = self.run_mods(
                &layer.id,
                width,
                height,
                mods,
                bytes,
                timeout,
                ask,
                &mut histograms,
            )?;
        }

        // the prefix commit: only now the whole cook has succeeded, and only if every input it
        // was derived from still reads as it did at the start (a file overwritten mid-cook). A
        // failed cook leaves the previous entry in place.
        if self.keep_prefix && self.key_of(layer, level) == key {
            if let Some(entry) = new_prefix {
                self.caches.prefix.set(&layer.id, level, entry);
            }
            self.caches
                .prefix
                .set_last_stack(&layer.id, level, key.steps.clone());
        }
        Ok(Fresh {
            placed: Placed {
                bitmap: Rgba8 {
                    width,
                    height,
                    data: bytes,
                },
                rect: rect_out,
            },
            key,
            histograms,
            reused: start,
        })
    }

    /// `mods` sent as consecutive same-backend runs, each the output of the one before.
    #[allow(clippy::too_many_arguments)]
    fn run_mods(
        &mut self,
        layer: &str,
        width: u32,
        height: u32,
        mods: Vec<CookMod>,
        image: Vec<u8>,
        timeout: Duration,
        ask: bool,
        histograms: &mut Vec<(String, Json)>,
    ) -> Result<Vec<u8>, CookError> {
        let mut runs: Vec<Vec<CookMod>> = vec![];
        for m in mods {
            match runs.last_mut() {
                Some(last) if last[0].backend == m.backend => last.push(m),
                _ => runs.push(vec![m]),
            }
        }
        let mut bytes = image;
        for run in runs {
            bytes = self.send_run(layer, width, height, run, bytes, timeout, ask, histograms)?;
        }
        Ok(bytes)
    }

    /// One `cook` request for a run: the image, then the mask planes in modifier order, then the
    /// driver planes (`packMaskedPayload`). `masks` and `drivers` are left out when empty, and
    /// `histograms` unless `ask` and a modifier of the run draws one.
    #[allow(clippy::too_many_arguments)]
    fn send_run(
        &mut self,
        layer: &str,
        width: u32,
        height: u32,
        run: Vec<CookMod>,
        image: Vec<u8>,
        timeout: Duration,
        ask: bool,
        histograms: &mut Vec<(String, Json)>,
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
        let asked: Vec<usize> = if ask {
            (0..run.len()).filter(|&i| run[i].histogram).collect()
        } else {
            vec![]
        };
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
        if !asked.is_empty() {
            header["histograms"] = json!(asked);
        }
        self.check_cancel()?;
        let started = Instant::now();
        let cancel = self.cooker.cancel.clone();
        let (reply, out) =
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
        // each entry's `modifierIndex` is an index into this request's modifiers; one that
        // names no asking modifier, or isn't 256 counts in four channels, is dropped
        for entry in reply
            .get("histograms")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
        {
            let Some(i) = entry.get("modifierIndex").and_then(Json::as_u64) else {
                continue;
            };
            let Some(m) = asked.contains(&(i as usize)).then(|| &run[i as usize]) else {
                continue;
            };
            if let Some(counts) = histogram_from_wire(entry) {
                histograms.retain(|(id, _)| *id != m.id);
                histograms.push((m.id.clone(), counts));
            }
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

/// A histogram entry of a cook reply as the panel reads it: `luma`, `r`, `g` and `b`, 256
/// counts each. Anything else is dropped.
fn histogram_from_wire(entry: &Json) -> Option<Json> {
    let mut out = Map::new();
    for channel in ["luma", "r", "g", "b"] {
        let counts = entry.get(channel)?.as_array()?;
        if counts.len() != 256 || !counts.iter().all(Json::is_number) {
            return None;
        }
        out.insert(channel.to_string(), Json::Array(counts.clone()));
    }
    Some(Json::Object(out))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod stride_tests {
    use super::*;
    use preset_geometry::PointSet;

    fn points(n: usize) -> Geometry {
        let mut g = Geometry::default();
        g.points
            .push(("p".into(), PointSet::new(vec![[0.0, 0.0]; n])));
        g
    }

    #[test]
    fn draft_thins_a_big_script_and_working_draws_every_point() {
        assert_eq!(draft_stride(Level::Draft, &points(50_000)), 3);
        assert_eq!(draft_stride(Level::Draft, &points(20_000)), 1);
        assert_eq!(draft_stride(Level::Draft, &points(0)), 1);
        assert_eq!(draft_stride(Level::Working, &points(50_000)), 1);
    }
}

#[cfg(test)]
mod document_pixel_tests {
    use super::*;
    use oblique_model::OpParam;

    fn param(name: &str, spatial: bool) -> OpParam {
        OpParam {
            name: name.into(),
            label: None,
            description: None,
            kind: "float".into(),
            default: json!(0.0),
            min: None,
            max: None,
            choices: vec![],
            choice_labels: Default::default(),
            scale: spatial.then(|| "spatial".to_string()),
            hard_max: false,
        }
    }

    fn hatch() -> Op {
        Op {
            name: "hatch".into(),
            label: None,
            description: None,
            category: None,
            params: vec![param("spacing", true), param("angle", false)],
            drivers: vec![],
            backend: "python".into(),
            histogram: false,
        }
    }

    fn at_scale(scale: [f64; 2]) -> Transform2D {
        Transform2D {
            x: 0.0,
            y: 0.0,
            scale_x: scale[0],
            scale_y: scale[1],
            rotation: 0.0,
        }
    }

    /// What a hatch with `spacing` 8 and `angle` 45 is sent as, on a layer with this transform
    /// at this level.
    fn sent(transform: Option<Transform2D>, level: Level) -> Map<String, Json> {
        let params = vec![
            ("spacing".to_string(), json!(8)),
            ("angle".into(), json!(45)),
        ];
        let factor = spatial_factor(level.factor(), transform.as_ref());
        scaled_params(Some(&hatch()), &params, factor)
    }

    #[test]
    fn a_layer_at_scale_two_sends_half_the_spacing_at_each_level() {
        let t = Some(at_scale([2.0, 2.0]));
        assert_eq!(js_json(&Json::Object(sent(t, Level::Baked)))["spacing"], 4);
        assert_eq!(
            js_json(&Json::Object(sent(t, Level::Working)))["spacing"],
            2
        );
        // a param that isn't spatial is sent as stored
        assert_eq!(sent(t, Level::Baked)["angle"], 45);
    }

    #[test]
    fn a_layer_at_scale_one_or_with_no_transform_sends_what_it_did_before() {
        for t in [Some(at_scale([1.0, 1.0])), None] {
            assert_eq!(js_json(&Json::Object(sent(t, Level::Baked)))["spacing"], 8);
            assert_eq!(
                js_json(&Json::Object(sent(t, Level::Working)))["spacing"],
                4
            );
        }
    }

    #[test]
    fn a_stretch_is_one_number_the_geometric_mean_of_its_scales() {
        // [2, 0.5] squashes the picture but its area is unchanged: s = 1
        let t = Some(at_scale([2.0, 0.5]));
        assert_eq!(js_json(&Json::Object(sent(t, Level::Baked)))["spacing"], 8);
        // a flip is a scale of the same size
        let t = Some(at_scale([-2.0, 2.0]));
        assert_eq!(js_json(&Json::Object(sent(t, Level::Baked)))["spacing"], 4);
    }

    #[test]
    fn a_scale_that_cant_divide_sends_the_value_the_level_gives() {
        for s in [
            [0.0, 2.0],
            [0.0, 0.0],
            [f64::NAN, 1.0],
            [f64::INFINITY, 1.0],
        ] {
            let t = Some(at_scale(s));
            assert_eq!(js_json(&Json::Object(sent(t, Level::Baked)))["spacing"], 8);
            assert_eq!(
                js_json(&Json::Object(sent(t, Level::Working)))["spacing"],
                4
            );
        }
    }
}
