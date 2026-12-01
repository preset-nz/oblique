//! The sidecar's framed-stdio protocol, Rust side: a port of `src/sidecar/frame.ts`
//! (`encodeFrame`, `tryDecodeFrame`, `FrameReassembler`). See architecture.md, "Python sidecar
//! protocol":
//!
//! ```text
//! [4 bytes u32 LE: header_len] [header_len bytes: UTF-8 JSON header] [payload bytes]
//! ```
//!
//! The header carries `payload_bytes` on every frame (0 when there is no payload). The app's
//! own relay in `src-tauri` never looks inside a frame; this is the first Rust codec.

use std::fmt;

use serde_json::{json, Map, Value};

/// One decoded frame: a JSON header and the payload bytes after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub header: Value,
    pub payload: Vec<u8>,
}

/// A frame whose header isn't JSON (the stream can't be trusted past it).
#[derive(Debug, PartialEq)]
pub struct FrameError(pub String);

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bad frame header: {}", self.0)
    }
}

impl std::error::Error for FrameError {}

/// One length-prefixed frame. `payload_bytes` is set from `payload`, replacing any the header
/// carried. A header that isn't a JSON object is sent as an empty one.
pub fn encode_frame(header: &Value, payload: &[u8]) -> Vec<u8> {
    let mut full: Map<String, Value> = header.as_object().cloned().unwrap_or_default();
    full.insert("payload_bytes".into(), json!(payload.len()));
    let header_bytes = serde_json::to_vec(&Value::Object(full)).expect("a JSON map serialises");
    let mut out = Vec::with_capacity(4 + header_bytes.len() + payload.len());
    out.extend_from_slice(&(header_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&header_bytes);
    out.extend_from_slice(payload);
    out
}

/// What the start of a buffer says about its first frame, once the header is whole.
struct Head {
    header: Value,
    /// Bytes of the length prefix and the header.
    header_end: usize,
    /// The whole frame: prefix, header and payload.
    total: usize,
}

fn read_head(buffer: &[u8]) -> Result<Option<Head>, FrameError> {
    let Some(prefix) = buffer.first_chunk::<4>() else {
        return Ok(None);
    };
    let header_len = u32::from_le_bytes(*prefix) as usize;
    let header_end = 4 + header_len;
    if buffer.len() < header_end {
        return Ok(None);
    }
    let header: Value =
        serde_json::from_slice(&buffer[4..header_end]).map_err(|e| FrameError(e.to_string()))?;
    let payload_bytes = header
        .get("payload_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    Ok(Some(Head {
        header,
        header_end,
        total: header_end + payload_bytes,
    }))
}

/// Decodes one frame from the start of `buffer`: the frame and the bytes it took. `Ok(None)`
/// when `buffer` doesn't hold a whole frame yet, which is what makes reassembly across chunk
/// boundaries possible.
pub fn try_decode_frame(buffer: &[u8]) -> Result<Option<(Frame, usize)>, FrameError> {
    let Some(head) = read_head(buffer)? else {
        return Ok(None);
    };
    if buffer.len() < head.total {
        return Ok(None);
    }
    let payload = buffer[head.header_end..head.total].to_vec();
    Ok(Some((
        Frame {
            header: head.header,
            payload,
        },
        head.total,
    )))
}

/// Finds the frames in an arbitrarily chunked byte stream (stdout is read in pieces, and a
/// frame can span several).
#[derive(Default)]
pub struct FrameReassembler {
    buffer: Vec<u8>,
}

impl FrameReassembler {
    pub fn new() -> FrameReassembler {
        FrameReassembler::default()
    }

