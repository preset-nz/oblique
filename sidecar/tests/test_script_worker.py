"""Describe and run through a real worker process, via the relay."""

import json
import threading
import time
from pathlib import Path

import pytest
from main import dispatch
from protocol import write_frame
from script.relay import Relay

STARTER = Path(__file__).resolve().parent.parent / "script" / "starter.py"


class Harness:
    def __init__(self):
        self.replies: dict[str, tuple[dict, bytes]] = {}
        self.cond = threading.Condition()
        self.relay = Relay(self._reply)
        self._n = 0

    def _reply(self, header, payload):
        with self.cond:
            self.replies[header["id"]] = (header, payload)
            self.cond.notify_all()

    def send(self, op, **fields):
        self._n += 1
        rid = f"r{self._n}"
        self.relay.submit({"op": op, "id": rid, **fields}, b"")
        return rid

    def wait(self, rid, timeout=60):
        with self.cond:
            assert self.cond.wait_for(lambda: rid in self.replies, timeout), (
                f"no reply to {rid}"
            )
            return self.replies[rid]

    def ask(self, op, **fields):
        return self.wait(self.send(op, **fields))

    def run(self, file, layer="L", params=None, seed=1, timeout_s=30):
        return self.ask(
            "script.run", file=str(file), layer=layer, params=params or {}, seed=seed, units="mm",
            page=[100, 100], px_per_unit=11.8, timeout_s=timeout_s,
        )  # fmt: skip


@pytest.fixture
def h():
    harness = Harness()
    yield harness
    harness.relay.close()


def script(tmp_path, body, name="sketch.py"):
    f = tmp_path / name
    f.write_text(
        "from oblique_sketch import Sketch, param, Points, Lines, Geometry, np\n" + body
    )
    return f


def test_the_starter_describes_and_runs(h, tmp_path):
    f = tmp_path / "sketch.py"
    f.write_text(STARTER.read_text())
    d, _ = h.ask("script.describe", file=str(f), units="mm", timeout_s=30)
    assert d["ok"] and d["class"] == "Swirl" and "error" not in d
    assert [p["name"] for p in d["params"]][:3] == ["count", "steps", "eddy"]
    assert d["description"].startswith("Specks blown round")
    r, payload = h.run(f, params={"count": 200, "steps": 10})
    assert r["ok"], r
    assert [s["name"] for s in r["sets"]] == ["specks", "trails"]
    assert r["sets"][0]["count"] == 200 and len(payload) > 0
    assert r["log"][-1] == ["info", "200 specks, 10 steps"]


def test_two_fresh_workers_give_identical_bytes(tmp_path):
    f = tmp_path / "sketch.py"
    f.write_text(STARTER.read_text())
    out = []
    for _ in range(2):
        h = Harness()
        try:
            r, payload = h.run(f, params={"count": 300, "steps": 20}, seed=9)
            assert r["ok"], r
            out.append((json.dumps(r["sets"]), payload))
        finally:
            h.relay.close()
    assert out[0] == out[1]
    # and a warm worker agrees with a fresh one
    h = Harness()
    try:
        h.run(f, params={"count": 10, "steps": 2}, seed=3)
        r, payload = h.run(f, params={"count": 300, "steps": 20}, seed=9)
        assert (json.dumps(r["sets"]), payload) == out[0]
    finally:
        h.relay.close()


def test_a_changed_count_leaves_the_wind_streams_phases_as_they_were(h, tmp_path):
    f = script(
        tmp_path,
        """
class S(Sketch):
    n = param.int(5)
    def generate(self):
        phase = self.rng.child("wind").uniform(0, 1, (3, 2))
        out = Points(self.rng.child("start").uniform(0, 1, (self.n, 2)))
        out["p"] = np.tile(phase.ravel()[:1], self.n)
        self.log.info(repr(phase.tolist()))
        return out
""",
    )
    a, _ = h.run(f, params={"n": 5})
    b, _ = h.run(f, params={"n": 50})
    assert a["log"][-1] == b["log"][-1]


