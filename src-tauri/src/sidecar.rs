//! Supervises the Python ops sidecar as a long-lived child process.
//!
//! Oblique keeps exactly one sidecar, and `oblique_cook::shared::Shared` is the handle to it.
//! Rust **reads the frames** (the length-prefixed header format, with `oblique-cook`'s codec) and
//! finds each reply's owner by its request `id`: a Rust caller's (`rs-<n>`), or the webview's.
//! What the webview gets is still **raw bytes**, one whole frame per `Channel` message
//! (`InvokeResponseBody::Raw`), and what it sends is still a raw invoke body written verbatim to
//! the child's stdin: JSON number arrays over Tauri's IPC cost ~120 ms per 0.1 MP cook (measured
//! 2026-07-04), and that is what raw bytes avoid. The decision to read the frames in Rust is
//! Georg's of 2026-12-11; the webview's own client (`src/sidecar/client.ts`) is unchanged.
//!
//! This module spawns and respawns the child and tells `Shared` when one is up (`attach`) and
//! when it is gone (`detach`, which fails the Rust requests in flight).
//!
//! See guidance/projects/oblique/design/architecture.md
//! Section "Python sidecar protocol" for the frame format.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use oblique_cook::shared::Shared;
use oblique_cook::sidecar::{settle_stderr, spawn_child, spawn_stderr_reader, Launch, SharedTail};
use serde::Serialize;
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request as IpcRequest};
use tauri::path::BaseDirectory;
use tauri::{AppHandle, Emitter, Manager};

const CRASH_WINDOW: Duration = Duration::from_secs(30);
const CRASH_GIVEUP_COUNT: usize = 5;
const RESPAWN_DELAY: Duration = Duration::from_secs(1);

/// The app's one sidecar, shared by the two commands below, the supervisor and (clone it out of
/// the managed state) any Rust code that needs the sidecar.
#[derive(Clone, Default)]
pub struct SidecarState {
    pub shared: Shared,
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
    let shared = app.state::<SidecarState>().shared.clone();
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

        let stderr_tail = SharedTail::default();
        let drain = spawn_stderr_reader(stderr, Arc::clone(&stderr_tail));
        shared.attach(stdin, stdout, Arc::clone(&stderr_tail));

        emit_status(&app, true, None);
        // The cook loop builds its `Cooker` on this sidecar, and cooks what is stale (it has
        // nothing to cook until the webview subscribes).
        app.state::<crate::cook::CookState>().cook.sidecar_up();
        // the script layers are described over this sidecar
        app.state::<crate::script_watch::ScriptState>()
            .refresh_soon();

        // Blocks until the child exits (killed externally, crashed, or quit).
        let exit_status = child.wait();
        // Let the stderr drain take the child's last lines before `detach` hands the tail to a
        // Rust caller's `Exited` (bounded: under uv a grandchild can hold the pipe open).
        settle_stderr(&drain);

        let error = match exit_status {
            Ok(status) => {
                shared.detach(status.to_string());
                Some(format!("sidecar exited: {status}"))
            }
            Err(err) => {
                shared.detach(format!("wait() failed: {err}"));
                Some(format!("sidecar wait() failed: {err}"))
            }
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

/// Register the webview's frame channel. Each whole frame the sidecar sends that isn't a Rust
/// caller's reply is pushed through it as raw bytes (`InvokeResponseBody::Raw`), one frame per
/// message, with no JSON serialisation on the hot path. A second call (the webview reloaded)
/// replaces the first.
#[tauri::command]
pub fn sidecar_subscribe(
    state: tauri::State<SidecarState>,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), String> {
    state.shared.set_webview_sink(move |bytes| {
        let _ = channel.send(InvokeResponseBody::Raw(bytes));
    });
    Ok(())
}

/// The webview's request: one whole frame as a raw body, written verbatim to the child's stdin.
#[tauri::command]
pub fn sidecar_send(
    state: tauri::State<SidecarState>,
    request: IpcRequest<'_>,
) -> Result<(), String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("sidecar_send expects a raw byte body".to_string());
    };
    state.shared.write_raw(bytes)
}
