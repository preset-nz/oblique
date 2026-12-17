//! The Python ops sidecar, reached without the app.
//!
//! The process side (`Launch`, `spawn_child`, the stderr drain) is what `src-tauri`'s supervisor
//! runs the long-lived child on, and what [`Sidecar`] runs a one-shot client on. [`Sidecar`]
//! speaks the framed-stdio protocol ([`crate::frame`]): one request in flight at a time, each
//! with a timeout, and no respawn. A one-shot run fails and says why. [`SidecarLink`] is what a
//! cook speaks to a sidecar through: a `Sidecar` of its own, or the app's [`crate::shared::Shared`].

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use oblique_model::{Catalogue, Op};
use serde_json::{json, Value};

use crate::frame::{encode_frame, Frame, FrameReassembler};
use crate::{Cancel, CookError};

/// The per-request timeout `client.ts` has (`REQUEST_TIMEOUT_MS`).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How many of the sidecar's last stderr lines an error carries.
const STDERR_TAIL_LINES: usize = 20;
/// How long an exited sidecar's stderr drain gets to finish before the tail is read. Bounded,
/// since a grandchild (`uv` runs Python) can keep the pipe open past the child's death.
const STDERR_SETTLE: Duration = Duration::from_millis(300);
/// How often a waiting request looks at whether the child is still alive.
pub(crate) const POLL_SLICE: Duration = Duration::from_millis(50);
/// How long a dropped client lets the sidecar leave by itself once its stdin is closed.
const EXIT_GRACE: Duration = Duration::from_secs(2);
const STDOUT_CHUNK_SIZE: usize = 64 * 1024;

/// How to start the sidecar.
#[derive(Clone, Debug, PartialEq)]
pub enum Launch {
    /// Dev: `uv run python main.py` in this folder.
    Uv { dir: PathBuf },
    /// Release: the PyInstaller-frozen `oblique-sidecar` executable.
    Frozen { exe: PathBuf },
}

impl Launch {
    /// As the app has always found it: the folder is `OBLIQUE_SIDECAR_DIR` if set, else in a
    /// debug build `<repo>/sidecar` (`CARGO_MANIFEST_DIR/../../sidecar`). A debug build runs it
    /// through uv and a release build runs `<folder>/oblique-sidecar`, env override included. A
    /// release build without the env var gives `None`, and the caller names the path.
    pub fn locate() -> Option<Launch> {
        let dir = match std::env::var_os("OBLIQUE_SIDECAR_DIR") {
            Some(dir) => PathBuf::from(dir),
            None if cfg!(debug_assertions) => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()?
                .parent()?
                .join("sidecar"),
            None => return None,
        };
        Some(if cfg!(debug_assertions) {
            Launch::Uv { dir }
        } else {
            Launch::Frozen {
                exe: dir.join("oblique-sidecar"),
            }
        })
    }

    /// For error messages: what was run.
    pub fn describe(&self) -> String {
        match self {
            Launch::Uv { dir } => format!("uv run python main.py in {}", dir.display()),
            Launch::Frozen { exe } => exe.display().to_string(),
        }
    }
}

/// Starts the sidecar with piped stdin, stdout and stderr.
pub fn spawn_child(launch: &Launch) -> std::io::Result<Child> {
    let mut command = match launch {
        Launch::Uv { dir } => {
            let mut command = Command::new("uv");
            command.args(["run", "python", "main.py"]).current_dir(dir);
            command
        }
        Launch::Frozen { exe } => Command::new(exe),
    };
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // The frozen sidecar is a console program; without this Windows opens a
    // console window beside the app for it.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn()
}

/// The last few lines the sidecar wrote to stderr.
#[derive(Default)]
pub struct StderrTail {
    lines: VecDeque<String>,
}

impl StderrTail {
    fn push(&mut self, line: String) {
        if self.lines.len() == STDERR_TAIL_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    /// The most recent line, if any: what the app's status shows.
    pub fn last_line(&self) -> Option<&str> {
        self.lines.back().map(String::as_str)
    }

    /// The kept lines, oldest first, one per line.
    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub type SharedTail = Arc<Mutex<StderrTail>>;

/// Drains the sidecar's stderr: echoed to ours (Python tracebacks surface here, never
/// swallowed) and kept in `tail`. Without it the child blocks once its stderr pipe fills.
pub fn spawn_stderr_reader(stderr: impl Read + Send + 'static, tail: SharedTail) -> JoinHandle<()> {
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            let Ok(line) = line else { break };
            eprintln!("[sidecar] {line}");
            tail.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(line);
        }
    })
}

