---
title: Worn Tape
node: op.vhs
group: modifier
category: distort
summary: "A still from a worn videotape: wobbling rows, creases, head-switching noise, colour bleed and a rolling beat."
thumbnail: img/vhs-thumb.webp
---

# Worn Tape

<!-- generated:begin — preset-docs rewrites this block; write outside it -->
A still from a worn videotape: wobbling rows, creases, head-switching noise, colour bleed and a rolling beat.

| Control | Range | Default | What it does |
|---|---|---|---|
| Enabled | on or off | on | Turns the effect on or off without losing its settings. |
| Amount | 0 to 1, or more | 1 | Scales every fault together. 0 leaves the picture untouched. |
| Wobble | 0 to 1, or more | 0.4 | How far the rows drift sideways. |
| Creases | 0 to 6, or more | 2 | How many creases cross the tape. |
| Tear | 0 to 1, or more | 0.5 | How badly a crease pulls its rows sideways and drops out. |
| Bottom noise | 0 to 1, or more | 0.5 | The head-switching band at the foot of the frame: skewed rows full of static. |
| Colour bleed | 0 to 1, or more | 0.5 | Splits red from blue sideways and smears colour to the right. |
| Brightness beat | 0 to 1, or more | 0.25 | Soft bands of light and dark that roll down the frame. |
| Phase | 0 to 100, or more | 0 | Moves the tape on. Near values are near moments, so it can be stepped to animate. |
| Seed | 0 to 2147483647, or more | 0 | Changes where the faults fall. |

Slots: `mask`.
<!-- generated:end -->

## Using it

Turns a picture into a still from a worn videotape. Add it to a layer with **Add modifier**.

### To age a picture

1. Add Worn Tape to the layer.
2. Set **Amount** for how worn the tape is overall.
3. Change **Seed** to move the faults, and **Phase** to pick the moment you like.

### Settings

- **Amount** Scales every fault together. 0 leaves the picture untouched.
- **Wobble** Sets how far the rows drift sideways.
- **Creases** Sets how many creases cross the tape.
- **Tear** Sets how badly a crease pulls its rows aside and how many white streaks it leaves.
- **Bottom noise** Sets the head-switching band at the foot of the frame: rows skewed to one side and full of static.
- **Colour bleed** Splits red from blue sideways and smears colour to the right of the detail it belongs to.
- **Brightness beat** Sets soft bands of light and dark down the frame. They roll as **Phase** changes.
- **Phase** Moves the tape on in time. Near values are near moments of the same tape.
- **Seed** Changes where the faults fall.

The faults are sized against the frame, so they look the same on a small picture and a large one, and a draft preview shows what the final render will.

### A sequence of frames

Export the picture, raise **Phase** by about 1, export again, and keep every other setting. Played in order, the creases drift down, the wobble moves and the static is new each time.

### Off the tape, and cut-outs

Where a row has slid, what it uncovers is flat grey. On a cut-out that stops short of the canvas edge there is no grey: the shape moves and the rest stays empty. Its colour split spills past the outline. The **Bottom noise** band only marks what is there, so a shape that doesn't reach the foot of the canvas shows none of it.

## Recipes

- **Lightly played.** Wobble 0.2, Creases 0, Bottom noise 0.25, Colour bleed 0.25, Brightness beat 0.1.
- **Chewed tape.** Wobble 0.8, Creases 4, Tear 0.8, Colour bleed 0.7.
- **Colour bleed only.** Wobble 0, Creases 0, Bottom noise 0, Brightness beat 0, Colour bleed 1.

## Examples

<!-- examples:begin — `just examples` rewrites this block; write outside it -->
![Worn Tape at its defaults](img/vhs-defaults.webp)

*Defaults.*

![Worn Tape, "Chewed tape": Wobble 0.8, Creases 4, Tear 0.8, Colour bleed 0.7, Seed 3](img/vhs-recipe.webp)

*Chewed tape: Worn Tape (Wobble 0.8, Creases 4, Tear 0.8, Colour bleed 0.7, Seed 3).*
<!-- examples:end -->
