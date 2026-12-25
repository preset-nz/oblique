//! The app's cook loop (Epic 29, story 5b): `oblique_cook::live::CookLoop` started over the app's
//! one sidecar, and the three commands the webview reaches it by.
//!
//! The loop knows nothing of Tauri. This module gives it what the app has:
//!
//! - **What it reads.** The open document, through [`DocumentHost::read`], one [`Scene`] per tick.
//!   The loop never holds the document's lock while it cooks.
//! - **Who it tells.** The commit hook (`DocumentHost::on_change`, not the status one: a gesture's
//!   end is no edit), the replaced hook (open and new, after the swap) and `supervise` once a
//!   sidecar is up (`sidecar.rs`).
//! - **Where it sends.** Every [`Out`] is one frame in the sidecar's format ([`encode`]) down the
//!   subscribed `Channel`, as raw bytes: no JSON number array on any path. The layers, the stale
//!   report, the missing sources and the background picture go to the preview thread alone
//!   (`preview.rs`), which composites them and sends a `frame` down the same channel. A cooked
//!   layer reaches the webview only as a DRAFT `thumb` for the layer list; the viewport draws the
//!   frames.
//!
//! **It cooks nothing until [`cook_subscribe`].** Until then the window behaves as it did before
//! the loop existed; the only thing the loop does on its own is build its `Cooker` when a sidecar
//! comes up, which asks that sidecar for `list_ops` once.
//!
//! See `guidance/projects/oblique/features/29-render-cli/app-cook-in-rust.md`, "The IPC shape".

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oblique_cook::frame::{encode_frame, try_decode_frame};
use oblique_cook::live::{CookLoop, Out};
use oblique_cook::scene::read_scene_lenient;
use oblique_cook::{Level, Placed, RasterRect};
use oblique_render::plan_from;
use serde_json::{json, Map, Value};
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request as IpcRequest, Response};
use tauri::{AppHandle, Manager, State};

use crate::document::DocumentHost;
use crate::preview::{Msg, Preview};
use crate::sidecar::SidecarState;

type Sink = Arc<Mutex<Option<Channel<InvokeResponseBody>>>>;

/// The cook loop, and the channel it sends to. Managed at launch (`lib.rs`), before the sidecar
/// is started: `supervise` finds it with `app.state`.
pub struct CookState {
    pub cook: CookLoop,
    /// The webview's channel; `None` until it subscribes. A second subscription (a reload)
    /// replaces it.
    sink: Sink,
    /// The preview thread: it composites what the loop cooks (Epic 29 story 6).
    preview: Preview,
}

impl CookState {
    /// Starts the loop's thread over the app's sidecar and document. Both states must be managed
    /// already (`SidecarState` by the builder, `DocumentHost` in `setup`).
    pub fn start(app: &AppHandle, trust: oblique_cook::TrustCheck) -> CookState {
        let shared = app.state::<SidecarState>().shared.clone();
        let sink = Sink::default();
        let to = Arc::clone(&sink);
        // the preview thread reads the plan from the document, outside any cook, and sends its
        // frames down the same channel
        let planning = app.clone();
        let listening = Arc::clone(&sink);
        let framing = Arc::clone(&sink);
        let preview = Preview::start(
            move || {
                let host = planning.try_state::<DocumentHost>()?;
                host.read(|tree, _| plan_from(tree).ok())?
            },
            move || {
                listening
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_some()
            },
            move |bytes| {
                if let Some(channel) = framing.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                    let _ = channel.send(InvokeResponseBody::Raw(bytes));
                }
            },
        );
        let feeding = preview.clone();
        let reading = app.clone();
        let reporting = app.clone();
        // a document the cook can't read is said once, until a read works again
        let said = AtomicBool::new(false);
        let cook = CookLoop::start(
            shared,
            move || {
                let host = reading.try_state::<DocumentHost>()?;
                // `None`: no document yet (the op catalogue hasn't arrived)
                let (scene, path) = host.read(|tree, path| {
                    (
                        read_scene_lenient(tree),
                        path.map(std::path::Path::to_path_buf),
                    )
                })?;
                match scene {
                    Ok(scene) => {
                        said.store(false, Ordering::Relaxed);
                        Some((scene, path))
                    }
                    Err(e) => {
                        if !said.swap(true, Ordering::Relaxed) {
                            eprintln!("[cook] the document can't be read for a cook: {e}");
                        }
                        None
                    }
                }
            },
            move |out| {
                // a script's log, warnings and failures are the panel's, not a frame's
                if let Some(scripts) = reporting.try_state::<crate::script_watch::ScriptState>() {
                    match &out {
                        Out::Script { layer, status } => scripts.said(layer, status),
                        Out::ScriptRunning { layer, running } => scripts.running(layer, *running),
                        _ => {}
                    }
                }
                feeding.feed(&out);
                let Some(bytes) = encode(&out) else { return };
                if let Some(channel) = to.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                    // the webview is gone (closing, or reloading): the next subscribe says all again
                    let _ = channel.send(InvokeResponseBody::Raw(bytes));
                }
            },
            Some(trust),
        );
        CookState {
            cook,
            sink,
            preview,
        }
    }

    /// Tells the loop what the document host does: a commit is an edit, and an open or new
    /// document drops every cache. (`sidecar_up` is `supervise`'s to say.) The preview thread is
    /// told the same two things, before the loop: a commit reads the plan again, and a replaced
    /// document drops its layers.
    pub fn listen_to(&self, host: &DocumentHost) {
        // the preview's hooks come first: a replaced document drops its layers before anything the
        // cook loop makes for the new one can reach it
        // (under the document's lock: a send, and nothing that reads it)
        let preview = self.preview.clone();
        host.on_replaced(move || preview.send(Msg::Reset));
        let preview = self.preview.clone();
        host.on_change(move || preview.send(Msg::Scene));
        let cook = self.cook.clone();
        host.on_change(move || cook.changed());
        let cook = self.cook.clone();
        host.on_replaced(move || cook.reset());
    }
}

