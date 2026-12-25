---
title: Chromatic Aberration
node: op.chromatic_aberration
group: modifier
category: distort
summary: "Split the red, green and blue apart: one shift each, or a cheap lens that splits more towards the edges."
thumbnail: img/chromatic_aberration-thumb.webp
---

# Chromatic Aberration

<!-- generated:begin — preset-docs rewrites this block; write outside it -->
Split the red, green and blue apart: one shift each, or a cheap lens that splits more towards the edges.

| Control | Range | Default | What it does |
|---|---|---|---|
| Enabled | on or off | on | Turns the effect on or off without losing its settings. |
| Mode | Shift (`shift`), Radial (`radial`) | Shift (`shift`) | Shift moves each channel one way. Radial grows the split outward from a centre. |
| Red distance | 0 to 64, or more | 6 | How far the red channel moves, in document pixels. 0 leaves it in place. |
| Red angle | 0 to 360, or more | 0 | Which way the red channel moves, in degrees: 0 is right, 90 is down. |
| Green distance | 0 to 64, or more | 0 | How far the green channel moves, in document pixels. 0 leaves it in place. |
| Green angle | 0 to 360, or more | 90 | Which way the green channel moves, in degrees: 0 is right, 90 is down. |
| Blue distance | 0 to 64, or more | 6 | How far the blue channel moves, in document pixels. 0 leaves it in place. |
| Blue angle | 0 to 360, or more | 180 | Which way the blue channel moves, in degrees: 0 is right, 90 is down. |
| Spread | 0 to 128, or more | 12 | How far red moves out and blue moves in at the farthest corner, in document pixels. |
| Centre across | 0 to 1, or more | 0.5 | Where the split is nothing, from 0 (left) to 1 (right). |
| Centre down | 0 to 1, or more | 0.5 | Where the split is nothing, from 0 (top) to 1 (bottom). |
| Ghosts | 0 to 4, or more | 0 | Extra faint copies of the split, each further out. 0 is none. |
| Ghost strength | 0 to 1, or more | 0.5 | How strong each copy is next to the one before. Higher keeps the far copies visible. |

Slots: `mask`.
<!-- generated:end -->

## Using it

Splits the picture's red, green and blue apart, so edges pick up coloured fringes. Add it to a layer with **Add modifier**.

### To shift the channels

1. Leave **Mode** on Shift.
2. Set a distance and an angle for each channel. A channel at distance 0 stays where it is.

The defaults move red 6 px to the right and blue 6 px to the left, and leave green.

### To make it look like a cheap lens

1. Set **Mode** to Radial.
2. Raise **Spread**.
3. Move **Centre across** and **Centre down** if the sharp spot shouldn't be in the middle.

Red is magnified and blue shrunk about the centre, so there is no split there and the most at the farthest corner.

### Settings

- **Mode** Chooses how the channels move. Each mode greys out the other's settings.
- **Red, Green and Blue distance** Set how far each channel moves, in document pixels. Shift only.
- **Red, Green and Blue angle** Set which way each channel moves: 0 is right, 90 is down, 180 is left, 270 is up. Shift only.
- **Spread** Sets how far red moves out and blue moves in at the farthest corner, in document pixels. Radial only.
- **Centre across** and **Centre down** Place the point where the split is nothing. Radial only.
- **Ghosts** Adds up to four fainter copies of the split, each one further out than the last.
- **Ghost strength** Sets how strong each copy is next to the one before it.

### Cut-outs

The fringes spill past the layer's outline: a cut-out gets coloured edges outside its shape. Where a shifted channel would read past the edge of the canvas, the edge pixel repeats.

To break an image into patches with different splits, make several selections and give each its own Chromatic Aberration with that selection as its mask, or use [Glitch Blocks](op.glitch_blocks.md).

## Recipes

- **Slight misalignment.** Red distance 2.5, Blue distance 2.5.
- **Three ways.** Red distance 16 at 210, Green distance 16 at 90, Blue distance 16 at 330.
- **Cheap lens.** Mode Radial, Spread 36, Ghosts 2.
- **Echo.** Red distance 14, Blue distance 14, Ghosts 3.

## Examples

<!-- examples:begin — `just examples` rewrites this block; write outside it -->
![Chromatic Aberration at its defaults](img/chromatic_aberration-defaults.webp)

*Defaults.*

![Chromatic Aberration, "Cheap lens": Mode Radial, Spread 36, Ghosts 2](img/chromatic_aberration-recipe.webp)

*Cheap lens: Chromatic Aberration (Mode Radial, Spread 36, Ghosts 2).*
<!-- examples:end -->
