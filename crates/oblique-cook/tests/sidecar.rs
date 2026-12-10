//! The sidecar client against the real sidecar, through uv (CI has uv, as `just check` runs
//! pytest): `ping`, the op catalogue with `backend` and `scale`, a `debug_echo` and a masked
//! `cook` round trip byte for byte, an unknown op's error verbatim. Plus the failures the client
//! names, on small stand-ins for the sidecar: killed mid-request, never answering, not there.

use std::time::Duration;

use oblique_cook::sidecar::{Launch, Sidecar, REQUEST_TIMEOUT};
use oblique_cook::CookError;
use serde_json::json;

fn real() -> Sidecar {
    let launch = Launch::locate().expect("a debug build finds the repo's sidecar folder");
    Sidecar::spawn(&launch).expect("the sidecar starts")
}

#[test]
fn ping_answers_with_a_version() {
    let mut sidecar = real();
    let (header, payload) = sidecar
        .request(json!({"op": "ping"}), &[], REQUEST_TIMEOUT, None)
        .unwrap();
    assert_eq!(header["ok"], true);
    assert!(header["version"].is_string(), "{header}");
    assert!(payload.is_empty());
}

#[test]
fn list_ops_parses_with_backend_and_scale() {
    let mut sidecar = real();
    let (catalogue, raw) = sidecar.list_ops().unwrap();
    assert_eq!(catalogue.0.len(), raw["ops"].as_array().unwrap().len());
    assert!(raw["categories"].is_array());
    assert!(catalogue.0.iter().all(|op| op.backend == "python"));
    let echo = catalogue.0.iter().find(|op| op.name == "debug_echo");
    assert!(echo.is_some(), "debug_echo is in the catalogue");
    let blur = catalogue
        .0
        .iter()
        .find(|op| op.name == "gaussian_blur")
        .expect("gaussian_blur");
    let radius = blur.params.iter().find(|p| p.name == "radius").unwrap();
    assert_eq!(radius.scale.as_deref(), Some("spatial"));
    // every param says how it scales
    assert!(catalogue
        .0
        .iter()
        .flat_map(|op| &op.params)
        .all(|p| matches!(p.scale.as_deref(), Some("spatial" | "none"))));
}

/// A payload that isn't a pattern the protocol could pass by luck, and long enough to take
/// several reads of the pipe.
fn noise(len: usize, seed: u32) -> Vec<u8> {
    let mut state = seed;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect()
}

#[test]
fn debug_echo_round_trips_the_payload_byte_for_byte() {
    let mut sidecar = real();
    let payload = noise(3 * 1024 * 1024 + 17, 7);
    let (header, back) = sidecar
        .request(json!({"op": "debug_echo"}), &payload, REQUEST_TIMEOUT, None)
        .unwrap();
    assert_eq!(header["ok"], true);
    assert_eq!(header["payload_bytes"], payload.len());
    assert!(back == payload, "the echoed payload came back changed");
}

#[test]
fn a_masked_cook_blends_by_the_mask_byte_for_byte() {
    let (w, h) = (4usize, 2usize);
    let image = noise(w * h * 4, 11);
    // 0 keeps the picture as it entered the op, 255 takes the op's result in full
    let mask: Vec<u8> = vec![0, 255, 255, 0, 255, 0, 0, 255];
    let mut payload = image.clone();
    payload.extend_from_slice(&mask);

    let mut sidecar = real();
    let (header, cooked) = sidecar
        .request(
            json!({
                "op": "cook", "width": w, "height": h,
                "modifiers": [{"type": "invert", "params": {}}],
                "masks": [{"modifierIndex": 0, "mask_bytes": w * h}],
            }),
            &payload,
            REQUEST_TIMEOUT,
            None,
        )
        .unwrap();
    assert_eq!(header["ok"], true);
    assert_eq!(
        (header["width"].as_u64(), header["height"].as_u64()),
        (Some(4), Some(2))
    );
    assert_eq!(header["timings_ms"][0]["type"], "invert");

    // invert flips the colour channels and leaves alpha alone
    let mut expected = image.clone();
    for (i, px) in expected.chunks_exact_mut(4).enumerate() {
        if mask[i] == 255 {
            for c in &mut px[..3] {
                *c = 255 - *c;
            }
        }
    }
    assert_eq!(cooked, expected);
    assert_ne!(cooked, image, "the mask let something through");
}

#[test]
fn an_unknown_ops_error_is_passed_on_verbatim_and_the_sidecar_keeps_serving() {
    let mut sidecar = real();
    let err = sidecar
        .request(
            json!({"op": "cook", "width": 1, "height": 1,
                   "modifiers": [{"type": "no_such_op", "params": {}}]}),
            &[0, 0, 0, 255],
            REQUEST_TIMEOUT,
            None,
        )
        .unwrap_err();
    match &err {
        CookError::Sidecar { error, .. } => assert_eq!(error, "unknown op 'no_such_op'"),
        other => panic!("{other:?}"),
    }
    assert_eq!(err.to_string(), "unknown op 'no_such_op'");
    // an ok:false answer doesn't end the run
    let (header, _) = sidecar
        .request(json!({"op": "ping"}), &[], REQUEST_TIMEOUT, None)
        .unwrap();
    assert_eq!(header["ok"], true);
}