def test_random_and_numpy_random_are_reseeded_and_print_goes_to_the_log(h, tmp_path):
    f = script(
        tmp_path,
        """
import random
class S(Sketch):
    def generate(self):
        print("hello from print")
        self.log.info(f"{random.random():.6f} {np.random.random():.6f}")
        return Points([[0, 0]])
""",
    )
    a, _ = h.run(f, seed=4)
    b, _ = h.run(f, seed=4)
    c, _ = h.run(f, seed=5)
    assert a["ok"], a
    assert ["info", "hello from print"] in a[
        "log"
    ]  # and the frame stream is intact: we parsed a reply
    assert a["log"] == b["log"] != c["log"]


def test_a_name_error_reports_the_scripts_line(h, tmp_path):
    f = script(
        tmp_path,
        "class S(Sketch):\n    def generate(self):\n        return Points([[cnt, 0]])\n",
    )
    r, _ = h.run(f)
    assert not r["ok"] and r["code"] == "script"
    assert r["error"] == "NameError: name 'cnt' is not defined"
    assert r["line"] == 4 and r["file"] == str(f.resolve())


def test_an_error_in_a_sibling_file_reports_that_file(h, tmp_path):
    (tmp_path / "base.py").write_text("def boom():\n    return missing\n")
    f = script(
        tmp_path,
        "from base import boom\nclass S(Sketch):\n    def generate(self):\n        boom()\n",
    )
    r, _ = h.run(f)
    assert (
        not r["ok"]
        and r["file"] == str((tmp_path / "base.py").resolve())
        and r["line"] == 2
    )


def test_log_error_reports_its_sentence_with_no_type(h, tmp_path):
    f = script(
        tmp_path,
        "class S(Sketch):\n    def generate(self):\n        self.log.error('too few walkers')\n",
    )
    r, _ = h.run(f)
    assert not r["ok"] and r["error"] == "too few walkers" and r["line"] == 4


def test_describe_reports_declaration_errors_ok_with_an_error(h, tmp_path):
    two = script(
        tmp_path, "class A(Sketch):\n    pass\nclass B(Sketch):\n    pass\n", "two.py"
    )
    d, _ = h.ask("script.describe", file=str(two), units="mm", timeout_s=30)
    assert d["ok"] and "more than one Sketch subclass (A, B)" in d["error"]["message"]
    none = script(tmp_path, "x = 1\n", "none.py")
    d, _ = h.ask("script.describe", file=str(none), units="mm", timeout_s=30)
    assert "no Sketch subclass" in d["error"]["message"]
    res = script(tmp_path, "class S(Sketch):\n    rng = param.int(1)\n", "res.py")
    d, _ = h.ask("script.describe", file=str(res), units="mm", timeout_s=30)
    assert "'rng' is reserved" in d["error"]["message"]
    pt = script(
        tmp_path, "class S(Sketch):\n    p = param.point((0.5, 0.5))\n", "pt.py"
    )
    d, _ = h.ask("script.describe", file=str(pt), units="mm", timeout_s=30)
    assert (
        "param.point comes with handles" in d["error"]["message"]
        and d["error"]["line"] == 3
    )
    imp = script(
        tmp_path,
        "from oblique_sketch import Shapes\nclass S(Sketch):\n    pass\n",
        "imp.py",
    )
    d, _ = h.ask("script.describe", file=str(imp), units="mm", timeout_s=30)
    assert "ImportError: cannot import name 'Shapes'" in d["error"]["message"]


def test_a_script_that_never_ends_is_killed_at_the_timeout(h, tmp_path):
    f = script(
        tmp_path,
        "class S(Sketch):\n    def generate(self):\n        while True:\n            pass\n",
    )
    started = time.monotonic()
    r, _ = h.run(f, timeout_s=1)
    assert (
        not r["ok"]
        and r["code"] == "timeout"
        and r["error"] == "the script ran longer than 1 s"
    )
    assert time.monotonic() - started < 30
    # and the next run starts a fresh worker
    ok = script(
        tmp_path,
        "class S(Sketch):\n    def generate(self):\n        return Points([[0, 0]])\n",
        "ok.py",
    )
    assert h.run(ok)[0]["ok"]


