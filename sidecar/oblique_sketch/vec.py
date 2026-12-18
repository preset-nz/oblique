"""Vector helpers for the moves every sketch makes, as the core API doc describes them.

They work on anything that holds 2D vectors along its last axis: an `(N, 2)` array, a single
`(2,)` vector, `pts.xy`. Angles are degrees, 0 pointing right and 90 up the page, turning
anticlockwise as you see it, though the page's y runs down."""

from __future__ import annotations

import numpy as np

from .errors import ScriptError


def _vectors(a, who):
    a = np.asarray(a, dtype=float)
    if a.ndim == 0 or a.shape[-1] != 2:
        raise ScriptError(
            f"{who}: needs 2D vectors (an array shaped (N, 2)), got shape {a.shape}."
        )
    return a


def length(a):
    """How long each vector is."""
    a = _vectors(a, "length")
    return np.hypot(a[..., 0], a[..., 1])


def angle(a):
    """Each vector's direction in degrees: 0 right, 90 up the page, 180 left, -90 down."""
    a = _vectors(a, "angle")
    # `0.0 - y` and not `-y`: a left-pointing (-1, 0) must read 180, never -180
    return np.degrees(np.arctan2(0.0 - a[..., 1], a[..., 0]))


def normalised(a):
    """The same directions at length 1; a zero vector stays zero."""
    a = _vectors(a, "normalised")
    n = length(a)[..., None]
    return np.where(n > 0, a / np.where(n > 0, n, 1.0), 0.0)


def perp(a):
    """Turned a quarter anticlockwise as you see it: right becomes up."""
    a = _vectors(a, "perp")
    return np.stack([a[..., 1], -a[..., 0]], axis=-1)


def rotated(a, deg):
    """Turned by `deg` degrees (a number, or one per vector), anticlockwise as you see it."""
    a = _vectors(a, "rotated")
    r = np.radians(np.asarray(deg, dtype=float))
    c, s = np.cos(r), np.sin(r)
    return np.stack(
        [a[..., 0] * c + a[..., 1] * s, -a[..., 0] * s + a[..., 1] * c], axis=-1
    )


def from_angle(deg, length=1):
    """Vectors from angles in degrees (0 right, 90 up the page), `length` long."""
    r = np.radians(np.asarray(deg, dtype=float))
    n = np.asarray(length, dtype=float)
    return np.stack([np.cos(r) * n, -np.sin(r) * n], axis=-1).view(Vec)


class Vec(np.ndarray):
    """An `(N, 2)` array of vectors with the helpers as methods. Otherwise an ordinary array.
    `pts.xy` is one."""

    def length(self):
        return length(self)

    def angle(self):
        return angle(self)

    def normalised(self):
        return normalised(self).view(Vec)

    def perp(self):
        return perp(self).view(Vec)

    def rotated(self, deg):
        return rotated(self, deg).view(Vec)


def falloff(d, reach, shape="gauss"):
    """1 at distance 0, fading to 0 by `reach`. `shape` is "gauss" (a bell, about 2% left at
    `reach`), "linear" or "smooth" (an ease). A negative distance counts as 0."""
    reach = np.asarray(reach, dtype=float)
    if np.any(reach <= 0):
        raise ScriptError("falloff: reach must be more than 0.")
    t = np.maximum(np.asarray(d, dtype=float), 0.0) / reach
    if shape == "gauss":
        return np.exp(-((2.0 * t) ** 2))
    if shape == "linear":
        return np.maximum(1.0 - t, 0.0)
    if shape == "smooth":
        u = np.minimum(t, 1.0)
        return 1.0 - u * u * (3.0 - 2.0 * u)
    raise ScriptError(
        f"falloff: no shape {shape!r}; the shapes are 'gauss', 'linear' and 'smooth'."
    )