#[test]
fn a_launch_that_isnt_there_says_what_was_run() {
    let exe = std::path::PathBuf::from("/definitely/not/here/oblique-sidecar");
    let err = Sidecar::spawn(&Launch::Frozen { exe })
        .err()
        .expect("no sidecar");
    assert!(matches!(err, CookError::Start { .. }), "{err:?}");
    assert!(
        err.to_string()
            .contains("/definitely/not/here/oblique-sidecar"),
        "{err}"
    );
}

/// Stand-ins for the sidecar, as shell scripts. Not the real one: killing `uv run python`
/// would orphan the Python under it, which keeps the pipes open, and a SIGKILLed Python writes
/// no stderr to carry.
#[cfg(unix)]
mod stand_ins {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(name: &str, body: &str) -> Launch {
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        Launch::Frozen { exe: path }
    }

    /// Another test's fork can hold the script's write handle for a moment ("text file busy").
    fn spawn(launch: &Launch) -> Sidecar {
        for _ in 0..50 {
            match Sidecar::spawn(launch) {
                Err(CookError::Start { reason, .. }) if reason.contains("busy") => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                other => return other.expect("the stand-in starts"),
            }
        }
        panic!("the stand-in stayed busy");
    }

    #[test]
    fn a_sidecar_killed_mid_request_carries_its_stderr_tail() {
        let launch = script(
            "killed-mid-request.sh",
            "echo 'loading the ops' >&2\n\
             echo 'Traceback: it is about to die' >&2\n\
             head -c 4 > /dev/null\n\
             kill -9 $$",
        );
        let mut sidecar = spawn(&launch);
        let err = sidecar
            .request(json!({"op": "ping"}), &[], Duration::from_secs(20), None)
            .unwrap_err();
        let CookError::Exited { status, stderr } = &err else {
            panic!("{err:?}");
        };
        assert!(!status.contains("exit status: 0"), "{status}");
        assert!(stderr.contains("loading the ops"), "{stderr}");
        assert!(stderr.contains("Traceback: it is about to die"), "{stderr}");
        let said = err.to_string();
        assert!(said.starts_with("the sidecar exited: "), "{said}");
        assert!(said.contains("it is about to die"), "{said}");
    }

    #[test]
    fn a_sidecar_that_never_answers_times_out_naming_the_request() {
        let launch = script("never-answers.sh", "exec sleep 60");
        let mut sidecar = spawn(&launch);
        let started = std::time::Instant::now();
        let err = sidecar
            .request(
                json!({"op": "cook", "width": 1, "height": 1,
                       "modifiers": [{"type": "invert"}, {"type": "gaussian_blur"}]}),
                &[0, 0, 0, 255],
                Duration::from_millis(400),
                None,
            )
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(matches!(err, CookError::TimedOut { .. }), "{err:?}");
        let said = err.to_string();
        assert!(said.contains("[invert, gaussian_blur] at 1x1"), "{said}");
        // dropping the client ends the stand-in (it ignores stdin, so Drop kills it)
        drop(sidecar);
    }

    #[test]
    fn a_cancel_set_mid_request_returns_within_a_second_and_the_child_goes_with_the_client() {
        let pid_file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cancel-sidecar.pid");
        let _ = std::fs::remove_file(&pid_file);
        let launch = script(
            "cancel-never-answers.sh",
            &format!("echo $$ > '{}'\nexec sleep 60", pid_file.display()),
        );
        let mut sidecar = spawn(&launch);
        let cancel: oblique_cook::Cancel = Default::default();
        let flag = std::sync::Arc::clone(&cancel);
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let started = std::time::Instant::now();
        let err = sidecar
            .request(
                json!({"op": "ping"}),
                &[],
                Duration::from_secs(30),
                Some(&cancel),
            )
            .unwrap_err();
        setter.join().unwrap();
        assert!(matches!(err, CookError::Cancelled), "{err:?}");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );

        // dropping the one-shot client kills its child: the cancel's cleanup
        // the script writes its pid as it starts, which a busy machine may do late
        let waited = std::time::Instant::now();
        let pid = loop {
            let text = std::fs::read_to_string(&pid_file).unwrap_or_default();
            if !text.trim().is_empty() {
                break text.trim().to_string();
            }
            assert!(waited.elapsed() < Duration::from_secs(10), "no pid written");
            std::thread::sleep(Duration::from_millis(20));
        };
        drop(sidecar);
        let alive = || {
            std::process::Command::new("kill")
                .args(["-0", &pid])
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        let waited = std::time::Instant::now();
        while alive() && waited.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!alive(), "the child {pid} outlived its client");
    }

    #[test]
    fn a_cancel_set_before_the_request_sends_nothing() {
        let sent = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cancel-before.bin");
        let _ = std::fs::remove_file(&sent);
        let launch = script(
            "cancel-before.sh",
            &format!("exec cat > '{}'", sent.display()),
        );
        let mut sidecar = spawn(&launch);
        let cancel: oblique_cook::Cancel = std::sync::Arc::new(true.into());
        let err = sidecar
            .request(
                json!({"op": "ping"}),
                &[],
                Duration::from_secs(30),
                Some(&cancel),
            )
            .unwrap_err();
        assert!(matches!(err, CookError::Cancelled), "{err:?}");
        drop(sidecar); // closes the stand-in's stdin, so `cat` ends
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(std::fs::metadata(&sent).map(|m| m.len()).unwrap_or(0), 0);
    }
}
