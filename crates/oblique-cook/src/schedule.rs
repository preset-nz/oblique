//! The cook scheduler's rules, pure: no threads, no clocks of its own, no cooking. A port of
//! `CookScheduler` (`src/cook/scheduler.ts`), driven by calls that carry an [`Instant`] and a
//! [`StaleView`] of the document and its caches. [`crate::live::CookLoop`] is the thread that
//! drives it.
//!
//! The rules (design/architecture.md, "Cook scheduler"; cook-pipeline.md; layer-as-driver.md):
//!
//! - **DRAFT is throttled.** A commit arms a draft timer for [`DRAFT_THROTTLE`] and an armed timer
//!   is left alone by the next commit. A scrub-drag commits on every pointermove (~8 ms apart),
//!   so a timer that re-armed would never reach its deadline until the drag stopped, and the
//!   picture would sit on the pre-drag WORKING bitmap for the whole gesture. Not re-arming gives
//!   a steady cadence under sustained change. The timer reads staleness fresh when it fires, so
//!   each cook uses the latest values.
//! - **WORKING is a true debounce.** Each commit pushes the [`WORKING_IDLE`] deadline out: it is
//!   the "user has stopped" signal. What a cook does to the caches never re-arms it (a finished
//!   cook is not a commit), or a few cooking layers would starve the WORKING results for ever.
//! - **BAKED is the settle pass.** [`SETTLE_IDLE`] after the last commit (a true debounce, like
//!   WORKING), and once no DRAFT or WORKING job is queued or in flight, every stale unlocked layer
//!   is queued at BAKED: the full-size cook the frame shows once editing has paused. BAKED jobs go
//!   after every DRAFT and WORKING job, first in first out among themselves, and the next commit
//!   drops those that haven't started (one in flight finishes; its result is stale by key).
//!   Locked layers get none: their bake is the cook.
//! - **A layer is stale when its key says so** ([`StaleView::stale`]), not when a flag is set.
//!   A timer enqueues every stale, unlocked layer at its level, visible or not: hidden drivers
//!   and thumbnails need the cook.
//! - **Per layer and level, one job is queued, and one may be in flight.** A request that
//!   arrives while it is in flight runs once more when it finishes, not twice.
//! - **One job at a time** (the sidecar is one serial Python loop), FIFO within a level, and a
//!   runnable DRAFT job always before any WORKING one, and WORKING before BAKED.
//! - **Drivers before consumers.** A layer whose modifier reads a pixel layer waits, at a level,
//!   while that driver has a cook queued, in flight or due again there, or (a locked driver) its
//!   bake is being rebuilt, so it reads the driver's fresh raster. Waiting never blocks the
//!   queue: the next runnable job goes instead. A driver that is stale but has no job (no source,
//!   a failed cook) holds nothing up, and a cycle (attaching refuses them) is never waited on.
//!   When a driver's cook finishes, its consumers stale at that level are enqueued, unless the
//!   driver reads them back (a cycle), which would send two layers recooking each other for ever.
//! - **A sidecar coming back up** enqueues every stale layer at every level (BAKED after the
//!   preview levels), and every locked layer with no bake.
//! - **Locked layers are never queued from staleness.** One with no bake (a document opened with
//!   its `.baked/` file missing, a redo into a lock) is queued as a [`Job::Rehydrate`], at most
//!   one per layer at a time, ahead of the cooks so the consumers that wait on it can go.
//! - **[`Job::Full`]** (Lock & Bake, Create Depth Map) goes ahead of every queued job and waits
//!   only for the job in flight.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use oblique_model::Level;

/// How long after the first commit of a burst a DRAFT cook is due, and the cadence while commits
/// keep arriving.
pub const DRAFT_THROTTLE: Duration = Duration::from_millis(80);
/// How long without a commit before the WORKING cooks are due.
pub const WORKING_IDLE: Duration = Duration::from_millis(400);
/// How long without a commit before the settle pass is due (the BAKED cooks), once the preview
/// levels have drained.
pub const SETTLE_IDLE: Duration = Duration::from_millis(400);

/// Which `cook_full` call a [`Job::Full`] answers.
pub type ReplyId = u64;

/// What the thread is to do next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    /// A stale layer cooked at a level: DRAFT or WORKING for the preview, BAKED for the settle
    /// pass.
    Cook { layer: String, level: Level },
    /// A locked layer with no bake: read from disk, else cooked at BAKED.
    Rehydrate { layer: String },
    /// A one-shot full-size cook for the caller that asked.
    Full { layer: String, reply: ReplyId },
}

/// What the scheduler asks of the document and the caches, as they stand now.
pub trait StaleView {
    /// Every layer's name, in the order they are looked at.
    fn layers(&self) -> Vec<&str>;
    /// Nothing is cached at `level`, or what is was cooked from a key that differs from now.
    fn stale(&self, layer: &str, level: Level) -> bool;
    fn locked(&self, layer: &str) -> bool;
    /// A bake is held for the layer.
    fn baked(&self, layer: &str) -> bool;
    /// The pixel layers the layer's enabled modifiers read (`Layer::reads`).
    fn reads(&self, layer: &str) -> &[String];
    /// Whether `a` reads `b`, directly or through the layers it reads.
    fn depends_on(&self, a: &str, b: &str) -> bool;
}

