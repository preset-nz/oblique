//! File > Export PNG, in Rust (Epic 29 story 7). The webview asks for the destination in its save
//! dialog and hands the open document to [`export_run`]; everything after that is here: the
//! document is snapshotted (`DocumentHost::snapshot`, so edits carry on during the cook), cooked at
//! full size through **the app's one sidecar** (`Cooker::over` a clone of `SidecarState`'s `Shared`:
//! no second process), composited on the GPU, encoded and written by `oblique-render`'s
//! `export_document`. No PNG bytes cross the IPC.
//!
//! The progress and the end come back on a `Channel` of [`ExportEvent`]s. Cancel sets a flag the
//! cook looks at between layers and while it waits on the sidecar; a cancelled request is
//! abandoned, and the sidecar finishes the op it was on (`oblique_cook::shared`).
//!
//! The `Cooker` isn't `Send`, so it and the `Renderer` are built on the blocking thread that uses
//! them and dropped when the job ends; dropping the `Cooker` leaves the app's sidecar running.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Mutex;

use oblique_cook::{Cancel, Cooker};
use oblique_render::{export_document, ExportOutput, ProofOptions, Renderer};
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};

use crate::document::DocumentHost;
use crate::sidecar::SidecarState;

/// What the webview asks for.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub kind: ExportKind,
    /// The file to write, from the save dialog.
    pub path: String,
    /// The proof's options (the dialog's, `margin: null` for the default one); only a `proof`
    /// export reads them.
    #[serde(default)]
    pub proof: Option<ProofOptions>,
}

