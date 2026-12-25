//! The preview thread (Epic 29, story 6, step 1): cooked layers are composited in Rust, on the GPU,
//! and the webview is sent one finished `frame`.
//!
//! The thread owns one [`Renderer`] (built on it, never moved onto it), one [`Layers`], the
//! latest [`Plan`] and the view's scale. It is told five things, in order, on one channel:
//!
//! - **`Layer`, `Stale`, `SourceMissing`, `Background`**: the cook loop's [`Out`]s
//!   ([`Preview::feed`]). An image background is decoded by the loop (the one-shot cook's decode,
//!   `Cooker::background_picture`) and put into `Layers` here, so a frame draws it as an export does;
//! - **`Scene`**: the document committed (the host's `on_change` hook, which runs under the
//!   document's lock and so only sends). The plan is read again, on this thread, outside any cook;
//! - **`Reset`**: a document was opened or made; everything held belongs to the old one.
//! - **`View`**: the webview's zoom changed ([`set_view_scale`](crate::cook::set_view_scale)): the
//!   frame's size follows it, so there is a recomposite and no cook.
//! - **`Bitmap`**: a caller wants a layer's cooked bytes ([`Preview::bitmap`], the command
//!   `cook_layer_bitmap`). It rides the same channel, so it is answered after every result sent
//!   before it, and it composites nothing.
//!
//! **Once per result.** The thread blocks for one message, takes every other that is waiting,
//! applies them all and composites once, into a frame of [`frame_size`]: the document times the
//! view's scale, capped at the document's own size. A frame still being composited is
//! never queued behind: what arrives meanwhile is one more composite, of the newest state. (Latest
//! wins without a queue of frames.)
//!
//! **The pure part is [`PreviewState`]**, which tests without a GPU or Tauri: it applies messages to
//! `Layers` and the plan and says whether a composite is due. [`Preview::start`] is the thread
//! around it, and takes the reader of the plan and the sink of frames as closures, so it knows
//! nothing of Tauri either.
//!
//! **The frame** is `[u32 LE header_len][JSON header][payload]` (`oblique_cook::frame`): the header
//! is `{kind: "frame", width, height, docWidth, docHeight, payload_bytes}` and the payload is
//! `width * height * 4` bytes of straight-alpha RGBA8 from [`Renderer::composite_at`]. The webview
//! maps frame pixels to the document by `width / docWidth`, so the frame's size is Rust's to choose.
//! No checkerboard
//! is in it: transparent pixels stay transparent for the webview to draw through. The viewport
//! blits it (`src/app/cookFeed.ts`).
//!
//! **The settle pass.** Each layer contributes the best fresh bitmap it holds ([`Renderer::composite_at`]):
//! its BAKED cook (the full-size one the cook loop makes once editing has paused), else WORKING,
//! else DRAFT, and a BAKED is area averaged down to the frame. A BAKED the cook loop says is stale
//! ([`Msg::Stale`] lists it at `Baked`) is dropped, never drawn: unlike the preview levels, an old
//! BAKED must not stand in for a WORKING that is newer.
//!
//! See `guidance/projects/oblique/features/29-render-cli/delete-webview-cook.md`.

use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use oblique_cook::frame::encode_frame;
use oblique_cook::live::Out;
use oblique_cook::{Placed, RasterRect, Rgba8 as CookRgba8};
use oblique_render::{Bitmap, Layers, Level, Plan, Rect, Renderer, Rgba8};
use serde_json::json;

/// The view scale a frame has until the webview says its own (`zoom * devicePixelRatio`): the old
/// half-size frame, so the first frame of a window isn't a full-size one.
pub const DEFAULT_VIEW_SCALE: f64 = 0.5;

/// The frame's size for a document of `document` pixels at view scale `scale` (screen pixels per
/// document pixel): the document times `min(scale, 1)`, each side rounded half up and at least one
/// pixel. Above 100 % the frame is the document's own size and the webview enlarges it, so a
/// frame is never bigger than the export.
pub fn frame_size(document: [f64; 2], scale: f64) -> (u32, u32) {
    let k = scale.min(1.0);
    let side = |d: f64| (d * k + 0.5).floor().max(1.0) as u32;
    (side(document[0]), side(document[1]))
}

/// What the preview thread is told.
#[derive(Clone, Debug)]
pub enum Msg {
    /// A layer cooked at a level (`Out::Layer`).
    Layer {
        id: String,
        level: Level,
        placed: Arc<Placed>,
    },
    /// Every layer that is stale anywhere, and at which levels (`Out::Stale`). A snapshot: a layer
    /// or level not listed is fresh. A BAKED listed here is dropped.
    Stale(Vec<(String, Vec<Level>)>),
    /// A layer's picture can't be read, or can again (`Out::SourceMissing`).
    SourceMissing { id: String, missing: bool },
    /// The decoded picture of an image background, or `None` when it is a colour or can't be read
    /// (`Out::Background`).
    Background(Option<Arc<CookRgba8>>),
    /// The document committed: read the plan again and composite.
    Scene,
    /// The webview's zoom changed: `scale` is its zoom times the device pixel ratio. The frame is
    /// made again at the size it asks for; nothing is cooked.
    View { scale: f64 },
    /// A document was opened or made: drop everything.
    Reset,
    /// A caller wants the bytes held for a layer at a level (a `layer` frame, or the words of why
    /// not). Answered by [`PreviewState::step`], never applied.
    Bitmap {
        id: String,
        level: Level,
        reply: Sender<Result<Vec<u8>, String>>,
    },
}

impl Msg {
    /// What the preview takes of one of the cook loop's results. The histograms, the status
    /// readout and failures are the webview's alone.
    pub fn from_out(out: &Out) -> Option<Msg> {
        match out {
            Out::Layer { id, level, placed } => Some(Msg::Layer {
                id: id.clone(),
                level: *level,
                placed: Arc::clone(placed),
            }),
            Out::Stale(layers) => Some(Msg::Stale(layers.clone())),
            Out::SourceMissing { id, missing } => Some(Msg::SourceMissing {
                id: id.clone(),
                missing: *missing,
            }),
            Out::Background(picture) => Some(Msg::Background(picture.clone())),
            Out::Histograms(_)
            | Out::LastCook { .. }
            | Out::Failed(_)
            | Out::Script { .. }
            | Out::ScriptRunning { .. } => None,
        }
    }
}

