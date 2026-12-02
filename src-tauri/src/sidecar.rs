//! Supervises the Python ops sidecar as a long-lived child process.
//!
//! Rust is a **dumb relay**: it never parses the framed-stdio protocol.
//! `sidecar_send` writes the raw invoke body verbatim to the child's
//! stdin; the stdout reader thread pushes raw byte chunks through the
//! IPC channel registered by `sidecar_subscribe`. Both directions use
//! Tauri 2 raw-bytes IPC — never JSON number arrays; that path cost
//! ~120 ms per 0.1 MP cook (measured 2026-07-04). Frame reassembly (the
//! length-prefixed header format) happens entirely in the TypeScript
//! client — Rust just moves bytes. (The headless cook, `oblique-cook`, is the Rust code that
//! does speak frames; this supervisor spawns the child through its `sidecar` module.)
//!
//! See guidance/projects/oblique/design/architecture.md
//! Section "Python sidecar protocol" for the frame format Rust
//! deliberately does not look inside.

use std::io::{Read, Write};
use std::process::ChildStdin;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use oblique_cook::sidecar::{spawn_child, spawn_stderr_reader, Launch, SharedTail};
use serde::Serialize;
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request as IpcRequest};
use tauri::path::BaseDirectory;
use tauri::{AppHandle, Emitter, Manager};

const CRASH_WINDOW: Duration = Duration::from_secs(30);
const CRASH_GIVEUP_COUNT: usize = 5;
const RESPAWN_DELAY: Duration = Duration::from_secs(1);
const STDOUT_CHUNK_SIZE: usize = 64 * 1024;

/// Shared handle to the running child's stdin (`None` while the sidecar is
/// down) and the webview's raw frame channel (`None` until the webview
/// calls `sidecar_subscribe`; chunks read before that are dropped, which
/// is safe because requests only originate from a subscribed webview).
#[derive(Default)]
pub struct SidecarState {
    stdin: Mutex<Option<ChildStdin>>,
    frame_channel: Arc<Mutex<Option<Channel<InvokeResponseBody>>>>,
}

#[derive(Clone, Serialize)]
struct SidecarStatus {
    up: bool,
    error: Option<String>,
}

/// How to start the sidecar (the process side lives in `oblique-cook`, which the headless
/// cook spawns it through too). `OBLIQUE_SIDECAR_DIR` always wins (dev convenience). Otherwise:
/// dev builds run `<repo>/sidecar` via `uv`; release builds resolve the PyInstaller-frozen
/// `sidecar-dist/` bundled as a Tauri resource (see `bundle.resources` in `tauri.conf.json`) and
/// run its frozen executable directly: friends' Macs have no Python/uv.
fn launch_for(app: &AppHandle) -> Launch {
    Launch::locate().unwrap_or_else(|| Launch::Frozen {
        exe: app
            .path()
            .resolve("sidecar-dist", BaseDirectory::Resource)
            .expect("bundled sidecar-dist resource is present")
            .join("oblique-sidecar"),
    })
}

fn emit_status(app: &AppHandle, up: bool, error: Option<String>) {
    let _ = app.emit("sidecar-status", SidecarStatus { up, error });
}

/// Spawn the sidecar and supervise it for the lifetime of the app.
/// Runs its own thread; call once from `setup`.
pub fn start(app: AppHandle) {
    thread::spawn(move || supervise(app));
}