/// Whether `cancel` is set. A request looks at it before it sends anything and on every poll.
pub(crate) fn is_cancelled(cancel: Option<&Cancel>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::Relaxed))
}

/// Gives the stderr drain of an exited child a moment to finish, so the tail an error carries has
/// the last lines. Bounded ([`STDERR_SETTLE`]), never a `join`: a grandchild (`uv` runs Python) can
/// keep the pipe open past the child's death.
pub fn settle_stderr(drain: &JoinHandle<()>) {
    let settle = Instant::now() + STDERR_SETTLE;
    while !drain.is_finished() && Instant::now() < settle {
        thread::sleep(Duration::from_millis(5));
    }
}

/// Something that answers sidecar requests: a child of its own ([`Sidecar`]), or the app's shared
/// one ([`crate::shared::Shared`]).
pub trait SidecarLink {
    /// `header` is an object (`id` is set by the link). Returns the answer's header and payload;
    /// `ok: false` is `CookError::Sidecar`, a dead child `CookError::Exited`. `cancel`, when set
    /// (before the request or while it is waited on), gives `CookError::Cancelled`: nothing is
    /// sent if it was set already, and a request in flight is abandoned.
    fn request(
        &mut self,
        header: Value,
        payload: &[u8],
        timeout: Duration,
        cancel: Option<&Cancel>,
    ) -> Result<(Value, Vec<u8>), CookError>;

    /// `list_ops`: the catalogue, typed, and the whole answer header as the sidecar sent it.
    fn list_ops(&mut self) -> Result<(Catalogue, Value), CookError> {
        let (header, _) = self.request(json!({"op": "list_ops"}), &[], REQUEST_TIMEOUT, None)?;
        let ops = header.get("ops").cloned().unwrap_or(Value::Null);
        let ops: Vec<Op> = serde_json::from_value(ops)
            .map_err(|e| CookError::Protocol(format!("the op catalogue from list_ops: {e}")))?;
        Ok((Catalogue(ops), header))
    }
}

/// What a reply is as a result: its header and payload, or the sidecar's `error` (and `code`)
/// when it answered `ok: false`. Both links call it, so neither words an error differently.
pub(crate) fn check_reply(frame: Frame) -> Result<(Value, Vec<u8>), CookError> {
    if frame.header.get("ok") == Some(&Value::Bool(false)) {
        // a script's failure keeps its file and line (the `Cooker` fills in a missing file)
        if matches!(
            frame.header.get("code").and_then(Value::as_str),
            Some("script" | "timeout" | "superseded" | "untrusted")
        ) {
            return Err(crate::script::error_of(&frame.header, ""));
        }
        return Err(CookError::Sidecar {
            error: frame
                .header
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("sidecar request failed")
                .to_string(),
            code: frame
                .header
                .get("code")
                .and_then(Value::as_str)
                .map(str::to_string),
        });
    }
    Ok((frame.header, frame.payload))
}

/// What the stdout reader thread tells the client.
enum Heard {
    Frame(Frame),
    /// The stream broke: a header that isn't JSON, or a read error.
    Broken(String),
    /// The sidecar closed stdout.
    Eof,
}

fn spawn_stdout_reader(mut stdout: impl Read + Send + 'static) -> Receiver<Heard> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut reassembler = FrameReassembler::new();
        let mut buf = vec![0u8; STDOUT_CHUNK_SIZE];
        loop {
            let heard = match stdout.read(&mut buf) {
                Ok(0) => {
                    let _ = tx.send(Heard::Eof);
                    return;
                }
                Ok(n) => match reassembler.push(&buf[..n]) {
                    Ok(frames) => frames.into_iter().map(Heard::Frame).collect(),
                    Err(e) => vec![Heard::Broken(e.to_string())],
                },
                Err(e) => vec![Heard::Broken(format!("reading the sidecar's stdout: {e}"))],
            };
            let broken = heard.iter().any(|h| matches!(h, Heard::Broken(_)));
            for h in heard {
                if tx.send(h).is_err() {
                    return;
                }
            }
            if broken {
                return;
            }
        }
    });
    rx
}

