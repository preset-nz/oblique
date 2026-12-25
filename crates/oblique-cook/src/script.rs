//! A script layer's side of the wire (sketchbook story 1): the `script.describe` and `script.run`
//! requests, the geometry frame decoded into `preset_geometry`'s types, and the sentence a
//! failure reads as. The sidecar's relay and worker are `sidecar/script/`; the frame's format is
//! `sidecar/script/wire.py`.

use preset_geometry::{Cap, Geometry, Join, LineSet, PointSet, ShapeSet, StrokeStyle};
use serde_json::{json, Map, Value as Json};

use crate::CookError;

/// The default time a run is given, and a describe.
pub const RUN_TIMEOUT_S: f64 = 30.0;
pub const DESCRIBE_TIMEOUT_S: f64 = 5.0;

/// `mm` is the document's px at 300 dpi, the same as the paper sizes.
const PX_PER_MM: f64 = 300.0 / 25.4;

/// `script.describe`. `trusted_sha256` is the digest of the file's contents when they are trusted
/// (or there is no trust check to ask: the CLI), and `None` when they aren't. Only a trusted
/// describe may have the worker import the file and its siblings; an untrusted one is read from
/// the source alone (`sidecar/script/static_describe.py`). The digest lets the worker fall back to
/// that read if the file changed after it was hashed. `units` is what the layer has stored: the
/// worker resolves the units the labels name, as it does for a run.
pub fn describe_request(file: &str, units: Option<&str>, trusted_sha256: Option<&str>) -> Json {
    let mut req = json!({"op": "script.describe", "file": file, "units": units, "timeout_s": DESCRIBE_TIMEOUT_S});
    req["trusted"] = json!(trusted_sha256.is_some());
    if let Some(digest) = trusted_sha256 {
        req["sha256"] = json!(digest);
    }
    req
}

/// The digest to send with a describe of a file with these contents: `Some` when `trust` says
/// they may run, or there is no check (`oblique render`), else `None`.
pub fn describe_trust(trust: Option<&crate::TrustCheck>, contents: &[u8]) -> Option<String> {
    use sha2::{Digest, Sha256};
    let hash: [u8; 32] = Sha256::digest(contents).into();
    let ok = trust.map_or(true, |check| check(&hash));
    ok.then(|| hash.iter().map(|b| format!("{b:02x}")).collect())
}

/// Pixels per page unit, and the page's size in those units, for a document `size` in px.
/// `unit` is 0 to 1 across the page's width, so circles stay round.
pub fn page_in(units: &str, size: [f64; 2]) -> (f64, [f64; 2]) {
    let per = match units {
        "px" => 1.0,
        "unit" => size[0].max(1.0),
        _ => PX_PER_MM,
    };
    (per, [size[0] / per, size[1] / per])
}

/// The stored `params` list as `{name: value}`: each record's one set field, colours as
/// `#rrggbb`. Later records of one name win.
pub fn flatten_params(list: &Json) -> Json {
    let mut out = Map::new();
    for rec in list.as_array().into_iter().flatten() {
        let Some(name) = rec.get("name").and_then(Json::as_str) else {
            continue;
        };
        for key in ["number", "flag", "choice"] {
            if let Some(v) = rec.get(key).filter(|v| !v.is_null()) {
                out.insert(name.to_string(), v.clone());
            }
        }
        if let Some(c) = rec.get("colour").and_then(Json::as_array) {
            let byte = |i: usize| {
                (c.get(i)
                    .and_then(Json::as_f64)
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0)
                    * 255.0)
                    .round() as u8
            };
            out.insert(
                name.to_string(),
                json!(format!("#{:02x}{:02x}{:02x}", byte(0), byte(1), byte(2))),
            );
        }
    }
    Json::Object(out)
}

/// `script.run`. `seed` and `units` are the layer's stored values; which ones apply is the
/// script's to say, so the page goes in every unit it could pick. `size` is the document's size in
/// px.
pub fn run_request(
    layer: &str,
    file: &str,
    params: &Json,
    seed: Option<i64>,
    units: Option<&str>,
    size: [f64; 2],
) -> Json {
    let pages: Map<String, Json> = ["mm", "px", "unit"]
        .into_iter()
        .map(|u| {
            let (per, page) = page_in(u, size);
            (u.to_string(), json!({"page": page, "px_per_unit": per}))
        })
        .collect();
    json!({
        "op": "script.run", "layer": layer, "file": file, "params": flatten_params(params),
        "seed": seed, "units": units, "pages": pages, "timeout_s": RUN_TIMEOUT_S,
    })
}