/// The wire form of a layer's bitmap: the header the webview's `cookFeed` reads, then
/// `width * height * 4` bytes of straight-alpha RGBA8. The full-size cook's answer
/// ([`cook_layer_full`]) and the on-demand one ([`cook_layer_bitmap`]) are made this way.
fn layer_frame(id: &str, level: Level, placed: &Placed) -> Vec<u8> {
    bitmap_frame(
        id,
        level,
        placed.bitmap.width,
        placed.bitmap.height,
        placed.rect,
        &placed.bitmap.data,
    )
}

/// [`layer_frame`] from the parts, for the preview thread, whose `Layers` hold the bytes in the
/// compositor's own type.
pub(crate) fn bitmap_frame(
    id: &str,
    level: Level,
    width: u32,
    height: u32,
    rect: Option<RasterRect>,
    rgba: &[u8],
) -> Vec<u8> {
    let mut header = Map::new();
    header.insert("kind".into(), json!("layer"));
    header.insert("id".into(), json!(id));
    header.insert("level".into(), json!(level.name()));
    header.insert("width".into(), json!(width));
    header.insert("height".into(), json!(height));
    // a pixel layer sits on the page and has no rect: the key is left out, not null
    if let Some(r) = rect {
        header.insert(
            "rect".into(),
            json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h}),
        );
    }
    encode_frame(&Value::Object(header), rgba)
}

/// A layer's DRAFT bitmap for the layer list's thumbnail: header `{kind: "thumb", id, width,
/// height}`, then `width * height * 4` bytes of straight-alpha RGBA8. DRAFT is one eighth of the
/// size, so it is small.
fn thumb_frame(id: &str, placed: &Placed) -> Vec<u8> {
    encode_frame(
        &json!({
            "kind": "thumb",
            "id": id,
            "width": placed.bitmap.width,
            "height": placed.bitmap.height,
        }),
        &placed.bitmap.data,
    )
}

