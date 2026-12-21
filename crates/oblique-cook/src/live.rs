//! The cook loop: the thread that keeps a document's layers cooked (Epic 29, story 5b).
//!
//! [`CookLoop`] owns one thread, one [`Cooker`] over the app's [`Shared`] sidecar and the
//! [`Caches`] that last between cooks. It knows nothing of Tauri or the document's lock: it is
//! told when the document changed ([`CookLoop::changed`], a send and nothing else), and it reads
//! the document through the closure it was started with, which holds the lock for as long as
//! reading a [`Scene`] takes. [`Schedule`] decides what to cook and when; this module cooks it
//! and says what came of it through `out`.
//!
//! - **The loop cooks nothing until [`CookLoop::subscribe`]**: nobody is listening, and a
//!   webview that comes back (a reload) is sent everything again.
//! - **A job at a time.** The sidecar is one serial Python loop, so a second cook would only
//!   overlap work that is milliseconds in Rust. A commit that lands while a job runs is seen
//!   when it finishes, with the time it was made at, so the timers count from the edit and not
//!   from when the loop got round to it.
//! - **A result is stored under the key it was cooked from.** After each job the scene is read
//!   again and every layer's staleness reported ([`Out::Stale`]), so a cook an edit overtook
//!   arrives already stale and is cooked again at the next tick.
//! - **A reset (open, new) can't be answered by the cook it overtakes.** [`CookLoop::reset`]
//!   bumps an epoch and cancels the job in flight at once; whatever that job makes is dropped,
//!   never sent. It must come after the document is replaced, so a job started in between
//!   doesn't read the old one.
//! - **Failures.** A `Source` failure (no file, a picture that won't decode, an Untitled
//!   document's relative path) is "no raster": no message, the layer stays stale, and the webview
//!   draws its placeholder. Any other error is [`Out::Failed`] once per burst; the burst ends on
//!   [`CookLoop::sidecar_up`], which also queues everything stale again.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use oblique_model::Level;
use serde_json::Value as Json;

use crate::keys::{CookKey, SourceKey};
use crate::scene::Scene;
use crate::schedule::{Job, ReplyId, Schedule, StaleView};
use crate::shared::Shared;
use crate::{Caches, Cancel, CookError, Cooker, Placed, Rgba8, Tapped};

/// What the loop tells its owner. Called on the loop's thread, in order.
#[derive(Clone, Debug)]
pub enum Out {
    /// A layer cooked at a level: `Baked` for a locked layer's bake, or for an unlocked layer the
    /// settle pass cooked at full size. A pixel layer's `rect` is `None`.
    Layer {
        id: String,
        level: Level,
        placed: Arc<Placed>,
    },
    /// Every layer that is stale anywhere, and at which levels (BAKED too: what the settle pass is
    /// for). A locked layer is never stale, and a layer that isn't is not listed.
    Stale(Vec<(String, Vec<Level>)>),
    /// `(layer, modifier id, bins)`: the histograms a draft cook counted, as `{luma, r, g, b}`.
    Histograms(Vec<(String, String, Json)>),
    /// What the status bar shows of the last cook.
    LastCook {
        label: String,
        level: Level,
        total_ms: f64,
        sidecar_ms: f64,
        width: u32,
        height: u32,
    },
    /// A cook failed, with the words to show. Once per burst.
    Failed(String),
    /// A layer's picture can't be read (`missing`), or can again: the "no raster" the loop
    /// otherwise says nothing of. Sent when it changes, so a compositor can draw the placeholder.
    SourceMissing { id: String, missing: bool },
    /// What a script layer's last run said (sketchbook story 1): its log and warnings after a
    /// run, or the failure that blanked the layer. Sent when a run finishes, not for a cook that
    /// only redrew.
    Script { layer: String, status: ScriptStatus },
    /// A script layer's `script.run` went to the sidecar (`running: true`) or came back, by an
    /// answer, a failure or a newer run taking its place (`false`). The panel shows a layer as
    /// cooking only once a run has lasted 300 ms, so a run is a `true` and a `false` however
    /// short. A cook that only redrew sends neither.
    ScriptRunning { layer: String, running: bool },
    /// The page's background picture, decoded at its own size, when it changes: `None` once the
    /// background is a colour (or the picture can't be read). Sent after every reset for an image
    /// background, so a compositor that dropped the old document's has the new one's
    /// ([`Layers::set_background`] in `oblique-render`).
    Background(Option<Arc<Rgba8>>),
}