/// What a `script.run` reply says the script declared (`controls`, `sidecar/script/worker.py`),
/// as far as the drawing needs it.
#[derive(Clone, Debug, PartialEq)]
pub struct Controls {
    /// The units the run used.
    pub units: String,
    /// The declared default colour, RGB 0 to 1. `None`: the script declares no ink.
    pub ink: Option<[f64; 3]>,
    /// The declared default line width, in `units`. `None`: not declared.
    pub line_width: Option<f64>,
    /// The declared default palette: stops by position with RGB. `None`: not declared.
    pub palette: Option<Vec<(f64, [f64; 3])>>,
    /// Whether the script declares the layer's sprite list.
    pub sprites: bool,
}

/// A reply without `controls` reads as nothing declared.
pub fn decode_controls(header: &Json) -> Controls {
    let c = header.get("controls");
    let get = |key: &str| c.and_then(|c| c.get(key));
    let rgb = |v: &Json| {
        v.as_array().map(|rgb| {
            let ch = |i: usize| rgb.get(i).and_then(Json::as_f64).unwrap_or(0.0);
            [ch(0), ch(1), ch(2)]
        })
    };
    Controls {
        units: get("units")
            .and_then(Json::as_str)
            .unwrap_or("mm")
            .to_string(),
        ink: get("ink").and_then(rgb),
        line_width: get("line_width").and_then(Json::as_f64),
        palette: get("palette").and_then(Json::as_array).map(|stops| {
            stops
                .iter()
                .filter_map(|s| Some((s.get(0)?.as_f64()?, rgb(s.get(1)?)?)))
                .collect()
        }),
        sprites: get("sprites").and_then(Json::as_bool).unwrap_or(false),
    }
}

/// The failure a `script.run` reply (`ok: false`) carries, as a layer's error.
pub fn error_of(header: &Json, fallback_file: &str) -> CookError {
    CookError::Script {
        file: header
            .get("file")
            .and_then(Json::as_str)
            .unwrap_or(fallback_file)
            .to_string(),
        message: header
            .get("error")
            .and_then(Json::as_str)
            .unwrap_or("the script failed")
            .to_string(),
        line: header.get("line").and_then(Json::as_u64).map(|l| l as u32),
        code: header
            .get("code")
            .and_then(Json::as_str)
            .unwrap_or("script")
            .to_string(),
    }
}

fn bad(why: impl Into<String>) -> CookError {
    CookError::Protocol(format!("the script's geometry frame: {}", why.into()))
}

/// One column of a set, as its header entry names it.
struct Column<'a> {
    dtype: &'a str,
    bytes: &'a [u8],
}

fn column<'a>(
    set: &'a Json,
    payload: &'a [u8],
    name: &str,
) -> Result<Option<Column<'a>>, CookError> {
    let Some(c) = set.get("columns").and_then(Json::as_array).and_then(|cs| {
        cs.iter()
            .find(|c| c.get("name").and_then(Json::as_str) == Some(name))
    }) else {
        return Ok(None);
    };
    let offset = c
        .get("offset")
        .and_then(Json::as_u64)
        .ok_or_else(|| bad(format!("column {name} has no offset")))? as usize;
    let len = c
        .get("bytes")
        .and_then(Json::as_u64)
        .ok_or_else(|| bad(format!("column {name} has no length")))? as usize;
    let bytes = payload
        .get(
            offset
                ..offset
                    .checked_add(len)
                    .ok_or_else(|| bad("a column runs past the payload"))?,
        )
        .ok_or_else(|| bad(format!("column {name} runs past the payload")))?;
    Ok(Some(Column {
        dtype: c.get("dtype").and_then(Json::as_str).unwrap_or(""),
        bytes,
    }))
}

fn f32s(c: &Column<'_>, name: &str) -> Result<Vec<f32>, CookError> {
    if c.dtype != "f32" || c.bytes.len() % 4 != 0 {
        return Err(bad(format!("column {name} isn't f32")));
    }
    Ok(c.bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect())
}

fn u32s(c: &Column<'_>, name: &str) -> Result<Vec<u32>, CookError> {
    if c.dtype != "u32" || c.bytes.len() % 4 != 0 {
        return Err(bad(format!("column {name} isn't u32")));
    }
    Ok(c.bytes
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect())
}