/// A one-shot client of the sidecar: spawns it, sends requests one at a time and reads the
/// answers. Dropping it closes the sidecar's stdin, gives it a moment to leave, then kills it.
pub struct Sidecar {
    child: Child,
    stdin: Option<ChildStdin>,
    heard: Receiver<Heard>,
    drain: Option<JoinHandle<()>>,
    tail: SharedTail,
    next_id: u64,
}

impl Sidecar {
    pub fn spawn(launch: &Launch) -> Result<Sidecar, CookError> {
        let mut child = spawn_child(launch).map_err(|e| CookError::Start {
            launch: launch.describe(),
            reason: e.to_string(),
        })?;
        let stdin = child.stdin.take().expect("child spawned with piped stdin");
        let stdout = child
            .stdout
            .take()
            .expect("child spawned with piped stdout");
        let stderr = child
            .stderr
            .take()
            .expect("child spawned with piped stderr");
        let tail = SharedTail::default();
        let drain = spawn_stderr_reader(stderr, Arc::clone(&tail));
        Ok(Sidecar {
            child,
            stdin: Some(stdin),
            heard: spawn_stdout_reader(stdout),
            drain: Some(drain),
            tail,
            next_id: 1,
        })
    }

    /// Sends `header` (an object; `id` is set here) and `payload`, and waits up to `timeout` for
    /// the answer with the same id. A frame with another id (a late answer to a request that
    /// timed out) is dropped. `ok: false` is the sidecar's `error`, verbatim. A set `cancel` is
    /// `CookError::Cancelled`: with the child of its own, the caller drops this client, which
    /// kills it.
    pub fn request(
        &mut self,
        header: Value,
        payload: &[u8],
        timeout: Duration,
        cancel: Option<&Cancel>,
    ) -> Result<(Value, Vec<u8>), CookError> {
        if is_cancelled(cancel) {
            return Err(CookError::Cancelled);
        }
        let Value::Object(mut fields) = header else {
            return Err(CookError::Protocol(
                "a request header is a JSON object".into(),
            ));
        };
        let id = self.next_id.to_string();
        self.next_id += 1;
        fields.insert("id".into(), json!(id));
        let header = Value::Object(fields);
        let what = describe_request(&header, payload.len());

        let frame = encode_frame(&header, payload);
        let written = match self.stdin.as_mut() {
            Some(stdin) => stdin.write_all(&frame).and_then(|_| stdin.flush()),
            None => Err(std::io::ErrorKind::BrokenPipe.into()),
        };
        if let Err(e) = written {
            // A sidecar that has gone has a reason; say it rather than the broken pipe.
            return Err(match self.reap(Duration::from_millis(500)) {
                Some(gone) => gone,
                None => CookError::Protocol(format!("writing {what} to the sidecar: {e}")),
            });
        }

        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            if is_cancelled(cancel) {
                return Err(CookError::Cancelled);
            }
            if now >= deadline {
                return Err(CookError::TimedOut {
                    request: what,
                    after: timeout,
                });
            }
            match self.heard.recv_timeout(POLL_SLICE.min(deadline - now)) {
                Ok(Heard::Frame(frame)) => {
                    if frame.header.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                        continue;
                    }
                    return check_reply(frame);
                }
                Ok(Heard::Broken(why)) => return Err(CookError::Protocol(why)),
                Ok(Heard::Eof) | Err(RecvTimeoutError::Disconnected) => {
                    // stdout closed: the child is going, or gone
                    return Err(self.reap(Duration::from_secs(2)).unwrap_or_else(|| {
                        CookError::Protocol("the sidecar closed stdout".into())
                    }));
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(gone) = self.reap(Duration::ZERO) {
                        return Err(gone);
                    }
                }
            }
        }
    }

    /// `list_ops`: the catalogue, typed, and the whole answer header as the sidecar sent it.
    pub fn list_ops(&mut self) -> Result<(Catalogue, Value), CookError> {
        SidecarLink::list_ops(self)
    }

    /// If the child has exited (waiting up to `wait` for it to), the error that says so, with
    /// the end of its stderr.
    fn reap(&mut self, wait: Duration) -> Option<CookError> {
        let deadline = Instant::now() + wait;
        let status: ExitStatus = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                _ => return None,
            }
        };
        // The drain finishes when the pipe closes; give it a moment, not forever.
        if let Some(drain) = &self.drain {
            settle_stderr(drain);
        }
        let stderr = self
            .tail
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .text();
        Some(CookError::Exited {
            status: status.to_string(),
            stderr,
        })
    }
}