/// One [`Out`] as one frame in the sidecar's format (`[u32 LE header_len][JSON header][payload]`),
/// or `None` when the webview has no use for it. Only `thumb` has a payload. A cooked layer, the
/// stale report and a missing source are the preview's to composite with: the webview sees a
/// layer's DRAFT as a thumbnail, and nothing of the rest (`cook_layer_bitmap` is the way to a
/// WORKING or BAKED bitmap, on demand).
pub fn encode(out: &Out) -> Option<Vec<u8>> {
    Some(match out {
        Out::Layer {
            id,
            level: Level::Draft,
            placed,
        } => thumb_frame(id, placed),
        // the preview's alone: it reads staleness and a missing source to choose what to draw
        Out::Layer { .. } | Out::Background(_) | Out::Stale(_) | Out::SourceMissing { .. } => {
            return None;
        }
        // the script panel's, over its own event (`script_watch.rs`)
        Out::Script { .. } | Out::ScriptRunning { .. } => return None,
        Out::Histograms(entries) => {
            let entries: Vec<Value> = entries
                .iter()
                .map(|(layer, modifier, bins)| {
                    json!({"layer": layer, "modifier": modifier, "bins": bins})
                })
                .collect();
            encode_frame(&json!({"kind": "histograms", "entries": entries}), &[])
        }
        Out::LastCook {
            label,
            level,
            total_ms,
            sidecar_ms,
            width,
            height,
        } => encode_frame(
            &json!({
                "kind": "lastCook",
                "nodeLabel": label,
                "level": level.name(),
                "totalMs": total_ms,
                "sidecarMs": sidecar_ms,
                "width": width,
                "height": height,
            }),
            &[],
        ),
        Out::Failed(message) => encode_frame(&json!({"kind": "failed", "message": message}), &[]),
    })
}

/// The webview is listening: register its channel, then let the loop cook. The loop sends what
/// it holds again to the new channel, and cooks the rest. A second call (the webview reloaded)
/// replaces the first channel.
#[tauri::command]
pub fn cook_subscribe(
    state: State<CookState>,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), String> {
    // the channel first, so what the loop sends on subscribing has somewhere to go
    *state.sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(channel);
    // a new window has no frame yet: one is made even if nothing is cooked again
    state.preview.send(Msg::Scene);
    state.cook.subscribe(true);
    Ok(())
}

/// The webview's zoom changed: `scale` is its zoom times the device pixel ratio, the screen pixels
/// one document pixel takes. The preview thread makes its frame the size the view shows
/// (`preview::frame_size`) and composites again; nothing is cooked. The webview debounces, so
/// this is one call per pause in zooming, never per wheel tick, and pan sends nothing.
#[tauri::command]
pub fn set_view_scale(state: State<CookState>, scale: f64) -> Result<(), String> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(format!("{scale} isn't a view scale"));
    }
    state.preview.send(Msg::View { scale });
    Ok(())
}

/// The bytes of a `pending://` file (Create Depth Map in an Untitled document), which the
/// webview made. One raw body: a frame whose header is `{path}` and whose payload is the PNG.
#[tauri::command]
pub fn cook_pending_put(
    state: State<CookState>,
    host: State<DocumentHost>,
    request: IpcRequest<'_>,
) -> Result<(), String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("cook_pending_put expects a raw byte body".to_string());
    };
    let (path, payload) = take_pending(&host, bytes)?;
    state.cook.put_pending(path, payload);
    Ok(())
}

/// Decodes a put and gives the document host its copy, which a save writes
/// (`document/held.rs`); what it returns is the cook's.
fn take_pending(host: &DocumentHost, bytes: &[u8]) -> Result<(String, Vec<u8>), String> {
    let (path, payload) = decode_pending(bytes)?;
    host.hold_file(path.clone(), payload.clone());
    Ok((path, payload))
}

/// The `path` and PNG bytes of a `cook_pending_put` body.
fn decode_pending(bytes: &[u8]) -> Result<(String, Vec<u8>), String> {
    let (frame, _) = try_decode_frame(bytes)
        .map_err(|e| e.to_string())?
        .ok_or("cook_pending_put: the frame is cut short")?;
    let path = frame
        .header
        .get("path")
        .and_then(Value::as_str)
        .ok_or("cook_pending_put: the header has no path")?;
    Ok((path.to_string(), frame.payload))
}

/// One layer cooked at full size, ahead of everything queued (Lock & Bake, Create Depth Map):
/// one `layer` frame at `baked`, or the cook's own words, naming the layer. The wait is on the
/// blocking pool, not the main thread.
#[tauri::command]
pub async fn cook_layer_full(
    state: State<'_, CookState>,
    layer: String,
) -> Result<Response, String> {
    let reply = state.cook.cook_full(layer);
    let full = tauri::async_runtime::spawn_blocking(move || reply.recv())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|_| "the cook loop has stopped".to_string())??;
    Ok(Response::new(layer_frame(
        &full.layer,
        Level::Baked,
        &full.placed,
    )))
}

