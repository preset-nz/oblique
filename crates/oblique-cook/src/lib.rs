//! Oblique's cook, without Tauri or a GPU (Epic 29, story 5a): the sidecar client, the frame
//! protocol it speaks, and (to come) every layer of a document cooked in one call.
//!
//! Not `oblique-render`, and no `wgpu`: the cook's tests run on a machine with no GPU.

use std::fmt;
use std::time::Duration;

pub mod frame;
pub mod sidecar;

/// Why a cook, or a request to the sidecar, failed. The first failure stops a run: there's no
/// partial result and no respawn.
#[derive(Debug)]
pub enum CookError {
    /// The sidecar didn't start: what was run, and why.
    Start { launch: String, reason: String },
    /// The sidecar exited: its status and the last lines it wrote to stderr.
    Exited { status: String, stderr: String },
    /// The sidecar didn't answer in time: which request, and how long it was given.
    TimedOut { request: String, after: Duration },
    /// The sidecar answered `ok: false`: its `error` verbatim, and its `code` when it sent one.
    Sidecar { error: String, code: Option<String> },
    /// The stream between us is broken: a bad frame, a closed pipe, a reply that isn't what
    /// `list_ops` is.
    Protocol(String),
}

impl fmt::Display for CookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CookError::Start { launch, reason } => {
                write!(f, "the sidecar didn't start ({launch}): {reason}")
            }
            CookError::Exited { status, stderr } if stderr.is_empty() => {
                write!(f, "the sidecar exited: {status}")
            }
            CookError::Exited { status, stderr } => {
                write!(f, "the sidecar exited: {status}\n{stderr}")
            }
            CookError::TimedOut { request, after } => write!(
                f,
                "the sidecar didn't answer {request} within {} s",
                after.as_secs_f64()
            ),
            CookError::Sidecar { error, .. } => f.write_str(error),
            CookError::Protocol(why) => write!(f, "the sidecar's stream: {why}"),
        }
    }
}

impl std::error::Error for CookError {}
