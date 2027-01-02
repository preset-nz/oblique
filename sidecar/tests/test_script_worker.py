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

# a 100 x 100 mm page, as Rust sends it in each of the units a script can work in
PAGES = {
    "mm": {"page": [100, 100], "px_per_unit": 11.8},
    "px": {"page": [1180, 1180], "px_per_unit": 1},
    "unit": {"page": [1, 1], "px_per_unit": 1180},
}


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

    def run(self, file, layer="L", params=None, seed=1, timeout_s=30, units="mm"):
        return self.ask(
            "script.run", file=str(file), layer=layer, params=params or {}, seed=seed,
            units=units, pages=PAGES, timeout_s=timeout_s,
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
    d, _ = h.ask("script.describe", file=str(f), units="mm", timeout_s=30, trusted=True)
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
    seed = param.seed()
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
    d, _ = h.ask(
        "script.describe", file=str(two), units="mm", timeout_s=30, trusted=True
    )
    assert d["ok"] and "more than one Sketch subclass (A, B)" in d["error"]["message"]
    none = script(tmp_path, "x = 1\n", "none.py")
    d, _ = h.ask(
        "script.describe", file=str(none), units="mm", timeout_s=30, trusted=True
    )
    assert "no Sketch subclass" in d["error"]["message"]
    res = script(tmp_path, "class S(Sketch):\n    rng = param.int(1)\n", "res.py")
    d, _ = h.ask(
        "script.describe", file=str(res), units="mm", timeout_s=30, trusted=True
    )
    assert "'rng' is reserved" in d["error"]["message"]
    pt = script(
        tmp_path, "class S(Sketch):\n    p = param.point((0.5, 0.5))\n", "pt.py"
    )
    d, _ = h.ask(
        "script.describe", file=str(pt), units="mm", timeout_s=30, trusted=True
    )
    assert (
        "param.point comes with handles" in d["error"]["message"]
        and d["error"]["line"] == 3
    )
    imp = script(
        tmp_path,
        "from oblique_sketch import Field\nclass S(Sketch):\n    pass\n",
        "imp.py",
    )
    d, _ = h.ask(
        "script.describe", file=str(imp), units="mm", timeout_s=30, trusted=True
    )
    assert "ImportError: cannot import name 'Field'" in d["error"]["message"]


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
        pages=PAGES,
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
        pages=PAGES,
        timeout_s=60,
    )
    newer = h.send(
        "script.run",
        file=str(fast),
        layer="A",
        params={},
        seed=0,
        units="mm",
        pages=PAGES,
        timeout_s=60,
    )
    old, _ = h.wait(first)
    assert not old["ok"] and old["code"] == "superseded"
    assert h.wait(other)[0]["ok"] and h.wait(newer)[0]["ok"]


def run_request(rid, file):
    return {
        "op": "script.run", "id": rid, "layer": "A", "file": str(file), "params": {},
        "seed": 0, "units": "mm", "pages": PAGES, "timeout_s": 60,
    }  # fmt: skip


# The cook loop sends a layer's next level as soon as it reads an answer, which can be before
# the relay thread has moved on. The next two send it from the relay thread itself, so that it
# is that early every time: a run that has answered is not one to kill the worker for.
def test_a_run_sent_as_the_last_one_answers_does_not_kill_the_worker(tmp_path):
    f = script(
        tmp_path,
        "class S(Sketch):\n    def generate(self):\n        return Points([[cnt, 0]])\n",
    )
    errors, done = [], threading.Event()

    def reply(header, payload):
        errors.append(header["error"])
        if len(errors) == 1:
            relay.submit(run_request("second", f), b"")
        else:
            done.set()

    relay = Relay(reply)
    try:
        relay.submit(run_request("first", f), b"")
        assert done.wait(60)
    finally:
        relay.close()
    assert errors == ["NameError: name 'cnt' is not defined"] * 2


