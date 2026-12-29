"""Op registry.

Every op is a pure function registered with the `@op` decorator: `(img:
np.ndarray RGBA8, params: dict) -> np.ndarray RGBA8`, same shape in/out,
must not mutate `img`. By default it also leaves alpha untouched; an op
that must write into or erase transparency declares `writes_alpha=True`
and is held to every other clause unchanged. The registry is the
sidecar's only extension point for image ops — the UI never hardcodes param schemas, it reads them from
`list_ops` (see guidance/projects/oblique/design/architecture.md Section
"Op backends"). Individual op implementations live in sibling modules
(`ops/gaussian_blur.py` etc.) and are imported at the bottom of this file
purely for their registration side effect.

`debug_echo` is the protocol's permanent round-trip canary (kept forever,
alongside its Rust-side twin).
"""

from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass, field
from typing import Any, Literal

ParamScale = Literal["spatial", "none"]
ParamType = Literal["float", "int", "bool", "enum", "color"]
ParamWidget = Literal["slider", "curve"]

# Pure fn (RGBA8 ndarray, params dict) -> RGBA8 ndarray, same shape, uint8 in/out,
# must not mutate its input. `debug_echo` is the exception grandfathered from
# Epic 01 (identity is type-agnostic, so it also works when handed raw bytes by
# the generic single-op dispatch path in main.py).
OpFn = Callable[[Any, dict[str, Any]], Any]


@dataclass(frozen=True)
class ParamSpec:
    """Honest param metadata — the UI builds panels from this, never hardcoded."""

    name: str
    type: ParamType
    default: Any
    min: float | None = None
    max: float | None = None
    step: float | None = None
    scale: ParamScale = "none"
    choices: tuple[str, ...] | None = None  # enum type only
    # UI hint: "slider" over the default number field, or "curve" (levels: black, white and
    # gamma drawn as one curve, with the number field beside it; see `curve` below)
    widget: ParamWidget | None = None
    # With `widget="curve"`: which other params of the op set the curve's two ends, in x and
    # in y, by role: `{"black": "black", "white": "white", "out_black": "out_black",
    # "out_white": "out_white"}` (levels). The panel draws all of them as one curve and writes
    # the ones that changed; each is normalised by its own param's min/max.
    # Validated at registration — see `_validate_curve`.
    curve: dict[str, str] | None = None
    # Disables this param in the panel when another of the same op's params
    # matches a condition — presentation only, the cook still receives and
    # ignores the value. Wire keys verbatim (`path`, plus exactly one of
    # `equals`/`notEquals`/`in`/`notIn`), so `to_dict` can emit it straight
    # through as `disabledWhen` with no translation layer. Validated at
    # registration — see `_validate_disabled_when`.
    disabled_when: dict[str, Any] | None = None
    # Presentation metadata for the panel, owned by the op's home backend
    # like everything else here. `label` is a short sentence-case name
    # ("Cell size"); `description` is one plain sentence — what the param
    # does and which way is "more" — shown as a hover tooltip. Both are
    # optional on the wire: the UI falls back to `name` when absent.
    label: str | None = None
    description: str | None = None
    # Display labels for some of an enum param's choices, `{choice: label}`.
    # The stored value stays the choice; only the picker's text changes
    # (`polaroid_600` shown as "Instant"). A choice without a label shows as
    # itself. Validated at registration — see `_validate_choice_labels`.
    choice_labels: dict[str, str] | None = None
    # `max` is a hard limit: the document refuses a value above it. Without this, `max` is only the
    # slider's end and a typed value may go past it (rhizome decision 53), which is right for most
    # ops and false for a param the op itself clamps (solid's opacity). Emitted only when true.
    hard_max: bool = False

    def to_dict(self) -> dict[str, Any]:
        d: dict[str, Any] = {
            "name": self.name,
            "type": self.type,
            "default": self.default,
            "scale": self.scale,
        }
        if self.min is not None:
            d["min"] = self.min
        if self.max is not None:
            d["max"] = self.max
        if self.hard_max:
            d["hard_max"] = True
        if self.step is not None:
            d["step"] = self.step
        if self.choices is not None:
            d["choices"] = list(self.choices)
        if self.widget is not None:
            d["widget"] = self.widget
        if self.curve is not None:
            d["curve"] = dict(self.curve)
        if self.label is not None:
            d["label"] = self.label
        if self.description is not None:
            d["description"] = self.description
        if self.choice_labels:
            d["choice_labels"] = dict(self.choice_labels)
        if self.disabled_when is not None:
            # Fresh dict, not a reference to `self.disabled_when` — a caller
            # holding the wire payload must not be able to mutate the spec
            # — with `in`/`notIn` values coerced to JSON-serialisable lists
            # (the annotation itself may hold a tuple).
            d["disabledWhen"] = {
                key: (list(value) if key in ("in", "notIn") else value)
                for key, value in self.disabled_when.items()
            }
        return d


