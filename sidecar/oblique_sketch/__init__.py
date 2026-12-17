"""The API a sketch script imports (sketchbook story 1: Points, Lines, strokes and params).

`Shapes`, `Field`, `Image`, `space` and the vector helpers aren't here yet, so a script that
imports one fails at describe with Python's own ImportError naming it.
"""

import numpy as np

from .data import Geometry, Lines, Points, Stroke
from .errors import ScriptError
from .sketch import Sketch, param

__all__ = [
    "Geometry",
    "Lines",
    "Points",
    "ScriptError",
    "Sketch",
    "Stroke",
    "np",
    "param",
]
