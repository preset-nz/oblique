---
title: Glitch Blocks
node: op.glitch_blocks
group: modifier
category: distort
summary: "Break the picture into slipped blocks: shifted sideways, colour split, some swapped, inverted or crushed."
thumbnail: img/glitch_blocks-thumb.webp
---

# Glitch Blocks

<!-- generated:begin — preset-docs rewrites this block; write outside it -->
Break the picture into slipped blocks: shifted sideways, colour split, some swapped, inverted or crushed.

| Control | Range | Default | What it does |
|---|---|---|---|
| Enabled | on or off | on | Turns the effect on or off without losing its settings. |
| Blocks | 0 to 120, or more | 32 | How many blocks. Each new one lands on top of the ones before. 0 leaves the picture untouched. |
| Smallest block | 0.01 to 1, or more | 0.06 | The shortest a block's long side gets, as a share of the picture's longer side. |
| Largest block | 0.01 to 1, or more | 0.5 | The longest a block's long side gets, as a share of the picture's longer side. |
| Horizontal | 0 to 1, or more | 0.85 | The blocks' shape. 1 is wide thin strips, 0.5 is near square, 0 is tall slivers. |
| Strength | 0 to 1, or more | 0.5 | How far the blocks slide and how wide their colour split is. 0 turns the effect off. |
| Colour swaps | 0 to 1, or more | 0.2 | Share of blocks with their channels swapped or inverted. |
| Crushed | 0 to 1, or more | 0.2 | Share of blocks crushed to coarse pixels and eight levels a channel. |
| Seed | 0 to 2147483647, or more | 0 | Changes where the blocks fall and what each does. |

Slots: `mask`.
<!-- generated:end -->

## Using it

Breaks the picture into slipped rectangles, the way a damaged signal does. Add it to a layer with **Add modifier**.

### To break up an image

1. Add Glitch Blocks to the layer.
2. Set **Blocks** and **Strength** for how much damage there is.
3. Change **Seed** until the blocks fall where you want them.

Raising **Blocks** adds new ones on top and leaves the others where they are.

### Settings

- **Blocks** Sets how many rectangles there are. 0 leaves the picture untouched.
- **Smallest block** and **Largest block** Set the range of the blocks' long side, as a share of the picture's longer side. Small ones are more common than large ones.
- **Horizontal** Sets their shape: 1 is wide thin strips, 0.5 near square, 0 tall slivers.
- **Strength** Sets how far blocks slide sideways and how wide their colour split is. 0 turns the effect off.
- **Colour swaps** Sets the share of blocks with their channels swapped or inverted.
- **Crushed** Sets the share of blocks turned to coarse pixels in eight levels a channel.
- **Seed** Changes where the blocks fall and what each one does.

Blocks overlap, and each one works on what the ones before it left, so damage builds up.

Every size is a share of the picture, so a draft preview shows the same blocks as the final render.

### Cut-outs

A block moves the layer's transparency with its content: it slides a slab of the shape and can leave a hole behind. No rectangle appears where the layer was empty. A block that reads past one side of the canvas wraps round to the other.

To keep the damage to one part of the picture, make a selection and give the modifier that mask.

## Recipes

- **A few slips.** Blocks 10, Strength 0.2, Colour swaps 0, Crushed 0.
- **Broken signal.** Blocks 50, Strength 0.8.
- **Fine static.** Blocks 120, Smallest block 0.02, Largest block 0.12.
- **Big slabs.** Blocks 8, Smallest block 0.3, Largest block 0.9.

## Examples

<!-- examples:begin — `just examples` rewrites this block; write outside it -->
![Glitch Blocks at its defaults](img/glitch_blocks-defaults.webp)

*Defaults.*

![Glitch Blocks, "Broken signal": Blocks 50, Strength 0.8, Seed 3](img/glitch_blocks-recipe.webp)

*Broken signal: Glitch Blocks (Blocks 50, Strength 0.8, Seed 3).*
<!-- examples:end -->