P = ParamSpec
"""Short alias used at op-registration call sites (`P("radius", "float", ...)`)."""


@dataclass(frozen=True)
class DriverSpec:
    """One driver an op offers (Epic 27, `design/driven-params.md`): a layer
    sets one of the op's values per pixel instead of one number for the whole
    image. `kind` is the stable name a document's driver binding carries
    (`"radius"`); `label` is what the picker says ("Blur follows a layer").
    Like params, the words live with the op's home backend, never in TypeScript.
    """

    kind: str
    label: str
    description: str | None = None

    def to_dict(self) -> dict[str, Any]:
        d: dict[str, Any] = {"kind": self.kind, "label": self.label}
        if self.description is not None:
            d["description"] = self.description
        return d


D = DriverSpec
"""Short alias used at op-registration call sites (`D("radius", label=...)`)."""


# Rec. 709 luma weights — the one definition of "what grey means" shared by
# every op that needs it (Copy of a Copy's mono conversion, `desaturate`'s amount=1
# greyscale). Lifted here rather than duplicated per-op so they can't drift.
LUMA_R709, LUMA_G709, LUMA_B709 = 0.2126, 0.7152, 0.0722


_HEX_DIGITS = frozenset("0123456789abcdefABCDEF")


def hex_to_rgb01(
    value: Any, fallback: tuple[float, float, float]
) -> tuple[float, float, float]:
    """Parse a `color`-typed param value into `(r, g, b)` floats in `[0, 1]`.

    Accepts `#rrggbb`, `#rgb`, and the same without the leading `#`,
    case-insensitive, with surrounding whitespace tolerated. Alpha
    (`#rrggbbaa`) is not accepted — colour params are opaque in this epic.

    Total: never raises. Any other input — `None`, a number, a wrong-length
    string, non-hex digits — returns `fallback` unchanged. Ops are pure and
    must survive a hand-edited `.oblique` with a garbage colour string
    without failing the cook.
    """
    if not isinstance(value, str):
        return fallback

    s = value.strip().removeprefix("#")

    if len(s) == 3:
        s = "".join(ch * 2 for ch in s)

    # Restricted to plain ASCII hex digits before parsing — `int(x, 16)`
    # alone would also accept a leading sign, underscores, or unicode
    # digits (e.g. "-1-2-3" is 6 chars and parses to negative floats),
    # which would silently break the documented [0, 1] range.
    if len(s) != 6 or not all(ch in _HEX_DIGITS for ch in s):
        return fallback

    r = int(s[0:2], 16)
    g = int(s[2:4], 16)
    b = int(s[4:6], 16)

    return (r / 255.0, g / 255.0, b / 255.0)


# Internal-name tokens that should render fully upper-cased in a derived
# label, rather than Title-Cased (e.g. "cmyk" -> "CMYK", not "Cmyk").
_ACRONYMS = {"cmyk", "dla"}


