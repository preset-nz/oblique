"""Sketch, param, the seeded streams, the log and the page."""

from __future__ import annotations

import numbers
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


class _Control(Param):
    """A control that isn't one of the script's params: its value is one of the layer's own, so
    it describes as a plain dict, not an op `ParamSpec`. One of each kind per script."""

    def spec(self, units):
        d = {
            "name": self.name,
            "type": self.type,
            "default": self.wire_default(),
            "scale": "none",
            "label": self.wire_label(units),
        }
        if self.description is not None:
            d["description"] = self.description
        if self.disabled_when is not None:
            d["disabledWhen"] = self.disabled_when.to_wire()
        return d


class _Seed(_Control):
    """Seeds `self.rng`, `random` and `np.random`; `self.<name>` is the number that did."""

    type = "seed"

    def __init__(self, default=0, **kw):
        if isinstance(default, bool) or default not in range(2**32):
            raise ScriptError("param.seed takes a whole number from 0 to 4294967295.")
        super().__init__(int(default), **kw)


UNITS = ("mm", "px", "unit")


class _Units(_Control):
    """What the page is measured in; `self.<name>` is the same string as `self.page.units`."""

    type = "units"

    def __init__(self, default="mm", **kw):
        if default not in UNITS:
            raise ScriptError("param.units takes mm, px or unit.")
        super().__init__(default, **kw)


class _Drawn(_Control):
    """A control applied when Oblique draws, so changing it never runs the script, and
    `generate` can't read it."""

    hint = ""

    def __get__(self, obj, owner=None):
        if obj is None:
            return self
        raise ScriptError(
            f"self.{self.name} is applied when Oblique draws, so generate can't read it.{self.hint}"
        )


class _Ink(_Drawn):
    """What a mark with no colour of its own is drawn in."""

    type = "ink"
    hint = " Use param.colour for a colour the script reads."

    def __init__(self, default="#000000", **kw):
        rgb = _hex_to_rgb(default) if isinstance(default, str) else default
        super().__init__(tuple(max(0.0, min(1.0, float(c))) for c in rgb), **kw)

    def wire_default(self):
        r, g, b = (round(c * 255) for c in self.default)
        return f"#{r:02x}{g:02x}{b:02x}"


class _LineWidth(_Drawn):
    """How wide a line with no width of its own is, in the script's units."""

    type = "line_width"

    def __init__(self, default=0.3, **kw):
        super().__init__(float(default), **kw)

    def wire_label(self, units):
        return f"{super().wire_label(units)} ({units})"


def _stop_colour(c):
    """A palette colour, a hex string or (r, g, b) 0 to 1, as (r, g, b); None for anything else."""
    if isinstance(c, str):
        h = c.lstrip("#")
        if len(h) != 6 or any(d not in "0123456789abcdefABCDEF" for d in h):
            return None
        return _hex_to_rgb(h)
    if not isinstance(c, (tuple, list)) or len(c) != 3:
        return None
    if any(isinstance(v, bool) or not isinstance(v, numbers.Real) for v in c):
        return None
    return tuple(max(0.0, min(1.0, float(v))) for v in c)


def _is_stop(item):
    """An `(at, colour)` pair: a number, then a string or a tuple."""
    return (
        isinstance(item, (tuple, list))
        and len(item) == 2
        and isinstance(item[0], numbers.Real)
        and isinstance(item[1], (str, tuple, list))
    )


def _stops(default):
    """A palette's default as ((at, rgb), ...): colours spread evenly from 0 to 1, or the pairs."""
    too_few = "param.palette needs two or more colours."
    if not isinstance(default, (tuple, list)) or len(default) < 2:
        raise ScriptError(too_few)
    if all(_is_stop(item) for item in default):
        ats, colours = [float(at) for at, _ in default], [c for _, c in default]
    else:
        ats = [i / (len(default) - 1) for i in range(len(default))]
        colours = list(default)
    colours = [_stop_colour(c) for c in colours]
    if None in colours:
        raise ScriptError(too_few)
    if not all(0 <= at <= 1 for at in ats) or ats != sorted(ats):
        raise ScriptError("param.palette stops have to run in order from 0 to 1.")
    return tuple(zip(ats, colours, strict=True))


class _Palette(_Drawn):
    """The colours a point's `value` picks from, for every mark in the layer."""

    type = "palette"

    def __init__(self, default=("#000000", "#ffffff"), **kw):
        super().__init__(_stops(default), **kw)

    def wire_default(self):
        return [{"at": at, "colour": [*rgb, 1.0]} for at, rgb in self.default]


class _Sprites(_Drawn):
    """The layer's own sprite list: what a point's `sprite` 4 and up draws."""

    type = "sprites"

    def __init__(self, *, label=None, description=None, disabled_when=None):
        super().__init__(
            None, label=label, description=description, disabled_when=disabled_when
        )


def control(params, kind):
    """The one declared control of `kind` among `params`, else None."""
    return next((p for p in params if p.type == kind), None)


def units_of(params, stored):
    """The units a script works in: the stored ones, else its declared default, when it declares
    units; else mm, and what is stored is ignored."""
    declared = control(params, "units")
    return (stored or declared.default) if declared else "mm"


def check_one_of_each(params):
    """Two controls of one kind are an error naming both."""
    seen = {}
    for p in params:
        if not isinstance(p, _Control):
            continue
        if p.type in seen:
            raise ScriptError(
                f"param.{p.type} is declared twice ({seen[p.type]}, {p.name}): a script has one."
            )
        seen[p.type] = p.name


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
    seed = _Seed
    units = _Units
    ink = _Ink
    line_width = _LineWidth
    palette = _Palette
    sprites = _Sprites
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
        # the layer's own, not a stored param: the drawing controls hold nothing to read
        own = {"seed": seed, "units": page.units}
        self._values = {
            k: own[p.type]
            if p.type in own
            else p.coerce(values[k])
            if k in values
            else p.default
            for k, p in self.declared().items()
            if not isinstance(p, _Drawn)
        }

    def generate(self):
        raise ScriptError("this sketch has no generate method.")