/// What the compositor is given, and whether it is due. No GPU: the thread does the compositing.
pub struct PreviewState {
    plan: Option<Plan>,
    layers: Layers,
    /// Something a composite would show has changed since the last one.
    wants_composite: bool,
    /// The plan must be read again before the next composite (a commit, or a new document).
    needs_plan: bool,
    /// The view's scale as the frame uses it, `min(zoom * dpr, 1)` ([`frame_size`]).
    view_scale: f64,
    /// How many times a message wrote to `layers` (a put, a flag, a removal): what a test counts to
    /// see that a commit with nothing new cooked left the layers alone.
    #[cfg_attr(not(test), allow(dead_code))]
    layer_writes: u64,
}

impl Default for PreviewState {
    fn default() -> PreviewState {
        PreviewState {
            plan: None,
            layers: Layers::default(),
            wants_composite: false,
            needs_plan: false,
            view_scale: DEFAULT_VIEW_SCALE,
            layer_writes: 0,
        }
    }
}

impl PreviewState {
    pub fn new() -> PreviewState {
        PreviewState::default()
    }

    /// The size of the frame the next composite makes, or `None` before there is a plan.
    pub fn frame_size(&self) -> Option<(u32, u32)> {
        self.plan
            .as_ref()
            .map(|p| frame_size(p.document_size, self.view_scale))
    }

    pub fn plan(&self) -> Option<&Plan> {
        self.plan.as_ref()
    }

    pub fn layers(&self) -> &Layers {
        &self.layers
    }

    #[cfg(test)]
    pub fn layer_writes(&self) -> u64 {
        self.layer_writes
    }

    /// Applies one message. Only changes state: it never composites and never reads the document.
    pub fn apply(&mut self, msg: Msg) {
        match msg {
            Msg::Layer { id, level, placed } => {
                let b = &placed.bitmap;
                // a layer with no pixels is no raster: it is left out, not a panic
                match Bitmap::new(b.width, b.height, b.data.clone()) {
                    Ok(bitmap) => {
                        let rect = placed.rect.map(|r| Rect {
                            x: r.x,
                            y: r.y,
                            w: r.w,
                            h: r.h,
                        });
                        self.layers.put(&id, level, bitmap, rect);
                        self.layer_writes += 1;
                        self.wants_composite = true;
                    }
                    Err(e) => eprintln!("[preview] a cooked layer \"{id}\" was left out: {e}"),
                }
            }
            Msg::Stale(listed) => {
                let ids: Vec<String> = self.layers.ids().map(str::to_string).collect();
                let mut changed = false;
                for id in &ids {
                    // an old BAKED must never be drawn over a fresh WORKING: it goes, and the
                    // settle pass makes the next
                    if self.layers.has(id, Level::Baked)
                        && listed
                            .iter()
                            .any(|(l, levels)| l == id && levels.contains(&Level::Baked))
                    {
                        self.layers.remove(id, Level::Baked);
                        self.layer_writes += 1;
                        changed = true;
                    }
                    for level in [Level::Draft, Level::Working] {
                        if !self.layers.has(id, level) {
                            continue;
                        }
                        let stale = listed
                            .iter()
                            .any(|(l, levels)| l == id && levels.contains(&level));
                        if self.layers.is_stale(id, level) != stale {
                            self.layers.set_stale(id, level, stale);
                            self.layer_writes += 1;
                            changed = true;
                        }
                    }
                }
                // a snapshot that changes no flag changes no picture: no composite for it
                self.wants_composite |= changed;
            }
            Msg::SourceMissing { id, missing } => {
                if self.layers.is_source_missing(&id) != missing {
                    self.layers.set_source_missing(&id, missing);
                    self.layer_writes += 1;
                    self.wants_composite = true;
                }
            }
            Msg::Background(picture) => {
                // a picture with no pixels is no picture: the background draws nothing
                let bitmap =
                    picture.and_then(|b| Bitmap::new(b.width, b.height, b.data.clone()).ok());
                self.layers.set_background(bitmap);
                self.layer_writes += 1;
                self.wants_composite = true;
            }
            Msg::Scene => {
                self.needs_plan = true;
                self.wants_composite = true;
            }
            Msg::View { scale } => {
                // a scale that isn't a size (not a number, zero) is the webview's mistake: ignored.
                // Above 100 % the frame is the document's, so a zoom further in changes nothing.
                if scale.is_finite() && scale > 0.0 {
                    let scale = scale.min(1.0);
                    if scale != self.view_scale {
                        self.view_scale = scale;
                        self.wants_composite = true;
                    }
                }
            }
            // answered by `step`, after the plan is read; nothing to apply
            Msg::Bitmap { .. } => {}
            Msg::Reset => {
                self.layers = Layers::new();
                self.layer_writes += 1;
                self.plan = None;
                self.needs_plan = true;
                self.wants_composite = true;
            }
        }
    }

    /// Takes the plan `read` gives. A layer the plan no longer has is removed from `Layers`, at
    /// every level, so what the GPU holds can't grow across a long session of edits.
    fn set_plan(&mut self, plan: Plan) {
        let kept: HashSet<&str> = plan.nodes.iter().map(|n| n.id.as_str()).collect();
        let gone: Vec<String> = self
            .layers
            .ids()
            .chain(self.layers.missing_sources())
            .filter(|id| !kept.contains(id))
            .map(str::to_string)
            .collect();
        for id in gone {
            for level in self.layers.levels(&id) {
                self.layers.remove(&id, level);
            }
            self.layers.set_source_missing(&id, false);
            self.layer_writes += 1;
        }
        // an unlock leaves the bake behind in `Layers`: it is not the layer's picture any more, and
        // a lock after more edits must not be answered with it. (A BAKED an unlocked layer holds
        // is the settle pass's, and goes only when it is said to be stale.)
        let was_locked: HashSet<&str> = self
            .plan
            .iter()
            .flat_map(|p| p.nodes.iter())
            .filter(|n| n.locked)
            .map(|n| n.id.as_str())
            .collect();
        for node in plan.nodes.iter().filter(|n| !n.locked) {
            if was_locked.contains(node.id.as_str()) && self.layers.has(&node.id, Level::Baked) {
                self.layers.remove(&node.id, Level::Baked);
                self.layer_writes += 1;
            }
        }
        self.plan = Some(plan);
    }

