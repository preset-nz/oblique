//! The box blur against planes the TypeScript it was ported from blurred
//! (`tests/golden/box-blur.json`, made by running that blur under Node on a pseudo-random plane
//! per case). Byte for byte. The matrix, colour, path-command and plane tests sit in the modules.

use oblique_raster::box_blur_mask;
use serde_json::Value;

fn bytes(v: &Value) -> Vec<u8> {
    v.as_str()
        .expect("a string of numbers")
        .split(',')
        .map(|n| n.parse().expect("a byte"))
        .collect()
}

#[test]
fn box_blur_matches_the_typescript_byte_for_byte() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/golden/box-blur.json"
    ))
    .unwrap();
    let cases: Vec<Value> = serde_json::from_str(&text).unwrap();
    assert!(cases.len() >= 7);
    for c in &cases {
        let (w, h) = (
            c["w"].as_u64().unwrap() as usize,
            c["h"].as_u64().unwrap() as usize,
        );
        let r = c["r"].as_f64().unwrap();
        let mut data = bytes(&c["before"]);
        assert_eq!(data.len(), w * h);
        box_blur_mask(&mut data, w, h, r);
        assert_eq!(data, bytes(&c["after"]), "{w} x {h}, radius {r}");
    }
}
