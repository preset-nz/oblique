"""Swirl: specks blown round the middle on a curling wind, drawn as dots with faint trails."""

from oblique_sketch import Geometry, Lines, Points, Sketch, Stroke, np, param


class Swirl(Sketch):
    """Specks blown round the middle on a curling wind. Dots where they end, faint trails behind."""

    # the specks
    count = param.int(3_000, min=100, max=50_000, label="Specks")
    steps = param.int(
        80,
        min=1,
        max=400,
        label="Steps per speck",
        description="How far each speck travels.",
    )

    # the wind
    eddy = param.length(40, min=5, max=200, label="Eddy size")
    gust = param.float(0.6, min=0, max=2, label="Wind")
    spin = param.float(
        1.0,
        min=-3,
        max=3,
        label="Spin",
        description="How fast the wind circles the middle. Negative turns the other way.",
    )
    reach = param.length(60, min=5, max=300, label="Reach")

    # the look
    size = param.length(0.6, min=0.1, max=5, label="Speck size")
    trails = param.bool(True, label="Trails")
    dashed = param.bool(
        False, label="Dashed trails", disabled_when=trails.equals(False)
    )
    ink = param.ink(label="Colour")
    seed = param.seed()

    def generate(self):
        w, h = self.page.size
        eye = np.array([w / 2, h / 2])
        xy = (
            eye
            + self.rng.child("start").normal(size=(self.count, 2)) * self.reach * 0.9
        )
        phase = self.rng.child("wind").uniform(0, 2 * np.pi, (3, 2))

        path = [xy]
        for _ in range(self.steps):  # a loop over steps, not over points
            xy = xy + self.wind(xy, eye, phase)
            path.append(xy)
        path = np.stack(path, axis=1)  # (count, steps + 1, 2)

        specks = Points(xy)
        specks["size"] = self.size * self.rng.child("size").uniform(
            0.5, 1.5, len(specks)
        )
        specks["opacity"] = 0.8
        out = Geometry(points={"specks": specks})

        if self.trails:
            lines = Lines.polylines(list(path))
            lines["width"] = self.size * 0.3
            lines["opacity"] = 0.15
            if self.dashed:
                lines.strokes = [
                    Stroke(dash=(self.size * 2, self.size * 2), cap="round")
                ]
            out.lines["trails"] = lines

        self.log.info(f"{len(specks)} specks, {self.steps} steps")
        return out

    def wind(self, xy, eye, phase):
        """A curling wind from three waves, plus a spin round the eye that fades past its reach."""
        k = 2 * np.pi / self.eddy
        x, y = xy[:, 0] * k, xy[:, 1] * k
        u = np.zeros(len(xy))
        v = np.zeros(len(xy))
        for i, (a, b) in enumerate(
            phase
        ):  # the curl of a sum of waves: it circles, never piles up
            f = 2.0**i
            u += np.sin(f * x + a) * np.cos(f * y + b) / f
            v -= np.cos(f * x + a) * np.sin(f * y + b) / f
        flow = np.stack([u, v], axis=1) * self.gust

        offset = xy - eye
        d = np.linalg.norm(offset, axis=1, keepdims=True)
        round_eye = np.concatenate(
            [offset[:, 1:], -offset[:, :1]], axis=1
        ) / np.maximum(d, 1e-9)
        return flow + round_eye * self.spin * np.exp(-((d / self.reach) ** 2))
