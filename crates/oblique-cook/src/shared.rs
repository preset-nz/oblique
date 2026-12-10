//! The app's one sidecar, as the process side sees it.
//!
//! Oblique keeps exactly one Python. [`Shared`] is the handle both the webview's relay and Rust
//! callers (export, then the cook loop) go through. The supervisor in `src-tauri` spawns the
//! child and [`Shared::attach`]es its pipes; a reader thread then reads each reply with
//! [`read_frame`] and hands it to whoever asked, by its request `id`:
//!
//! - a Rust caller's request carries an `rs-<n>` id and is waiting in the pending map: it gets
//!   the reply as a [`Frame`];
//! - an `rs-` id nobody waits for is a late answer (the request timed out or was abandoned): it
//!   is dropped;
//! - anything else is the webview's (its ids are UUIDs, which can never start with `rs-`): the
//!   whole frame's bytes go to the webview's sink, raw, as one message. Rust never parses what
//!   the webview sends either: [`Shared::write_raw`] writes its bytes under the stdin lock.
//!
//! The webview's requests are not tracked here; it keeps its own pending map and timeouts. The
//! sidecar is one serial Python loop, so requests from both sides queue behind each other at the
//! child's stdin. Cancelling a Rust request is abandoning it: the pending entry goes and the
//! sidecar finishes the op it was on.
//!
//! No Tauri here: the tests run in this crate against the real sidecar.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::ChildStdin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::frame::{encode_frame, read_frame, Frame, RawFrame};
use crate::sidecar::{
    check_reply, describe_request, is_cancelled, SharedTail, SidecarLink, POLL_SLICE,
};
use crate::{Cancel, CookError};

/// What a Rust caller's reply is, or the reason there won't be one.
type Reply = Result<Frame, CookError>;

/// The webview's side: called with each whole frame's bytes, in order.
type Sink = Box<dyn FnMut(Vec<u8>) + Send>;

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Inner {
    /// `None` while no child is up. Held for one whole frame by every writer.
    stdin: Mutex<Option<ChildStdin>>,
    /// Rust requests in flight, by id. Never the webview's.
    pending: Mutex<HashMap<String, Sender<Reply>>>,
    sink: Mutex<Option<Sink>>,
    next_id: AtomicU64,
    /// The current child's stderr tail, which an `Exited` error carries.
    tail: Mutex<Option<SharedTail>>,
}

/// The app's one sidecar, as the process side sees it. Cheap to clone; every clone is the same
/// child.
#[derive(Clone, Default)]
pub struct Shared {
    inner: Arc<Inner>,
}

impl Shared {
    pub fn new() -> Shared {
        Shared::default()
    }

    /// The webview's frame sink (`sidecar_subscribe`): called with each whole frame's bytes, in
    /// order, for a reply that isn't a Rust caller's. `src-tauri` sends it down the raw
    /// `Channel`. A second call (a webview reload) replaces the sink. With none set, such frames
    /// are dropped.
    pub fn set_webview_sink(&self, sink: impl FnMut(Vec<u8>) + Send + 'static) {
        *locked(&self.inner.sink) = Some(Box::new(sink));
    }

    /// The webview's request (`sidecar_send`): its bytes, one whole frame, written verbatim under
    /// the stdin lock. Rust does not parse what the webview sends.
    pub fn write_raw(&self, frame: &[u8]) -> Result<(), String> {
        let mut stdin = locked(&self.inner.stdin);
        match stdin.as_mut() {
            Some(stdin) => stdin
                .write_all(frame)
                .and_then(|_| stdin.flush())
                .map_err(|err| format!("failed to write to sidecar stdin: {err}")),
            None => Err("sidecar is not running".to_string()),
        }
    }

    /// A new child is up: take its stdin, and run the reader thread on its stdout. `tail` is its
    /// stderr tail, for the error a request gets if it dies.
    pub fn attach(
        &self,
        stdin: ChildStdin,
        mut stdout: impl Read + Send + 'static,
        tail: SharedTail,
    ) {
        *locked(&self.inner.tail) = Some(tail);
        *locked(&self.inner.stdin) = Some(stdin);
        let inner = Arc::clone(&self.inner);
        thread::spawn(move || loop {
            match read_frame(&mut stdout) {
                Ok(Some(frame)) => inner.route(frame),
                // a clean end: the supervisor's `wait` follows with `detach`
                Ok(None) => return,
                Err(e) => {
                    // the stream can't be trusted past a bad frame
                    inner.fail_pending(|| CookError::Protocol(e.to_string()));
                    return;
                }
            }
        });
    }

