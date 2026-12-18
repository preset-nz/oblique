"""Sketch, param, the seeded streams, the log and the page."""

from __future__ import annotations

import zlib

import numpy as np

from . import shapes
from .errors import ScriptError

RESERVED = ("rng", "page", "log", "cell", "generate", "setup", "step", "draw")
_counter = [0]


class Rng:
    """A seeded numpy Generator. `child(name)` is an independent stream per name (crc32, not
    `hash()`), so adding a jitter step doesn't reshuffle the scatter before it."""

    def __init__(self, seed, path=()):
        self.seed, self.path = seed, tuple(path)
        seq = np.random.SeedSequence(
            [seed, *[zlib.crc32(p.encode()) for p in self.path]]
        )
        self._g = np.random.Generator(np.random.PCG64(seq))

    def child(self, name):
        return Rng(self.seed, (*self.path, name))

    def __getattr__(self, k):
        return getattr(self._g, k)


class Log:
    """`info` is a note, `warn` a result to look at, `error` stops the run."""

    def __init__(self):
        self.lines: list[tuple[str, str]] = []
        self.warnings = 0

    def info(self, msg):
        self.lines.append(("info", str(msg)))

    def warn(self, msg):
        self.warnings += 1
        self.lines.append(("warn", str(msg)))

    def error(self, msg):
        raise ScriptError(str(msg))


class Page:
    def __init__(self, w, h, units="mm", px_per_unit=None):
        self.size = np.array([w, h], dtype=float)
        self.units = units
        # What curves are flattened against. Unknown: the 300 dpi the cook uses for mm, else 1.
        self.px_per_unit = float(
            px_per_unit if px_per_unit else (300 / 25.4 if units == "mm" else 1.0)
        )

    @property
    def bounds(self):
        return (0.0, 0.0, *self.size)


class _Condition:
    """A `disabled_when` built from another param. It reads the param's name when described,
    because the name is only set once the class body has finished."""

    def __init__(self, target, key, value):
        self.target, self.key, self.value = target, key, value

    def to_wire(self):
        value = list(self.value) if self.key in ("in", "notIn") else self.value
        return {"path": self.target.name, self.key: value}


class Param:
    type = "?"

    def __init__(
        self, default=None, *, label=None, description=None, disabled_when=None
    ):
        self.default, self.label, self.description = default, label, description
        self.disabled_when = disabled_when
        self.name = ""
        _counter[0] += 1
        self.order = _counter[0]

    def __set_name__(self, owner, name):
        self.name = name

    def __get__(self, obj, owner=None):
        if obj is None:
            return self
        return obj._values[self.name]

    def equals(self, v):
        return _Condition(self, "equals", v)

    def not_equals(self, v):
        return _Condition(self, "notEquals", v)

    def is_in(self, v):
        return _Condition(self, "in", v)

    def not_in(self, v):
        return _Condition(self, "notIn", v)

    def coerce(self, v):
        """The stored value as the script reads it; a wrong type falls back to the default."""
        return v

    def spec(self, units):
        from ops import ParamSpec

        d = ParamSpec(
            self.name,
            self.type,
            self.wire_default(),
            min=getattr(self, "min", None),
            max=getattr(self, "max", None),
            step=getattr(self, "step", None),
            choices=getattr(self, "choices", None),
            label=self.wire_label(units),
            description=self.description,
        ).to_dict()
        if self.disabled_when is not None:
            d["disabledWhen"] = self.disabled_when.to_wire()
        return d

    def wire_default(self):
        return self.default

    def wire_label(self, units):
        return self.label or self.name.replace("_", " ").capitalize()


class _Num(Param):
    cast = float

    def __init__(self, default, min=None, max=None, step=None, **kw):
        super().__init__(default, **kw)
        self.min, self.max, self.step = min, max, step

    def coerce(self, v):
        if isinstance(v, bool) or not isinstance(v, (int, float)):
            return self.default
        return self.cast(v)


class _Float(_Num):
    type = "float"


class _Int(_Num):
    type = "int"
    cast = staticmethod(lambda v: round(v))


class _Length(_Float):
    """A number in the layer's units; the unit goes in the label and nothing is scaled."""

    def wire_label(self, units):
        return f"{super().wire_label(units)} ({units})"


class _Bool(Param):
    type = "bool"

    def coerce(self, v):
        return v if isinstance(v, bool) else self.default


class _Choice(Param):
    type = "enum"

    def __init__(self, default, choices, **kw):
        super().__init__(default, **kw)
        self.choices = tuple(choices)

    def coerce(self, v):
        return v if v in self.choices else self.default


def _hex_to_rgb(s):
    s = s.lstrip("#")
    return tuple(int(s[i : i + 2], 16) / 255 for i in (0, 2, 4))


class _Colour(Param):
    type = "color"

    def __init__(self, default, **kw):
        super().__init__(
            _hex_to_rgb(default) if isinstance(default, str) else tuple(default), **kw
        )

    def wire_default(self):
        r, g, b = (round(max(0.0, min(1.0, c)) * 255) for c in self.default)
        return f"#{r:02x}{g:02x}{b:02x}"

    def coerce(self, v):
        if isinstance(v, str) and len(v.lstrip("#")) == 6:
            try:
                return _hex_to_rgb(v)
            except ValueError:
                pass
        return self.default


def _later(what):
    def refuse(*a, **kw):
        raise ScriptError(
            f"param.{what} comes with {'handles' if what == 'point' else 'inputs'}, in a later version."
        )

    return refuse


class param:
    float = _Float
    int = _Int
    length = _Length
    bool = _Bool
    choice = _Choice
    colour = _Colour
    point = staticmethod(_later("point"))
    layer = staticmethod(_later("layer"))


class Sketch:
    """One subclass per script file. Class attributes declare the params; `generate` returns
    Points, Lines or a Geometry. A fresh instance per run."""

    @classmethod
    def declared(cls) -> dict[str, Param]:
        found: dict[str, Param] = {}
        for c in reversed(cls.__mro__):
            for k, v in vars(c).items():
                if isinstance(v, Param):
                    found[k] = v
        return dict(sorted(found.items(), key=lambda kv: kv[1].order))

    def __init__(self, page, seed=0, values=None):
        self.page = page
        shapes.set_px_per_unit(page.px_per_unit)
        self.rng = Rng(seed)
        self.log = Log()
        values = values or {}
        self._values = {
            k: p.coerce(values[k]) if k in values else p.default
            for k, p in self.declared().items()
        }

    def generate(self):
        raise ScriptError("this sketch has no generate method.")