impl SidecarLink for Sidecar {
    fn request(
        &mut self,
        header: Value,
        payload: &[u8],
        timeout: Duration,
        cancel: Option<&Cancel>,
    ) -> Result<(Value, Vec<u8>), CookError> {
        Sidecar::request(self, header, payload, timeout, cancel)
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        // The sidecar's loop ends at stdin's EOF.
        self.stdin = None;
        let deadline = Instant::now() + EXIT_GRACE;
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        // Under uv this kills uv, not the Python it started; that Python reads stdin's EOF too.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The request in a line, for a timeout's message: its op, a `cook`'s modifiers and size, and
/// the payload's size.
pub(crate) fn describe_request(header: &Value, payload_len: usize) -> String {
    let op = header.get("op").and_then(Value::as_str).unwrap_or("?");
    let mut what = format!("the {op} request");
    if let Some(modifiers) = header.get("modifiers").and_then(Value::as_array) {
        let names: Vec<_> = modifiers
            .iter()
            .map(|m| m.get("type").and_then(Value::as_str).unwrap_or("?"))
            .collect();
        what.push_str(&format!(" [{}]", names.join(", ")));
    }
    if let (Some(w), Some(h)) = (
        header.get("width").and_then(Value::as_u64),
        header.get("height").and_then(Value::as_u64),
    ) {
        what.push_str(&format!(" at {w}x{h}"));
    }
    what.push_str(&format!(" ({payload_len} payload bytes)"));
    what
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_described_by_its_op_modifiers_and_size() {
        let header = json!({"op": "cook", "width": 8, "height": 4,
            "modifiers": [{"type": "invert"}, {"type": "gaussian_blur"}]});
        assert_eq!(
            describe_request(&header, 128),
            "the cook request [invert, gaussian_blur] at 8x4 (128 payload bytes)"
        );
        assert_eq!(
            describe_request(&json!({"op": "ping"}), 0),
            "the ping request (0 payload bytes)"
        );
    }

    #[test]
    fn the_stderr_tail_keeps_the_last_lines() {
        let mut tail = StderrTail::default();
        for i in 0..(STDERR_TAIL_LINES + 5) {
            tail.push(format!("line {i}"));
        }
        assert_eq!(tail.last_line(), Some("line 24"));
        let text = tail.text();
        assert!(text.starts_with("line 5\n"), "{text}");
        assert_eq!(text.lines().count(), STDERR_TAIL_LINES);
    }

    /// A stderr that gives `text` after `delay`, then ends.
    struct SlowStderr {
        delay: Duration,
        text: Option<&'static str>,
    }

    impl Read for SlowStderr {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            thread::sleep(self.delay);
            let Some(text) = self.text.take() else {
                return Ok(0);
            };
            buf[..text.len()].copy_from_slice(text.as_bytes());
            Ok(text.len())
        }
    }

    #[test]
    fn settling_lets_the_stderr_drain_finish_but_never_waits_for_ever() {
        // a drain that is a moment behind the exit: its last line is in the tail once settled
        let tail = SharedTail::default();
        let drain = spawn_stderr_reader(
            SlowStderr {
                delay: Duration::from_millis(100),
                text: Some("Traceback: the last words\n"),
            },
            Arc::clone(&tail),
        );
        settle_stderr(&drain);
        assert!(drain.is_finished());
        assert!(tail.lock().unwrap().text().contains("the last words"));

        // one a grandchild holds open: bounded by STDERR_SETTLE
        let held = spawn_stderr_reader(
            SlowStderr {
                delay: Duration::from_secs(3),
                text: None,
            },
            SharedTail::default(),
        );
        let started = Instant::now();
        settle_stderr(&held);
        assert!(!held.is_finished());
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_launch_says_what_it_runs() {
        let uv = Launch::Uv {
            dir: PathBuf::from("/x/sidecar"),
        };
        assert_eq!(uv.describe(), "uv run python main.py in /x/sidecar");
        let frozen = Launch::Frozen {
            exe: PathBuf::from("/x/oblique-sidecar"),
        };
        assert_eq!(frozen.describe(), "/x/oblique-sidecar");
    }
}