    /// The child is gone (the supervisor has its exit status): clear stdin and fail every pending
    /// Rust request with `CookError::Exited { status, stderr }`. Requests made from now on fail
    /// at once until the next [`attach`](Shared::attach). The webview's own requests aren't
    /// touched; they time out as they always have.
    pub fn detach(&self, status: String) {
        // stdin first: a request that registers after the drain below finds it gone and fails
        *locked(&self.inner.stdin) = None;
        let stderr = locked(&self.inner.tail)
            .as_ref()
            .map(|tail| locked(tail).text())
            .unwrap_or_default();
        self.inner.fail_pending(|| CookError::Exited {
            status: status.clone(),
            stderr: stderr.clone(),
        });
    }

    /// How many Rust requests are waiting for an answer.
    pub fn pending_len(&self) -> usize {
        locked(&self.inner.pending).len()
    }
}

impl Inner {
    fn route(&self, frame: RawFrame) {
        let waiter = frame.id().and_then(|id| locked(&self.pending).remove(id));
        if let Some(waiter) = waiter {
            let _ = waiter.send(Ok(frame.into_frame()));
            return;
        }
        // a late answer to a Rust request that timed out or was abandoned
        if frame.id().is_some_and(|id| id.starts_with(RUST_ID_PREFIX)) {
            return;
        }
        if let Some(sink) = locked(&self.sink).as_mut() {
            sink(frame.bytes);
        }
    }

    fn fail_pending(&self, why: impl Fn() -> CookError) {
        let waiting: Vec<_> = locked(&self.pending).drain().collect();
        for (_, waiter) in waiting {
            let _ = waiter.send(Err(why()));
        }
    }
}

/// What a Rust request's id starts with. A UUID is hex and dashes, so it never does.
const RUST_ID_PREFIX: &str = "rs-";

/// Removes a request's pending entry on any way out of `request`.
struct Entry<'a> {
    inner: &'a Inner,
    id: String,
}

impl Drop for Entry<'_> {
    fn drop(&mut self) {
        locked(&self.inner.pending).remove(&self.id);
    }
}

impl SidecarLink for Shared {
    fn request(
        &mut self,
        header: Value,
        payload: &[u8],
        timeout: Duration,
        cancel: Option<&Cancel>,
    ) -> Result<(Value, Vec<u8>), CookError> {
        // before anything is sent
        if is_cancelled(cancel) {
            return Err(CookError::Cancelled);
        }
        let Value::Object(mut fields) = header else {
            return Err(CookError::Protocol(
                "a request header is a JSON object".into(),
            ));
        };
        let n = self.inner.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let id = format!("{RUST_ID_PREFIX}{n}");
        fields.insert("id".into(), json!(id));
        let header = Value::Object(fields);
        let what = describe_request(&header, payload.len());
        let frame = encode_frame(&header, payload);

        let (tx, rx) = mpsc::channel();
        let entry = Entry {
            inner: &self.inner,
            id,
        };
        {
            // Under the stdin lock: that a child is up, the pending entry, then the frame. The
            // entry is there before the first byte, so even an instant answer finds it, and
            // `detach` (which clears stdin under this lock, then drains) can't miss it.
            let mut stdin = locked(&self.inner.stdin);
            let Some(stdin) = stdin.as_mut() else {
                return Err(CookError::Protocol("the sidecar is not running".into()));
            };
            locked(&self.inner.pending).insert(entry.id.clone(), tx);
            if let Err(e) = stdin.write_all(&frame).and_then(|_| stdin.flush()) {
                return Err(CookError::Protocol(format!(
                    "writing {what} to the sidecar: {e}"
                )));
            }
        }

        let deadline = Instant::now() + timeout;
        loop {
            // Abandoned, not killed: the entry goes (`Entry`'s drop), the late reply is dropped by
            // the `rs-` rule, and the sidecar finishes the op it is on.
            if is_cancelled(cancel) {
                return Err(CookError::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(CookError::TimedOut {
                    request: what,
                    after: timeout,
                });
            }
            match rx.recv_timeout(POLL_SLICE.min(deadline - now)) {
                Ok(Ok(frame)) => return check_reply(frame),
                Ok(Err(e)) => return Err(e),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(CookError::Protocol(
                        "the sidecar went away before it answered".into(),
                    ))
                }
            }
        }
    }
}
