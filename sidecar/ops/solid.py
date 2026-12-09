"""`solid` — a generator: one colour at one opacity over the whole page.

The first op in the `generate` category (Epic 30). It is a layer's source, not a modifier: the
layer's source is a transparent page the size of the level, this op draws on it, and the layer's
modifiers run after. It ignores the input's pixels and takes only its size. Colour params are
opaque (`hex_to_rgb01` rejects `#rrggbbaa`), so the alpha is the separate `opacity` float.
"""

from __future__ import annotations

from typing import Any

import numpy as np

from ops import P, hex_to_rgb01, op

_DEFAULT_COLOUR = "#000000"
_DEFAULT_COLOUR_RGB01 = hex_to_rgb01(_DEFAULT_COLOUR, (0.0, 0.0, 0.0))


@op(
    "solid",
    category="generate",
    label="Solid Colour",
    description="A page of one colour at one opacity. A layer's source, reached from Layer, Add.",
    writes_alpha=True,
    params=[
        P(
            "colour",
            "color",
            default=_DEFAULT_COLOUR,
            label="Colour",
            description="The colour the layer is filled with.",
        ),
        P(
            "opacity",
            "float",
            min=0.0,
            max=1.0,
            hard_max=True,
            default=1.0,
            step=0.01,
            widget="slider",
            label="Opacity",
            description="How solid the fill is. 0 is transparent; 1 is fully opaque.",
        ),
    ],
)
def solid(img: np.ndarray, params: dict[str, Any]) -> np.ndarray:
    try:
        opacity = float(params.get("opacity", 1.0))
    except (TypeError, ValueError):
        opacity = 1.0
    if not np.isfinite(opacity):
        opacity = 1.0
    opacity = max(0.0, min(1.0, opacity))

    r, g, b = hex_to_rgb01(params.get("colour", _DEFAULT_COLOUR), _DEFAULT_COLOUR_RGB01)
    pixel = np.array(
        [round(r * 255.0), round(g * 255.0), round(b * 255.0), round(opacity * 255.0)],
        dtype=np.uint8,
    )
    out = np.empty(img.shape, dtype=np.uint8)
    out[...] = pixel
    return out