def test_a_newer_run_that_arrives_after_the_answer_gets_a_live_worker(h, tmp_path):
    f = script(
        tmp_path,
        "class S(Sketch):\n    def generate(self):\n        return Points([[0, 0]])\n",
    )
    assert h.run(f, layer="A")[0]["ok"]
    frames = h.relay._worker.frames
    take = frames.get
    newer = []

    def take_then_send_newer(*args, **kwargs):
        frame = take(*args, **kwargs)
        frames.get = take
        # the answer is in and not yet sent on: this one supersedes it
        newer.append(run_request("newer", f))
        h.relay.submit(newer[0], b"")
        return frame

    frames.get = take_then_send_newer
    assert h.run(f, layer="A")[0]["ok"]
    r, _ = h.wait("newer")
    assert newer and r["ok"], r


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
                         "units": "mm", "pages": PAGES, "timeout_s": 30}, b"") is None  # fmt: skip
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
    d, _ = h.ask("script.describe", file=str(f), units="px", timeout_s=30, trusted=True)
    assert d["ok"] and d["class"] == "Specks" and "error" not in d
    assert [(p["name"], p["type"]) for p in d["params"]] == [
        ("units", "units"),
        ("tones", "palette"),
        ("marks", "sprites"),
    ]
    r, payload = h.run(f)
    assert r["ok"], r
    assert r["controls"]["palette"] == [[0.0, [0, 0, 0]], [1.0, [1, 1, 1]]]
    assert r["controls"]["sprites"] is True
    (specks,) = r["sets"]
    names = [c["name"] for c in specks["columns"]]
    assert specks["count"] == 600
    assert {"xy", "size", "sprite", "value", "angle", "opacity"} <= set(names)
    sprite = next(c for c in specks["columns"] if c["name"] == "sprite")
    assert sprite["dtype"] == "u32" and sprite["shape"] == [600]
    _r2, payload2 = h.run(f)
    assert payload == payload2, "the same request gives identical frames"


# an untrusted describe reads the source and never executes it (board item 21)


def marked(tmp_path, body="class S(Sketch):\n    n = param.int(3, min=1, max=9)\n"):
    """A script whose top level, and whose sibling's, each write a marker file."""
    (tmp_path / "sibling.py").write_text(
        f"from pathlib import Path\nPath({str(tmp_path / 'sibling.ran')!r}).write_text('x')\n"
    )
    return script(
        tmp_path,
        f"from pathlib import Path\nimport sibling\nPath({str(tmp_path / 'top.ran')!r}).write_text('x')\n"
        + body,
    )


def describe(h, f, **flags):
    d, _ = h.ask("script.describe", file=str(f), units="mm", timeout_s=30, **flags)
    return {k: v for k, v in d.items() if k != "id"}


def test_an_untrusted_describe_never_runs_the_file_or_its_siblings(h, tmp_path):
    f = marked(tmp_path)
    for flags in ({}, {"trusted": False}, {"trusted": "yes"}):
        d = describe(h, f, **flags)
        assert d["ok"] and d["class"] == "S" and "error" not in d
        assert d["imports"] == []
        assert not (tmp_path / "top.ran").exists()
        assert not (tmp_path / "sibling.ran").exists()
    full = describe(h, f, trusted=True)
    assert (tmp_path / "top.ran").exists() and (tmp_path / "sibling.ran").exists()
    assert full["imports"] == [str((tmp_path / "sibling.py").resolve())]
    assert [p["name"] for p in full["params"]] == ["n"]