def default_label(name: str) -> str:
    """Derive a presentation label from a stable internal op name:
    snake_case -> Title Case, with known acronym tokens upper-cased
    outright (`cmyk_halftone` -> "CMYK Halftone"). Pure and total; the
    internal `name` itself is never altered — this is presentation only.
    """
    tokens = name.split("_")
    words = [t.upper() if t in _ACRONYMS else t.capitalize() for t in tokens]
    return " ".join(words)


@dataclass(frozen=True)
class Category:
    """One op category: the stable `id` an op names, and the `label` the
    Add modifier picker shows as a heading."""

    id: str
    label: str


# The one list of op categories, in the order the picker shows them. An op
# names one by `id` at registration (`@op(..., category="colour")`); an
# unknown id fails at import. `list_ops` reports this list beside the ops so
# the UI takes both the order and the headings from here. What an op *is* to
# someone browsing — separate from the rhizome lane `modifier` every op shares.
CATEGORIES: tuple[Category, ...] = (
    Category("colour", "Colour"),
    Category("print", "Print"),
    Category("film", "Film"),
    Category("distort", "Distort"),
    Category("edges", "Edges"),
    # Generators (Epic 30): an op that draws a layer's source rather than changing pixels. The
    # Add modifier picker leaves it out; Layer > Add offers it.
    Category("generate", "Generate"),
)
CATEGORY_IDS: frozenset[str] = frozenset(c.id for c in CATEGORIES)


def categories_to_list() -> list[dict[str, str]]:
    """`CATEGORIES` as the wire list `list_ops` reports, in declared order."""
    return [{"id": c.id, "label": c.label} for c in CATEGORIES]


@dataclass(frozen=True)
class Op:
    name: str
    backend: Literal["python"]
    params: list[ParamSpec]
    fn: OpFn
    label: str = ""
    description: str = ""
    writes_alpha: bool = False
    # An id from `CATEGORIES`; None only for the `debug_` canaries, which no
    # picker shows (a test holds every other op to having one).
    category: str | None = None
    # What a layer can drive on this op (Epic 27). Empty for almost every op;
    # `to_dict` leaves the key out then, so an undriven op's wire entry is
    # exactly what it was before drivers.
    drivers: list[DriverSpec] = field(default_factory=list)
    # The op's panel draws a histogram of the op's input (levels, over its curve). The
    # webview asks per modifier on a draft cook; see `handlers/cook.py`. False for
    # almost every op, and `to_dict` leaves the key out then.
    histogram: bool = False

    def to_dict(self) -> dict[str, Any]:
        d: dict[str, Any] = {
            "name": self.name,
            "backend": self.backend,
            "params": [p.to_dict() for p in self.params],
            "label": self.label or default_label(self.name),
            "writes_alpha": self.writes_alpha,
        }
        if self.description:
            d["description"] = self.description
        if self.category:
            d["category"] = self.category
        if self.drivers:
            d["drivers"] = [driver.to_dict() for driver in self.drivers]
        if self.histogram:
            d["histogram"] = True
        return d


OPS: dict[str, Op] = {}

_DISABLED_WHEN_OPERATORS = ("equals", "notEquals", "in", "notIn")