/// How long [`fetch_bitmap`] waits for the cook loop to finish what it has in hand.
const BITMAP_WAIT: Duration = Duration::from_secs(30);

/// The bytes of one layer at one level, as a `layer` frame, from what Rust already holds (the
/// preview's `Layers`, which every cook result reaches in order). Nothing is cooked for it.
///
/// - **DRAFT and WORKING** are read once the loop's preview cooks are done (`wait_idle`; the
///   settle pass's BAKED cooks are not waited for): a request that follows an
///   edit by a few milliseconds would otherwise find the picture from before it. A level that is
///   still out of date after that is refused ([`PreviewState::bitmap_frame`]).
/// - **BAKED** is read straight away, since a locked layer's bake never goes stale, and waits for
///   the loop only when it is absent (a lock whose rehydrate has not run yet, a document just
///   opened).
///
/// `ask` reads the preview; `wait_idle` is `true` once the loop has nothing armed, queued or
/// running, and `false` when [`BITMAP_WAIT`] ran out.
fn fetch_bitmap(
    id: &str,
    level: Level,
    ask: impl Fn() -> Result<Vec<u8>, String>,
    wait_idle: impl Fn() -> bool,
) -> Result<Vec<u8>, String> {
    let busy = || {
        format!(
            "\"{id}\" is still cooking after {} seconds",
            BITMAP_WAIT.as_secs()
        )
    };
    if level != Level::Baked {
        return if wait_idle() { ask() } else { Err(busy()) };
    }
    match ask() {
        Ok(frame) => Ok(frame),
        Err(_) if wait_idle() => ask(),
        Err(_) => Err(busy()),
    }
}

