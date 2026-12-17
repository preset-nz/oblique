"""The script worker: a separate process that imports a script, describes or runs it, and encodes
the geometry. One request at a time over the sidecar's frame protocol on stdin and stdout; the
relay (`relay.py`) owns it and kills it on a newer run, a timeout or exit."""

from __future__ import annotations

import collections
import importlib.util
import itertools
import os
import random
import sys
import traceback

import numpy as np
from protocol import read_frame, stdin_buffer, stdout_buffer, write_frame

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
    from oblique_sketch.sketch import RESERVED

    found = [
        c
        for c in vars(module).values()
        if isinstance(c, type)
        and issubclass(c, Sketch)
        and c is not Sketch
        and c.__module__ == module.__name__
    ]
    if not found:
        raise ScriptError(
            "this file defines no Sketch subclass: add one class that subclasses Sketch."
        )
    if len(found) > 1:
        names = ", ".join(c.__name__ for c in found)
        raise ScriptError(
            f"this file defines more than one Sketch subclass ({names}): keep one."
        )
    cls = found[0]
    for name in cls.declared():
        if name in RESERVED:
            raise ScriptError(f"{name!r} is reserved by Sketch: rename the param.")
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


def handle(header, log_lines):
    op = header.get("op")
    file = header["file"]
    units = header.get("units", "mm")
    folder = os.path.dirname(os.path.realpath(file))
    out = {"id": header.get("id")}
    try:
        module, folder, imports = load(file)
        cls = sketch_class(module)
        if op == "script.describe":
            params = [p.spec(units) for p in cls.declared().values()]
            return {
                **out,
                "ok": True,
                "class": cls.__name__,
                "description": (cls.__doc__ or "").strip(),
                "params": params,
                "imports": imports,
            }, b""
        from oblique_sketch.data import as_geometry
        from oblique_sketch.sketch import Page

        from . import wire

        seed = int(header.get("seed", 0))
        random.seed(seed)
        np.random.seed(seed % 2**32)
        w, h = header["page"]
        sketch = cls(Page(w, h, units), seed, header.get("params", {}))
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
