---
title: Contour
node: op.contour
group: modifier
category: print
summary: "Draw a pen line where the picture jumps: round a figure's outline, along edges in its tone, or where a layer it follows steps. Stack two for a heavy outline over fine inner lines."
thumbnail: img/contour-thumb.webp
---

# Contour

<!-- generated:begin — preset-docs rewrites this block; write outside it -->
Draw a pen line where the picture jumps: round a figure's outline, along edges in its tone, or where a layer it follows steps. Stack two for a heavy outline over fine inner lines.

| Control | Range | Default | What it does |
|---|---|---|---|
| Enabled | on or off | on | Turns the effect on or off without losing its settings. |
| Source | edge, tone | edge | What the line follows: the outline of the figure (its own alpha), or edges between light and dark. Not used while the line follows a layer. |
| Threshold | 0.1 to 1, or more | 0.5 | Lower draws more. For the outline, how solid a pixel must be to count as the figure: 0.5 sits on its edge. For tone or a followed layer, how big a jump it takes. |
| Line width | 0.5 to 64 | 4 | Width of the line in document pixels. |
| Smallest piece | 0 to 200, or more | 8 | Pieces of line smaller than this across, in document pixels, are left out. 0 keeps everything. |
| Ink colour | text | #000000 | Colour of the line. |
| Paper is transparent | on or off | off | Leaves only the line, with everything else transparent. Off draws the line on the picture. |

Slots: `mask`, `driver`.
<!-- generated:end -->

## Using it

Adds a pen line to the picture. The picture stays as it was and the line is drawn on top, so Hatch followed by Contour keeps its hatching under the line.

**What the line follows.**

- **Source edge**: the figure's own outline, holes included. It needs transparency around the figure, such as a cut-out or a mask. A picture that is solid to its borders gets no line.
- **Source tone**: edges between light and dark, read over white paper.
- **Line follows a layer**: where another layer jumps. Follow a depth layer and the line marks where one part passes in front of another, while a surface that only turns away gets none. The followed layer is read as 8-bit grey, so two parts of the same value have no line between them. The layer can stay hidden. **Source** is not used while following.

**As you turn it.**

- **Threshold** is how much it takes to draw. For the outline it is how solid a pixel must be to count as the figure. For tone or a followed layer, lower finds smaller jumps.
- **Line width** is in document pixels, and the line is centred on the edge, so half of it sits outside the figure.
- **Smallest piece** drops specks and short stray strokes.

**Where to put it in the stack.**

- After Hatch, so the line stays solid.
- A Tone contour goes before any other Contour. After one, it traces both sides of the earlier line.
- Hatch with **Paper is transparent** on leaves every stroke with its own edge, and an outline would trace them all. Put the Contour on a copy of the figure instead, with its own **Paper is transparent** on, above the hatched one.

## Recipes

- **Inked figure.** Hatch, then Contour at Line width 6.
- **Heavy outline, fine inner lines.** Contour with Source edge at Line width 6, then a second Contour following a depth layer at Line width 2, Threshold 0.35.

## Examples

<!-- examples:begin — `just examples` rewrites this block; write outside it -->
![Contour at its defaults](img/contour-defaults.webp)

*Defaults.*

![Contour, "Inked figure": Hatch (Spacing 7, Pen width 0.7, Gamma 1.6), then Contour (Line width 6)](img/contour-recipe.webp)

*Inked figure: Hatch (Spacing 7, Pen width 0.7, Gamma 1.6), then Contour (Line width 6).*
<!-- examples:end -->