def _validate_disabled_when(
    op_name: str, spec: ParamSpec, params_by_name: dict[str, ParamSpec]
) -> None:
    """Validates one param's `disabled_when` at registration time, so a typo
    fails at import rather than silently in the UI (story 5 doc,
    "Validate at registration")."""
    cond = spec.disabled_when
    if cond is None:
        return

    path = cond.get("path")
    if not isinstance(path, str) or path == spec.name or path not in params_by_name:
        raise ValueError(
            f"{op_name}.{spec.name}: disabled_when path {path!r} must name "
            "another param of the same op"
        )

    unknown_keys = set(cond) - {"path", *_DISABLED_WHEN_OPERATORS}
    if unknown_keys:
        raise ValueError(
            f"{op_name}.{spec.name}: disabled_when has unknown key(s) "
            f"{sorted(unknown_keys)}"
        )

    operator_keys = [key for key in _DISABLED_WHEN_OPERATORS if key in cond]
    if len(operator_keys) != 1:
        raise ValueError(
            f"{op_name}.{spec.name}: disabled_when must set exactly one of "
            f"{_DISABLED_WHEN_OPERATORS}, got {operator_keys}"
        )
    operator = operator_keys[0]
    operand = cond[operator]

    if operator in ("in", "notIn"):
        if not isinstance(operand, (list, tuple)) or len(operand) == 0:
            raise ValueError(
                f"{op_name}.{spec.name}: disabled_when.{operator} must be a "
                "non-empty list/tuple"
            )
        values = list(operand)
    else:
        values = [operand]

    referenced = params_by_name[path]
    if referenced.type == "enum" and referenced.choices is not None:
        bad = [value for value in values if value not in referenced.choices]
        if bad:
            raise ValueError(
                f"{op_name}.{spec.name}: disabled_when references {path!r} "
                f"with value(s) {bad} not in its choices {referenced.choices}"
            )


CURVE_ROLES = ("black", "white", "out_black", "out_white")


def _validate_curve(
    op_name: str, spec: ParamSpec, params_by_name: dict[str, ParamSpec]
) -> None:
    """Validates one param's `curve` at registration time: it needs `widget="curve"`, a float
    param, and exactly the four roles `black`, `white`, `out_black` and `out_white` (all required:
    levels is the only user, and the panel's curve moves each end in x and y), each naming another
    bounded float param of the same op (the panel normalises an end by that param's min and max)."""
    if spec.curve is None:
        if spec.widget == "curve":
            raise ValueError(
                f"{op_name}.{spec.name}: widget 'curve' needs curve={{{', '.join(CURVE_ROLES)}}}"
            )
        return
    if spec.widget != "curve" or spec.type != "float":
        raise ValueError(
            f"{op_name}.{spec.name}: curve only applies to a float param with widget='curve'"
        )
    if set(spec.curve) != set(CURVE_ROLES):
        raise ValueError(
            f"{op_name}.{spec.name}: curve must name exactly {list(CURVE_ROLES)}, "
            f"got {sorted(spec.curve)}"
        )
    for role, name in spec.curve.items():
        end = params_by_name.get(name)
        if (
            end is None
            or name == spec.name
            or end.type != "float"
            or end.min is None
            or end.max is None
        ):
            raise ValueError(
                f"{op_name}.{spec.name}: curve {role} {name!r} must name another float "
                "param of the same op with a min and a max"
            )


def _validate_choice_labels(op_name: str, spec: ParamSpec) -> None:
    """Validates one param's `choice_labels` at registration time: only enum
    params carry them, and every key must be one of the param's choices."""
    labels = spec.choice_labels
    if not labels:
        return

    if spec.type != "enum" or spec.choices is None:
        raise ValueError(
            f"{op_name}.{spec.name}: choice_labels only applies to an enum param"
        )

    unknown = [choice for choice in labels if choice not in spec.choices]
    if unknown:
        raise ValueError(
            f"{op_name}.{spec.name}: choice_labels names {unknown}, which are "
            f"not in its choices {spec.choices}"
        )