fn i32s(c: &Column<'_>, name: &str) -> Result<Vec<i32>, CookError> {
    if c.dtype != "i32" || c.bytes.len() % 4 != 0 {
        return Err(bad(format!("column {name} isn't i32")));
    }
    Ok(c.bytes
        .chunks_exact(4)
        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect())
}

fn pairs(v: Vec<f32>, name: &str) -> Result<Vec<[f32; 2]>, CookError> {
    if v.len() % 2 != 0 {
        return Err(bad(format!("column {name} isn't N x 2")));
    }
    Ok(v.chunks_exact(2).map(|p| [p[0], p[1]]).collect())
}

fn triples(v: Vec<f32>, name: &str) -> Result<Vec<[f32; 3]>, CookError> {
    if v.len() % 3 != 0 {
        return Err(bad(format!("column {name} isn't N x 3")));
    }
    Ok(v.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect())
}

fn opt_f32(set: &Json, payload: &[u8], name: &str) -> Result<Option<Vec<f32>>, CookError> {
    column(set, payload, name)?
        .map(|c| f32s(&c, name))
        .transpose()
}

fn named_rgb(set: &Json, payload: &[u8], name: &str) -> Result<Option<Vec<[f32; 3]>>, CookError> {
    column(set, payload, name)?
        .map(|c| f32s(&c, name).and_then(|v| triples(v, name)))
        .transpose()
}

fn opt_rgb(set: &Json, payload: &[u8]) -> Result<Option<Vec<[f32; 3]>>, CookError> {
    named_rgb(set, payload, "colour")
}

fn strokes_of(set: &Json) -> Vec<StrokeStyle> {
    set.get("strokes")
        .and_then(Json::as_array)
        .map(|a| a.iter().map(stroke_style).collect())
        .unwrap_or_default()
}

fn stroke_style(j: &Json) -> StrokeStyle {
    StrokeStyle {
        width: j.get("width").and_then(Json::as_f64).map(|w| w as f32),
        dash: j.get("dash").and_then(Json::as_array).map(|d| {
            d.iter()
                .filter_map(Json::as_f64)
                .map(|x| x as f32)
                .collect()
        }),
        offset: j.get("offset").and_then(Json::as_f64).unwrap_or(0.0) as f32,
        cap: match j.get("cap").and_then(Json::as_str) {
            Some("round") => Cap::Round,
            Some("square") => Cap::Square,
            _ => Cap::Butt,
        },
        join: match j.get("join").and_then(Json::as_str) {
            Some("round") => Join::Round,
            Some("bevel") => Join::Bevel,
            _ => Join::Miter,
        },
    }
}