    /// Applies a batch and says whether to composite, once for all of it. The plan is read (by
    /// `read_plan`) only when a composite is due and it is out of date: after a commit, after a
    /// reset, and until the first one has been read, since the host has no document until the op
    /// catalogue arrives and its first commit may not come.
    ///
    /// `false` when nothing changed that a composite would show, when there is no plan yet, or when
    /// the document has no size. A due composite that can't be made yet stays due.
    pub fn step(
        &mut self,
        msgs: impl IntoIterator<Item = Msg>,
        read_plan: impl FnOnce() -> Option<Plan>,
    ) -> bool {
        let mut asks = vec![];
        for msg in msgs {
            match msg {
                Msg::Bitmap { id, level, reply } => asks.push((id, level, reply)),
                msg => self.apply(msg),
            }
        }
        if !self.wants_composite && asks.is_empty() {
            return false;
        }
        if self.needs_plan || self.plan.is_none() {
            // `None`: no document yet, or one that can't be read. The old plan stays.
            if let Some(plan) = read_plan() {
                self.set_plan(plan);
            }
            self.needs_plan = false;
        }
        // every result and commit that came before the ask is applied, and the plan is read
        // again if a commit came with them
        for (id, level, reply) in asks {
            let _ = reply.send(self.bitmap_frame(&id, level));
        }
        if !self.wants_composite {
            return false;
        }
        match &self.plan {
            Some(p) if p.document_size[0] >= 1.0 && p.document_size[1] >= 1.0 => {
                self.wants_composite = false;
                true
            }
            _ => false,
        }
    }

    /// A `layer` frame of the bytes held for `id` at exactly `level`, or the words of why there
    /// are none. Only what is true now is answered:
    ///
    /// - **BAKED** is a locked layer's, so the plan must say it is locked; it is never stale.
    /// - **DRAFT and WORKING** are refused while the cook of that level is out of date (the
    ///   caller waited for the loop to go idle first, so what is left is a cook that failed).
    pub fn bitmap_frame(&self, id: &str, level: Level) -> Result<Vec<u8>, String> {
        let at = level_name(level);
        if level == Level::Baked {
            let node = self
                .plan
                .as_ref()
                .ok_or_else(|| "no document is open".to_string())?
                .nodes
                .iter()
                .find(|n| n.id == id)
                .ok_or_else(|| format!("no layer \"{id}\" in the document"))?;
            if !node.locked {
                return Err(format!("\"{id}\" isn't locked, so it has no bake"));
            }
        }
        let (bitmap, rect) = self
            .layers
            .bitmap(id, level)
            .ok_or_else(|| format!("\"{id}\" has no {at} cook yet"))?;
        if self.layers.is_stale(id, level) {
            return Err(format!("the {at} cook of \"{id}\" is out of date"));
        }
        let rect = rect.map(|r| RasterRect {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        });
        Ok(crate::cook::bitmap_frame(
            id,
            level,
            bitmap.width,
            bitmap.height,
            rect,
            &bitmap.rgba,
        ))
    }
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Draft => "DRAFT",
        Level::Working => "WORKING",
        Level::Baked => "BAKED",
    }
}

/// One composited picture as one `frame` message (see the module doc for its shape).
pub fn encode_frame_message(plan: &Plan, image: &Rgba8) -> Vec<u8> {
    encode_frame(
        &json!({
            "kind": "frame",
            "width": image.width,
            "height": image.height,
            "docWidth": plan.document_size[0],
            "docHeight": plan.document_size[1],
        }),
        &image.data,
    )
}

/// The thread's handle: cloneable, and a send is all any caller does.
#[derive(Clone)]
pub struct Preview {
    tx: Sender<Msg>,
}

impl Preview {
    /// Starts the thread. `read_plan` reads the open document's plan (`None`: no document yet);
    /// `listening` says whether anyone would see a frame; `emit` takes each finished frame's bytes.
    /// All three run on the thread.
    pub fn start(
        read_plan: impl Fn() -> Option<Plan> + Send + 'static,
        listening: impl Fn() -> bool + Send + 'static,
        mut emit: impl FnMut(Vec<u8>) + Send + 'static,
    ) -> Preview {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("oblique-preview".into())
            .spawn(move || {
                // built here: the renderer isn't moved between threads. With no adapter (CI, a bad
                // driver) the thread says so once and keeps draining, so no sender ever errors.
                let mut renderer = match Renderer::new() {
                    Ok(r) => Some(r),
                    Err(e) => {
                        eprintln!("[preview] no frames will be made: {e}");
                        None
                    }
                };
                run(rx, &mut renderer, &read_plan, &listening, &mut emit);
            })
            .expect("the preview thread starts");
        Preview { tx }
    }

    pub fn send(&self, msg: Msg) {
        // the thread is gone only when the app is closing
        let _ = self.tx.send(msg);
    }

    /// The bytes held for a layer at a level, as a `layer` frame, or the words of why not
    /// ([`PreviewState::bitmap_frame`]). Blocks until the thread has applied everything sent
    /// before the ask: call it from a blocking context, never the main thread.
    pub fn bitmap(&self, id: &str, level: Level) -> Result<Vec<u8>, String> {
        let (reply, answer) = mpsc::channel();
        self.tx
            .send(Msg::Bitmap {
                id: id.to_string(),
                level,
                reply,
            })
            .map_err(|_| "the preview has stopped".to_string())?;
        answer
            .recv()
            .map_err(|_| "the preview has stopped".to_string())?
    }

    /// Passes on what the cook loop made that the preview shows.
    pub fn feed(&self, out: &Out) {
        if let Some(msg) = Msg::from_out(out) {
            self.send(msg);
        }
    }
}