    /// Feeds in the next chunk and returns the frames now complete. After an error the stream
    /// is unusable: the caller stops reading.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Frame>, FrameError> {
        self.buffer.extend_from_slice(chunk);
        let mut frames = vec![];
        let mut consumed = 0;
        while let Some((frame, taken)) = try_decode_frame(&self.buffer[consumed..])? {
            frames.push(frame);
            consumed += taken;
        }
        self.buffer.drain(..consumed);
        Ok(frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> (Frame, usize) {
        try_decode_frame(bytes).unwrap().expect("a whole frame")
    }

    #[test]
    fn a_header_with_no_payload_round_trips() {
        let encoded = encode_frame(&json!({"id": "abc", "op": "ping"}), &[]);
        let (frame, taken) = decode(&encoded);
        assert_eq!(
            frame.header,
            json!({"id": "abc", "op": "ping", "payload_bytes": 0})
        );
        assert!(frame.payload.is_empty());
        assert_eq!(taken, encoded.len());
    }

    #[test]
    fn a_header_with_a_payload_round_trips() {
        let encoded = encode_frame(&json!({"id": "xyz", "ok": true}), &[1, 2, 3, 4, 5]);
        let (frame, _) = decode(&encoded);
        assert_eq!(
            frame.header,
            json!({"id": "xyz", "ok": true, "payload_bytes": 5})
        );
        assert_eq!(frame.payload, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn the_prefix_is_a_little_endian_header_length() {
        let encoded = encode_frame(&json!({"op": "ping"}), &[9]);
        let len = u32::from_le_bytes(encoded[..4].try_into().unwrap()) as usize;
        let header: Value = serde_json::from_slice(&encoded[4..4 + len]).unwrap();
        assert_eq!(header, json!({"op": "ping", "payload_bytes": 1}));
        assert_eq!(encoded.len(), 4 + len + 1);
        assert_eq!(encoded[4 + len..], [9]);
    }

    #[test]
    fn payload_bytes_is_set_from_the_payload_not_the_header() {
        let encoded = encode_frame(&json!({"payload_bytes": 99}), &[1, 2]);
        assert_eq!(decode(&encoded).0.header["payload_bytes"], 2);
    }

    #[test]
    fn a_large_payload_round_trips() {
        let payload: Vec<u8> = (0..10 * 1024 * 1024).map(|i| (i / 40960) as u8).collect();
        let encoded = encode_frame(&json!({"id": "big"}), &payload);
        let (frame, _) = decode(&encoded);
        assert_eq!(frame.header["payload_bytes"], payload.len());
        // no big-vector diff on failure: compare, then say where
        assert!(frame.payload == payload, "the payload came back changed");
    }

    #[test]
    fn a_buffer_shorter_than_the_prefix_is_not_a_frame_yet() {
        assert_eq!(try_decode_frame(&[1, 2]), Ok(None));
    }

    #[test]
    fn a_header_not_fully_buffered_is_not_a_frame_yet() {
        let encoded = encode_frame(&json!({"id": "partial"}), &[]);
        assert_eq!(try_decode_frame(&encoded[..5]), Ok(None));
    }

    #[test]
    fn a_payload_not_fully_buffered_is_not_a_frame_yet() {
        let encoded = encode_frame(&json!({"id": "partial"}), &[1, 2, 3, 4]);
        assert_eq!(try_decode_frame(&encoded[..encoded.len() - 1]), Ok(None));
    }

    #[test]
    fn a_header_that_is_not_json_is_an_error() {
        let mut bytes = 3u32.to_le_bytes().to_vec();
        bytes.extend_from_slice(b"{no");
        assert!(try_decode_frame(&bytes).is_err());
    }

    #[test]
    fn a_frame_split_across_two_chunks_reassembles() {
        let encoded = encode_frame(&json!({"id": "split"}), &[9, 8, 7]);
        let split = encoded.len() / 2;
        let mut r = FrameReassembler::new();
        assert_eq!(r.push(&encoded[..split]).unwrap(), []);
        let frames = r.push(&encoded[split..]).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].header["id"], "split");
        assert_eq!(frames[0].payload, [9, 8, 7]);
    }

    #[test]
    fn a_frame_delivered_a_byte_at_a_time_reassembles() {
        let encoded = encode_frame(&json!({"id": "trickle"}), &[1, 2, 3]);
        let mut r = FrameReassembler::new();
        let mut frames = vec![];
        for byte in &encoded {
            frames.extend(r.push(&[*byte]).unwrap());
        }
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].header["id"], "trickle");
    }

    #[test]
    fn several_frames_in_one_chunk_all_come_out() {
        let mut combined = encode_frame(&json!({"id": "one"}), &[]);
        combined.extend(encode_frame(&json!({"id": "two"}), &[1]));
        let frames = FrameReassembler::new().push(&combined).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].header["id"], "one");
        assert_eq!(frames[1].header["id"], "two");
    }

    #[test]
    fn a_partial_trailing_frame_carries_over_to_the_next_push() {
        let mut combined = encode_frame(&json!({"id": "complete"}), &[]);
        combined.extend(encode_frame(&json!({"id": "incomplete"}), &[1, 2, 3]));
        let cut = combined.len() - 2;
        let mut r = FrameReassembler::new();
        let first = r.push(&combined[..cut]).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].header["id"], "complete");
        let second = r.push(&combined[cut..]).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].header["id"], "incomplete");
    }
}