fn supervise(app: AppHandle) {
    preset_app_kit::splash::status(&app, "Starting the image engine…");
    let launch = launch_for(&app);
    let mut crash_times: Vec<Instant> = Vec::new();

    loop {
        let mut child = match spawn_child(&launch) {
            Ok(child) => child,
            Err(err) => {
                let msg = format!("failed to spawn sidecar: {err}");
                emit_status(&app, false, Some(msg));
                if record_crash_and_check_giveup(&mut crash_times) {
                    return;
                }
                thread::sleep(RESPAWN_DELAY);
                continue;
            }
        };

        let stdin = child.stdin.take().expect("child spawned with piped stdin");
        let stdout = child
            .stdout
            .take()
            .expect("child spawned with piped stdout");
        let stderr = child
            .stderr
            .take()
            .expect("child spawned with piped stderr");

        if let Some(state) = app.try_state::<SidecarState>() {
            *state.stdin.lock().expect("sidecar stdin mutex poisoned") = Some(stdin);
        }

        let stderr_tail = SharedTail::default();
        spawn_stderr_reader(stderr, Arc::clone(&stderr_tail));
        let frame_channel = app
            .try_state::<SidecarState>()
            .map(|state| Arc::clone(&state.frame_channel))
            .unwrap_or_default();
        spawn_stdout_reader(frame_channel, stdout);

        emit_status(&app, true, None);

        // Blocks until the child exits (killed externally, crashed, or quit).
        let exit_status = child.wait();

        if let Some(state) = app.try_state::<SidecarState>() {
            *state.stdin.lock().expect("sidecar stdin mutex poisoned") = None;
        }

        let error = match exit_status {
            Ok(status) => Some(format!("sidecar exited: {status}")),
            Err(err) => Some(format!("sidecar wait() failed: {err}")),
        };
        let stderr_tail = stderr_tail
            .lock()
            .expect("stderr tail mutex poisoned")
            .last_line()
            .unwrap_or_default()
            .to_string();
        let combined = if stderr_tail.is_empty() {
            error
        } else {
            Some(format!("{}\n{}", error.unwrap_or_default(), stderr_tail))
        };

        if record_crash_and_check_giveup(&mut crash_times) {
            emit_status(&app, false, combined);
            return;
        }

        emit_status(&app, false, combined);
        thread::sleep(RESPAWN_DELAY);
    }
}

/// Records a crash and returns true if the supervisor should give up
/// (5+ crashes within the trailing 30 s window).
fn record_crash_and_check_giveup(crash_times: &mut Vec<Instant>) -> bool {
    let now = Instant::now();
    crash_times.retain(|t| now.duration_since(*t) <= CRASH_WINDOW);
    crash_times.push(now);
    crash_times.len() >= CRASH_GIVEUP_COUNT
}

fn spawn_stdout_reader(
    frame_channel: Arc<Mutex<Option<Channel<InvokeResponseBody>>>>,
    mut stdout: impl Read + Send + 'static,
) {
    thread::spawn(move || {
        let mut buf = vec![0u8; STDOUT_CHUNK_SIZE];
        loop {
            match stdout.read(&mut buf) {
                Ok(0) => break, // EOF: child closed stdout
                Ok(n) => {
                    let guard = frame_channel.lock().expect("frame channel mutex poisoned");
                    if let Some(channel) = guard.as_ref() {
                        let _ = channel.send(InvokeResponseBody::Raw(buf[..n].to_vec()));
                    }
                }
                Err(_) => break,
            }
        }
    });
}

/// Register the webview's frame channel. Chunks from the sidecar's stdout
/// are pushed through it as raw bytes (`InvokeResponseBody::Raw`) — no
/// JSON serialisation on the hot path.
#[tauri::command]
pub fn sidecar_subscribe(
    state: tauri::State<SidecarState>,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), String> {
    *state
        .frame_channel
        .lock()
        .map_err(|_| "frame channel mutex poisoned".to_string())? = Some(channel);
    Ok(())
}

#[tauri::command]
pub fn sidecar_send(
    state: tauri::State<SidecarState>,
    request: IpcRequest<'_>,
) -> Result<(), String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("sidecar_send expects a raw byte body".to_string());
    };
    let mut guard = state
        .stdin
        .lock()
        .map_err(|_| "sidecar stdin mutex poisoned".to_string())?;
    match guard.as_mut() {
        Some(stdin) => stdin
            .write_all(bytes)
            .and_then(|_| stdin.flush())
            .map_err(|err| format!("failed to write to sidecar stdin: {err}")),
        None => Err("sidecar is not running".to_string()),
    }
}
