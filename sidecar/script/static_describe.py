"""Describing a script that hasn't been trusted: its source is parsed, never imported.

Importing a file runs its top-level code and its sibling imports, and an untrusted script must
not run before the person presses Run. So an untrusted `script.describe` reads the one Sketch
subclass, its docstring and its declared params from the syntax tree. Only the param helpers
(`param.float` and friends) are built, from literal arguments (`ast.literal_eval`, never `eval`).
A param with anything else in its arguments is left out; the full describe, once the script is
trusted, brings it back along with the sibling `imports`.
"""

from __future__ import annotations

import ast

from oblique_sketch import ScriptError
from oblique_sketch.sketch import RESERVED, check_one_of_each, units_of

NO_SKETCH = (
    "this file defines no Sketch subclass: add one class that subclasses Sketch."
)


def many_sketches(names):
    return f"this file defines more than one Sketch subclass ({', '.join(names)}): keep one."


def reserved(name):
    return f"{name!r} is reserved by Sketch: rename the param."


_MODULES = ("oblique_sketch", "oblique_sketch.sketch")
_HELPERS = (
    "float",
    "int",
    "length",
    "bool",
    "choice",
    "colour",
    "seed",
    "units",
    "ink",
    "line_width",
    "palette",
    "sprites",
)
_CONDITIONS = ("equals", "not_equals", "is_in", "not_in")


class _Names:
    """What the file's imports bind: names for `Sketch`, for `param`, and for the module."""

    def __init__(self, tree):
        self.sketch: set[str] = set()
        self.param: set[str] = set()
        self.modules: set[str] = set()
        for node in ast.walk(tree):
            if (
                isinstance(node, ast.ImportFrom)
                and node.level == 0
                and node.module in _MODULES
            ):
                for a in node.names:
                    bound = a.asname or a.name
                    if a.name == "*":
                        self.sketch.add("Sketch")
                        self.param.add("param")
                    elif a.name == "Sketch":
                        self.sketch.add(bound)
                    elif a.name == "param":
                        self.param.add(bound)
            elif isinstance(node, ast.Import):
                for a in node.names:
                    if a.name in _MODULES:
                        self.modules.add(a.asname or "oblique_sketch")

    def is_module(self, node):
        return isinstance(node, ast.Name) and node.id in self.modules

    def is_sketch(self, node, local):
        if isinstance(node, ast.Name):
            return node.id in self.sketch or node.id in local
        return (
            isinstance(node, ast.Attribute)
            and node.attr == "Sketch"
            and self.is_module(node.value)
        )

    def helper(self, call):
        """`float` for `param.float(...)` (or `oblique_sketch.param.float(...)`), else None."""
        f = call.func
        if not (isinstance(f, ast.Attribute) and f.attr in _HELPERS):
            return None
        v = f.value
        if isinstance(v, ast.Name) and v.id in self.param:
            return f.attr
        if (
            isinstance(v, ast.Attribute)
            and v.attr == "param"
            and self.is_module(v.value)
        ):
            return f.attr
        return None


def _condition(node, known):
    """`other.equals(literal)` for a param declared earlier in the class; else ValueError."""
    if (
        isinstance(node, ast.Call)
        and isinstance(node.func, ast.Attribute)
        and node.func.attr in _CONDITIONS
        and isinstance(node.func.value, ast.Name)
        and node.func.value.id in known
        and len(node.args) == 1
        and not node.keywords
    ):
        return getattr(known[node.func.value.id], node.func.attr)(
            ast.literal_eval(node.args[0])
        )
    raise ValueError("not a condition on an earlier param")


def _build(call, helper, known):
    from oblique_sketch.sketch import param

    args = [ast.literal_eval(a) for a in call.args]
    kwargs = {}
    for kw in call.keywords:
        if kw.arg is None:
            raise ValueError("**kwargs")
        if kw.arg == "disabled_when":
            is_none = isinstance(kw.value, ast.Constant) and kw.value.value is None
            kwargs[kw.arg] = None if is_none else _condition(kw.value, known)
        else:
            kwargs[kw.arg] = ast.literal_eval(kw.value)
    return getattr(param, helper)(*args, **kwargs)


def _declared(cls, names):
    known = {}
    for stmt in cls.body:
        if isinstance(stmt, ast.Assign) and len(stmt.targets) == 1:
            target, value = stmt.targets[0], stmt.value
        elif isinstance(stmt, ast.AnnAssign) and stmt.value is not None:
            target, value = stmt.target, stmt.value
        else:
            continue
        if not isinstance(target, ast.Name):
            continue
        known.pop(target.id, None)
        helper = names.helper(value) if isinstance(value, ast.Call) else None
        if helper is None:
            continue
        if target.id in RESERVED:
            raise ScriptError(reserved(target.id))
        try:
            p = _build(value, helper, known)
        except Exception:  # noqa: BLE001 - not literal, or not what the helper takes: left out
            p = None
        if p is not None:
            p.name = target.id
            known[target.id] = p
    found = sorted(known.values(), key=lambda p: p.order)
    check_one_of_each(found)
    return found


def read(file, units):
    """The describe reply's fields for `file`, read from its source alone. `units` is what the
    layer has stored, or None."""
    with open(file, "rb") as f:
        tree = ast.parse(f.read(), filename=file)
    names = _Names(tree)
    classes = [n for n in tree.body if isinstance(n, ast.ClassDef)]
    local: set[str] = set()
    grew = True
    while grew:  # a subclass of a Sketch subclass in this file is one too
        grew = False
        for c in classes:
            if c.name not in local and any(names.is_sketch(b, local) for b in c.bases):
                local.add(c.name)
                grew = True
    found = [c for c in classes if c.name in local]
    if not found:
        raise ScriptError(NO_SKETCH)
    if len(found) > 1:
        raise ScriptError(many_sketches(c.name for c in found))
    cls = found[0]
    declared = _declared(cls, names)
    units = units_of(declared, units)
    return {
        "class": cls.name,
        "description": (ast.get_docstring(cls) or "").strip(),
        "params": [p.spec(units) for p in declared],
        "imports": [],
    }