def test_a_second_run_for_a_layer_supersedes_the_first_and_another_layer_waits(
    h, tmp_path
):
    slow = script(
        tmp_path,
        "import time\nclass S(Sketch):\n    def generate(self):\n        time.sleep(30)\n        return Points([[0, 0]])\n",
        "slow.py",
    )
    fast = script(
        tmp_path,
        "class S(Sketch):\n    def generate(self):\n        return Points([[0, 0]])\n",
        "fast.py",
    )
    first = h.send(
        "script.run",
        file=str(slow),
        layer="A",
        params={},
        seed=0,
        units="mm",
        page=[1, 1],
        px_per_unit=1,
        timeout_s=60,
    )
    time.sleep(1.5)  # let the worker get into the sleep
    other = h.send(
        "script.run",
        file=str(fast),
        layer="B",
        params={},
        seed=0,
        units="mm",
        page=[1, 1],
        px_per_unit=1,
        timeout_s=60,
    )
    newer = h.send(
        "script.run",
        file=str(fast),
        layer="A",
        params={},
        seed=0,
        units="mm",
        page=[1, 1],
        px_per_unit=1,
        timeout_s=60,
    )
    old, _ = h.wait(first)
    assert not old["ok"] and old["code"] == "superseded"
    assert h.wait(other)[0]["ok"] and h.wait(newer)[0]["ok"]


def test_an_edited_sibling_module_is_reimported(h, tmp_path):
    base = tmp_path / "base.py"
    base.write_text("N = 3\n")
    f = script(
        tmp_path,
        "from base import N\nclass S(Sketch):\n    def generate(self):\n        return Points(np.zeros((N, 2)))\n",
    )
    assert h.run(f)[0]["sets"][0]["count"] == 3
    time.sleep(0.01)
    base.write_text("N = 7  # edited\n")
    r, _ = h.run(f)
    assert r["sets"][0]["count"] == 7 and r["imports"] == [str(base.resolve())]


def test_the_op_loop_stays_responsive_while_a_script_sleeps(tmp_path):
    f = script(
        tmp_path,
        "import time\nclass S(Sketch):\n    def generate(self):\n        time.sleep(2)\n        return Points([[0, 0]])\n",
    )
    got: dict = {}
    done = threading.Event()

    def reply(h, p):
        got[h["id"]] = h
        done.set()

    import main

    main._relay = Relay(reply)
    try:
        assert dispatch({"id": "s", "op": "script.run", "file": str(f), "layer": "L", "params": {}, "seed": 0,
                         "units": "mm", "page": [1, 1], "px_per_unit": 1, "timeout_s": 30}, b"") is None  # fmt: skip
        time.sleep(1.0)
        t = time.monotonic()
        header, _ = dispatch({"id": "p", "op": "ping"}, b"")
        assert header["ok"] and time.monotonic() - t < 0.1
        assert done.wait(60) and got["s"]["ok"]
    finally:
        main._relay.close()
        main._relay = None


def test_frames_reach_stdout_whole_from_two_threads(tmp_path):
    import io

    buf = io.BytesIO()
    threads = [
        threading.Thread(
            target=lambda i=i: [
                write_frame(buf, {"id": i}, b"x" * 1000) for _ in range(50)
            ]
        )
        for i in range(4)
    ]
    [t.start() for t in threads]
    [t.join() for t in threads]
    from protocol import read_frame

    buf.seek(0)
    for _ in range(200):
        _header, payload = read_frame(buf)
        assert payload == b"x" * 1000


SPRITES = (
    Path(__file__).resolve().parents[2]
    / "crates"
    / "oblique-cook"
    / "tests"
    / "fixtures"
    / "script"
    / "sprites.py"
)


def test_the_sprites_fixture_describes_and_runs(h, tmp_path):
    f = tmp_path / "sprites.py"
    f.write_text(SPRITES.read_text())
    d, _ = h.ask("script.describe", file=str(f), units="px", timeout_s=30)
    assert d["ok"] and d["class"] == "Specks" and "error" not in d
    r, payload = h.run(f)
    assert r["ok"], r
    (specks,) = r["sets"]
    names = [c["name"] for c in specks["columns"]]
    assert specks["count"] == 600
    assert {"xy", "size", "sprite", "value", "angle", "opacity"} <= set(names)
    sprite = next(c for c in specks["columns"] if c["name"] == "sprite")
    assert sprite["dtype"] == "u32" and sprite["shape"] == [600]
    _r2, payload2 = h.run(f)
    assert payload == payload2, "the same request gives identical frames"
