"""Specks drawn as sprites: the puff (3), the layer's own first sprite (4) and its file (5), with a
`value` that runs across the page so a palette picks their colour."""

from oblique_sketch import Points, Sketch, param


class Specks(Sketch):
    units = param.units("px")
    tones = param.palette()
    marks = param.sprites()

    def generate(self):
        w, h = self.page.size
        n = 600
        xy = self.rng.uniform([0, 0], [w, h], size=(n, 2))
        specks = Points(xy, size=14)
        specks["sprite"] = self.rng.integers(3, 6, size=n)
        specks["value"] = xy[:, 0] / w
        specks["angle"] = self.rng.uniform(0, 360, size=n)
        specks["opacity"] = 0.6
        return specks
