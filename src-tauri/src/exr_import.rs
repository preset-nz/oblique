//! Import of an EXR: the file is read here and handed to the webview as PNGs, so neither the
//! webview nor the cook needs an EXR reader of its own.

use oblique_cook::frame::encode_frame;
use oblique_image::split_exr;
use serde_json::json;
use tauri::ipc::Response;

/// The PNGs of the EXR at `path`, as one frame: the header is `{width, height, planes: [{plane,
/// bytes}]}` and the payload those PNGs end to end.
#[tauri::command]
pub async fn exr_split(path: String) -> Result<Response, String> {
    tauri::async_runtime::spawn_blocking(move || frame_of(&path))
        .await
        .map_err(|e| e.to_string())?
        .map(Response::new)
}

fn frame_of(path: &str) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let split = split_exr(&bytes).map_err(|e| e.to_string())?;
    let planes: Vec<_> = split
        .planes
        .iter()
        .map(|(plane, png)| json!({"plane": plane.name(), "bytes": png.len()}))
        .collect();
    let payload: Vec<u8> = split.planes.into_iter().flat_map(|(_, png)| png).collect();
    Ok(encode_frame(
        &json!({"width": split.width, "height": split.height, "planes": planes}),
        &payload,
    ))
}

#[cfg(test)]
mod tests {
    use oblique_cook::frame::try_decode_frame;
    use preset_image::{write, Channel, Image, DEPTH, MASK};

    use super::*;

    /// The shape `src/project/exrIpc.ts` reads.
    #[test]
    fn the_frame_names_each_plane_and_its_length_in_payload_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.exr");
        let bytes = write(&Image {
            width: 2,
            height: 1,
            channels: vec![
                Channel::new(MASK, vec![0.0, 1.0]),
                Channel::new(DEPTH, vec![0.5, 1.0]),
            ],
        })
        .unwrap();
        std::fs::write(&path, bytes).unwrap();

        let out = frame_of(path.to_str().unwrap()).unwrap();
        let (frame, _) = try_decode_frame(&out).unwrap().unwrap();

        assert_eq!(frame.header["width"], 2);
        assert_eq!(frame.header["height"], 1);
        let planes = frame.header["planes"].as_array().unwrap();
        assert_eq!(planes[0]["plane"], "mask");
        assert_eq!(planes[1]["plane"], "depth");
        let lengths: u64 = planes.iter().map(|p| p["bytes"].as_u64().unwrap()).sum();
        assert_eq!(lengths, frame.payload.len() as u64);
        let second = planes[0]["bytes"].as_u64().unwrap() as usize;
        assert!(frame.payload[second..].starts_with(b"\x89PNG"));
    }

    #[test]
    fn a_missing_file_is_an_error() {
        assert!(frame_of("/nowhere/a.exr").is_err());
    }
}