/// How a script layer's last run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptStatus {
    /// It ran: what it said (`[level, text]`) and how many of those were warnings.
    Ran {
        log: Vec<(String, String)>,
        warnings: u32,
    },
    /// It didn't. `code` is `script`, `timeout` or `untrusted`; the layer is blank.
    Failed {
        code: String,
        message: String,
        file: String,
        line: Option<u32>,
    },
}

/// The answer to [`CookLoop::cook_full`].
#[derive(Clone, Debug)]
pub struct Full {
    pub layer: String,
    pub placed: Arc<Placed>,
}

/// Sees every sidecar `cook` request, from the loop's thread: what a test counts.
pub type TapFn = Arc<dyn Fn(&Tapped<'_>) + Send + Sync>;

/// What the loop is started with beyond the document: the script trust check, and the test seams.
#[derive(Default)]
pub struct Options {
    /// Whether a script may run on this machine (`Cooker`'s `Caches::set_trust`). `None` runs
    /// everything, as `oblique render` does.
    pub trust: Option<crate::TrustCheck>,
    /// Called after every sidecar `cook` request the loop's cooker sends.
    pub tap: Option<TapFn>,
}

enum Msg {
    Changed(Instant),
    SidecarUp,
    Reset,
    Subscribe(bool),
    PutPending(String, Vec<u8>),
    Full(String, Sender<Result<Full, String>>),
    WhenIdle(Sender<()>),
    WhenPreviewsIdle(Sender<()>),
}

/// The handle to the cook thread. Cheap to clone; the thread ends when the last clone goes.
#[derive(Clone)]
pub struct CookLoop {
    tx: Sender<Msg>,
    epoch: Arc<AtomicU64>,
    cancel: Cancel,
}

impl CookLoop {
    /// Starts the thread. `read` is `pom.read(|d| (read_scene_lenient(d.tree()), d.path()))`:
    /// it takes the document's lock for as long as that takes and never cooks. `None` is a
    /// document that can't be read just now, which cooks nothing. `out` is called on the thread.
    pub fn start(
        shared: Shared,
        read: impl Fn() -> Option<(Scene, Option<PathBuf>)> + Send + 'static,
        out: impl FnMut(Out) + Send + 'static,
        trust: Option<crate::TrustCheck>,
    ) -> CookLoop {
        CookLoop::start_with(
            shared,
            read,
            out,
            Options {
                trust,
                ..Options::default()
            },
        )
    }

    /// [`start`](CookLoop::start) with the test seams of [`Options`].
    pub fn start_with(
        shared: Shared,
        read: impl Fn() -> Option<(Scene, Option<PathBuf>)> + Send + 'static,
        out: impl FnMut(Out) + Send + 'static,
        options: Options,
    ) -> CookLoop {
        let (tx, rx) = mpsc::channel();
        let epoch = Arc::new(AtomicU64::new(0));
        let cancel: Cancel = Arc::new(AtomicBool::new(false));
        let handle = CookLoop {
            tx,
            epoch: Arc::clone(&epoch),
            cancel: Arc::clone(&cancel),
        };
        thread::Builder::new()
            .name("oblique-cook".into())
            .spawn(move || {
                let out: OutSink = Arc::new(Mutex::new(Box::new(out)));
                let mut core = Core {
                    shared,
                    read: Box::new(read),
                    out: Arc::clone(&out),
                    hook: options.tap,
                    epoch,
                    cancel,
                    cooker: None,
                    sidecar_ms: Rc::new(Cell::new(0.0)),
                    caches: {
                        let mut caches = Caches::default();
                        caches.set_trust(options.trust);
                        caches.set_run_watch(Some(Arc::new(move |layer: &str, running: bool| {
                            let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
                            (*out)(Out::ScriptRunning {
                                layer: layer.to_string(),
                                running,
                            });
                        })));
                        caches
                    },
                    schedule: Schedule::new(),
                    subscribed: false,
                    world: None,
                    histograms: HashMap::new(),
                    burst: false,
                    missing: HashSet::new(),
                    script_said: HashMap::new(),
                    background: None,
                    replies: HashMap::new(),
                    next_reply: 0,
                    idle_waiters: vec![],
                    previews_waiters: vec![],
                    last_full: None,
                };
                core.run(rx);
            })
            .expect("the cook thread starts");
        handle
    }

    /// The document changed (`DocumentHost::on_change`): a send, nothing else. Stamped now, so
    /// the timers count from this and not from when the loop gets to it.
    pub fn changed(&self) {
        let _ = self.tx.send(Msg::Changed(Instant::now()));
    }

    /// The sidecar is up (`supervise`, after `attach`): the loop makes its `Cooker` (and again
    /// at each one after), ends the failure burst, and queues everything stale.
    pub fn sidecar_up(&self) {
        let _ = self.tx.send(Msg::SidecarUp);
    }

    /// A document was opened or made: every cache and the `pending://` files go, and the job in
    /// flight is cancelled and its result dropped. Call it once the document has been replaced.
    pub fn reset(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.cancel.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Reset);
    }

    /// Whether anyone is listening. `true` sends everything the loop holds again (a webview
    /// that reloaded) and cooks the rest; nothing is cooked before it.
    pub fn subscribe(&self, on: bool) {
        let _ = self.tx.send(Msg::Subscribe(on));
    }

    /// The bytes of a `pending://` file (Create Depth Map in an Untitled document), as the
    /// webview holds them. Bytes put again under a name replace the old ones.
    pub fn put_pending(&self, path: String, bytes: Vec<u8>) {
        let _ = self.tx.send(Msg::PutPending(path, bytes));
    }

    /// One layer cooked at full size, drivers and all, ahead of everything queued (Lock & Bake,
    /// Create Depth Map). The answer is its bitmap, or the words of the failure, naming the
    /// layer. It leaves the preview caches as they were.
    pub fn cook_full(&self, layer: String) -> Receiver<Result<Full, String>> {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Msg::Full(layer, tx.clone())).is_err() {
            let _ = tx.send(Err("the cook loop has stopped".into()));
        }
        rx
    }

    /// Answered once nothing is armed, queued or running: what a test waits for.
    pub fn when_idle(&self) -> Receiver<()> {
        let (tx, rx) = mpsc::channel();
        let _ = self.tx.send(Msg::WhenIdle(tx));
        rx
    }

    /// Answered once the DRAFT and WORKING cooks are done: nothing of them armed, queued or
    /// running. The settle pass (BAKED cooks of the layers that changed) may still be at work,
    /// which a caller that wants a preview level's bytes has no reason to wait for.
    pub fn when_previews_idle(&self) -> Receiver<()> {
        let (tx, rx) = mpsc::channel();
        let _ = self.tx.send(Msg::WhenPreviewsIdle(tx));
        rx
    }
}