/// A `script.run` reply's sets as geometry. A column that is the wrong type or length is a
/// protocol error: the frame is the sidecar's, so a bad one is a bug, not a script's mistake.
/// The wire's `starts` has one more entry than there are lines (the end of the last); the
/// geometry's has one per line.
pub fn decode_geometry(header: &Json, payload: &[u8]) -> Result<Geometry, CookError> {
    let mut out = Geometry::default();
    for set in header
        .get("sets")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        let name = set
            .get("name")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string();
        match set.get("kind").and_then(Json::as_str) {
            Some("points") => {
                let xy =
                    column(set, payload, "xy")?.ok_or_else(|| bad("a points set without xy"))?;
                let xy = pairs(f32s(&xy, "xy")?, "xy")?;
                let mut p = PointSet::new(xy);
                if let Some(c) = column(set, payload, "id")? {
                    p.id = u32s(&c, "id")?;
                }
                p.size = opt_f32(set, payload, "size")?;
                p.angle = opt_f32(set, payload, "angle")?;
                p.colour = opt_rgb(set, payload)?;
                p.opacity = opt_f32(set, payload, "opacity")?;
                p.value = opt_f32(set, payload, "value")?;
                p.sprite = column(set, payload, "sprite")?
                    .map(|c| u32s(&c, "sprite"))
                    .transpose()?;
                p.validate().map_err(|e| bad(format!("{name}: {e}")))?;
                out.points.push((name, p));
            }
            Some("lines") => {
                let xy =
                    column(set, payload, "xy")?.ok_or_else(|| bad("a lines set without xy"))?;
                let mut l = LineSet {
                    xy: pairs(f32s(&xy, "xy")?, "xy")?,
                    ..LineSet::default()
                };
                if let Some(c) = column(set, payload, "starts")? {
                    let mut starts = u32s(&c, "starts")?;
                    starts.pop(); // the end of the last line is the end of `xy`
                    l.starts = starts;
                }
                l.width = opt_f32(set, payload, "width")?;
                l.colour = opt_rgb(set, payload)?;
                l.opacity = opt_f32(set, payload, "opacity")?;
                l.stroke = column(set, payload, "stroke")?
                    .map(|c| i32s(&c, "stroke"))
                    .transpose()?;
                l.strokes = strokes_of(set);
                // Lines start on stroke 0 (script API, Strokes): a set that never names a
                // `stroke` column is drawn with its first style, so `.strokes` alone takes.
                if l.stroke.is_none() && !l.strokes.is_empty() {
                    l.stroke = Some(vec![0; l.len()]);
                }
                l.validate().map_err(|e| bad(format!("{name}: {e}")))?;
                out.lines.push((name, l));
            }
            Some("shapes") => {
                let xy =
                    column(set, payload, "xy")?.ok_or_else(|| bad("a shapes set without xy"))?;
                let mut sh = ShapeSet {
                    xy: pairs(f32s(&xy, "xy")?, "xy")?,
                    ..ShapeSet::default()
                };
                // Unlike a line set's, these keep their end entry: `contours` ends on the vertex
                // count and `starts` on the contour count.
                if let Some(c) = column(set, payload, "contours")? {
                    sh.contours = u32s(&c, "contours")?;
                }
                if let Some(c) = column(set, payload, "starts")? {
                    sh.starts = u32s(&c, "starts")?;
                }
                sh.fill = named_rgb(set, payload, "fill")?;
                sh.fill_opacity = opt_f32(set, payload, "fill_opacity")?;
                sh.stroke = column(set, payload, "stroke")?
                    .map(|c| i32s(&c, "stroke"))
                    .transpose()?;
                sh.stroke_colour = named_rgb(set, payload, "stroke_colour")?;
                sh.opacity = opt_f32(set, payload, "opacity")?;
                sh.strokes = strokes_of(set);
                sh.validate().map_err(|e| bad(format!("{name}: {e}")))?;
                out.shapes.push((name, sh));
            }
            other => return Err(bad(format!("a set of kind {other:?}"))),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f32_bytes(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    /// Back-to-back columns, as `wire.py` lays them out: (name, dtype, bytes).
    fn frame(cols: &[(&str, &str, Vec<u8>)]) -> (Vec<Json>, Vec<u8>) {
        let mut payload = vec![];
        let mut entries = vec![];
        for (name, dtype, bytes) in cols {
            entries.push(json!({"name": name, "dtype": dtype, "offset": payload.len(), "bytes": bytes.len()}));
            payload.extend_from_slice(bytes);
        }
        (entries, payload)
    }

    #[test]
    fn value_and_sprite_columns_decode_beside_the_others() {
        let (columns, payload) = frame(&[
            ("xy", "f32", f32_bytes(&[1.0, 2.0, 3.0, 4.0])),
            ("value", "f32", f32_bytes(&[0.25, 1.5])),
            (
                "sprite",
                "u32",
                [3u32, 5].iter().flat_map(|x| x.to_le_bytes()).collect(),
            ),
        ]);
        let header =
            json!({"sets": [{"kind": "points", "name": "s", "count": 2, "columns": columns}]});
        let g = decode_geometry(&header, &payload).unwrap();
        let p = &g.points[0].1;
        assert_eq!(
            p.value.as_deref(),
            Some(&[0.25, 1.5][..]),
            "not clamped here"
        );
        assert_eq!(p.sprite.as_deref(), Some(&[3, 5][..]));
    }

    #[test]
    fn a_shapes_set_decodes_with_its_contours_and_columns() {
        let u32_bytes = |v: &[u32]| -> Vec<u8> { v.iter().flat_map(|x| x.to_le_bytes()).collect() };
        // Shape 0 is a square, shape 1 a square with a hole.
        let square = |x: f32, s: f32| [x, 0.0, x + s, 0.0, x + s, s, x, s];
        let xy: Vec<f32> = [square(0.0, 4.0), square(10.0, 8.0), square(12.0, 2.0)].concat();
        let (columns, payload) = frame(&[
            ("xy", "f32", f32_bytes(&xy)),
            ("contours", "u32", u32_bytes(&[0, 4, 8, 12])),
            ("starts", "u32", u32_bytes(&[0, 1, 3])),
            ("fill", "f32", f32_bytes(&[1.0, 0.0, 0.0, 0.0, 1.0, 0.0])),
            (
                "stroke",
                "i32",
                [0i32, -1].iter().flat_map(|x| x.to_le_bytes()).collect(),
            ),
            ("opacity", "f32", f32_bytes(&[0.5, 1.0])),
        ]);
        let header = json!({"sets": [{"kind": "shapes", "name": "s", "count": 2, "columns": columns,
            "strokes": [{"width": 0.5, "dash": [1.0, 2.0], "cap": "round"}]}]});
        let g = decode_geometry(&header, &payload).unwrap();
        let sh = &g.shapes[0].1;
        assert_eq!((sh.len(), sh.xy.len()), (2, 12));
        assert_eq!(sh.contours_of(1).count(), 2, "the second shape has a hole");
        assert_eq!(sh.fill.as_deref().map(<[_]>::len), Some(2));
        assert_eq!(sh.stroke.as_deref(), Some(&[0, -1][..]));
        assert_eq!(sh.opacity.as_deref(), Some(&[0.5, 1.0][..]));
        assert_eq!(sh.strokes[0].width, Some(0.5));
    }

    #[test]
    fn a_shapes_set_with_a_column_of_the_wrong_length_or_bad_starts_is_refused() {
        let u32_bytes = |v: &[u32]| -> Vec<u8> { v.iter().flat_map(|x| x.to_le_bytes()).collect() };
        let tri = f32_bytes(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        for (starts, opacity) in [(vec![0u32, 1], vec![0.5f32, 1.0]), (vec![0, 2], vec![0.5])] {
            let (columns, payload) = frame(&[
                ("xy", "f32", tri.clone()),
                ("contours", "u32", u32_bytes(&[0, 3])),
                ("starts", "u32", u32_bytes(&starts)),
                ("opacity", "f32", f32_bytes(&opacity)),
            ]);
            let header =
                json!({"sets": [{"kind": "shapes", "name": "s", "count": 1, "columns": columns}]});
            assert!(decode_geometry(&header, &payload).is_err());
        }
    }

    #[test]
    fn a_sprite_column_of_the_wrong_length_is_refused() {
        let (columns, payload) = frame(&[
            ("xy", "f32", f32_bytes(&[1.0, 2.0, 3.0, 4.0])),
            ("sprite", "u32", 3u32.to_le_bytes().to_vec()),
        ]);
        let header =
            json!({"sets": [{"kind": "points", "name": "s", "count": 2, "columns": columns}]});
        assert!(decode_geometry(&header, &payload).is_err());
    }

    #[test]
    fn points_decode_with_their_columns_and_ids() {
        let (columns, payload) = frame(&[
            ("xy", "f32", f32_bytes(&[1.0, 2.0, 3.0, 4.0])),
            (
                "id",
                "u32",
                [0u32, 1].iter().flat_map(|x| x.to_le_bytes()).collect(),
            ),
            ("size", "f32", f32_bytes(&[0.5, 1.5])),
            ("opacity", "f32", f32_bytes(&[0.8, 0.8])),
        ]);
        let header =
            json!({"sets": [{"kind": "points", "name": "specks", "count": 2, "columns": columns}]});
        let g = decode_geometry(&header, &payload).unwrap();
        let (name, p) = &g.points[0];
        assert_eq!(name, "specks");
        assert_eq!(p.xy, [[1.0, 2.0], [3.0, 4.0]]);
        assert_eq!(p.id, [0, 1]);
        assert_eq!(p.size.as_deref(), Some(&[0.5, 1.5][..]));
        assert!(p.angle.is_none() && p.colour.is_none());
    }

    #[test]
    fn lines_decode_with_starts_one_per_line_and_their_strokes() {
        let (columns, payload) = frame(&[
            (
                "xy",
                "f32",
                f32_bytes(&[0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 5.0, 5.0, 6.0, 6.0]),
            ),
            (
                "starts",
                "u32",
                [0u32, 3, 5].iter().flat_map(|x| x.to_le_bytes()).collect(),
            ),
            (
                "stroke",
                "i32",
                [0i32, -1].iter().flat_map(|x| x.to_le_bytes()).collect(),
            ),
            ("width", "f32", f32_bytes(&[0.2, 0.4])),
        ]);
        let header = json!({"sets": [{"kind": "lines", "name": "trails", "count": 2, "columns": columns,
            "strokes": [{"width": null, "dash": [1.0, 0.5], "offset": 0.25, "cap": "round", "join": "bevel"}]}]});
        let g = decode_geometry(&header, &payload).unwrap();
        let l = &g.lines[0].1;
        assert_eq!(l.starts, [0, 3]);
        assert_eq!(l.line(0).len(), 3);
        assert_eq!(l.line(1).len(), 2);
        assert_eq!(l.stroke.as_deref(), Some(&[0, -1][..]));
        let s = &l.strokes[0];
        assert_eq!(s.width, None);
        assert_eq!(s.dash.as_deref(), Some(&[1.0, 0.5][..]));
        assert_eq!((s.offset, s.cap, s.join), (0.25, Cap::Round, Join::Bevel));
    }

    #[test]
    fn lines_without_a_stroke_column_draw_with_their_first_style() {
        let (columns, payload) = frame(&[
            (
                "xy",
                "f32",
                f32_bytes(&[0.0, 0.0, 1.0, 0.0, 5.0, 5.0, 6.0, 6.0]),
            ),
            (
                "starts",
                "u32",
                [0u32, 2, 4].iter().flat_map(|x| x.to_le_bytes()).collect(),
            ),
        ]);
        let header = json!({"sets": [{"kind": "lines", "name": "trails", "count": 2, "columns": columns,
            "strokes": [{"width": null, "dash": [1.0, 1.0], "offset": 0.0, "cap": "round", "join": "miter"}]}]});
        let g = decode_geometry(&header, &payload).unwrap();
        assert_eq!(g.lines[0].1.stroke.as_deref(), Some(&[0, 0][..]));
    }

    #[test]
    fn a_short_or_mistyped_column_is_a_protocol_error_naming_it() {
        let (columns, payload) = frame(&[("xy", "u32", vec![0; 8])]);
        let header = json!({"sets": [{"kind": "points", "name": "p", "columns": columns}]});
        assert!(decode_geometry(&header, &payload)
            .unwrap_err()
            .to_string()
            .contains("xy"));
        let header = json!({"sets": [{"kind": "points", "name": "p",
            "columns": [{"name": "xy", "dtype": "f32", "offset": 0, "bytes": 64}]}]});
        assert!(decode_geometry(&header, &[0; 8]).is_err());
    }

    #[test]
    fn a_failure_reads_as_file_line_and_message() {
        let e = error_of(
            &json!({"ok": false, "code": "script", "error": "NameError: name 'cnt' is not defined",
                    "file": "/doc/scripts/sketch.py", "line": 12}),
            "x.py",
        );
        assert_eq!(
            e.to_string(),
            "sketch.py, line 12: NameError: name 'cnt' is not defined"
        );
        let e = error_of(
            &json!({"code": "timeout", "error": "the script ran longer than 30 s"}),
            "scripts/sketch.py",
        );
        assert_eq!(e.to_string(), "sketch.py: the script ran longer than 30 s");
    }

    #[test]
    fn params_flatten_to_names_and_colours_to_hex() {
        let list = json!([{"name": "count", "number": 500.0}, {"name": "trails", "flag": false},
            {"name": "ink", "colour": [1.0, 0.0, 0.5, 1.0]}, {"name": "kind", "choice": "a"}]);
        assert_eq!(
            flatten_params(&list),
            json!({"count": 500.0, "trails": false, "ink": "#ff0080", "kind": "a"})
        );
    }

    #[test]
    fn a_describe_says_whether_the_file_is_trusted_and_by_which_digest() {
        let bytes = b"print(1)";
        let digest = describe_trust(None, bytes).expect("no check is the CLI: trusted");
        assert_eq!(digest.len(), 64);
        let yes: crate::TrustCheck = std::sync::Arc::new(|_| true);
        let no: crate::TrustCheck = std::sync::Arc::new(|_| false);
        assert_eq!(describe_trust(Some(&yes), bytes), Some(digest.clone()));
        assert_eq!(describe_trust(Some(&no), bytes), None);

        let trusted = describe_request("a.py", Some("mm"), Some(&digest));
        assert_eq!(trusted["trusted"], true);
        assert_eq!(trusted["sha256"], digest.as_str());
        let untrusted = describe_request("a.py", None, None);
        assert_eq!(untrusted["units"], Json::Null);
        assert_eq!(untrusted["trusted"], false);
        assert!(untrusted.get("sha256").is_none());
    }

    #[test]
    fn units_say_how_many_px_a_page_unit_is() {
        let (per, page) = page_in("unit", [2000.0, 1000.0]);
        assert_eq!((per, page), (2000.0, [1.0, 0.5]));
        assert_eq!(page_in("px", [10.0, 20.0]), (1.0, [10.0, 20.0]));
        assert!((page_in("mm", [2480.0, 3508.0]).0 - 11.811).abs() < 1e-3);
    }
}