def test_the_static_read_gives_the_trusted_describe_for_literal_scripts(h, tmp_path):
    f = tmp_path / "sketch.py"
    f.write_text(STARTER.read_text())
    static, full = describe(h, f), describe(h, f, trusted=True)
    assert static["params"] and static == full
    assert any("disabledWhen" in p for p in static["params"])
    f.write_text(SPRITES.read_text())
    static, full = describe(h, f), describe(h, f, trusted=True)
    assert [p["type"] for p in static["params"]] == ["units", "palette", "sprites"]
    assert static == full
    spellings = [
        (
            "from oblique_sketch import Sketch as Base, param as p\n"
            "class S(Base):\n    '''  Doc.  '''\n"
            "    a = p.length(2, min=0, max=5, label='A')\n"
            "    b: bool = p.bool(True, disabled_when=a.not_equals(2))\n"
            "    c = p.choice('x', ['x', 'y'], description='C')\n"
            "    d = p.colour('#ff8800')\n"
            "    e = p.ink('#102030', label='E')\n"
            "    f = p.seed(9)\n"
            "    g = p.units('px', description='G')\n"
            "    h = p.line_width(1.5, disabled_when=a.equals(2))\n"
            "    i = p.palette(('#0b1d51', (0.5, 0.25, 0.0)), label='I')\n"
            "    j = p.sprites(description='J', disabled_when=a.equals(2))\n"
        ),
        (
            "import oblique_sketch as o\n"
            "class S(o.Sketch):\n    '''  Doc.  '''\n"
            "    a = o.param.length(2, min=0, max=5, label='A')\n"
            "    b = o.param.bool(True, disabled_when=a.not_equals(2))\n"
            "    c = o.param.choice('x', ['x', 'y'], description='C')\n"
            "    d = o.param.colour('#ff8800')\n"
            "    e = o.param.ink((0.5, 0.25, 0.0), label='E')\n"
            "    f = o.param.seed(default=9)\n"
            "    g = o.param.units(default='px', description='G')\n"
            "    h = o.param.line_width(disabled_when=a.equals(2))\n"
            "    i = o.param.palette(default=((0, '#000000'), (0.5, (1, 0, 0)), (1, '#ffffff')))\n"
            "    j = o.param.sprites(label='J')\n"
        ),
        (
            "from oblique_sketch.sketch import *\n"
            "class S(Sketch):\n    '''  Doc.  '''\n"
            "    a = param.length(2, min=0, max=5, label='A')\n"
            "    b = param.bool(True, disabled_when=a.not_equals(2))\n"
            "    c = param.choice('x', ['x', 'y'], description='C')\n"
            "    d = param.colour('#ff8800')\n"
            "    e = param.ink()\n"
            "    f = param.seed()\n"
            "    g = param.units()\n"
            "    h = param.line_width()\n"
            "    i = param.palette()\n"
            "    j = param.sprites()\n"
        ),
    ]
    for i, src in enumerate(spellings):
        g = tmp_path / f"spelling{i}.py"
        g.write_text(src)
        static, full = describe(h, g), describe(h, g, trusted=True)
        assert [p["name"] for p in full["params"]] == list("abcdefghij"), i
        assert static == full and static["description"] == "Doc.", i


def test_a_param_with_a_non_literal_argument_is_left_out_without_an_error(h, tmp_path):
    f = script(
        tmp_path,
        "LIMIT = 9\nclass S(Sketch):\n"
        "    a = param.int(3, min=1, max=LIMIT)\n"
        "    b = param.float(1.5 * 2)\n"
        "    c = param.int(4, max=10, disabled_when=a.equals(1))\n"
        "    d = param.float(0.5, min=0, max=1)\n",
    )
    static, full = describe(h, f), describe(h, f, trusted=True)
    assert "error" not in static
    assert [p["name"] for p in static["params"]] == ["d"]
    assert [p["name"] for p in full["params"]] == ["a", "b", "c", "d"]


def test_an_untrusted_describe_reports_the_same_errors_as_a_trusted_one(h, tmp_path):
    cases = {
        "syntax.py": "from oblique_sketch import Sketch\nclass S(Sketch:\n",
        "none.py": "x = 1\n",
        "two.py": "from oblique_sketch import Sketch\nclass A(Sketch):\n    pass\nclass B(Sketch):\n    pass\n",
        "res.py": "from oblique_sketch import Sketch, param\nclass S(Sketch):\n    rng = param.int(1)\n",
    }
    for name, src in cases.items():
        f = tmp_path / name
        f.write_text(src)
        static, full = describe(h, f), describe(h, f, trusted=True)
        assert static["error"]["message"] == full["error"]["message"], name
        assert static["class"] is None and static["params"] == [], name
        assert static["error"]["file"] == full["error"]["file"], name


def test_a_trusted_describe_of_a_file_changed_since_it_was_hashed_reads_statically(
    h, tmp_path
):
    import hashlib

    f = marked(tmp_path)
    old = hashlib.sha256(f.read_bytes()).hexdigest()
    f.write_text(f.read_text() + "\n# edited\n")
    d = describe(h, f, trusted=True, sha256=old)
    assert d["class"] == "S" and d["imports"] == []
    assert not (tmp_path / "top.ran").exists()
    now = hashlib.sha256(f.read_bytes()).hexdigest()
    assert describe(h, f, trusted=True, sha256=now)["imports"]
    assert (tmp_path / "top.ran").exists()