/// The scene a tick read, and the file it is of.
struct World {
    scene: Scene,
    project: Option<PathBuf>,
}

/// The loop's way out. Shared with the cook's run watch, which says a script run has begun while
/// a cook is still in the loop's own hands.
type OutSink = Arc<Mutex<Box<dyn FnMut(Out) + Send>>>;

type Read = Box<dyn Fn() -> Option<(Scene, Option<PathBuf>)> + Send>;

/// What the thread holds.
struct Core {
    shared: Shared,
    read: Read,
    out: OutSink,
    hook: Option<TapFn>,
    epoch: Arc<AtomicU64>,
    cancel: Cancel,
    /// Built on the first `sidecar_up`. Not `Send`, so made here and never moved.
    cooker: Option<Cooker>,
    /// What the cooker's tap has seen of the sidecar's time since the job began.
    sidecar_ms: Rc<Cell<f64>>,
    caches: Caches,
    schedule: Schedule,
    subscribed: bool,
    /// The document as last read.
    world: Option<Arc<World>>,
    /// The last histogram of each modifier: a step inside a reused prefix reports nothing, and a
    /// webview that reloaded has none.
    histograms: HashMap<(String, String), Json>,
    /// A failure was reported since the sidecar last came up.
    burst: bool,
    /// The layers whose picture couldn't be read at their last cook ([`Out::SourceMissing`]).
    missing: HashSet<String>,
    /// What each script layer's last [`Out::Script`] said, so the same status is sent once.
    script_said: HashMap<String, ScriptStatus>,
    /// What the background picture was last read from and sent for ([`Out::Background`]); `None`
    /// is a colour background, or nothing sent since a reset.
    background: Option<SourceKey>,
    replies: HashMap<ReplyId, Sender<Result<Full, String>>>,
    next_reply: ReplyId,
    idle_waiters: Vec<Sender<()>>,
    previews_waiters: Vec<Sender<()>>,
    /// The last full-size cook, for a layer that is locked straight after (Lock & Bake): its
    /// bake is this, as long as the key says nothing changed.
    last_full: Option<(String, CookKey, Arc<Placed>)>,
}