fn run(
    rx: Receiver<Msg>,
    renderer: &mut Option<Renderer>,
    read_plan: &dyn Fn() -> Option<Plan>,
    listening: &dyn Fn() -> bool,
    emit: &mut dyn FnMut(Vec<u8>),
) {
    let mut state = PreviewState::new();
    // blocks for one message, then takes what else is waiting: a burst is one composite
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        batch.extend(rx.try_iter());
        if !state.step(batch, read_plan) {
            continue;
        }
        let (Some(renderer), Some(plan), Some(size)) =
            (renderer.as_mut(), state.plan(), state.frame_size())
        else {
            continue;
        };
        if !listening() {
            continue;
        }
        match renderer.composite_at(plan, state.layers(), size) {
            Ok(image) => emit(encode_frame_message(plan, &image)),
            Err(e) => eprintln!("[preview] the composite failed: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oblique_cook::{RasterRect, Rgba8 as CookRgba8};
    use oblique_render::{Blend, NodeKind, Output, PlanNode};

    fn node(id: &str) -> PlanNode {
        PlanNode {
            id: id.into(),
            kind: NodeKind::Pixel,
            visible: true,
            output: Output::Image,
            locked: false,
            blend: Blend::Normal,
            opacity: 1.0,
            transform: None,
            source_size: Some([4.0, 4.0]),
        }
    }

    fn plan(ids: &[&str]) -> Plan {
        Plan {
            document_size: [16.0, 8.0],
            background: None,
            nodes: ids.iter().map(|i| node(i)).collect(),
        }
    }

    fn layer(id: &str, level: Level) -> Msg {
        Msg::Layer {
            id: id.into(),
            level,
            placed: Arc::new(Placed {
                bitmap: CookRgba8 {
                    width: 2,
                    height: 2,
                    data: vec![9; 16],
                },
                rect: Some(RasterRect {
                    x: 1.0,
                    y: 2.0,
                    w: 3.0,
                    h: 4.0,
                }),
            }),
        }
    }

    fn stale(list: &[(&str, &[Level])]) -> Msg {
        Msg::Stale(
            list.iter()
                .map(|(id, l)| (id.to_string(), l.to_vec()))
                .collect(),
        )
    }

    /// A state that has its plan and holds `a` and `b` at draft and working, all fresh.
    fn settled() -> PreviewState {
        let mut s = PreviewState::new();
        let held = vec![
            layer("a", Level::Draft),
            layer("a", Level::Working),
            layer("b", Level::Draft),
            layer("b", Level::Working),
            Msg::Scene,
        ];
        assert!(s.step(held, || Some(plan(&["a", "b"]))));
        s
    }

    /// The `layer` frame's header and payload, taken apart by hand.
    fn parts(bytes: &[u8]) -> (serde_json::Value, Vec<u8>) {
        let n = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        (
            serde_json::from_slice(&bytes[4..4 + n]).unwrap(),
            bytes[4 + n..].to_vec(),
        )
    }

    fn locked_plan(ids: &[&str], locked: &[&str]) -> Plan {
        let mut p = plan(ids);
        for n in &mut p.nodes {
            n.locked = locked.contains(&n.id.as_str());
        }
        p
    }

    /// What a `Msg::Bitmap` ask answers, with the batch it rides in.
    fn ask(
        s: &mut PreviewState,
        before: Vec<Msg>,
        read: Option<Plan>,
        id: &str,
        level: Level,
    ) -> Result<Vec<u8>, String> {
        let (reply, answer) = mpsc::channel();
        let mut msgs = before;
        msgs.push(Msg::Bitmap {
            id: id.into(),
            level,
            reply,
        });
        s.step(msgs, || read);
        answer.try_recv().expect("an ask is answered by its step")
    }

    #[test]
    fn an_ask_is_answered_with_the_held_bytes_their_level_and_their_rect() {
        let mut s = settled();
        let frame = s.bitmap_frame("a", Level::Working).unwrap();
        let (header, payload) = parts(&frame);
        assert_eq!(header["kind"], "layer");
        assert_eq!(header["id"], "a");
        assert_eq!(header["level"], "working");
        assert_eq!(
            (header["width"].as_u64(), header["height"].as_u64()),
            (Some(2), Some(2))
        );
        assert_eq!(
            header["rect"],
            serde_json::json!({"x": 1.0, "y": 2.0, "w": 3.0, "h": 4.0})
        );
        assert_eq!(payload, vec![9; 16]);
        // and through a step: nothing to composite for it
        let (reply, answer) = mpsc::channel();
        let due = s.step(
            vec![Msg::Bitmap {
                id: "a".into(),
                level: Level::Draft,
                reply,
            }],
            || panic!("no commit came with it: the plan is not read again"),
        );
        assert!(!due, "an ask composites nothing");
        assert!(answer.try_recv().unwrap().is_ok());
    }

    #[test]
    fn the_thread_answers_an_ask_after_the_results_sent_before_it_with_or_without_a_gpu() {
        let preview = Preview::start(|| Some(plan(&["a"])), || false, |_| {});
        preview.send(layer("a", Level::Working));
        preview.send(Msg::Scene);
        let frame = preview.bitmap("a", Level::Working).unwrap();
        assert_eq!(parts(&frame).1, vec![9; 16]);
        assert!(preview.bitmap("a", Level::Draft).is_err());
        // a reset drops what it held
        preview.send(Msg::Reset);
        assert!(preview.bitmap("a", Level::Working).is_err());
    }

    #[test]
    fn an_ask_sees_every_result_sent_before_it_and_a_missing_level_is_refused_in_words() {
        let mut s = settled();
        let e = ask(&mut s, vec![], None, "a", Level::Baked).unwrap_err();
        assert!(e.contains("\"a\""), "{e}");
        // the bake lands in the same batch as the ask, ahead of it, with the plan that locks it
        let frame = ask(
            &mut s,
            vec![layer("a", Level::Baked), Msg::Scene],
            Some(locked_plan(&["a", "b"], &["a"])),
            "a",
            Level::Baked,
        )
        .unwrap();
        assert_eq!(parts(&frame).0["level"], "baked");
        let e = ask(&mut s, vec![], None, "nope", Level::Working).unwrap_err();
        assert!(e.contains("\"nope\""), "{e}");
    }

    #[test]
    fn a_stale_level_is_refused_and_a_fresh_cook_of_it_is_answered() {
        let mut s = settled();
        s.step(vec![stale(&[("a", &[Level::Working])])], || None);
        let e = s.bitmap_frame("a", Level::Working).unwrap_err();
        assert!(e.contains("out of date") && e.contains("\"a\""), "{e}");
        assert!(
            s.bitmap_frame("a", Level::Draft).is_ok(),
            "the other level is fresh"
        );
        s.step(vec![layer("a", Level::Working)], || None);
        assert!(s.bitmap_frame("a", Level::Working).is_ok());
    }

    #[test]
    fn a_bake_is_answered_only_while_the_plan_says_the_layer_is_locked() {
        let mut s = settled();
        s.step(vec![layer("a", Level::Baked), Msg::Scene], || {
            Some(locked_plan(&["a", "b"], &["a"]))
        });
        assert!(s.bitmap_frame("a", Level::Baked).is_ok());
        // not locked: refused, even before the plan is read again
        assert!(s
            .bitmap_frame("b", Level::Baked)
            .unwrap_err()
            .contains("isn't locked"));
        // an unlock drops the bake, so a lock after more edits is never answered with it
        s.step(vec![Msg::Scene], || Some(locked_plan(&["a", "b"], &[])));
        assert!(!s.layers().has("a", Level::Baked));
        s.step(vec![Msg::Scene], || Some(locked_plan(&["a", "b"], &["a"])));
        assert!(s
            .bitmap_frame("a", Level::Baked)
            .unwrap_err()
            .contains("no BAKED cook"));
    }

    /// A state with `a` held at all three levels, fresh, and `b` at draft and working.
    fn settled_at_baked() -> PreviewState {
        let mut s = settled();
        s.step(vec![layer("a", Level::Baked)], || None);
        s
    }

    #[test]
    fn a_fresh_baked_is_what_the_frame_draws_over_working() {
        let s = settled_at_baked();
        assert_eq!(s.layers().best_level("a"), Some(Level::Baked));
        assert_eq!(s.layers().best_level("b"), Some(Level::Working));
    }

    #[test]
    fn once_stale_lists_a_layer_at_baked_working_is_drawn_not_the_old_baked() {
        let mut s = settled_at_baked();
        assert!(s.step(vec![stale(&[("a", &[Level::Baked])])], || None));
        assert!(!s.layers().has("a", Level::Baked));
        assert_eq!(s.layers().best_level("a"), Some(Level::Working));
        // the other levels and the other layer are as they were
        assert!(s.layers().has("a", Level::Working));
        assert_eq!(s.layers().best_level("b"), Some(Level::Working));
    }

    #[test]
    fn a_baked_cooked_again_is_drawn_and_a_layer_not_listed_keeps_its_baked() {
        let mut s = settled_at_baked();
        s.step(vec![layer("b", Level::Baked)], || None);
        s.step(vec![stale(&[("a", &[Level::Baked])])], || None);
        assert_eq!(s.layers().best_level("b"), Some(Level::Baked));
        s.step(vec![layer("a", Level::Baked)], || None);
        assert_eq!(s.layers().best_level("a"), Some(Level::Baked));
        // a snapshot that lists no baked changes nothing
        let writes = s.layer_writes();
        s.step(vec![stale(&[])], || None);
        assert_eq!(s.layers().best_level("a"), Some(Level::Baked));
        assert_eq!(s.layer_writes(), writes);
    }

    #[test]
    fn a_plan_read_after_an_edit_does_not_drop_an_unlocked_layers_baked() {
        let mut s = settled_at_baked();
        s.step(vec![Msg::Scene], || Some(plan(&["a", "b"])));
        assert_eq!(s.layers().best_level("a"), Some(Level::Baked));
    }

    #[test]
    fn a_burst_of_messages_is_one_composite_not_one_each() {
        let mut s = PreviewState::new();
        let burst = vec![
            layer("a", Level::Draft),
            layer("a", Level::Working),
            stale(&[("a", &[Level::Working])]),
            Msg::SourceMissing {
                id: "b".into(),
                missing: true,
            },
            Msg::Scene,
        ];
        assert!(s.step(burst, || Some(plan(&["a", "b"]))));
        // nothing waiting is nothing to composite
        assert!(!s.step(vec![], || panic!("no plan is read for nothing")));
    }

    #[test]
    fn the_plan_is_read_once_per_batch_however_many_commits_are_in_it() {
        let mut s = PreviewState::new();
        let mut reads = 0;
        let commits = (0..5).map(|_| Msg::Scene);
        assert!(s.step(commits, || {
            reads += 1;
            Some(plan(&["a"]))
        }));
        assert_eq!(reads, 1);
    }

    #[test]
    fn a_commit_with_nothing_new_cooked_composites_once_and_leaves_the_layers_alone() {
        let mut s = settled();
        let writes = s.layer_writes();
        assert!(s.step(vec![Msg::Scene], || Some(plan(&["a", "b"]))));
        assert_eq!(s.layer_writes(), writes, "no layer was written");
        assert_eq!(s.layers().ids().count(), 2);
        assert!(!s.step(vec![], || panic!("composited again")));
    }

    #[test]
    fn a_stale_snapshot_that_changes_no_flag_composites_nothing() {
        let mut s = settled();
        assert!(s.step(vec![stale(&[("a", &[Level::Working])])], || None));
        // the same snapshot again: the picture is what it was
        assert!(!s.step(vec![stale(&[("a", &[Level::Working])])], || None));
    }

    #[test]
    fn stale_sets_the_flag_of_the_right_layer_and_level_and_a_later_snapshot_clears_it() {
        let mut s = settled();
        s.step(
            vec![stale(&[("a", &[Level::Working]), ("b", &[Level::Draft])])],
            || None,
        );
        let l = s.layers();
        assert!(l.is_stale("a", Level::Working));
        assert!(!l.is_stale("a", Level::Draft));
        assert!(l.is_stale("b", Level::Draft));
        assert!(!l.is_stale("b", Level::Working));
        // a snapshot, not a delta: what it doesn't list is fresh again
        s.step(vec![stale(&[("b", &[Level::Draft])])], || None);
        let l = s.layers();
        assert!(!l.is_stale("a", Level::Working));
        assert!(l.is_stale("b", Level::Draft));
        // and a fresh cook of the level is fresh
        s.step(vec![layer("b", Level::Draft)], || None);
        assert!(!s.layers().is_stale("b", Level::Draft));
    }

    #[test]
    fn a_missing_source_is_flagged_on_its_own_layer_and_cleared() {
        let mut s = settled();
        let miss = |id: &str, missing| Msg::SourceMissing {
            id: id.into(),
            missing,
        };
        assert!(s.step(vec![miss("b", true)], || None));
        assert!(s.layers().is_source_missing("b"));
        assert!(!s.layers().is_source_missing("a"));
        assert!(s.step(vec![miss("b", false)], || None));
        assert!(!s.layers().is_source_missing("b"));
        // already so: no composite
        assert!(!s.step(vec![miss("b", false)], || None));
    }

    #[test]
    fn a_layer_the_plan_no_longer_has_is_removed_at_every_level() {
        let mut s = settled();
        s.step(
            vec![
                layer("b", Level::Baked),
                Msg::SourceMissing {
                    id: "b".into(),
                    missing: true,
                },
            ],
            || None,
        );
        assert_eq!(s.layers().levels("b").len(), 3);
        // b is deleted in the document
        assert!(s.step(vec![Msg::Scene], || Some(plan(&["a"]))));
        let l = s.layers();
        assert_eq!(l.ids().collect::<Vec<_>>(), vec!["a"]);
        assert!(l.levels("b").is_empty());
        assert!(!l.is_source_missing("b"));
        assert_eq!(l.levels("a"), vec![Level::Working, Level::Draft]);
    }

    #[test]
    fn many_layers_made_and_deleted_leave_only_what_the_plan_holds() {
        let mut s = settled();
        for i in 0..50 {
            let id = format!("tmp{i}");
            s.step(
                vec![layer(&id, Level::Draft), layer(&id, Level::Working)],
                || Some(plan(&["a", "b", &id])),
            );
            s.step(vec![Msg::Scene], || Some(plan(&["a", "b"])));
            assert_eq!(s.layers().ids().count(), 2, "after {i} deletions");
        }
    }

    #[test]
    fn a_reset_drops_everything_and_reads_the_new_documents_plan() {
        let mut s = settled();
        let mut reads = 0;
        assert!(s.step(vec![Msg::Reset], || {
            reads += 1;
            Some(plan(&["z"]))
        }));
        assert_eq!(reads, 1);
        assert_eq!(s.layers().ids().count(), 0);
        assert_eq!(s.plan().unwrap().nodes[0].id, "z");
    }

    #[test]
    fn with_no_document_yet_nothing_composites_until_a_plan_can_be_read() {
        let mut s = PreviewState::new();
        assert!(!s.step(vec![layer("a", Level::Draft)], || None));
        // still due: the next message finds the plan
        assert!(s.step(vec![stale(&[])], || Some(plan(&["a"]))));
    }

    #[test]
    fn a_document_with_no_size_composites_nothing() {
        let mut s = PreviewState::new();
        let mut p = plan(&["a"]);
        p.document_size = [0.0, 8.0];
        assert!(!s.step(vec![Msg::Scene], || Some(p)));
    }

    #[test]
    fn a_cooked_layer_keeps_its_rect_and_bytes() {
        let mut s = PreviewState::new();
        s.apply(layer("a", Level::Working));
        assert!(s.layers().has("a", Level::Working));
        assert_eq!(s.layers().levels("a"), vec![Level::Working]);
    }

    #[test]
    fn only_what_the_picture_shows_goes_from_the_cook_to_the_preview() {
        let placed = match layer("a", Level::Draft) {
            Msg::Layer { placed, .. } => placed,
            _ => unreachable!(),
        };
        assert!(Msg::from_out(&Out::Layer {
            id: "a".into(),
            level: Level::Draft,
            placed
        })
        .is_some());
        assert!(Msg::from_out(&Out::Stale(vec![])).is_some());
        assert!(Msg::from_out(&Out::SourceMissing {
            id: "a".into(),
            missing: true
        })
        .is_some());
        assert!(Msg::from_out(&Out::Failed("x".into())).is_none());
        assert!(Msg::from_out(&Out::Histograms(vec![])).is_none());
    }

    #[test]
    fn the_frame_is_a_header_and_the_composites_rgba_with_transparency_kept() {
        let image = Rgba8 {
            width: 2,
            height: 1,
            // one opaque pixel, one fully transparent: no checkerboard is painted under it
            data: vec![255, 0, 0, 255, 0, 0, 0, 0],
        };
        let bytes = encode_frame_message(&plan(&["a"]), &image);
        let n = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        let header: serde_json::Value = serde_json::from_slice(&bytes[4..4 + n]).unwrap();
        assert_eq!(
            header,
            json!({
                "kind": "frame",
                "width": 2,
                "height": 1,
                "docWidth": 16.0,
                "docHeight": 8.0,
                "payload_bytes": 8,
            })
        );
        assert_eq!(&bytes[4 + n..], image.data.as_slice());
        assert_eq!(
            bytes[4 + n + 7],
            0,
            "the transparent pixel stays transparent"
        );
    }

    /// A renderer, or a printed reason to skip (CI on Ubuntu has no adapter). `OBLIQUE_REQUIRE_GPU=1`
    /// makes a missing one a failure, as in `oblique-render`'s tests.
    fn gpu() -> Option<Renderer> {
        match Renderer::new() {
            Ok(r) => Some(r),
            Err(e) => {
                if std::env::var("OBLIQUE_REQUIRE_GPU").is_ok_and(|v| v == "1") {
                    panic!("OBLIQUE_REQUIRE_GPU=1 but there is no GPU renderer: {e}");
                }
                eprintln!("SKIPPED (no GPU adapter): {e}");
                None
            }
        }
    }

    #[test]
    fn the_thread_sends_the_frame_a_direct_composite_makes_and_a_move_without_a_layer_message_follows(
    ) {
        let Some(mut direct) = gpu() else { return };
        let cooked = Arc::new(Placed {
            bitmap: CookRgba8 {
                width: 4,
                height: 4,
                data: (0..64).map(|i| (i * 4) as u8).collect(),
            },
            rect: None,
        });
        let current = Arc::new(std::sync::Mutex::new(plan(&["a"])));
        let reading = Arc::clone(&current);
        let (frames, rx) = mpsc::channel();
        let preview = Preview::start(
            move || Some(reading.lock().unwrap().clone()),
            || true,
            move |bytes| {
                let _ = frames.send(bytes);
            },
        );
        let wait = || {
            rx.recv_timeout(std::time::Duration::from_secs(20))
                .expect("a frame")
        };
        let payload = |bytes: &[u8]| {
            let n = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
            bytes[4 + n..].to_vec()
        };

        // what the thread holds, held by hand, composited directly
        let mut layers = Layers::new();
        layers.put(
            "a",
            Level::Working,
            Bitmap::new(4, 4, cooked.bitmap.data.clone()).unwrap(),
            None,
        );
        preview.send(Msg::Layer {
            id: "a".into(),
            level: Level::Working,
            placed: cooked,
        });
        preview.send(Msg::Scene);
        // the burst may be one frame or two (the thread may take the first message alone): the
        // last one is the state after all of them
        let mut got = wait();
        while let Ok(more) = rx.recv_timeout(std::time::Duration::from_millis(300)) {
            got = more;
        }
        let size = frame_size(plan(&["a"]).document_size, DEFAULT_VIEW_SCALE);
        let want = direct.composite_at(&plan(&["a"]), &layers, size).unwrap();
        assert_eq!(
            payload(&got),
            want.data,
            "the thread's frame is the direct composite"
        );

        // a move: the plan changes, no layer message
        let mut moved = plan(&["a"]);
        moved.nodes[0].transform = Some(oblique_render::Transform {
            x: 3.0,
            y: 2.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
        });
        *current.lock().unwrap() = moved.clone();
        preview.send(Msg::Scene);
        let got = wait();
        let want = direct.composite_at(&moved, &layers, size).unwrap();
        assert_eq!(
            payload(&got),
            want.data,
            "a moved layer is a fresh composite"
        );
    }

    #[test]
    fn a_background_picture_is_put_into_the_layers_and_composites_once_and_a_reset_drops_it() {
        let mut s = settled();
        let picture = Arc::new(CookRgba8 {
            width: 2,
            height: 2,
            data: vec![7; 16],
        });
        assert!(s.step(vec![Msg::Background(Some(picture))], || None));
        assert!(s.layers().has_background());
        // none: a colour background, or a picture that can't be read
        assert!(s.step(vec![Msg::Background(None)], || None));
        assert!(!s.layers().has_background());
        let picture = Arc::new(CookRgba8 {
            width: 1,
            height: 1,
            data: vec![1, 2, 3, 4],
        });
        s.step(vec![Msg::Background(Some(picture))], || None);
        s.step(vec![Msg::Reset], || Some(plan(&["a"])));
        assert!(!s.layers().has_background(), "the old document's picture");
    }

    #[test]
    fn what_the_cook_says_of_the_background_reaches_the_preview() {
        assert!(matches!(
            Msg::from_out(&Out::Background(None)),
            Some(Msg::Background(None))
        ));
    }

    /// A link with a catalogue of nothing: a document with no layers asks the sidecar for nothing.
    struct NoSidecar;

    impl oblique_cook::sidecar::SidecarLink for NoSidecar {
        fn request(
            &mut self,
            _header: serde_json::Value,
            _payload: &[u8],
            _timeout: std::time::Duration,
            _cancel: Option<&oblique_cook::Cancel>,
        ) -> Result<(serde_json::Value, Vec<u8>), oblique_cook::CookError> {
            Ok((json!({"ok": true, "ops": []}), vec![]))
        }
    }

    #[test]
    fn an_image_background_is_drawn_in_the_frame_as_the_one_shot_composite_draws_it() {
        use oblique_cook::scene::{Background as SceneBackground, Scene};
        use oblique_cook::{Caches, Cooked, Cooker};

        let Some(mut direct) = gpu() else { return };
        // the picture is a pending file, so no disk is touched: 6 x 4, opaque (the decode of a
        // translucent pixel is premultiplied and back, as the webview's was), every pixel different
        let picture = CookRgba8 {
            width: 6,
            height: 4,
            data: (0..6 * 4 * 4)
                .map(|i| if i % 4 == 3 { 255 } else { (i * 9 + 5) as u8 })
                .collect(),
        };
        let mut caches = Caches::default();
        caches.set_pending(
            "pending://bg.png".into(),
            oblique_render::encode_png(&picture),
        );
        let scene = Scene {
            document_size: [16.0, 8.0],
            background: Some(SceneBackground::Image {
                source: "pending://bg.png".into(),
            }),
            layers: vec![],
        };
        let mut cooker = Cooker::over(NoSidecar).expect("a cooker over a stub");
        // what the loop decodes (and `cook_scene` decodes the same way)
        let decoded = cooker
            .background_picture(&mut caches, &scene, None)
            .unwrap()
            .expect("an image background has a picture");
        assert_eq!(
            *decoded, picture,
            "the decode is the picture that was encoded"
        );

        let mut plan = plan(&[]);
        plan.background = Some(oblique_render::Background::Image {
            source_path: "pending://bg.png".into(),
            source_size: [6.0, 4.0],
        });
        // the one-shot's way: the cooked result as the compositor takes it
        let cooked = Cooked {
            level: Level::Working,
            layers: vec![],
            background: Some((*decoded).clone()),
        };
        let want = direct
            .composite(&plan, &Layers::from_cooked(&cooked), Level::Working)
            .unwrap();
        assert!(
            want.data.iter().any(|&b| b != 0),
            "the background is in the picture"
        );

        let current = Arc::new(std::sync::Mutex::new(plan.clone()));
        let reading = Arc::clone(&current);
        let (frames, rx) = mpsc::channel();
        let preview = Preview::start(
            move || Some(reading.lock().unwrap().clone()),
            || true,
            move |bytes| {
                let _ = frames.send(bytes);
            },
        );
        preview.feed(&Out::Background(Some(decoded)));
        preview.send(Msg::Scene);
        let mut got = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("a frame");
        while let Ok(more) = rx.recv_timeout(std::time::Duration::from_millis(300)) {
            got = more;
        }
        let n = u32::from_le_bytes(got[..4].try_into().unwrap()) as usize;
        assert_eq!(
            &got[4 + n..],
            want.data.as_slice(),
            "the frame is the one-shot composite, image background and all"
        );
    }

    // ---- the frame follows the view (Epic 32 story 5) ----

    #[test]
    fn a_frame_is_the_document_times_the_view_scale_capped_at_one_rounded_half_up_and_never_empty()
    {
        assert_eq!(frame_size([16.0, 8.0], 0.25), (4, 2));
        assert_eq!(frame_size([16.0, 8.0], 1.0), (16, 8));
        assert_eq!(
            frame_size([16.0, 8.0], 3.0),
            (16, 8),
            "above 100 % the frame is the document's"
        );
        assert_eq!(frame_size([10.0, 10.0], 0.25), (3, 3), "2.5 rounds up");
        assert_eq!(frame_size([4.0, 4.0], 0.001), (1, 1), "at least a pixel");
        assert_eq!(frame_size([3496.0, 1092.0], 0.5), (1748, 546));
    }

    #[test]
    fn a_view_message_makes_the_frame_the_size_it_asks_for_and_composites_again_with_no_cook() {
        let mut s = settled();
        assert_eq!(
            s.frame_size(),
            Some((8, 4)),
            "until told: the half-size frame"
        );
        let writes = s.layer_writes();

        // a quarter of the document
        assert!(
            s.step(vec![Msg::View { scale: 0.25 }], || panic!(
                "a zoom reads no plan"
            )),
            "a new size is a composite"
        );
        assert_eq!(s.frame_size(), Some((4, 2)));
        // the same scale again is nothing to show
        assert!(!s.step(vec![Msg::View { scale: 0.25 }], || None));

        // the document's own size, and further in is the same frame: no composite for it
        assert!(s.step(vec![Msg::View { scale: 1.0 }], || None));
        assert_eq!(s.frame_size(), Some((16, 8)));
        assert!(!s.step(vec![Msg::View { scale: 3.0 }], || None));
        assert!(!s.step(vec![Msg::View { scale: 8.0 }], || None));
        assert_eq!(s.frame_size(), Some((16, 8)));

        // not a scale: ignored
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(!s.step(vec![Msg::View { scale: bad }], || None));
        }
        assert_eq!(s.frame_size(), Some((16, 8)));
        assert_eq!(s.layer_writes(), writes, "no cook and no layer was touched");
    }

    #[test]
    fn a_view_before_the_plan_is_kept_for_the_first_frame() {
        let mut s = PreviewState::new();
        assert_eq!(s.frame_size(), None);
        s.step(vec![Msg::View { scale: 0.25 }], || None);
        s.step(vec![Msg::Scene], || Some(plan(&["a"])));
        assert_eq!(s.frame_size(), Some((4, 2)));
    }

    /// The contract (display-fidelity.md, step 4): a document of a hatched picture, a blurred one
    /// and text, every layer fresh at BAKED, is in the window at view scale 1 what the export
    /// writes. The hatched layer is drawn smaller than its picture, so the area-averaged path is
    /// in both. Real sidecar (uv), GPU and a font; each skips with its reason unless
    /// `OBLIQUE_REQUIRE_GPU` or `OBLIQUE_REQUIRE_FONTS` is 1.
    #[test]
    fn a_settled_frame_at_view_scale_one_is_the_export() {
        use oblique_cook::sidecar::Launch;
        use oblique_cook::Cooker;
        use oblique_model::Oblique;
        use oblique_render::{encode_png, export_document, plan_from, ExportOutput};
        use rhizome_core::IdSource;
        use rhizome_pom::{Document, MemoryStore};
        use serde_json::{json, Value};

        let Some(mut renderer) = gpu() else { return };
        let Some(face) = oblique_text::catalogue().first().cloned() else {
            assert!(
                std::env::var("OBLIQUE_REQUIRE_FONTS").map_or(true, |v| v != "1"),
                "OBLIQUE_REQUIRE_FONTS=1 but this machine has no fonts"
            );
            eprintln!("SKIPPED: this machine has no fonts for the text layer");
            return;
        };
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/preview-contract");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // a smooth picture, so a hatch has tone to draw and a blur has something to soften
        let (w, h) = (96u32, 64u32);
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                data.extend([
                    (x * 255 / w) as u8,
                    (y * 255 / h) as u8,
                    ((x * 7 + y * 13) % 256) as u8,
                    255,
                ]);
            }
        }
        std::fs::write(
            dir.join("pic.png"),
            encode_png(&Rgba8 {
                width: w,
                height: h,
                data,
            }),
        )
        .unwrap();

        let mut cooker =
            Cooker::start(&Launch::locate().expect("a debug build finds the sidecar")).unwrap();
        let mut doc = Document::<Oblique>::new_in(
            cooker.catalogue(),
            MemoryStore::default(),
            IdSource::sequential(),
        )
        .unwrap();
        doc.run("document.set_size", &json!({"size": [120.0, 80.0]}))
            .unwrap();
        let pixel = |id: &str, modifiers: Value, transform: Value| {
            json!({
                "id": id, "type": "pixel", "label": id, "state": "active", "output": "image",
                "visible": true, "blendMode": "normal", "opacity": 1.0, "modifiers": modifiers,
                "sourcePath": "pic.png", "sourceSize": [w as f64, h as f64],
                "transform2d": transform,
            })
        };
        let at = |x: f64, y: f64, scale: f64| json!({"x": x, "y": y, "scaleX": scale, "scaleY": scale, "rotation": 0.0});
        let layers = [
            pixel(
                "blurred",
                json!([{"id": "m1", "type": "gaussian_blur", "enabled": true,
                        "params": {"radius": 3.0}}]),
                at(0.0, 0.0, 1.0),
            ),
            // drawn at 0.6 of its picture: the page's pixels are coarser than the hatch's
            pixel(
                "hatched",
                json!([{"id": "m2", "type": "hatch", "enabled": true,
                        "params": {"spacing": 3.0}}]),
                at(20.0, 10.0, 0.6),
            ),
            json!({
                "id": "words", "type": "text", "label": "Words", "state": "active",
                "output": "image", "visible": true, "blendMode": "normal", "opacity": 1.0,
                "modifiers": [], "content": "Hatch", "fontSize": 24.0, "tracking": 0.0,
                "kerning": 100.0, "lineHeight": 1.2, "align": "left", "fill": "#ffffff",
                "stroke": null, "position": {"x": 6.0, "y": 60.0},
                "font": {"family": face.family, "style": face.style,
                         "postscriptName": face.postscript_name, "weight": face.weight as f64,
                         "italic": face.italic, "category": face.category},
            }),
        ];
        for node in &layers {
            doc.run("layer.add", &json!({ "node": node })).unwrap();
        }
        let path = dir.join("contract.oblique");

        // the window: every layer cooked at BAKED and held, the view at 100 %
        let cooked = cooker
            .cook(doc.tree(), Some(&path), Level::Baked)
            .expect("the document cooks");
        assert_eq!(cooked.layers.len(), 3);
        let mut msgs: Vec<Msg> = cooked
            .layers
            .iter()
            .map(|l| Msg::Layer {
                id: l.id.clone(),
                level: Level::Baked,
                placed: Arc::new(Placed {
                    bitmap: l.bitmap.clone(),
                    rect: l.rect,
                }),
            })
            .collect();
        msgs.push(Msg::View { scale: 1.0 });
        msgs.push(Msg::Scene);
        let mut state = PreviewState::new();
        assert!(state.step(msgs, || plan_from(doc.tree()).ok()));
        let size = state.frame_size().unwrap();
        let frame = renderer
            .composite_at(state.plan().unwrap(), state.layers(), size)
            .unwrap();
        assert_eq!(size, (120, 80), "view scale 1 is the document's size");
        assert!(
            frame.data.windows(4).any(|p| p != &frame.data[..4]),
            "the frame has something in it"
        );

        // the export, the way File > Export PNG writes it
        let dest = dir.join("export.png");
        export_document(
            &mut cooker,
            &mut renderer,
            doc.tree(),
            Some(&path),
            &ExportOutput::Png,
            &dest,
            &mut |_| {},
        )
        .unwrap();
        let exported = std::fs::read(&dest).unwrap();
        assert_eq!(
            encode_png(&frame),
            exported,
            "the settled frame at 100 % is not the exported file"
        );

        // the same state at a quarter: a quarter-size frame (the picture itself is the next story's)
        assert!(state.step(vec![Msg::View { scale: 0.25 }], || None));
        let size = state.frame_size().unwrap();
        assert_eq!(size, (30, 20));
        let small = renderer
            .composite_at(state.plan().unwrap(), state.layers(), size)
            .unwrap();
        assert_eq!((small.width, small.height), (30, 20));
        assert_eq!(small.data.len(), 30 * 20 * 4);
    }
}
