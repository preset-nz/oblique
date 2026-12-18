"""The API a sketch script imports (Points, Lines, Shapes, strokes, params and the vector helpers).

`Field`, `Image` and `space` aren't here yet, so a script that imports one fails at describe
with Python's own ImportError naming it. `vec` (with `vec.from_angle`) and `falloff` are; the
rest of the vector helpers are methods on `pts.xy`.
"""

import numpy as np

from . import vec
from .data import Geometry, Lines, Points, Stroke
from .errors import ScriptError
from .shapes import Shapes
from .sketch import Sketch, param
from .vec import falloff

__all__ = [
    "Geometry",
    "Lines",
    "Points",
    "ScriptError",
    "Shapes",
    "Sketch",
    "Stroke",
    "falloff",
    "np",
    "param",
    "vec",
]
