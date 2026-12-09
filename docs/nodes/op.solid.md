---
title: Solid Colour
node: op.solid
group: generator
category: generate
summary: A page of one colour at one opacity. A layer's source, reached from Layer, Add.
thumbnail: img/solid-thumb.webp
---

# Solid Colour

<!-- generated:begin — preset-docs rewrites this block; write outside it -->
A page of one colour at one opacity. A layer's source, reached from Layer, Add.

| Control | Range | Default | What it does |
|---|---|---|---|
| Colour | text | #000000 | The colour the layer is filled with. |
| Opacity | 0 to 1 | 1 | How solid the fill is. 0 is transparent; 1 is fully opaque. |
<!-- generated:end -->

## Using it

Solid Colour is a layer, not a modifier: Layer, Add, Solid Colour puts a page of flat colour on top of the stack. Set the colour and opacity in the Properties panel. Resize the page and the layer resizes with it.

From there it behaves like any layer. Stack modifiers on it, change its blend mode, or use it as a mask, where white shows and black hides.

## Recipes

- **A tint over everything.** Add a Solid Colour on top, then set its blend mode to Multiply and lower its opacity.
- **A flat background.** Add a Solid Colour, then send it to the back.

## Examples

<!-- examples:begin — `just examples` rewrites this block; write outside it -->
![Solid Colour, "A tint over everything": Colour #5b8fd9, Opacity 0.7, Multiply blend](img/solid-recipe.webp)

*A tint over everything: Solid Colour (Colour #5b8fd9, Opacity 0.7), Multiply blend.*
<!-- examples:end -->
