"""The script worker: a separate process that imports a script, describes or runs it, and encodes
the geometry. One request at a time over the sidecar's frame protocol on stdin and stdout; the
relay (`relay.py`) owns it and kills it on a newer run, a timeout or exit."""

from __future__ import annotations

import collections
import hashlib
import importlib.util
import itertools
import os
import random
import sys
import traceback

import numpy as np
from protocol import read_frame, stdin_buffer, stdout_buffer, write_frame

from . import static_describe

LOG_LINES = 200
_counter = itertools.count()


class _LogWriter:
    """What `print` writes to: the run's log, never the frame stream."""

    def __init__(self, sink):
        self._sink = sink
        self._partial = ""

    def write(self, s):
        self._partial += s
        *lines, self._partial = self._partial.split("\n")
        for line in lines:
            self._sink(line)
        return len(s)

    def flush(self):
        if self._partial:
            self._sink(self._partial)
            self._partial = ""

    def isatty(self):
        return False


def _under(path, folder):
    path = os.path.realpath(path)
    return path == folder or path.startswith(folder + os.sep)


def load(file):
    """Imports `file` as fresh code: every module under its folder is dropped first, so an edited
    sibling is seen. Returns the module, its folder and the sibling files it brought in."""
    file = os.path.realpath(file)
    folder = os.path.dirname(file)
    for name, mod in list(sys.modules.items()):
        f = getattr(mod, "__file__", None)
        if f and name != "__main__" and _under(f, folder):
            del sys.modules[name]
    importlib.invalidate_caches()
    if folder in sys.path:
        sys.path.remove(folder)
    sys.path.insert(0, folder)
    name = f"_oblique_script_{next(_counter)}"
    spec = importlib.util.spec_from_file_location(name, file)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    imports = sorted(
        os.path.realpath(m.__file__)
        for n, m in sys.modules.items()
        if n != name and getattr(m, "__file__", None) and _under(m.__file__, folder)
    )
    return module, folder, [i for i in imports if i != file]


def sketch_class(module):
    from oblique_sketch import ScriptError, Sketch
    from oblique_sketch.sketch import RESERVED, check_one_of_each

    found = [
        c
        for c in vars(module).values()
        if isinstance(c, type)
        and issubclass(c, Sketch)
        and c is not Sketch
        and c.__module__ == module.__name__
    ]
    if not found:
        raise ScriptError(static_describe.NO_SKETCH)
    if len(found) > 1:
        raise ScriptError(static_describe.many_sketches(c.__name__ for c in found))
    cls = found[0]
    for name in cls.declared():
        if name in RESERVED:
            raise ScriptError(static_describe.reserved(name))
    check_one_of_each(cls.declared().values())
    return cls


def where(exc, file, folder):
    """The last traceback frame in the script or one of its siblings: its file and line."""
    if isinstance(exc, SyntaxError) and exc.filename and _under(exc.filename, folder):
        return os.path.realpath(exc.filename), exc.lineno
    best = (os.path.realpath(file), None)
    for fs in traceback.extract_tb(exc.__traceback__):
        if _under(fs.filename, folder) and "oblique_sketch" not in fs.filename:
            best = (os.path.realpath(fs.filename), fs.lineno)
    return best


def sentence(exc):
    from oblique_sketch import ScriptError

    if isinstance(exc, ScriptError):
        return str(exc)
    if isinstance(exc, SyntaxError):
        return f"SyntaxError: {exc.msg}"
    return f"{type(exc).__name__}: {exc}"


def may_import(header, file):
    """Whether a describe may execute the file: only when Rust says the script is trusted (a
    request without the flag is not) and, when it sent the digest it checked, the file still
    has it. A file edited since falls back to the static read."""
    if header.get("trusted") is not True:
        return False
    want = header.get("sha256")
    if want is None:
        return True
    try:
        with open(file, "rb") as f:
            return hashlib.sha256(f.read()).hexdigest() == want
    except OSError:
        return False


def controls_of(params, units):
    """What the run reply says was declared, for Rust to draw with: the units the run used, and
    each drawing control's declared default, or None where there is none."""
    from oblique_sketch.sketch import control

    ink = control(params, "ink")
    width = control(params, "line_width")
    palette = control(params, "palette")
    return {
        "units": units,
        "ink": list(ink.default) if ink else None,
        "line_width": width.default if width else None,
        "palette": [[at, list(rgb)] for at, rgb in palette.default]
        if palette
        else None,
        "sprites": control(params, "sprites") is not None,
    }


def handle(header, log_lines):
    op = header.get("op")
    file = header["file"]
    units = header.get("units")  # what the layer has stored, or None
    folder = os.path.dirname(os.path.realpath(file))
    out = {"id": header.get("id")}
    try:
        if op == "script.describe" and not may_import(header, file):
            return {**out, "ok": True, **static_describe.read(file, units)}, b""
        module, folder, imports = load(file)
        cls = sketch_class(module)
        from oblique_sketch.sketch import Page, control, units_of

        declared = list(cls.declared().values())
        units = units_of(declared, units)
        if op == "script.describe":
            params = [p.spec(units) for p in declared]
            return {
                **out,
                "ok": True,
                "class": cls.__name__,
                "description": (cls.__doc__ or "").strip(),
                "params": params,
                "imports": imports,
            }, b""
        from oblique_sketch.data import as_geometry

        from . import wire

        seeded = control(declared, "seed")
        stored = header.get("seed")
        seed = int(seeded.default if stored is None else stored) if seeded else 0
        random.seed(seed)
        np.random.seed(seed % 2**32)
        view = header["pages"][units]
        w, h = view["page"]
        sketch = cls(
            Page(w, h, units, view["px_per_unit"]), seed, header.get("params", {})
        )
        geometry = as_geometry(sketch.generate())
        sets, payload = wire.encode(geometry)
        log = [*log_lines, *sketch.log.lines][-LOG_LINES:]
        return {
            **out,
            "ok": True,
            "sets": sets,
            "log": [list(x) for x in log],
            "warnings": sketch.log.warnings,
            "imports": imports,
            "controls": controls_of(declared, units),
        }, payload
    except Exception as exc:  # noqa: BLE001 - a script's mistake is the layer's error, not a crash
        f, line = where(exc, file, folder)
        if op == "script.describe":
            err = {"message": sentence(exc), "file": f}
            if line:
                err["line"] = line
            return {
                **out,
                "ok": True,
                "class": None,
                "description": "",
                "params": [],
                "imports": [],
                "error": err,
            }, b""
        reply = {
            **out,
            "ok": False,
            "code": "script",
            "error": sentence(exc),
            "file": f,
            "log": [list(x) for x in log_lines][-LOG_LINES:],
        }
        if line:
            reply["line"] = line
        return reply, b""


def main():
    sys.dont_write_bytecode = True
    stdin, frames = stdin_buffer(), stdout_buffer()
    printed: collections.deque = collections.deque(maxlen=LOG_LINES)
    sys.stdout = sys.stderr = _LogWriter(lambda line: printed.append(("info", line)))
    while True:
        try:
            header, _ = read_frame(stdin)
        except EOFError:
            break
        printed.clear()
        reply, payload = handle(header, list(printed))
        # `print` output arrives while `handle` runs, so it is read after
        if "log" in reply:
            reply["log"] = ([["info", t] for _, t in printed] + reply["log"])[
                -LOG_LINES:
            ]
        write_frame(frames, reply, payload)