/// One layer's cooked bitmap at `level` (`draft`, `working` or `baked`), as one `layer` frame:
/// smart select's input, the bake a save writes, the baked picture Create Depth Map reads. The
/// wait is on the blocking pool, not the main thread. Rejects with words naming the layer when
/// nothing true can be said of it ([`fetch_bitmap`]).
#[tauri::command]
pub async fn cook_layer_bitmap(
    state: State<'_, CookState>,
    layer: String,
    level: String,
) -> Result<Response, String> {
    let level = Level::parse(&level).ok_or_else(|| format!("\"{level}\" isn't a cook level"))?;
    let preview = state.preview.clone();
    let cook = state.cook.clone();
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        fetch_bitmap(
            &layer,
            level,
            || preview.bitmap(&layer, level),
            || cook.when_previews_idle().recv_timeout(BITMAP_WAIT).is_ok(),
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(Response::new(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oblique_cook::{RasterRect, Rgba8};

    /// A frame taken apart by hand, so the test doesn't lean on the decoder it feeds.
    fn split(bytes: &[u8]) -> (Value, &[u8]) {
        let n = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        let header: Value = serde_json::from_slice(&bytes[4..4 + n]).unwrap();
        (header, &bytes[4 + n..])
    }

    fn placed(w: u32, h: u32, rect: Option<RasterRect>) -> Arc<Placed> {
        let data = (0..w * h * 4).map(|i| (i % 251) as u8).collect();
        Arc::new(Placed {
            bitmap: Rgba8 {
                width: w,
                height: h,
                data,
            },
            rect,
        })
    }

    #[test]
    fn a_draft_layer_is_a_thumb_a_header_and_its_rgba() {
        let p = placed(3, 2, None);
        let bytes = encode(&Out::Layer {
            id: "a".into(),
            level: Level::Draft,
            placed: Arc::clone(&p),
        })
        .expect("a draft goes to the layer list");
        let (header, payload) = split(&bytes);
        assert_eq!(
            header,
            json!({"kind": "thumb", "id": "a", "width": 3, "height": 2, "payload_bytes": 24})
        );
        assert_eq!(payload, p.bitmap.data.as_slice());
    }

    #[test]
    fn a_placed_layers_thumb_has_no_rect_and_a_working_or_baked_layer_is_not_sent() {
        let rect = RasterRect {
            x: -10.0,
            y: 5.5,
            w: 120.0,
            h: 80.0,
        };
        let bytes = encode(&Out::Layer {
            id: "t".into(),
            level: Level::Draft,
            placed: placed(2, 2, Some(rect)),
        })
        .unwrap();
        let (header, payload) = split(&bytes);
        assert!(header.get("rect").is_none(), "{header}");
        assert_eq!(payload.len(), 16);
        // the preview composites these; the webview doesn't hold them
        for level in [Level::Working, Level::Baked] {
            assert!(encode(&Out::Layer {
                id: "t".into(),
                level,
                placed: placed(2, 2, None),
            })
            .is_none());
        }
        assert!(encode(&Out::Background(None)).is_none());
    }

    #[test]
    fn the_full_size_cooks_answer_is_still_a_layer_frame_with_its_rect_and_level() {
        let rect = RasterRect {
            x: -10.0,
            y: 5.5,
            w: 120.0,
            h: 80.0,
        };
        let p = placed(2, 2, Some(rect));
        let bytes = layer_frame("t", Level::Baked, &p);
        let (header, payload) = split(&bytes);
        assert_eq!(header["kind"], "layer");
        assert_eq!(header["level"], "baked");
        assert_eq!(
            header["rect"],
            json!({"x": -10.0, "y": 5.5, "w": 120.0, "h": 80.0})
        );
        assert_eq!(payload.len(), 16);
        let bytes = layer_frame("a", Level::Working, &placed(1, 1, None));
        let (header, _) = split(&bytes);
        assert_eq!(header["level"], "working");
        assert!(header.get("rect").is_none(), "left out, not null: {header}");
    }

    #[test]
    fn the_on_demand_frame_is_the_layer_frame_made_from_parts() {
        let rect = RasterRect {
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
        };
        let p = placed(2, 2, Some(rect));
        assert_eq!(
            bitmap_frame("t", Level::Working, 2, 2, Some(rect), &p.bitmap.data),
            layer_frame("t", Level::Working, &p)
        );
    }

    /// `fetch_bitmap` with an `ask` that answers from a queue and a `wait_idle` that is counted.
    fn fetch(
        level: Level,
        answers: Vec<Result<Vec<u8>, String>>,
        idle: bool,
    ) -> (Result<Vec<u8>, String>, usize, usize) {
        use std::cell::{Cell, RefCell};
        let answers = RefCell::new(answers.into_iter());
        let (asked, waited) = (Cell::new(0), Cell::new(0));
        let got = fetch_bitmap(
            "a",
            level,
            || {
                asked.set(asked.get() + 1);
                answers
                    .borrow_mut()
                    .next()
                    .expect("asked more than planned")
            },
            || {
                waited.set(waited.get() + 1);
                idle
            },
        );
        (got, asked.get(), waited.get())
    }

    #[test]
    fn a_working_bitmap_waits_for_the_loop_before_it_reads() {
        let (got, asked, waited) = fetch(Level::Working, vec![Ok(vec![1])], true);
        assert_eq!((got, asked, waited), (Ok(vec![1]), 1, 1));
        // never idle: refused in words naming the layer, and nothing is read
        let (got, asked, _) = fetch(Level::Working, vec![], false);
        assert!(got.unwrap_err().contains("\"a\" is still cooking"));
        assert_eq!(asked, 0);
        // idle but still stale: the cook's refusal stands
        let (got, _, _) = fetch(Level::Draft, vec![Err("out of date".into())], true);
        assert_eq!(got, Err("out of date".into()));
    }

    #[test]
    fn a_bake_is_read_at_once_and_waits_only_when_it_is_missing() {
        let (got, asked, waited) = fetch(Level::Baked, vec![Ok(vec![2])], true);
        assert_eq!((got, asked, waited), (Ok(vec![2]), 1, 0));
        // a lock whose rehydrate hasn't run: wait for it, then read again
        let (got, asked, waited) = fetch(
            Level::Baked,
            vec![Err("no bake yet".into()), Ok(vec![3])],
            true,
        );
        assert_eq!((got, asked, waited), (Ok(vec![3]), 2, 1));
        // still absent after the loop went idle: refused, not written
        let (got, _, _) = fetch(
            Level::Baked,
            vec![Err("no bake yet".into()), Err("still no bake".into())],
            true,
        );
        assert_eq!(got, Err("still no bake".into()));
        let (got, asked, _) = fetch(Level::Baked, vec![Err("no bake yet".into())], false);
        assert!(got.unwrap_err().contains("still cooking"));
        assert_eq!(asked, 1);
    }

    #[test]
    fn staleness_and_a_missing_source_are_the_previews_alone() {
        assert!(encode(&Out::Stale(vec![("a".into(), vec![Level::Working])])).is_none());
        assert!(encode(&Out::SourceMissing {
            id: "a".into(),
            missing: true,
        })
        .is_none());
    }

    #[test]
    fn histograms_are_entries_of_layer_modifier_and_bins() {
        let bins = json!({"luma": [1, 2], "r": [3], "g": [4], "b": [5]});
        let bytes = encode(&Out::Histograms(vec![(
            "a".into(),
            "m1".into(),
            bins.clone(),
        )]))
        .unwrap();
        let (header, payload) = split(&bytes);
        assert_eq!(header["kind"], "histograms");
        assert_eq!(
            header["entries"],
            json!([{"layer": "a", "modifier": "m1", "bins": bins}])
        );
        assert!(payload.is_empty());
    }

    #[test]
    fn the_last_cook_readout_is_camel_cased() {
        let bytes = encode(&Out::LastCook {
            label: "Photo".into(),
            level: Level::Working,
            total_ms: 12.5,
            sidecar_ms: 8.0,
            width: 640,
            height: 480,
        })
        .unwrap();
        let (header, payload) = split(&bytes);
        assert_eq!(
            header,
            json!({
                "kind": "lastCook",
                "nodeLabel": "Photo",
                "level": "working",
                "totalMs": 12.5,
                "sidecarMs": 8.0,
                "width": 640,
                "height": 480,
                "payload_bytes": 0,
            })
        );
        assert!(payload.is_empty());
    }

    #[test]
    fn a_failure_is_its_message() {
        let bytes = encode(&Out::Failed("the sidecar exited".into())).unwrap();
        let (header, payload) = split(&bytes);
        assert_eq!(header["kind"], "failed");
        assert_eq!(header["message"], "the sidecar exited");
        assert!(payload.is_empty());
    }

    #[test]
    fn what_encode_makes_the_sidecars_decoder_reads_back() {
        let p = placed(4, 4, None);
        let bytes = encode(&Out::Layer {
            id: "a".into(),
            level: Level::Draft,
            placed: Arc::clone(&p),
        })
        .unwrap();
        let (frame, used) = try_decode_frame(&bytes).unwrap().unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(frame.payload, p.bitmap.data);
    }

    #[test]
    fn a_pending_put_is_a_path_and_the_png_bytes() {
        let body = encode_frame(&json!({"path": "pending://depth/x.png"}), b"\x89PNG....");
        let (path, bytes) = decode_pending(&body).unwrap();
        assert_eq!(path, "pending://depth/x.png");
        assert_eq!(bytes, b"\x89PNG....");
    }

    #[test]
    fn a_pending_put_reaches_the_document_so_a_save_can_write_it() {
        use preset_app_kit::Document as _;
        let dir = crate::test_dir::TestDir::new();
        let app = tauri::test::mock_app();
        let host = DocumentHost::new();
        let pom = rhizome_pom::Pom::<crate::document::Oblique>::files_in(Default::default());
        let transport = host.init(pom.unwrap()).unwrap();
        let layer = json!({"id": "a", "type": "pixel", "label": "A", "state": "active",
            "output": "image", "visible": true, "blendMode": "normal", "opacity": 1.0,
            "modifiers": [], "sourcePath": "pending://depth/x.png", "sourceSize": [1.0, 1.0]});
        rhizome_pom::Host::run(
            &**transport.host(),
            "layer.add",
            &json!({"node": layer}),
            None,
        )
        .unwrap();

        let body = encode_frame(&json!({"path": "pending://depth/x.png"}), b"png-bytes");
        take_pending(&host, &body).unwrap();
        host.save(app.handle(), &dir.path().join("p.oblique"))
            .unwrap();

        let written = std::fs::read(dir.path().join("p.oblique.depth/x.png")).unwrap();
        assert_eq!(written, b"png-bytes");
    }

    #[test]
    fn a_pending_put_without_a_path_or_cut_short_is_refused() {
        let no_path = encode_frame(&json!({"name": "x"}), b"png");
        assert!(decode_pending(&no_path).unwrap_err().contains("no path"));
        let whole = encode_frame(&json!({"path": "pending://x.png"}), b"png-bytes");
        let cut = &whole[..whole.len() - 3];
        assert!(decode_pending(cut).unwrap_err().contains("cut short"));
        assert!(decode_pending(&[1, 2]).is_err());
    }
}