#[derive(Default)]
pub struct Schedule {
    draft_due: Option<Instant>,
    working_due: Option<Instant>,
    settle_due: Option<Instant>,
    /// The settle deadline has passed and the preview jobs haven't drained: BAKED is queued when
    /// they do.
    settling: bool,
    draft: Vec<String>,
    working: Vec<String>,
    baked: Vec<String>,
    rehydrate: Vec<String>,
    full: VecDeque<(String, ReplyId)>,
    in_flight: Option<Job>,
    /// Cooks asked for while their layer and level were in flight: each runs once more.
    again: HashSet<(String, Level)>,
    /// Locked layers whose rehydrate is queued or in flight.
    rehydrating: HashSet<String>,
}

impl Schedule {
    pub fn new() -> Schedule {
        Schedule::default()
    }

    /// A commit to the document. Arms the draft timer unless it is armed (not re-armed: see the
    /// module's rules), pushes the working and settle deadlines out, and drops the BAKED cooks
    /// that haven't started.
    pub fn changed(&mut self, now: Instant) {
        if self.draft_due.is_none() {
            self.draft_due = Some(now + DRAFT_THROTTLE);
        }
        self.working_due = Some(now + WORKING_IDLE);
        self.settle_due = Some(now + SETTLE_IDLE);
        self.settling = false;
        self.baked.clear();
        self.again.retain(|(_, level)| *level != Level::Baked);
    }

    /// A sidecar is up (again): every stale layer is queued at every level, BAKED after the
    /// preview levels, and every locked layer with no bake is rehydrated. Takes the view, which
    /// the rule needs: the layers that are stale are only known to it.
    pub fn sidecar_up(&mut self, view: &dyn StaleView) {
        self.enqueue_stale(Level::Draft, view);
        self.enqueue_stale(Level::Working, view);
        self.enqueue_stale(Level::Baked, view);
        self.rehydrate_locked(view);
    }

    /// Asks for a full-size cook of `layer`: ahead of everything queued.
    pub fn full(&mut self, layer: String, reply: ReplyId) {
        self.full.push_back((layer, reply));
    }

    /// When the next timer is due: the loop sleeps until then.
    pub fn deadline(&self) -> Option<Instant> {
        [self.draft_due, self.working_due, self.settle_due]
            .into_iter()
            .flatten()
            .min()
    }

    /// Fires the timers that are due at `now`: the draft one queues every stale unlocked layer
    /// at DRAFT, the working one at WORKING, and the settle one waits for those to drain and
    /// then queues BAKED ([`settle`](Schedule::settle)). Layers are all queued before any job is taken
    /// ([`next`](Schedule::next)), so a consumer listed above its driver sees the driver's job
    /// and waits for it.
    pub fn tick(&mut self, now: Instant, view: &dyn StaleView) {
        let mut fired = false;
        if self.draft_due.is_some_and(|d| d <= now) {
            self.draft_due = None;
            self.enqueue_stale(Level::Draft, view);
            fired = true;
        }
        if self.working_due.is_some_and(|w| w <= now) {
            self.working_due = None;
            self.enqueue_stale(Level::Working, view);
            fired = true;
        }
        if self.settle_due.is_some_and(|s| s <= now) {
            self.settle_due = None;
            self.settling = true;
        }
        if fired {
            self.rehydrate_locked(view);
        }
        self.settle(view);
    }

    /// Queues BAKED for every stale unlocked layer, once the settle deadline has passed and no
    /// DRAFT or WORKING job is armed, queued or in flight. Called whenever one of those could
    /// have just stopped being true.
    fn settle(&mut self, view: &dyn StaleView) {
        let preview_in_flight = matches!(
            &self.in_flight,
            Some(Job::Cook { level, .. }) if *level != Level::Baked
        );
        if self.settling
            && self.draft_due.is_none()
            && self.working_due.is_none()
            && self.draft.is_empty()
            && self.working.is_empty()
            && !preview_in_flight
        {
            self.settling = false;
            self.enqueue_stale(Level::Baked, view);
        }
    }

    /// The next job, if none is in flight: a full-size cook, then a rehydrate, then the first
    /// DRAFT cook not waiting on a driver, then the first WORKING one, then the first BAKED one. Takes the job into
    /// flight: [`finished`](Schedule::finished) gives it back.
    pub fn next(&mut self, view: &dyn StaleView) -> Option<Job> {
        if self.in_flight.is_some() {
            return None;
        }
        let job = if let Some((layer, reply)) = self.full.pop_front() {
            Job::Full { layer, reply }
        } else if let Some(i) = self
            .rehydrate
            .iter()
            .position(|l| !self.waits_on_rehydrate(l, view))
        {
            Job::Rehydrate {
                layer: self.rehydrate.remove(i),
            }
        } else {
            let mut found = None;
            for level in [Level::Draft, Level::Working, Level::Baked] {
                let at = self
                    .queue(level)
                    .iter()
                    .position(|l| !self.waits_on_driver(l, level, view));
                if let Some(i) = at {
                    found = Some(Job::Cook {
                        layer: self.queue_mut(level).remove(i),
                        level,
                    });
                    break;
                }
            }
            found?
        };
        self.in_flight = Some(job.clone());
        Some(job)
    }

