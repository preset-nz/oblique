"""The sidecar without onnxruntime (platform-support.md, decision 4).

The Windows freeze leaves onnxruntime out, because AI is Mac-only. The Python is the same on
every platform, so what has to hold is that nothing imports onnxruntime until a model session is
built: the sidecar starts, answers `ping` and `list_ops`, and serves a non-AI request, and a
request that does need a model fails with an error, not a crash.

This runs the real `main.py` in a child process, with the import blocked the way a freeze that
excluded the package behaves (`sys.modules["onnxruntime"] = None` makes `import onnxruntime`
raise `ImportError`), and talks to it in frames over its pipes.
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

from protocol import read_frame, write_frame

SIDECAR = Path(__file__).resolve().parent.parent

# Blocks onnxruntime, then runs main.py as `python main.py` would.
LAUNCH = (
    "import runpy, sys\n"
    "sys.modules['onnxruntime'] = None\n"
    "runpy.run_path('main.py', run_name='__main__')\n"
)


def serve(requests: list[tuple[dict, bytes]]) -> list[tuple[dict, bytes]]:
    """Send `requests` to a sidecar that cannot import onnxruntime and return its replies."""
    child = subprocess.Popen(
        [sys.executable, "-c", LAUNCH],
        cwd=SIDECAR,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    assert child.stdin is not None and child.stdout is not None
    for header, payload in requests:
        write_frame(child.stdin, header, payload)
    child.stdin.close()
    replies = [read_frame(child.stdout) for _ in requests]
    child.stdout.close()
    stderr = child.stderr.read().decode() if child.stderr else ""
    assert child.wait(timeout=30) == 0, stderr
    return replies


def test_the_block_really_stops_onnxruntime_importing():
    # Guards the test itself: with the block in place the import must fail, or the tests below
    # would pass on a machine that has onnxruntime and prove nothing.
    probe = subprocess.run(
        [
            sys.executable,
            "-c",
            "import sys; sys.modules['onnxruntime'] = None; import onnxruntime",
        ],
        capture_output=True,
        check=False,
    )
    assert probe.returncode != 0
    assert b"onnxruntime" in probe.stderr


def test_it_serves_non_ai_requests_without_onnxruntime():
    echo = bytes(range(256))
    replies = serve(
        [
            ({"id": "1", "op": "ping"}, b""),
            ({"id": "2", "op": "list_ops"}, b""),
            ({"id": "3", "op": "debug_echo"}, echo),
            # The magic wand is NumPy only and stays on every platform: no mask, so it says so
            # itself rather than failing to import.
            ({"id": "4", "op": "select_colour"}, b""),
        ]
    )
    (ping, _), (list_ops, _), (echoed, echo_back), (colour, _) = replies

    assert ping["ok"] is True and ping["id"] == "1"
    assert list_ops["ok"] is True
    names = [o["name"] for o in list_ops["ops"]]
    assert "debug_echo" in names
    assert "gaussian_blur" in names  # the real ops are all there, not only the test one
    assert echoed["ok"] is True and echo_back == echo
    assert colour["id"] == "4"
    assert "onnxruntime" not in colour.get("error", "")


def test_a_request_that_needs_a_model_fails_with_an_error_not_a_crash(tmp_path):
    model_dir = tmp_path / "depth_anything_v2_small"
    model_dir.mkdir()
    (model_dir / "manifest.json").write_text(
        "{}"
    )  # "installed": app-kit writes it last
    replies = serve(
        [
            (
                {
                    "id": "d",
                    "op": "depth",
                    "width": 2,
                    "height": 2,
                    "model_dir": str(model_dir),
                },
                bytes(16),
            ),
            # The loop is still alive after the failure.
            ({"id": "p", "op": "ping"}, b""),
        ]
    )
    (depth, _), (ping, _) = replies

    assert depth["id"] == "d" and depth["ok"] is False
    assert "onnxruntime" in depth["error"]
    assert ping["ok"] is True