/// The scheduler's view of the document and the caches.
struct View<'a> {
    scene: &'a Scene,
    project: Option<&'a Path>,
    caches: &'a Caches,
    ops: &'a oblique_model::Catalogue,
}

impl StaleView for View<'_> {
    fn layers(&self) -> Vec<&str> {
        self.scene.layers.iter().map(|l| l.id.as_str()).collect()
    }

    fn stale(&self, layer: &str, level: Level) -> bool {
        self.scene.layer(layer).is_some_and(|l| {
            self.caches
                .stale(self.scene, l, level, self.project, self.ops)
        })
    }

    fn locked(&self, layer: &str) -> bool {
        self.scene.layer(layer).is_some_and(|l| l.locked)
    }

    fn baked(&self, layer: &str) -> bool {
        self.caches.has_bake(layer)
    }

    fn reads(&self, layer: &str) -> &[String] {
        self.scene.layer(layer).map_or(&[], |l| l.reads.as_slice())
    }

    fn depends_on(&self, a: &str, b: &str) -> bool {
        let mut seen = std::collections::HashSet::new();
        let mut todo = vec![a];
        while let Some(n) = todo.pop() {
            if !seen.insert(n) {
                continue;
            }
            for r in self.reads(n) {
                if r == b {
                    return true;
                }
                todo.push(r);
            }
        }
        false
    }
}

/// The script failure under a layer's name, if that is what this is.
fn script_failure(e: &CookError) -> Option<&CookError> {
    match e {
        CookError::Script { .. } => Some(e),
        CookError::Layer { cause, .. } => script_failure(cause),
        _ => None,
    }
}

/// Whether the failure is a missing or unreadable picture, however it is wrapped.
fn is_source(e: &CookError) -> bool {
    match e {
        CookError::Source { .. } => true,
        CookError::Layer { cause, .. } => is_source(cause),
        _ => false,
    }
}