    /// The job from [`next`](Schedule::next) is done (it cooked, failed or was skipped). A cook
    /// asked for meanwhile runs again, and the consumers of a driver that are stale are queued
    /// behind it.
    pub fn finished(&mut self, job: &Job, view: &dyn StaleView) {
        self.in_flight = None;
        match job {
            Job::Cook { layer, level } => {
                if self.again.remove(&(layer.clone(), *level)) {
                    self.enqueue(layer, *level);
                }
                // a commit since the settle timer was armed makes BAKED a settle pass's to queue,
                // all of it, once it is due
                if *level != Level::Baked || (self.settle_due.is_none() && !self.settling) {
                    self.enqueue_consumers(layer, &[*level], view);
                }
            }
            Job::Rehydrate { layer } => {
                self.rehydrating.remove(layer);
                // its bake is the raster they read: a consumer cooked before it is stale now
                self.enqueue_consumers(layer, &[Level::Draft, Level::Working], view);
            }
            Job::Full { .. } => {}
        }
        self.settle(view);
    }

    /// A document was opened or made: nothing queued or armed carries over.
    pub fn reset(&mut self) {
        *self = Schedule::default();
    }

    /// Nothing is armed, queued or in flight.
    pub fn idle(&self) -> bool {
        self.previews_idle()
            && self.settle_due.is_none()
            && !self.settling
            && self.baked.is_empty()
            && self.in_flight.is_none()
    }

    /// Nothing is armed, queued or in flight except the settle pass: every preview level a
    /// caller could wait for is as cooked as it is going to be.
    pub fn previews_idle(&self) -> bool {
        self.draft_due.is_none()
            && self.working_due.is_none()
            && self.draft.is_empty()
            && self.working.is_empty()
            && self.rehydrate.is_empty()
            && self.full.is_empty()
            && !matches!(&self.in_flight, Some(j) if !matches!(j, Job::Cook { level: Level::Baked, .. }))
    }

    fn queue(&self, level: Level) -> &Vec<String> {
        match level {
            Level::Draft => &self.draft,
            Level::Working => &self.working,
            Level::Baked => &self.baked,
        }
    }

    fn queue_mut(&mut self, level: Level) -> &mut Vec<String> {
        match level {
            Level::Draft => &mut self.draft,
            Level::Working => &mut self.working,
            Level::Baked => &mut self.baked,
        }
    }

    fn enqueue_stale(&mut self, level: Level, view: &dyn StaleView) {
        for layer in view.layers() {
            // a locked layer is frozen: its bake, never a cook from its staleness
            if !view.locked(layer) && view.stale(layer, level) {
                self.enqueue(layer, level);
            }
        }
    }

    /// One queue entry per layer and level. A request for the one in flight is remembered, and
    /// made again when it finishes.
    fn enqueue(&mut self, layer: &str, level: Level) {
        if matches!(&self.in_flight, Some(Job::Cook { layer: l, level: v }) if l == layer && *v == level)
        {
            self.again.insert((layer.to_string(), level));
            return;
        }
        let queue = self.queue_mut(level);
        if !queue.iter().any(|l| l == layer) {
            queue.push(layer.to_string());
        }
    }

    /// A locked layer with no bake gets one rehydrate, until it finishes.
    fn rehydrate_locked(&mut self, view: &dyn StaleView) {
        for layer in view.layers() {
            if view.locked(layer)
                && !view.baked(layer)
                && self.rehydrating.insert(layer.to_string())
            {
                self.rehydrate.push(layer.to_string());
            }
        }
    }

    /// A cook of `layer` at `level` is queued, in flight, or due to run again.
    fn busy(&self, layer: &str, level: Level) -> bool {
        self.queue(level).iter().any(|l| l == layer)
            || matches!(&self.in_flight, Some(Job::Cook { layer: l, level: v }) if l == layer && *v == level)
            || self.again.contains(&(layer.to_string(), level))
    }

    /// Whether `layer` has to wait, at `level`, for a driver it reads: a direct driver with a
    /// cook queued, in flight or due again there, or a locked one being rehydrated. A driver
    /// that itself reads `layer` is never waited on.
    fn waits_on_driver(&self, layer: &str, level: Level, view: &dyn StaleView) -> bool {
        view.reads(layer).iter().any(|driver| {
            driver != layer
                && (self.busy(driver, level) || self.rehydrating.contains(driver.as_str()))
                && !view.depends_on(driver, layer)
        })
    }

    /// Whether a locked `layer` being rehydrated has to wait for a locked driver it reads to be
    /// rehydrated first. A cook of the driver queued at BAKED isn't waited on: a rehydrate reads
    /// the bake from disk, or cooks full size drivers and all.
    fn waits_on_rehydrate(&self, layer: &str, view: &dyn StaleView) -> bool {
        view.reads(layer).iter().any(|driver| {
            driver != layer
                && self.rehydrating.contains(driver.as_str())
                && !view.depends_on(driver, layer)
        })
    }

