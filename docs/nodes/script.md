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
| Seed | 0 to 4294967295 | 0 | The script's random seed: the same seed draws the same picture. |
| Units | mm, px, unit | mm | What the script's coordinates mean: millimetres at 300 dpi, document pixels, or 0 to 1 across the page. |
| Colour | colour | #000000 | What a point or line without a colour of its own is drawn in. |
| Line width | 0 to 1000 | 0.3 | How wide a line without a width of its own is, in the script's units. |
| Palette | structured | empty | The colours a point's value picks from: stops from 0 to 1, with the colour at each. A point with a colour of its own ignores it. |

References: `file`.
<!-- generated:end -->

## Using it