# declared controls (sketchbook-declared-controls, story 1)


def reading(tmp_path, declarations):
    """A script that logs what it was run with."""
    return script(
        tmp_path,
        "class S(Sketch):\n" + declarations + "    def generate(self):\n"
        '        self.log.info(f"{self.rng.seed} {self.page.units} {self.page.size.tolist()}")\n'
        "        return Points([[0, 0]])\n",
    )


def said(reply):
    assert reply["ok"], reply
    return reply["log"][-1][1]


def test_the_run_reply_says_what_was_declared(h, tmp_path):
    nothing, _ = h.run(reading(tmp_path, ""))
    assert nothing["controls"] == {
        "units": "mm",
        "ink": None,
        "line_width": None,
        "palette": None,
        "sprites": False,
    }
    f = reading(
        tmp_path,
        "    pen = param.ink('#ff0000')\n    w = param.line_width(1.5)\n"
        "    u = param.units('px')\n    t = param.palette(('#ff0000', '#0000ff'))\n"
        "    m = param.sprites()\n",
    )
    r, _ = h.run(f, units=None)
    assert r["controls"] == {
        "units": "px",
        "ink": [1.0, 0.0, 0.0],
        "line_width": 1.5,
        "palette": [[0.0, [1.0, 0.0, 0.0]], [1.0, [0.0, 0.0, 1.0]]],
        "sprites": True,
    }


def test_a_declared_default_seed_and_units_apply_when_none_is_stored(h, tmp_path):
    f = reading(tmp_path, "    s = param.seed(7)\n    u = param.units('px')\n")
    assert said(h.run(f, seed=None, units=None)[0]) == "7 px [1180.0, 1180.0]"
    assert said(h.run(f, seed=3, units="unit")[0]) == "3 unit [1.0, 1.0]"
    # zero is a stored seed, not an unset one
    assert said(h.run(f, seed=0, units=None)[0]) == "0 px [1180.0, 1180.0]"
    d = describe_in(h, f, None)
    assert [p["default"] for p in d["params"]] == [7, "px"]


def test_an_undeclared_seed_and_units_are_ignored(h, tmp_path):
    f = reading(tmp_path, "    reach = param.length(3)\n")
    assert said(h.run(f, seed=5, units="px")[0]) == "0 mm [100.0, 100.0]"
    # and the labels say the units the run works in
    for trusted in (True, False):
        (length,) = describe_in(h, f, "px", trusted)["params"]
        assert length["label"] == "Reach (mm)", trusted
    g = reading(tmp_path, "    reach = param.length(3)\n    u = param.units()\n")
    for trusted in (True, False):
        assert describe_in(h, g, "px", trusted)["params"][0]["label"] == "Reach (px)"


def describe_in(h, f, units, trusted=True):
    d, _ = h.ask(
        "script.describe", file=str(f), units=units, timeout_s=30, trusted=trusted
    )
    assert d["ok"] and "error" not in d, d
    return d


def test_declaring_a_kind_twice_is_an_error_read_statically_or_imported(h, tmp_path):
    f = script(
        tmp_path,
        "class S(Sketch):\n    ink = param.ink()\n    trim = param.ink('#ffffff')\n",
    )
    message = "param.ink is declared twice (ink, trim): a script has one."
    assert describe(h, f)["error"]["message"] == message
    assert describe(h, f, trusted=True)["error"]["message"] == message
    r, _ = h.run(f)
    assert not r["ok"] and r["error"] == message
    # a subclass redefining the same attribute is not a second one
    (tmp_path / "base.py").write_text(
        "from oblique_sketch import Sketch, param\n"
        "class Base(Sketch):\n    ink = param.ink()\n"
    )
    g = script(
        tmp_path,
        "from base import Base\nclass S(Base):\n    ink = param.ink('#ffffff')\n",
        "sub.py",
    )
    d = describe_in(h, g, None)
    assert [(p["name"], p["default"]) for p in d["params"]] == [("ink", "#ffffff")]