impl Core {
    fn run(&mut self, rx: Receiver<Msg>) {
        loop {
            let msg = match self.wait() {
                Some(d) => match rx.recv_timeout(d) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(m) => Some(m),
                    Err(_) => return,
                },
            };
            if let Some(m) = msg {
                self.handle(m);
            }
            self.pump(&rx);
        }
    }

    /// How long to sleep for the next timer; `None` waits for a message.
    fn wait(&self) -> Option<std::time::Duration> {
        if self.cooker.is_none() {
            return None;
        }
        self.schedule
            .deadline()
            .map(|d| d.saturating_duration_since(Instant::now()))
    }

    fn emit(&mut self, epoch: u64, out: Out) {
        // a reset since the job began: nothing it made belongs to the document that's open now
        if self.epoch.load(Ordering::SeqCst) == epoch {
            (self.out.lock().unwrap_or_else(|e| e.into_inner()))(out);
        }
    }

    fn now_epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Changed(at) => {
                if self.subscribed {
                    self.schedule.changed(at);
                }
            }
            Msg::SidecarUp => self.sidecar_up(),
            Msg::Reset => self.reset(),
            Msg::Subscribe(on) => self.subscribe(on),
            Msg::PutPending(path, bytes) => {
                self.caches.set_pending(path, bytes);
                if self.subscribed {
                    self.schedule.changed(Instant::now());
                }
            }
            Msg::Full(layer, tx) => {
                if self.cooker.is_none() {
                    let _ = tx.send(Err("the sidecar isn't running".into()));
                    return;
                }
                self.next_reply += 1;
                self.replies.insert(self.next_reply, tx);
                self.schedule.full(layer, self.next_reply);
            }
            Msg::WhenIdle(tx) => self.idle_waiters.push(tx),
            Msg::WhenPreviewsIdle(tx) => self.previews_waiters.push(tx),
        }
    }

    fn fail_replies(&mut self, why: &str) {
        for (_, tx) in self.replies.drain() {
            let _ = tx.send(Err(why.to_string()));
        }
    }

    fn sidecar_up(&mut self) {
        self.burst = false;
        match Cooker::over(self.shared.clone()) {
            Ok(mut cooker) => {
                cooker.set_cancel(Some(Arc::clone(&self.cancel)));
                let seen = Rc::clone(&self.sidecar_ms);
                let hook = self.hook.clone();
                cooker.set_tap(Some(Box::new(move |t| {
                    seen.set(seen.get() + t.elapsed.as_secs_f64() * 1000.0);
                    if let Some(hook) = &hook {
                        hook(t);
                    }
                })));
                self.cooker = Some(cooker);
            }
            Err(e) => {
                let epoch = self.now_epoch();
                self.fail(epoch, e);
                return;
            }
        }
        if self.subscribed {
            self.queue_everything_stale();
        }
    }

    /// Every stale layer at both levels, and the locked ones with no bake, as a new webview or
    /// a new sidecar needs. Then what is stale is said.
    fn queue_everything_stale(&mut self) {
        self.refresh();
        let (Some(world), Some(cooker)) = (self.world.clone(), self.cooker.as_ref()) else {
            return;
        };
        let ops = cooker.catalogue();
        let view = View {
            scene: &world.scene,
            project: world.project.as_deref(),
            caches: &self.caches,
            ops: &ops,
        };
        self.schedule.sidecar_up(&view);
        self.report_stale();
    }

    fn reset(&mut self) {
        // the epoch was bumped by the caller, and the job it cancelled is over: it is ours again
        self.cancel.store(false, Ordering::SeqCst);
        self.caches.reset();
        self.schedule.reset();
        self.histograms.clear();
        self.world = None;
        self.last_full = None;
        // the new document's first failure is its own
        self.burst = false;
        self.missing.clear();
        self.script_said.clear();
        self.background = None;
        self.fail_replies("the document was replaced");
        // the new document cooks from its first tick, with or without a commit to say so
        if self.subscribed {
            self.schedule.changed(Instant::now());
        }
    }

    fn subscribe(&mut self, on: bool) {
        if !on {
            self.subscribed = false;
            self.schedule.reset();
            self.fail_replies("the cook loop is not listening");
            return;
        }
        self.subscribed = true;
        let epoch = self.now_epoch();
        // what the loop holds goes again; the rest is cooked again
        self.caches.drop_unkept();
        let mut held: Vec<(String, Level, Arc<Placed>)> = self
            .caches
            .kept()
            .into_iter()
            .map(|(name, level, placed)| (name.to_string(), level, Arc::clone(placed)))
            .collect();
        held.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        for (id, level, placed) in held {
            self.emit(epoch, Out::Layer { id, level, placed });
        }
        if !self.histograms.is_empty() {
            let mut all: Vec<(String, String, Json)> = self
                .histograms
                .iter()
                .map(|((l, m), bins)| (l.clone(), m.clone(), bins.clone()))
                .collect();
            all.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
            self.emit(epoch, Out::Histograms(all));
        }
        self.schedule.changed(Instant::now());
        if self.cooker.is_some() {
            self.queue_everything_stale();
        }
    }

    /// Reads the document again, and lets go of what it no longer holds. `None` from the read
    /// (a document that can't be read just now) leaves nothing to cook against.
    fn refresh(&mut self) {
        match (self.read)() {
            Some((scene, project)) => {
                self.caches.retain_layers(&scene, project.as_deref());
                self.histograms
                    .retain(|(layer, _), _| scene.layer(layer).is_some());
                self.world = Some(Arc::new(World { scene, project }));
                let epoch = self.now_epoch();
                self.sync_background(epoch);
            }
            None => self.world = None,
        }
    }

    /// Decodes the background picture and sends it, when what it is read from has changed since
    /// it was last sent (the same decode the one-shot cook makes: [`Cooker::background_picture`]).
    /// A picture that can't be read is a background of nothing, as the layer it would be is "no
    /// raster": no failure is reported, and a file that appears or changes is a new key.
    fn sync_background(&mut self, epoch: u64) {
        let (Some(world), Some(cooker)) = (self.world.clone(), self.cooker.as_mut()) else {
            return;
        };
        let project = world.project.as_deref();
        let key = self.caches.background_key(&world.scene, project);
        if key == self.background {
            return;
        }
        let picture = if key.is_some() {
            match cooker.background_picture(&mut self.caches, &world.scene, project) {
                Ok(picture) => picture,
                // a cancel (a reset overtook it) says nothing of the picture: the next read tries again
                Err(e) if e.is_cancelled() => return,
                Err(_) => None,
            }
        } else {
            None
        };
        self.background = key;
        self.emit(epoch, Out::Background(picture));
    }

    /// Takes messages, fires what is due and runs jobs until there is nothing to do.
    fn pump(&mut self, rx: &Receiver<Msg>) {
        loop {
            loop {
                match rx.try_recv() {
                    Ok(m) => self.handle(m),
                    Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
                }
            }
            if self.cooker.is_some() {
                let now = Instant::now();
                if self.schedule.deadline().is_some_and(|d| d <= now) {
                    self.tick(now);
                }
                self.answer_previews_idle();
                if let Some(job) = self.next_job() {
                    self.run_job(job);
                    continue;
                }
            }
            break;
        }
        self.answer_previews_idle();
        if self.schedule.idle() {
            for tx in self.idle_waiters.drain(..) {
                let _ = tx.send(());
            }
        }
    }

    /// Tells whoever waits for the preview levels that they are cooked, which can be while the
    /// settle pass is still to run.
    fn answer_previews_idle(&mut self) {
        if self.schedule.previews_idle() {
            for tx in self.previews_waiters.drain(..) {
                let _ = tx.send(());
            }
        }
    }

    fn tick(&mut self, now: Instant) {
        self.refresh();
        let (Some(world), Some(cooker)) = (self.world.clone(), self.cooker.as_ref()) else {
            // nothing to cook against: the timers that fired are spent, the next commit arms them
            self.schedule.tick(now, &NoLayers);
            return;
        };
        let ops = cooker.catalogue();
        let view = View {
            scene: &world.scene,
            project: world.project.as_deref(),
            caches: &self.caches,
            ops: &ops,
        };
        self.schedule.tick(now, &view);
    }

    fn next_job(&mut self) -> Option<Job> {
        let (Some(world), Some(cooker)) = (self.world.clone(), self.cooker.as_ref()) else {
            // a full-size cook doesn't wait for a tick to have read the document
            return self.schedule.next(&NoLayers);
        };
        let ops = cooker.catalogue();
        let view = View {
            scene: &world.scene,
            project: world.project.as_deref(),
            caches: &self.caches,
            ops: &ops,
        };
        self.schedule.next(&view)
    }

    fn run_job(&mut self, job: Job) {
        let epoch = self.now_epoch();
        self.sidecar_ms.set(0.0);
        let mut after = vec![];
        match &job {
            Job::Cook { layer, level } => self.cook_job(epoch, layer, *level, &mut after),
            Job::Rehydrate { layer } => self.rehydrate_job(epoch, layer),
            Job::Full { layer, reply } => self.full_job(epoch, layer, *reply),
        }
        // what the document is now, which the result is judged against
        self.refresh();
        if let (Some(world), Some(cooker)) = (self.world.clone(), self.cooker.as_ref()) {
            let ops = cooker.catalogue();
            let view = View {
                scene: &world.scene,
                project: world.project.as_deref(),
                caches: &self.caches,
                ops: &ops,
            };
            self.schedule.finished(&job, &view);
        } else {
            self.schedule.finished(&job, &NoLayers);
        }
        if !matches!(job, Job::Full { .. }) {
            self.report_stale();
            for out in after {
                self.emit(epoch, out);
            }
        }
    }

    /// Says which layers are stale where, against the document as last read.
    fn report_stale(&mut self) {
        let (Some(world), Some(cooker)) = (self.world.clone(), self.cooker.as_ref()) else {
            return;
        };
        let ops = cooker.catalogue();
        let mut stale = vec![];
        for layer in world.scene.layers.iter().filter(|l| !l.locked) {
            let levels: Vec<Level> = [Level::Draft, Level::Working, Level::Baked]
                .into_iter()
                .filter(|&level| {
                    self.caches
                        .stale(&world.scene, layer, level, world.project.as_deref(), &ops)
                })
                .collect();
            if !levels.is_empty() {
                stale.push((layer.id.clone(), levels));
            }
        }
        let epoch = self.now_epoch();
        self.emit(epoch, Out::Stale(stale));
    }

    /// Reports a failure: a missing picture is no raster and says nothing, a cancel is not a
    /// failure, anything else is said once per burst.
    fn fail(&mut self, epoch: u64, e: CookError) {
        // a failure of a cook a reset overtook belongs to no document that is open now
        if is_source(&e) || e.is_cancelled() || self.burst || self.now_epoch() != epoch {
            return;
        }
        self.burst = true;
        self.emit(epoch, Out::Failed(e.to_string()));
    }

    /// Says a layer's picture is unreadable, or readable again, when that has changed.
    fn set_source_missing(&mut self, epoch: u64, id: &str, missing: bool) {
        let changed = if missing {
            self.missing.insert(id.to_string())
        } else {
            self.missing.remove(id)
        };
        if changed {
            self.emit(
                epoch,
                Out::SourceMissing {
                    id: id.to_string(),
                    missing,
                },
            );
        }
    }

    fn cook_job(&mut self, epoch: u64, id: &str, level: Level, after: &mut Vec<Out>) {
        let (Some(world), Some(cooker)) = (self.world.clone(), self.cooker.as_mut()) else {
            return;
        };
        let Some(layer) = world.scene.layer(id) else {
            return;
        };
        let project = world.project.as_deref();
        // it may have been made fresh since it was queued (an edit undone, a driver's recook)
        if layer.locked
            || !self
                .caches
                .stale(&world.scene, layer, level, project, &cooker.catalogue())
        {
            return;
        }
        let started = Instant::now();
        match cooker.cook_layer(&mut self.caches, &world.scene, layer, level, project, true) {
            Ok(cooked) => {
                let (width, height) = (cooked.placed.bitmap.width, cooked.placed.bitmap.height);
                let entries: Vec<(String, String, Json)> = cooked
                    .histograms
                    .into_iter()
                    .map(|(modifier, bins)| {
                        self.histograms
                            .insert((id.to_string(), modifier.clone()), bins.clone());
                        (id.to_string(), modifier, bins)
                    })
                    .collect();
                self.emit(
                    epoch,
                    Out::Layer {
                        id: id.to_string(),
                        level,
                        placed: cooked.placed,
                    },
                );
                self.set_source_missing(epoch, id, false);
                if let Some((log, warnings)) = self.caches.script_said(id) {
                    let status = ScriptStatus::Ran { log, warnings };
                    if self.script_said.get(id) != Some(&status) {
                        self.script_said.insert(id.to_string(), status.clone());
                        self.emit(
                            epoch,
                            Out::Script {
                                layer: id.to_string(),
                                status,
                            },
                        );
                    }
                }
                if !entries.is_empty() {
                    after.push(Out::Histograms(entries));
                }
                after.push(Out::LastCook {
                    label: layer.label.clone(),
                    level,
                    total_ms: started.elapsed().as_secs_f64() * 1000.0,
                    sidecar_ms: self.sidecar_ms.get(),
                    width,
                    height,
                });
            }
            Err(e) => {
                if let Some(CookError::Script {
                    file,
                    message,
                    line,
                    code,
                }) = script_failure(&e)
                {
                    // a newer run took this one's place: the newer one reports
                    if code != "superseded" {
                        let status = ScriptStatus::Failed {
                            code: code.clone(),
                            message: message.clone(),
                            file: file.clone(),
                            line: *line,
                        };
                        self.blank_script_layer(epoch, id, level, status);
                    }
                    return;
                }
                if is_source(&e) && !e.is_cancelled() {
                    self.set_source_missing(epoch, id, true);
                }
                self.fail(epoch, e);
            }
        }
    }

    /// A script layer that failed: a transparent bitmap under the key the cook was run from, so
    /// the layer isn't tried again until the file, a param, the seed or the trust changes, sent
    /// as the layer and as the failure. Neither goes to the toast.
    fn blank_script_layer(&mut self, epoch: u64, id: &str, level: Level, status: ScriptStatus) {
        let (Some(world), Some(cooker)) = (self.world.clone(), self.cooker.as_ref()) else {
            return;
        };
        let Some(layer) = world.scene.layer(id) else {
            return;
        };
        let key = self.caches.key_for(
            &world.scene,
            layer,
            level,
            world.project.as_deref(),
            &cooker.catalogue(),
        );
        let (width, height) = key.size;
        let placed = Arc::new(Placed {
            bitmap: Rgba8 {
                width,
                height,
                data: vec![0; width as usize * height as usize * 4],
            },
            rect: None,
        });
        self.caches.put_cooked(id, level, key, Arc::clone(&placed));
        self.emit(
            epoch,
            Out::Layer {
                id: id.to_string(),
                level,
                placed,
            },
        );
        // the same failure at the next level is not news
        if self.script_said.get(id) != Some(&status) {
            self.script_said.insert(id.to_string(), status.clone());
            self.emit(
                epoch,
                Out::Script {
                    layer: id.to_string(),
                    status,
                },
            );
        }
    }

    /// A locked layer with no bake: the file on disk, else the full-size cook Lock & Bake just
    /// made, else a cook.
    fn rehydrate_job(&mut self, epoch: u64, id: &str) {
        let (Some(world), Some(cooker)) = (self.world.clone(), self.cooker.as_mut()) else {
            return;
        };
        let Some(layer) = world.scene.layer(id) else {
            return;
        };
        let project = world.project.as_deref();
        if !layer.locked || self.caches.has_bake(id) {
            return;
        }
        let ops = cooker.catalogue();
        let key = self
            .caches
            .key_for(&world.scene, layer, Level::Baked, project, &ops);
        let placed = if let Some(bake) = cooker.read_bake(&world.scene, layer, project) {
            Arc::new(bake)
        } else if let Some(p) = self
            .last_full
            .as_ref()
            .filter(|(l, k, _)| l == id && *k == key)
            .map(|(_, _, p)| Arc::clone(p))
        {
            p
        } else {
            match cooker.cook_full(&mut self.caches, &world.scene, layer, project) {
                Ok((p, _)) => p,
                Err(e) => {
                    self.fail(epoch, e);
                    return;
                }
            }
        };
        self.caches.put(id, Level::Baked, key, Arc::clone(&placed));
        self.emit(
            epoch,
            Out::Layer {
                id: id.to_string(),
                level: Level::Baked,
                placed,
            },
        );
    }

    fn full_job(&mut self, epoch: u64, id: &str, reply: ReplyId) {
        // the document as it is when the caller asked, not as the last tick saw it
        self.refresh();
        let Some(tx) = self.replies.remove(&reply) else {
            return;
        };
        let answer = (|| {
            let world = self
                .world
                .clone()
                .ok_or_else(|| "the document can't be read".to_string())?;
            let layer = world
                .scene
                .layer(id)
                .ok_or_else(|| format!("no layer {id} in the document"))?;
            let cooker = self
                .cooker
                .as_mut()
                .ok_or_else(|| "the sidecar isn't running".to_string())?;
            let (placed, key) = cooker
                .cook_full(
                    &mut self.caches,
                    &world.scene,
                    layer,
                    world.project.as_deref(),
                )
                .map_err(|e| e.to_string())?;
            self.last_full = Some((id.to_string(), key, Arc::clone(&placed)));
            Ok(Full {
                layer: id.to_string(),
                placed,
            })
        })();
        let answer = if self.now_epoch() == epoch {
            answer
        } else {
            Err("the document was replaced".to_string())
        };
        let _ = tx.send(answer);
    }
}

/// A view of no document: the scheduler's timers spent, and a full-size cook taken, with nothing
/// read yet.
struct NoLayers;

impl StaleView for NoLayers {
    fn layers(&self) -> Vec<&str> {
        vec![]
    }
    fn stale(&self, _: &str, _: Level) -> bool {
        false
    }
    fn locked(&self, _: &str) -> bool {
        false
    }
    fn baked(&self, _: &str) -> bool {
        false
    }
    fn reads(&self, _: &str) -> &[String] {
        &[]
    }
    fn depends_on(&self, _: &str, _: &str) -> bool {
        false
    }
}
