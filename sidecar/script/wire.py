"""The geometry frame: sets of columns as a JSON-able header entry each, plus one payload of the
columns' little-endian bytes back to back. The Rust reader is `crates/oblique-cook/src/script.rs`."""

from __future__ import annotations

import numpy as np
from oblique_sketch import ScriptError

_DTYPES = {"f32": "<f4", "u32": "<u4", "i32": "<i4", "u8": "u1"}


class _Packer:
    def __init__(self):
        self.columns: list[dict] = []
        self.chunks: list[bytes] = []
        self.size = 0

    def add(self, name, dtype, arr, shape, who):
        try:
            a = np.ascontiguousarray(
                np.asarray(arr).astype(_DTYPES[dtype]).reshape(shape)
            )
        except (ValueError, TypeError) as e:
            raise ScriptError(
                f"{who}: column {name!r} can't be sent as {dtype}: {e}"
            ) from e
        raw = a.tobytes()
        self.columns.append(
            {
                "name": name,
                "dtype": dtype,
                "shape": list(shape),
                "offset": self.size,
                "bytes": len(raw),
            }
        )
        self.chunks.append(raw)
        self.size += len(raw)


def _check(who, name, arr, n, width=None):
    a = np.asarray(arr)
    ok = a.shape == (n,) if width is None else a.shape == (n, width)
    if not ok:
        want = f"{n}" if width is None else f"{n} x {width}"
        raise ScriptError(
            f"{who}: column {name!r} has shape {a.shape}, expected {want}."
        )


def _whole_numbers(who, arr):
    """A `sprite` column: whole numbers from 0, as the sprite set is numbered."""
    a = np.asarray(arr)
    if a.dtype.kind not in "iub":
        f = a.astype(float)
        if not np.all(np.isfinite(f)) or not np.all(f == np.floor(f)):
            raise ScriptError(f"{who}: column 'sprite' must be whole numbers from 0.")
        a = f
    if np.any(a < 0):
        raise ScriptError(f"{who}: column 'sprite' must be whole numbers from 0.")
    return a


def _stroke(s) -> dict:
    return {
        "width": None if s.width is None else float(s.width),
        "dash": None if s.dash is None else [float(x) for x in s.dash],
        "offset": float(s.offset),
        "cap": s.cap,
        "join": s.join,
    }


def encode(geometry) -> tuple[list[dict], bytes]:
    """Shapes, then lines, then points is the draw order; each kind keeps the order it was added in."""
    sets: list[dict] = []
    packer_all = b""
    for name, sh in geometry.shapes.items():
        who = f"shapes {name!r}"
        n = len(sh)
        pk = _Packer()
        pk.add("xy", "f32", sh.xy, (len(sh.xy), 2), who)
        pk.add("contours", "u32", sh.contours, (len(sh.contours),), who)
        pk.add("starts", "u32", sh.starts, (n + 1,), who)
        for col in ("fill_opacity", "opacity"):
            if col in sh.attrs:
                _check(who, col, sh.attrs[col], n)
                pk.add(col, "f32", sh.attrs[col], (n,), who)
        for col in ("fill", "stroke_colour"):
            if col in sh.attrs:
                _check(who, col, sh.attrs[col], n, 3)
                pk.add(col, "f32", sh.attrs[col], (n, 3), who)
        _check(who, "stroke", sh.attrs["stroke"], n)
        pk.add("stroke", "i32", sh.attrs["stroke"], (n,), who)
        sets.append(
            {
                "kind": "shapes",
                "name": name,
                "count": n,
                "columns": pk.columns,
                "strokes": [_stroke(s) for s in sh.strokes],
                "_at": len(packer_all),
            }
        )
        packer_all += b"".join(pk.chunks)
    for name, p in geometry.points.items():
        who = f"points {name!r}"
        n = len(p)
        pk = _Packer()
        pk.add("xy", "f32", p.xy, (n, 2), who)
        pk.add("id", "u32", p.cols["id"], (n,), who)
        for col in ("size", "opacity"):
            if col in p.cols:
                _check(who, col, p.cols[col], n)
                pk.add(col, "f32", p.cols[col], (n,), who)
        if "angle" in p.cols:  # the API's degrees, the drawing's radians
            _check(who, "angle", p.cols["angle"], n)
            pk.add("angle", "f32", np.radians(p.cols["angle"].astype(float)), (n,), who)
        if "colour" in p.cols:
            _check(who, "colour", p.cols["colour"], n, 3)
            pk.add("colour", "f32", p.cols["colour"], (n, 3), who)
        if "value" in p.cols:  # 0 to 1; Rust clamps what is past it
            _check(who, "value", p.cols["value"], n)
            pk.add("value", "f32", p.cols["value"], (n,), who)
        if "sprite" in p.cols:
            _check(who, "sprite", p.cols["sprite"], n)
            pk.add("sprite", "u32", _whole_numbers(who, p.cols["sprite"]), (n,), who)
        sets.append(
            {
                "kind": "points",
                "name": name,
                "count": n,
                "columns": pk.columns,
                "_at": len(packer_all),
            }
        )
        packer_all += b"".join(pk.chunks)
    for name, ln in geometry.lines.items():
        who = f"lines {name!r}"
        n = len(ln)
        pk = _Packer()
        pk.add("xy", "f32", ln.xy, (len(ln.xy), 2), who)
        pk.add("starts", "u32", ln.starts, (n + 1,), who)
        for col in ("width", "opacity"):
            if col in ln.attrs:
                _check(who, col, ln.attrs[col], n)
                pk.add(col, "f32", ln.attrs[col], (n,), who)
        if "colour" in ln.attrs:
            _check(who, "colour", ln.attrs["colour"], n, 3)
            pk.add("colour", "f32", ln.attrs["colour"], (n, 3), who)
        if "stroke" in ln.attrs:
            _check(who, "stroke", ln.attrs["stroke"], n)
            pk.add("stroke", "i32", ln.attrs["stroke"], (n,), who)
        sets.append(
            {
                "kind": "lines",
                "name": name,
                "count": n,
                "columns": pk.columns,
                "strokes": [_stroke(s) for s in ln.strokes],
                "_at": len(packer_all),
            }
        )
        packer_all += b"".join(pk.chunks)
    # offsets are into the one payload
    for s in sets:
        base = s.pop("_at")
        for c in s["columns"]:
            c["offset"] += base
    return sets, packer_all
