"""The relay: script requests answered from a thread, so a script never holds up the op loop.

It owns one worker process (started on the first request, kept between runs), a queue, the
per-layer supersede and the timeout. Replies go out through `reply(header, payload)`, in whatever
order they finish; Rust routes them by `id`."""

from __future__ import annotations

import collections
import os
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

from protocol import read_frame, write_frame

DEFAULT_TIMEOUT_S = 30.0
_EOF = object()


def worker_command() -> list[str]:
    if getattr(sys, "frozen", False):
        return [sys.executable, "--script-worker"]
    return [
        sys.executable,
        str(Path(__file__).resolve().parent.parent / "main.py"),
        "--script-worker",
    ]


class _Job:
    def __init__(self, header, payload):
        self.header, self.payload = header, payload
        self.layer = header.get("layer") if header.get("op") == "script.run" else None
        self.superseded = False


class _Worker:
    def __init__(self):
        env = {**os.environ, "PYTHONHASHSEED": "0"}
        self.proc = subprocess.Popen(
            worker_command(), stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env
        )
        self.frames: queue.Queue = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        try:
            while True:
                self.frames.put(read_frame(self.proc.stdout))
        except (EOFError, ValueError, OSError):
            self.frames.put(_EOF)

    def send(self, header, payload):
        write_frame(self.proc.stdin, header, payload)

    def kill(self):
        try:
            self.proc.kill()
        except OSError:
            pass

    def close(self):
        self.kill()
        self.proc.wait()


class Relay:
    def __init__(self, reply):
        self._reply = reply
        self._cond = threading.Condition()
        self._queue: collections.deque[_Job] = collections.deque()
        self._current: _Job | None = None
        self._worker: _Worker | None = None
        self._thread: threading.Thread | None = None

    def submit(self, header, payload=b""):
        job = _Job(header, payload)
        dropped: list[_Job] = []
        with self._cond:
            if job.layer is not None:
                # a newer run for the layer replaces a queued one and kills one in flight
                for old in [j for j in self._queue if j.layer == job.layer]:
                    self._queue.remove(old)
                    dropped.append(old)
                cur = self._current
                if cur is not None and cur.layer == job.layer and not cur.superseded:
                    cur.superseded = True
                    if self._worker is not None:
                        self._worker.kill()
            self._queue.append(job)
            if self._thread is None:
                self._thread = threading.Thread(target=self._loop, daemon=True)
                self._thread.start()
            self._cond.notify()
        for old in dropped:
            self._fail(old, "superseded", "a newer run of this layer replaced it")

    def close(self):
        with self._cond:
            w, self._worker = self._worker, None
        if w is not None:
            w.close()

    def _fail(self, job, code, message):
        self._answer(
            job,
            {"id": job.header.get("id"), "ok": False, "code": code, "error": message},
        )

    def _answer(self, job, header, payload=b""):
        """Lets go of the job, then sends its answer. In that order: whoever reads the answer
        may send the layer's next run at once, and that must not kill the idle worker."""
        dead = None
        with self._cond:
            if self._current is job:
                self._current = None
                # a newer run killed the worker, perhaps after this answer was in
                if job.superseded:
                    dead, self._worker = self._worker, None
        if dead is not None:
            dead.close()
        self._reply(header, payload)

    def _loop(self):
        while True:
            with self._cond:
                while not self._queue:
                    self._cond.wait()
                job = self._queue.popleft()
                self._current = job
            try:
                self._serve(job)
            except Exception as e:  # noqa: BLE001 - the relay must outlive any one request
                self._fail(job, "script", f"the script relay failed: {e}")
            finally:
                with self._cond:
                    self._current = None

    def _serve(self, job):
        if job.superseded:
            return self._fail(
                job, "superseded", "a newer run of this layer replaced it"
            )
        if self._worker is None:
            self._worker = _Worker()
        worker = self._worker
        timeout = float(job.header.get("timeout_s") or DEFAULT_TIMEOUT_S)
        try:
            worker.send(job.header, job.payload)
        except (BrokenPipeError, OSError):
            pass  # the read below finds the worker gone
        deadline = time.monotonic() + timeout
        while True:
            try:
                frame = worker.frames.get(timeout=max(0.0, deadline - time.monotonic()))
            except queue.Empty:
                worker.close()
                self._worker = None
                return self._fail(
                    job, "timeout", f"the script ran longer than {timeout:g} s"
                )
            if frame is _EOF:
                code = worker.proc.wait()
                self._worker = None
                if job.superseded:
                    return self._fail(
                        job, "superseded", "a newer run of this layer replaced it"
                    )
                return self._fail(
                    job, "script", f"the script's process stopped (exit {code})"
                )
            header, payload = frame
            if header.get("id") == job.header.get("id"):
                return self._answer(job, header, payload)