def op(
    name: str,
    params: list[ParamSpec] | None = None,
    *,
    label: str = "",
    description: str = "",
    writes_alpha: bool = False,
    category: str | None = None,
    drivers: list[DriverSpec] | None = None,
    histogram: bool = False,
) -> Callable[[OpFn], OpFn]:
    """Decorator; registers a pure fn (RGBA8 ndarray, params dict) -> RGBA8 ndarray.

    `label`/`description` are presentation-only metadata surfaced through
    `list_ops` — the stable identifier for scene files, scope keys and
    dispatch stays `name`, always. When `label` is omitted, one is derived
    from `name` at serialisation time (see `default_label`). `category` is an
    id from `CATEGORIES`, which groups the op in the Add modifier picker; an
    unknown id raises at registration.

    `drivers` lists what a layer can drive on this op (`D("radius", label=...)`).
    A driven modifier's fn is called as `fn(img, params, drivers)` with
    `drivers = {kind: float32 plane in 0..1, shape (h, w)}`, at the cook's size,
    white meaning the full effect, as masks do. A modifier with no driver
    attached is called as `fn(img, params)`, exactly as an op that offers none;
    so a driver-capable fn takes `drivers=None` as its third parameter.

    `histogram=True` marks an op whose panel shows a histogram of the op's own input
    (levels). The cook can then return 256-bin counts of the picture as it reaches that
    modifier (`handlers/cook.py`); the op's fn is unchanged.

    Ops are pure, deterministic (seeded randomness only), same-size RGBA8
    in and out, and never mutate their input. By default they also leave
    alpha untouched — an op that must write into or erase transparency
    declares `writes_alpha=True` and is held to every other clause
    unchanged.
    """

    if category is not None and category not in CATEGORY_IDS:
        raise ValueError(
            f"{name}: unknown category {category!r}; known: {[c.id for c in CATEGORIES]}"
        )

    driver_list = list(drivers or [])
    kinds = [driver.kind for driver in driver_list]
    if len(set(kinds)) != len(kinds):
        raise ValueError(f"{name}: duplicate driver kind in {kinds}")

    def decorator(fn: OpFn) -> OpFn:
        param_list = params or []
        params_by_name = {p.name: p for p in param_list}
        for spec in param_list:
            _validate_disabled_when(name, spec, params_by_name)
            _validate_curve(name, spec, params_by_name)
            _validate_choice_labels(name, spec)

        OPS[name] = Op(
            name=name,
            backend="python",
            params=param_list,
            fn=fn,
            label=label,
            description=description,
            writes_alpha=writes_alpha,
            category=category,
            drivers=driver_list,
            histogram=histogram,
        )
        return fn

    return decorator


@op("debug_echo")
def debug_echo(payload: bytes, params: dict[str, Any]) -> bytes:
    """Identity op — returns the payload unchanged. The protocol's canary."""
    return payload


# Imported for registration side effect only — each module calls `@op(...)`
# at import time. Keep at the bottom so `OPS`/`op`/`P` exist first.
from ops import bloom as _bloom  # noqa: F401
from ops import chromatic_aberration as _chromatic_aberration  # noqa: F401
from ops import cmyk_halftone as _cmyk_halftone  # noqa: F401
from ops import colour_crush as _colour_crush  # noqa: F401
from ops import colour_keep as _colour_keep  # noqa: F401
from ops import colourise as _colourise  # noqa: F401
from ops import contour as _contour  # noqa: F401
from ops import desaturate as _desaturate  # noqa: F401
from ops import dilate as _dilate  # noqa: F401
from ops import edge_noise as _edge_noise  # noqa: F401
from ops import erode as _erode  # noqa: F401
from ops import film_burn as _film_burn  # noqa: F401
from ops import film_stock as _film_stock  # noqa: F401
from ops import gaussian_blur as _gaussian_blur  # noqa: F401
from ops import glitch_blocks as _glitch_blocks  # noqa: F401
from ops import grain as _grain  # noqa: F401
from ops import hatch as _hatch  # noqa: F401
from ops import ink_starved as _ink_starved  # noqa: F401
from ops import invert as _invert  # noqa: F401
from ops import jpeg_corrupt as _jpeg_corrupt  # noqa: F401
from ops import levels as _levels  # noqa: F401
from ops import pixelate as _pixelate  # noqa: F401
from ops import recolour as _recolour  # noqa: F401
from ops import smear as _smear  # noqa: F401
from ops import solid as _solid  # noqa: F401
from ops import technicolor as _technicolor  # noqa: F401
from ops import threshold as _threshold  # noqa: F401
from ops import vhs as _vhs  # noqa: F401
from ops import xerox as _xerox  # noqa: F401
