---
title: Solid Colour
node: op.solid
group: modifier
category: generate
summary: A page of one colour at one opacity. A layer's source, reached from Layer, Add.
---

# Solid Colour

<!-- generated:begin — preset-docs rewrites this block; write outside it -->
A page of one colour at one opacity. A layer's source, reached from Layer, Add.

| Control | Range | Default | What it does |
|---|---|---|---|
| Enabled | on or off | on | Turns the effect on or off without losing its settings. |
| Colour | text | #000000 | The colour the layer is filled with. |
| Opacity | 0 to 1, or more | 1 | How solid the fill is. 0 is transparent; 1 is fully opaque. |

Slots: `mask`.
<!-- generated:end -->

## Using it

Solid Colour is a layer's source, not a modifier: you add it from Layer, Add, Solid Colour, and it makes a new layer the size of the page, filled with one colour, on top of the stack and selected. It is black and fully opaque to begin with. Pick a different colour or lower the opacity in the Properties panel. Dragging either one is a single undo step.

The layer has no picture file behind it, so saving and reopening the document brings it back as it was, and there is never a missing-file warning. It follows the page: change the page size and the layer stays page-sized.

Modifiers on the layer act on the filled pixels like any other layer's. Used as a layer mask, white shows and black hides, so a black solid hides what it masks and a white one shows it. An opacity of 0 makes the fill transparent, which hides with the alpha channel.

Solid Colour doesn't appear in the Add Modifier list.

## Recipes

- **A tint over everything.** Add a Solid Colour on top, then set its blend mode to Multiply and lower its opacity.
- **A flat background.** Add a Solid Colour, then send it to the back.
