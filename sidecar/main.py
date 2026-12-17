"""Oblique Python ops sidecar — long-lived framed-stdio loop.

Spawned and supervised by the Tauri app (see src-tauri/src/sidecar.rs).
Reads one frame at a time from stdin, dispatches on `header["op"]`, and
writes a response frame with the matching `id`. Never crashes on a bad
request: unknown ops and handler exceptions both produce `ok: false`
responses and the loop keeps serving.
"""

from __future__ import annotations

import sys
import traceback
from typing import Any

from handlers.cook import handle_cook
from handlers.depth import handle_depth
from handlers.segment import handle_segment
from handlers.select_colour import handle_select_colour
from ops import OPS, categories_to_list
from protocol import read_frame, stdin_buffer, stdout_buffer, write_frame

VERSION = "0.1.0"


def handle_ping(header: dict[str, Any], payload: bytes) -> tuple[dict[str, Any], bytes]:
    return {"id": header["id"], "ok": True, "version": VERSION}, b""


def handle_list_ops(
    header: dict[str, Any], payload: bytes
) -> tuple[dict[str, Any], bytes]:
    ops = [op.to_dict() for op in OPS.values()]
    return {
        "id": header["id"],
        "ok": True,
        "ops": ops,
        "categories": categories_to_list(),
    }, b""


_relay = None


def relay():
    """The script relay, made on the first script request. Its replies go out of order from its
    own thread (`protocol.write_frame` takes a lock for it)."""
    global _relay
    if _relay is None:
        from script.relay import Relay

        _relay = Relay(lambda h, p: write_frame(stdout_buffer(), h, p))
    return _relay


def dispatch(
    header: dict[str, Any], payload: bytes
) -> tuple[dict[str, Any], bytes] | None:
    """The answer, or `None` for a request the relay answers later."""
    op_name = header.get("op")

    if op_name in ("script.describe", "script.run"):
        relay().submit(header, payload)
        return None

    if op_name == "ping":
        return handle_ping(header, payload)
    if op_name == "list_ops":
        return handle_list_ops(header, payload)
    if op_name == "cook":
        return handle_cook(header, payload)
    if op_name == "segment":
        return handle_segment(header, payload)
    if op_name == "depth":
        return handle_depth(header, payload)
    if op_name == "select_colour":
        return handle_select_colour(header, payload)

    op = OPS.get(op_name)
    if op is None:
        return {
            "id": header.get("id"),
            "ok": False,
            "error": f"unknown op '{op_name}'",
        }, b""

    try:
        result = op.fn(payload, header.get("params", {}))
    except Exception:  # noqa: BLE001 - per-request guard, must never crash the loop
        last_line = traceback.format_exc().strip().splitlines()[-1]
        return {"id": header.get("id"), "ok": False, "error": last_line}, b""

    return {"id": header["id"], "ok": True}, result


def main() -> None:
    stdin = stdin_buffer()
    stdout = stdout_buffer()

    while True:
        try:
            header, payload = read_frame(stdin)
        except EOFError:
            break

        try:
            response = dispatch(header, payload)
        except Exception:  # noqa: BLE001 - per-request guard, must never crash the loop
            last_line = traceback.format_exc().strip().splitlines()[-1]
            response = ({"id": header.get("id"), "ok": False, "error": last_line}, b"")

        if response is None:
            continue
        write_frame(stdout, *response)


if __name__ == "__main__":
    if "--script-worker" in sys.argv:
        from script.worker import main as worker_main

        worker_main()
        sys.exit(0)
    try:
        main()
    except BrokenPipeError:
        sys.exit(0)