    /// After a driver's cook: its consumers that are stale at `levels` get a cook, so the fresh
    /// raster is read even when nothing else would wake them. Not a consumer the driver reads
    /// back.
    fn enqueue_consumers(&mut self, driver: &str, levels: &[Level], view: &dyn StaleView) {
        for consumer in view.layers() {
            if consumer == driver
                || view.locked(consumer)
                || !view.reads(consumer).iter().any(|r| r == driver)
                || view.depends_on(driver, consumer)
            {
                continue;
            }
            for &level in levels {
                if view.stale(consumer, level) {
                    self.enqueue(consumer, level);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! `scheduler.test.ts`, case by case, with a fake view and instants made by adding to one
    //! base. Where the TypeScript ran two cooks at once, one runs here, and the test says what
    //! that changes. The cases about dirty flags (churn, a flag rising) have no counterpart:
    //! staleness is a key now, and a finished cook is not a commit.

    use std::collections::{HashMap, HashSet};

    use super::*;

    use Level::{Baked, Draft, Working};

    #[derive(Default)]
    struct Fake {
        layers: Vec<String>,
        stale: HashSet<(String, Level)>,
        locked: HashSet<String>,
        baked: HashSet<String>,
        reads: HashMap<String, Vec<String>>,
    }

    impl Fake {
        fn layer(&mut self, name: &str) -> &mut Fake {
            self.layers.push(name.to_string());
            self
        }
        fn mark(&mut self, name: &str, levels: &[Level]) -> &mut Fake {
            for l in levels {
                self.stale.insert((name.to_string(), *l));
            }
            self
        }
        fn feeds(&mut self, name: &str, driver: &str) -> &mut Fake {
            self.reads
                .entry(name.to_string())
                .or_default()
                .push(driver.to_string());
            self
        }
        fn lock(&mut self, name: &str) -> &mut Fake {
            self.locked.insert(name.to_string());
            self
        }
    }

    impl StaleView for Fake {
        fn layers(&self) -> Vec<&str> {
            self.layers.iter().map(String::as_str).collect()
        }
        fn stale(&self, layer: &str, level: Level) -> bool {
            self.stale.contains(&(layer.to_string(), level))
        }
        fn locked(&self, layer: &str) -> bool {
            self.locked.contains(layer)
        }
        fn baked(&self, layer: &str) -> bool {
            self.baked.contains(layer)
        }
        fn reads(&self, layer: &str) -> &[String] {
            self.reads.get(layer).map_or(&[], Vec::as_slice)
        }
        fn depends_on(&self, a: &str, b: &str) -> bool {
            let mut seen = HashSet::new();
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

    /// A scheduler, its view and a clock that is one base instant plus milliseconds.
    struct Sim {
        s: Schedule,
        v: Fake,
        base: Instant,
    }

    impl Sim {
        fn new(v: Fake) -> Sim {
            Sim {
                s: Schedule::new(),
                v,
                base: Instant::now(),
            }
        }
        fn at(&self, ms: u64) -> Instant {
            self.base + Duration::from_millis(ms)
        }
        fn changed(&mut self, ms: u64) {
            self.s.changed(self.at(ms));
        }
        fn tick(&mut self, ms: u64) {
            self.s.tick(self.at(ms), &self.v);
        }
        fn next(&mut self) -> Option<Job> {
            self.s.next(&self.v)
        }
        /// The job is done; `cooked` clears the layer's staleness at its level, as a cook does.
        fn done(&mut self, job: &Job, cooked: bool) {
            if let (true, Job::Cook { layer, level }) = (cooked, job) {
                self.v.stale.remove(&(layer.clone(), *level));
            }
            self.s.finished(job, &self.v);
        }
        /// Takes jobs and finishes each as cooked, until none is left: what a loop does.
        fn run_all(&mut self) -> Vec<Job> {
            let mut ran = vec![];
            while let Some(job) = self.next() {
                self.done(&job, true);
                ran.push(job);
            }
            ran
        }
    }

    fn cook(layer: &str, level: Level) -> Job {
        Job::Cook {
            layer: layer.into(),
            level,
        }
    }

    fn rehydrate(layer: &str) -> Job {
        Job::Rehydrate {
            layer: layer.into(),
        }
    }

    fn one(name: &str, levels: &[Level]) -> Fake {
        let mut v = Fake::default();
        v.layer(name).mark(name, levels);
        v
    }

    #[test]
    fn waits_80ms_before_the_first_draft_cook_for_a_stale_layer() {
        let mut sim = Sim::new(one("a", &[Draft, Working]));
        sim.changed(0);
        sim.tick(79);
        assert_eq!(sim.next(), None);
        sim.tick(81);
        assert_eq!(sim.next(), Some(cook("a", Draft)));
    }

    #[test]
    fn a_finished_cook_does_not_push_the_working_deadline_out() {
        // the TypeScript churn case: a draft cook completing must not re-arm the 400 ms clock,
        // or a few cooking layers starve the working results. A finish is not a commit here.
        let mut v = Fake::default();
        v.layer("a").mark("a", &[Draft, Working]);
        v.layer("b").mark("b", &[Working]);
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(100);
        let job = sim.next().unwrap();
        assert_eq!(job, cook("a", Draft));
        sim.done(&job, true);
        assert_eq!(sim.next(), None);
        sim.tick(399);
        assert_eq!(sim.next(), None);
        sim.tick(401);
        assert_eq!(sim.run_all(), [cook("a", Working), cook("b", Working)]);
    }

    #[test]
    fn promotes_to_working_after_400ms_with_no_further_commit() {
        let mut sim = Sim::new(one("a", &[Draft, Working]));
        sim.changed(0);
        sim.tick(80);
        assert_eq!(sim.run_all(), [cook("a", Draft)]);
        sim.tick(399);
        assert_eq!(sim.next(), None);
        sim.tick(400);
        assert_eq!(sim.run_all(), [cook("a", Working)]);
        assert!(sim.s.idle());
    }

    #[test]
    fn keeps_cooking_draft_every_80ms_through_a_sustained_scrub() {
        // throttle, not debounce: a commit every 8 ms for 240 ms is three 80 ms windows
        let mut sim = Sim::new(one("a", &[Draft, Working]));
        let mut drafts = 0;
        for i in 0..30u64 {
            sim.changed(i * 8);
            // the commit made the layer stale again
            sim.v.mark("a", &[Draft, Working]);
            sim.tick(i * 8 + 8);
            for job in sim.run_all() {
                match job {
                    Job::Cook { level: Draft, .. } => drafts += 1,
                    other => panic!("only draft cooks while the scrub goes on, got {other:?}"),
                }
            }
        }
        assert_eq!(drafts, 3);
    }

    #[test]
    fn working_stays_held_off_while_commits_keep_coming_and_goes_400ms_after_the_last() {
        let mut sim = Sim::new(one("a", &[Draft, Working]));
        sim.changed(0);
        sim.tick(100);
        assert_eq!(sim.run_all(), [cook("a", Draft)]);
        // real edits every 200 ms: under the 400 ms bar
        let mut last = 0;
        for i in 1..=3u64 {
            last = i * 200;
            sim.changed(last);
            sim.tick(last + 1);
            for job in sim.run_all() {
                assert!(
                    !matches!(job, Job::Cook { level: Working, .. }),
                    "no working cook while the edits go on"
                );
            }
            sim.v.mark("a", &[Draft, Working]);
        }
        sim.tick(last + 399);
        assert!(!sim.run_all().contains(&cook("a", Working)));
        sim.tick(last + 401);
        assert!(sim.run_all().contains(&cook("a", Working)));
    }

    #[test]
    fn a_newer_request_while_in_flight_runs_once_more_not_twice() {
        let mut sim = Sim::new(one("a", &[Draft, Working]));
        sim.changed(0);
        sim.tick(80);
        let first = sim.next().unwrap();
        assert_eq!(first, cook("a", Draft));
        // two more commits while it is in flight: each fires the throttle, none stacks up
        sim.changed(81);
        sim.tick(161);
        assert_eq!(
            sim.next(),
            None,
            "one job at a time, and it is still in flight"
        );
        sim.changed(162);
        sim.tick(242);
        assert_eq!(sim.next(), None);
        // finish it without clearing staleness (the edits made the result stale)
        sim.done(&first, false);
        assert_eq!(sim.next(), Some(cook("a", Draft)));
        sim.done(&cook("a", Draft), true);
        assert_eq!(sim.next(), None, "exactly one more run");
    }

    #[test]
    fn runs_one_job_at_a_time_first_in_first_out() {
        // the TypeScript ran two at once and started the third when a slot freed
        let mut v = Fake::default();
        for n in ["a", "b", "c"] {
            v.layer(n).mark(n, &[Draft, Working]);
        }
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(80);
        let a = sim.next().unwrap();
        assert_eq!(a, cook("a", Draft));
        assert_eq!(sim.next(), None, "a is in flight");
        sim.done(&a, true);
        let b = sim.next().unwrap();
        assert_eq!(b, cook("b", Draft));
        sim.done(&b, true);
        assert_eq!(sim.next(), Some(cook("c", Draft)));
    }

    #[test]
    fn draft_goes_before_working_in_the_queue() {
        let mut v = Fake::default();
        v.layer("busy").mark("busy", &[Draft]);
        v.layer("workingNode").mark("workingNode", &[Working]);
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(80);
        let busy = sim.next().unwrap();
        assert_eq!(busy, cook("busy", Draft));
        // the working job queues behind the one in flight
        sim.tick(400);
        assert_eq!(sim.next(), None);
        // a new draft job queues after it, and still goes first
        sim.v.layer("draftNode").mark("draftNode", &[Draft]);
        // (the in-flight cook is about to land: it is no longer stale by the time the timer fires)
        sim.v.stale.remove(&("busy".to_string(), Draft));
        sim.changed(401);
        sim.tick(481);
        sim.done(&busy, true);
        assert_eq!(sim.next(), Some(cook("draftNode", Draft)));
        sim.done(&cook("draftNode", Draft), true);
        assert_eq!(sim.next(), Some(cook("workingNode", Working)));
    }

    #[test]
    fn a_stale_layer_is_queued_at_both_levels_when_the_sidecar_comes_back_up() {
        let mut sim = Sim::new(one("a", &[Draft, Working]));
        sim.changed(0);
        sim.tick(80);
        let job = sim.next().unwrap();
        // the cook failed: the layer stays stale
        sim.done(&job, false);
        assert_eq!(sim.next(), None);
        sim.s.sidecar_up(&sim.v);
        assert_eq!(sim.next(), Some(cook("a", Draft)));
        sim.done(&cook("a", Draft), false);
        assert_eq!(sim.next(), Some(cook("a", Working)));
    }

    // ---------------------------------------------------------------- locked layers

    #[test]
    fn a_locked_layer_with_no_bake_is_rehydrated() {
        let mut v = Fake::default();
        v.layer("a").lock("a");
        let mut sim = Sim::new(v);
        sim.s.sidecar_up(&sim.v);
        assert_eq!(sim.next(), Some(rehydrate("a")));
    }

    #[test]
    fn a_locked_layer_that_has_a_bake_is_never_rehydrated() {
        let mut v = Fake::default();
        v.layer("a").lock("a");
        v.baked.insert("a".into());
        let mut sim = Sim::new(v);
        sim.s.sidecar_up(&sim.v);
        sim.changed(0);
        sim.tick(500);
        assert_eq!(sim.next(), None);
    }

    #[test]
    fn a_locked_layer_is_never_queued_from_staleness() {
        let mut v = Fake::default();
        v.layer("a").lock("a").mark("a", &[Draft, Working]);
        v.baked.insert("a".into());
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(400);
        assert_eq!(sim.next(), None);
        sim.s.sidecar_up(&sim.v);
        assert_eq!(sim.next(), None);
    }

    #[test]
    fn a_failed_rehydrate_is_tried_again_when_the_sidecar_comes_back_up() {
        let mut v = Fake::default();
        v.layer("a").lock("a");
        let mut sim = Sim::new(v);
        sim.s.sidecar_up(&sim.v);
        let job = sim.next().unwrap();
        assert_eq!(job, rehydrate("a"));
        // it failed: no bake
        sim.done(&job, false);
        assert_eq!(sim.next(), None);
        sim.s.sidecar_up(&sim.v);
        assert_eq!(sim.next(), Some(rehydrate("a")));
    }

    #[test]
    fn a_layer_already_rehydrating_gets_no_second_rehydrate() {
        let mut v = Fake::default();
        v.layer("a").lock("a");
        let mut sim = Sim::new(v);
        sim.s.sidecar_up(&sim.v);
        // an unrelated commit and both timers while the rehydrate is queued, then in flight
        sim.changed(0);
        sim.tick(80);
        let job = sim.next().unwrap();
        assert_eq!(job, rehydrate("a"));
        sim.changed(100);
        sim.tick(500);
        sim.s.sidecar_up(&sim.v);
        assert_eq!(sim.next(), None);
        sim.v.baked.insert("a".into());
        sim.done(&job, true);
        assert_eq!(sim.next(), None);
    }

    // ---------------------------------------------------------------- drivers before consumers

    fn driven() -> Fake {
        let mut v = Fake::default();
        v.layer("photo").mark("photo", &[Draft, Working]);
        v.layer("depth").mark("depth", &[Draft, Working]);
        v.feeds("photo", "depth");
        v
    }

    #[test]
    fn the_driver_cooks_first_even_when_the_consumer_sits_above_it() {
        let mut sim = Sim::new(driven());
        sim.changed(0);
        sim.tick(80);
        let depth = sim.next().unwrap();
        assert_eq!(depth, cook("depth", Draft));
        assert_eq!(sim.next(), None);
        sim.done(&depth, true);
        assert_eq!(sim.next(), Some(cook("photo", Draft)));
    }

    #[test]
    fn waiting_never_blocks_the_queue_an_independent_layer_goes_ahead() {
        let mut v = Fake::default();
        v.layer("photo").mark("photo", &[Draft]);
        v.layer("other").mark("other", &[Draft]);
        v.layer("depth").mark("depth", &[Draft]);
        v.feeds("photo", "depth");
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(80);
        assert_eq!(
            sim.run_all(),
            [
                cook("other", Draft),
                cook("depth", Draft),
                cook("photo", Draft)
            ]
        );
    }

    #[test]
    fn a_driver_that_is_stale_but_has_no_cook_coming_holds_nothing_up() {
        // depth is stale at draft only (its cook failed and left it so): photo's working cook
        // still runs
        let mut v = Fake::default();
        v.layer("photo").mark("photo", &[Working]);
        v.layer("depth").mark("depth", &[Draft]);
        v.feeds("photo", "depth");
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(80);
        let depth = sim.next().unwrap();
        assert_eq!(depth, cook("depth", Draft));
        sim.done(&depth, false);
        sim.tick(400);
        assert_eq!(sim.next(), Some(cook("photo", Working)));
    }

    #[test]
    fn a_consumer_waits_for_a_locked_drivers_bake_to_be_rebuilt() {
        let mut v = Fake::default();
        v.layer("photo").mark("photo", &[Draft]);
        v.layer("depth").lock("depth");
        v.feeds("photo", "depth");
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(80);
        // the rehydrate goes ahead of the cook, and the cook is not offered while it runs
        let job = sim.next().unwrap();
        assert_eq!(job, rehydrate("depth"));
        assert_eq!(sim.next(), None);
        sim.v.baked.insert("depth".into());
        sim.done(&job, true);
        assert_eq!(sim.next(), Some(cook("photo", Draft)));
    }

    #[test]
    fn a_consumer_is_held_back_while_a_locked_drivers_rehydrate_is_queued() {
        // the rule on its own, with the rehydrate not yet taken
        let mut v = Fake::default();
        v.layer("photo").mark("photo", &[Draft]);
        v.layer("depth").lock("depth");
        v.feeds("photo", "depth");
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(80);
        assert!(sim.s.waits_on_driver("photo", Draft, &sim.v));
        sim.v.baked.insert("depth".into());
        let job = sim.next().unwrap();
        sim.done(&job, true);
        assert!(!sim.s.waits_on_driver("photo", Draft, &sim.v));
    }

    #[test]
    fn a_cycle_from_elsewhere_never_stalls_the_queue() {
        let mut v = Fake::default();
        v.layer("a").mark("a", &[Draft]);
        v.layer("b").mark("b", &[Draft]);
        v.feeds("a", "b");
        v.feeds("b", "a");
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(80);
        let mut ran = sim.run_all();
        ran.sort_by_key(|j| format!("{j:?}"));
        assert_eq!(ran, [cook("a", Draft), cook("b", Draft)]);
        // and a finished cook in a cycle doesn't send the other round again for ever
        assert_eq!(sim.next(), None);
    }

    #[test]
    fn a_consumer_stale_at_a_level_gets_a_cook_when_its_drivers_cook_there_finishes() {
        let mut v = Fake::default();
        v.layer("photo");
        v.layer("depth").mark("depth", &[Draft, Working]);
        v.feeds("photo", "depth");
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(80);
        let depth = sim.next().unwrap();
        assert_eq!(depth, cook("depth", Draft));
        // the driver's fresh raster makes the consumer's key differ: stale, with no commit to wake it
        sim.v.mark("photo", &[Draft, Working]);
        sim.done(&depth, true);
        // same level only: a draft cook never starts working work ahead of the idle timer
        assert_eq!(sim.next(), Some(cook("photo", Draft)));
        sim.done(&cook("photo", Draft), true);
        assert_eq!(sim.next(), None);
    }

    #[test]
    fn a_rehydrated_bake_wakes_the_consumers_stale_against_it() {
        let mut v = Fake::default();
        v.layer("photo");
        v.layer("depth").lock("depth");
        v.feeds("photo", "depth");
        let mut sim = Sim::new(v);
        sim.s.sidecar_up(&sim.v);
        let job = sim.next().unwrap();
        assert_eq!(job, rehydrate("depth"));
        sim.v.baked.insert("depth".into());
        sim.v.mark("photo", &[Draft, Working]);
        sim.done(&job, true);
        assert_eq!(
            sim.run_all(),
            [cook("photo", Draft), cook("photo", Working)]
        );
    }

    // ---------------------------------------------------------------- the settle pass

    #[test]
    fn baked_is_queued_400ms_after_the_last_commit_once_the_working_jobs_drain() {
        let mut v = Fake::default();
        v.layer("a").mark("a", &[Draft, Working, Baked]);
        v.layer("b").mark("b", &[Working, Baked]);
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(100);
        assert_eq!(sim.run_all(), [cook("a", Draft)]);
        sim.tick(399);
        assert_eq!(sim.next(), None, "not before the quiet period is over");
        sim.tick(400);
        // the working jobs go, and only then the baked ones, in layer order
        assert_eq!(
            sim.run_all(),
            [
                cook("a", Working),
                cook("b", Working),
                cook("a", Baked),
                cook("b", Baked)
            ]
        );
        assert!(sim.s.idle());
    }

    #[test]
    fn baked_waits_for_a_working_job_in_flight_and_is_queued_when_it_finishes() {
        let mut v = Fake::default();
        v.layer("a").mark("a", &[Working, Baked]);
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(400);
        let working = sim.next().unwrap();
        assert_eq!(working, cook("a", Working));
        // the settle deadline has passed with the working job still running
        sim.tick(900);
        assert_eq!(sim.next(), None);
        sim.done(&working, true);
        assert_eq!(sim.next(), Some(cook("a", Baked)));
    }

    #[test]
    fn a_commit_before_the_baked_jobs_start_drops_them_and_the_quiet_period_starts_again() {
        let mut v = Fake::default();
        v.layer("a").mark("a", &[Draft, Working, Baked]);
        v.layer("b").mark("b", &[Working, Baked]);
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(400);
        // the draft and working jobs run; the baked ones are queued behind them and not started
        for _ in 0..3 {
            let job = sim.next().unwrap();
            assert!(!matches!(job, Job::Cook { level: Baked, .. }));
            sim.done(&job, true);
        }
        sim.tick(401);
        assert!(!sim.s.baked.is_empty(), "the settle pass queued them");
        sim.v.mark("a", &[Draft, Working, Baked]);
        sim.changed(450);
        assert!(sim.s.baked.is_empty(), "the commit dropped them");
        sim.tick(849);
        assert_eq!(
            sim.run_all(),
            [cook("a", Draft)],
            "no baked cook inside the new quiet period"
        );
        sim.tick(850);
        assert_eq!(
            sim.run_all(),
            [cook("a", Working), cook("a", Baked), cook("b", Baked)]
        );
    }

    #[test]
    fn draft_and_working_always_go_before_baked() {
        let mut v = Fake::default();
        v.layer("a").mark("a", &[Draft, Working, Baked]);
        v.layer("b").mark("b", &[Draft, Working, Baked]);
        let mut sim = Sim::new(v);
        // the sidecar coming up queues everything stale at once
        sim.s.sidecar_up(&sim.v);
        assert_eq!(
            sim.run_all(),
            [
                cook("a", Draft),
                cook("b", Draft),
                cook("a", Working),
                cook("b", Working),
                cook("a", Baked),
                cook("b", Baked)
            ]
        );
    }

    #[test]
    fn a_locked_layer_gets_no_baked_cook() {
        let mut v = Fake::default();
        v.layer("a").mark("a", &[Working, Baked]);
        v.layer("l").lock("l").mark("l", &[Working, Baked]);
        v.baked.insert("l".into());
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(400);
        assert_eq!(sim.run_all(), [cook("a", Working), cook("a", Baked)]);
        sim.s.sidecar_up(&sim.v);
        assert_eq!(sim.next(), None);
    }

    #[test]
    fn a_layer_fresh_at_baked_is_not_queued_there() {
        let mut sim = Sim::new(one("a", &[Working]));
        sim.changed(0);
        sim.tick(400);
        assert_eq!(sim.run_all(), [cook("a", Working)]);
    }

    #[test]
    fn a_driver_cooks_at_baked_before_its_consumer() {
        let mut v = Fake::default();
        v.layer("photo").mark("photo", &[Baked]);
        v.layer("depth").mark("depth", &[Baked]);
        v.feeds("photo", "depth");
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(400);
        assert_eq!(sim.run_all(), [cook("depth", Baked), cook("photo", Baked)]);
    }

    #[test]
    fn a_commit_during_a_baked_cook_leaves_nothing_queued_behind_it_until_the_next_settle() {
        let mut v = Fake::default();
        v.layer("a").mark("a", &[Baked]);
        v.layer("b").mark("b", &[Baked]);
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(400);
        let a = sim.next().unwrap();
        assert_eq!(a, cook("a", Baked));
        sim.changed(500);
        assert!(sim.s.baked.is_empty(), "b's baked cook was dropped");
        sim.done(&a, false);
        assert_eq!(sim.next(), None);
        sim.v.mark("a", &[Baked]);
        sim.tick(900);
        assert_eq!(sim.run_all(), [cook("a", Baked), cook("b", Baked)]);
    }

    #[test]
    fn previews_are_idle_while_only_the_settle_pass_remains() {
        let mut v = Fake::default();
        v.layer("a").mark("a", &[Working, Baked]);
        let mut sim = Sim::new(v);
        sim.changed(0);
        assert!(!sim.s.previews_idle());
        sim.tick(400);
        let working = sim.next().unwrap();
        sim.done(&working, true);
        assert!(sim.s.previews_idle());
        assert!(!sim.s.idle(), "a baked job is queued");
    }

    // ---------------------------------------------------------------- full-size cooks, reset

    #[test]
    fn a_full_cook_goes_ahead_of_everything_queued_and_waits_only_for_the_job_in_flight() {
        let mut v = Fake::default();
        v.layer("a").mark("a", &[Draft]);
        v.layer("b").mark("b", &[Draft]);
        let mut sim = Sim::new(v);
        sim.changed(0);
        sim.tick(80);
        let a = sim.next().unwrap();
        assert_eq!(a, cook("a", Draft));
        sim.s.full("b".into(), 7);
        assert_eq!(sim.next(), None, "it waits for the job in flight");
        sim.done(&a, true);
        let full = sim.next().unwrap();
        assert_eq!(
            full,
            Job::Full {
                layer: "b".into(),
                reply: 7
            }
        );
        sim.done(&full, true);
        assert_eq!(sim.next(), Some(cook("b", Draft)));
    }

    #[test]
    fn a_reset_drops_what_was_armed_and_queued() {
        let mut v = one("a", &[Draft, Working]);
        v.layer("l").lock("l");
        let mut sim = Sim::new(v);
        sim.s.sidecar_up(&sim.v);
        sim.changed(0);
        sim.s.full("a".into(), 1);
        assert!(!sim.s.idle());
        sim.s.reset();
        assert!(sim.s.idle());
        assert_eq!(sim.s.deadline(), None);
        sim.tick(1000);
        assert_eq!(sim.next(), None);
        // a locked layer can be rehydrated again after a reset
        sim.s.sidecar_up(&sim.v);
        let job = sim.next().unwrap();
        assert_eq!(job, rehydrate("l"));
        sim.done(&job, true);
        assert_eq!(sim.next(), Some(cook("a", Draft)));
    }

    #[test]
    fn the_deadline_is_the_earlier_timer_and_goes_when_both_have_fired() {
        let mut sim = Sim::new(one("a", &[Draft, Working]));
        assert_eq!(sim.s.deadline(), None);
        sim.changed(10);
        assert_eq!(sim.s.deadline(), Some(sim.at(90)));
        sim.changed(50);
        // the draft timer was not re-armed, the working one was
        assert_eq!(sim.s.deadline(), Some(sim.at(90)));
        sim.tick(90);
        assert_eq!(sim.s.deadline(), Some(sim.at(450)));
        sim.tick(450);
        assert_eq!(sim.s.deadline(), None);
    }
}
