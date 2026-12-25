---
title: Script
node: script
group: generator
summary: A Python file that places points and lines; Oblique draws them.
---

# Script

<!-- generated:begin — preset-docs rewrites this block; write outside it -->
A Python file that places points and lines; Oblique draws them.

| Control | Range | Default | What it does |
|---|---|---|---|
| Params | structured | empty | The script's own settings, by name. |
| Seed | 0 to 4294967295 | 0 | The script's random seed: the same seed draws the same picture. Shows when the script declares it. |
| Units | mm, px, unit | mm | What the script's coordinates mean: millimetres at 300 dpi, document pixels, or 0 to 1 across the page. Shows when the script declares it. |
| Colour | colour | #000000 | What a point or line without a colour of its own is drawn in. Shows when the script declares it. |
| Line width | 0 to 1000 | 0.3 | How wide a line without a width of its own is, in the script's units. Shows when the script declares it. |
| Palette | structured | empty | The colours a point's value picks from: stops from 0 to 1, with the colour at each. A point with a colour of its own ignores it. Shows when the script declares it. |

References: `file`.
<!-- generated:end -->

## Using it

The controls are declared in the script. Seed, Units, Colour, Line width, Palette and the Sprites list each show only when the script declares them, with `param.seed`, `param.units`, `param.ink`, `param.line_width`, `param.palette` and `param.sprites`, and they sit with the script's own settings in the order they're written. Each takes the default the script gives it until you set a value; a sprite list starts empty. A script that declares none of them has none of these controls and draws with seed 0, millimetres, black, a width of 0.3, a point's value read from black to white and only the four built-in sprites. A value you have set, and the sprites you have added, are kept while their declaration is away, and apply again when the declaration returns.