impl ExportRequest {
    /// What `export_document` is asked to write: refuses a proof without its options.
    fn output(&self) -> Result<ExportOutput, String> {
        match (self.kind, &self.proof) {
            (ExportKind::Png, _) => Ok(ExportOutput::Png),
            (ExportKind::Proof, Some(opts)) => Ok(ExportOutput::Proof(opts.clone())),
            (ExportKind::Proof, None) => Err("a proof export needs its options".to_string()),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ExportKind {
    Png,
    Proof,
}

/// What the webview hears back, in order: `Progress` before each visible layer's cook, then one of
/// `Done` and `Cancelled` (a failure rejects the `invoke` instead).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum ExportEvent {
    Progress {
        done: usize,
        total: usize,
        label: String,
    },
    Done {
        width: u32,
        height: u32,
    },
    Cancelled,
}

/// The one export that may run at a time, and its cancel flag. `Some` while it runs.
#[derive(Default)]
pub struct ExportState {
    cancel: Mutex<Option<Cancel>>,
}

/// Claims the state for one export, and frees it on every way out.
struct Running<'a> {
    state: &'a ExportState,
    cancel: Cancel,
}

impl<'a> Running<'a> {
    fn claim(state: &'a ExportState) -> Result<Running<'a>, String> {
        let mut slot = state.cancel.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return Err("an export is already running".to_string());
        }
        let cancel = Cancel::default();
        *slot = Some(Cancel::clone(&cancel));
        Ok(Running { state, cancel })
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        *self.state.cancel.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Exports the open document to `request.path`. Resolves `Ok(())` when it wrote the file (after a
/// `Done` event) or was cancelled (after `Cancelled`); anything else rejects with the error's
/// own words, naming the layer where the cook can.
#[tauri::command]
pub async fn export_run(
    app: AppHandle,
    state: State<'_, ExportState>,
    host: State<'_, DocumentHost>,
    request: ExportRequest,
    on_event: Channel<ExportEvent>,
) -> Result<(), String> {
    let output = request.output()?;
    let running = Running::claim(&state)?;
    let snapshot = host
        .snapshot()
        .ok_or_else(|| "the document isn't ready yet".to_string())?;
    let cancel = Cancel::clone(&running.cancel);
    let shared = app.state::<SidecarState>().shared.clone();
    let dest = PathBuf::from(&request.path);

    let outcome = tauri::async_runtime::spawn_blocking(move || {
        // the renderer first: with no adapter nothing is cooked
        let mut renderer = Renderer::new().map_err(|e| e.to_string())?;
        // the app's one sidecar: a clone of its handle, never a child of this export's own
        let mut cooker = Cooker::over(shared).map_err(|e| e.to_string())?;
        cooker.set_cancel(Some(cancel));
        // a bake on disk may be older than a lock made since the last save
        cooker.use_bakes(!snapshot.unsaved);
        let result = export_document(
            &mut cooker,
            &mut renderer,
            &snapshot.tree,
            snapshot.path.as_deref(),
            &output,
            &dest,
            &mut |p| {
                let _ = on_event.send(ExportEvent::Progress {
                    done: p.done,
                    total: p.total,
                    label: p.label.to_string(),
                });
            },
        );
        match result {
            Ok(done) => {
                let _ = on_event.send(ExportEvent::Done {
                    width: done.width,
                    height: done.height,
                });
                Ok(())
            }
            Err(e) if e.is_cancelled() => {
                let _ = on_event.send(ExportEvent::Cancelled);
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    })
    .await
    .map_err(|e| format!("the export stopped unexpectedly: {e}"))?;
    drop(running);
    outcome
}

/// Stops the running export, if there is one. The cook gives up at its next look at the flag and
/// the webview hears `Cancelled`.
#[tauri::command]
pub fn export_cancel(state: State<'_, ExportState>) {
    if let Some(cancel) = state
        .cancel
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        cancel.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_request_reads_as_the_webview_sends_it() {
        let r: ExportRequest =
            serde_json::from_value(json!({"kind": "png", "path": "/tmp/a.png"})).unwrap();
        assert_eq!((r.kind, r.path.as_str()), (ExportKind::Png, "/tmp/a.png"));
        assert!(matches!(r.output(), Ok(ExportOutput::Png)));
        // a kind this build doesn't know is refused, not guessed
        assert!(serde_json::from_value::<ExportRequest>(
            json!({"kind": "gif", "path": "/tmp/a.gif"})
        )
        .is_err());
    }

    #[test]
    fn a_proof_request_reads_as_the_webview_sends_it_and_refuses_what_is_not_a_proof() {
        let r: ExportRequest = serde_json::from_value(json!({
            "kind": "proof", "path": "/tmp/a-proof.png",
            "proof": {"margin": null, "paper": "transparent", "marks": true, "edgeMarks": true,
                      "bars": true, "steps": 7, "barEdge": "right"}
        }))
        .unwrap();
        let Ok(ExportOutput::Proof(p)) = r.output() else {
            panic!("a proof");
        };
        assert_eq!((p.margin, p.steps.get()), (None, 7));
        assert!(p.edge_marks);

        // a proof with no options, and steps the bars don't have, are refused
        let bare: ExportRequest =
            serde_json::from_value(json!({"kind": "proof", "path": "/tmp/p.png"})).unwrap();
        assert_eq!(
            bare.output().err().as_deref(),
            Some("a proof export needs its options")
        );
        let four = serde_json::from_value::<ExportRequest>(json!({
            "kind": "proof", "path": "/tmp/p.png", "proof": {"margin": null, "steps": 4}
        }))
        .unwrap_err();
        assert!(four.to_string().contains("3, 5 or 7"), "{four}");
    }

    #[test]
    fn events_are_tagged_for_the_webview() {
        let p = ExportEvent::Progress {
            done: 1,
            total: 3,
            label: "Photo".into(),
        };
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            json!({"event": "progress", "done": 1, "total": 3, "label": "Photo"})
        );
        assert_eq!(
            serde_json::to_value(ExportEvent::Done {
                width: 8,
                height: 4
            })
            .unwrap(),
            json!({"event": "done", "width": 8, "height": 4})
        );
        assert_eq!(
            serde_json::to_value(ExportEvent::Cancelled).unwrap(),
            json!({"event": "cancelled"})
        );
    }

    #[test]
    fn a_second_export_is_refused_while_one_runs_and_the_slot_frees_on_every_exit() {
        let state = ExportState::default();
        let first = Running::claim(&state).unwrap();
        assert_eq!(
            Running::claim(&state).err().as_deref(),
            Some("an export is already running")
        );
        drop(first);
        assert!(Running::claim(&state).is_ok(), "the slot was freed");
    }

    #[test]
    fn cancel_sets_the_running_exports_flag_and_nothing_when_none_runs() {
        let state = ExportState::default();
        let running = Running::claim(&state).unwrap();
        // what `export_cancel` does with the managed state
        let set = |state: &ExportState| {
            if let Some(c) = state.cancel.lock().unwrap().as_ref() {
                c.store(true, Ordering::Relaxed);
            }
        };
        set(&state);
        assert!(running.cancel.load(Ordering::Relaxed));
        drop(running);
        set(&state); // no export: no panic, no effect
        assert!(
            Running::claim(&state)
                .unwrap()
                .cancel
                .load(Ordering::Relaxed)
                == false
        );
    }

    /// The one sidecar (Epic 29 story 13, Decided C): the only place `src-tauri` starts a child is
    /// the supervisor. A debug assertion can't say it (the supervisor may respawn mid-export, which
    /// is not this code's doing), so the source says it: the export never spawns or starts one.
    #[test]
    fn the_export_starts_no_sidecar_of_its_own() {
        let source = include_str!("export.rs");
        let code = source.split("#[cfg(test)]").next().unwrap();
        for forbidden in [
            "spawn_child",
            "Cooker::start",
            "Sidecar::spawn",
            "Command::new",
        ] {
            assert!(!code.contains(forbidden), "export.rs uses {forbidden}");
        }
        assert!(code.contains("Cooker::over(shared)"));
    }
}
