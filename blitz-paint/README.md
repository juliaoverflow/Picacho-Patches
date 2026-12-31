# blitz-paint

Upstream: [`blitz-paint`](https://crates.io/crates/blitz-paint) 0.3.0-beta.8,
from [DioxusLabs/blitz](https://github.com/DioxusLabs/blitz).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to the Blitz authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Inline gradient backgrounds

`draw_inline_backgrounds` in `src/text.rs`, and the row and row-group colors
in `draw_table_row_backgrounds` (`src/render/background.rs`). Upstream paints
an inline box's `background-color` but not its `background-image`. Emails'
dark styles commonly set `background: linear-gradient(c, c)` on an element
whose light `background-color` comes from a later rule; browsers paint the
gradient over that color, so the element is dark. Without the gradient, a
`<span>` such as a tracking number showed white text on a white box. The patch
paints an inline box's gradient layers over its background color, and gives a
table row or row group whose top layer is a one-color gradient that color
(behind a cell's rounded corners, the light color showed as triangles).

Remove when upstream paints inline background images.

### 0002 Anonymous table rows

`draw_table_row_backgrounds` in `src/render/background.rs`. A block directly
in a table is laid out in an anonymous row of its own (blitz-dom's 0005),
whose `node_id` is the block itself. Its background is the block's, painted
as the cell's; as a row's it would be painted again behind it. Rows marked
`anonymous` paint no row background. Needs blitz-dom's 0005.

Remove with blitz-dom's 0005.

### 0003 SVG image layers

`render_svg_image` in `src/render.rs` (drawn inside `draw_svg_image`'s
isolated group, for an `<img>`'s SVG, an SVG background layer and an inline
`<svg>`) and `is_image_layer` in `src/lib.rs`. A raster image is
recorded as one image fill, but an SVG image as ordinary fills and strokes,
which a consumer of the recorded scene couldn't tell from the document's
own drawing. Picacho recolors the scene for dark reading and leaves images
alone, so SVG logos were recolored and photos weren't. SVG images are now
drawn inside an even-odd layer clipped to the image's viewport (nothing else
pushes an even-odd layer), which `is_image_layer` recognizes. Clipping to the
viewport is what browsers do for SVG used as an image.

Remove when upstream marks image content in the scene it records.

### 0004 Paint budget

`src/budget.rs`. Gradient layers, box shadows and text shadows are recorded
for every box or run of text they apply to, so a few kilobytes of CSS took
gigabytes: 1,000 layers on 3,000 elements, 6 GB and 13 s. One `paint_scene`
(sub-documents included) now has 100,000 units for them together: one for each
gradient fill, color stop and 10,000 pixels filled; 3 for a box shadow and a
text shadow, 30 for a blurred text shadow, plus their pixels and a unit for
each 16 glyphs a text shadow draws again. A mask costs one for each layer.
Past that no more of them are painted; backgrounds' colors, pictures, borders
and text are.

Past the budget an element whose gradients can't be paid for still gets a flat
fill in the first color of an opaque linear one that covers it (inline boxes
too), so light text keeps its ground.

A block's lines are all walked whether they show or not, so inline backgrounds,
text shadows and text masks skip the lines off the page before anything is
taken.

Layers under an opaque linear gradient that covers the whole box aren't made
at all, and an element has at most four `background-clip: text` groups, each of
which draws its text again. Nested elements draw it once for each level: the
glyphs of each drawing are paid for (a unit for 16), and once nothing is left
no new group starts.

`background-repeat: space` (backgrounds and masks) fills once for each tile:
tiles are paid for, one unit each, and past 500 of them, or past the budget,
the layer is drawn as `repeat` is.

blitz-paint has no tests of its own: Picacho's
`display/html/paint_budget_tests.rs` checks this.

Remove when upstream bounds what one scene may record.

### 0005 Shrunk pictures

`to_peniko_image` and the two places that draw a picture (`src/render.rs`,
`src/render/background.rs`) go by the pixels `RasterImageData` holds, which
blitz-dom's 0012 may make fewer than the picture's own size. Needs that patch.

Remove with blitz-dom's 0012.

### 0006 Inline text clips

`draw_inline_backgrounds` in `src/text/parley.rs`, with the charge for a
block's text clip in `src/render/background.rs`. It didn't look at
`background-clip: text`, so a gradient heading in a `<span>` or `<a>` was
painted as a solid bar, its transparent text unseen (on a block it worked).
The layers clipped to the text are now drawn into the glyphs of the element
and of the elements in it, run by run. Past the paint budget the text is
drawn in the color of the topmost opaque gradient, or the background color.
The two layers a run or a block is clipped with are paid for by their area,
the first 16 layers of an inline element are looked at,
and the flat ground is taken from layers clipped as what is drawn.

0004's charges by area go by the size painted: that of a run's fill,
past its advance, and that of any box once CSS transforms apply.
A blurred text shadow pays for the room its blur takes,
and a CSS mask's layers for the element's size.

Remove when upstream clips inline backgrounds to their text.

### 0007 Decoration budget

`draw_decoration_line` in `src/text_decorations.rs`. A wavy, dotted or dashed
line was made curve by curve and mark by mark over its whole length, shown or
not, so one line of text spread far apart took gigabytes, and nested
decorations over many lines took as much in plain fills. Only the part near
what is shown is made now, cut at a whole period so the pattern stands where it
did, and coordinates that aren't finite or are past 1e16 draw nothing. Each
decoration costs a unit of 0004's budget, and each dozen waves, or two dots
or dashes, another; a line whose pattern can't be paid for, or thicker than 1,000 pixels,
is drawn solid, and none once nothing is left. Needs 0004.

Picacho's `display/html/decoration_tests.rs` checks this.

Remove when upstream bounds what one scene may record.

### 0008 Marker fields

`draw_marker` in `src/render.rs` passes over the field blitz-dom's 0015 adds
to `ListItemLayout`. Needs that patch.

Remove with blitz-dom's 0015.

### 0009 Shared marker layouts

`stroke_text` in `src/text/parley.rs` and `draw_marker` in `src/render.rs`:
blitz-dom's 0016 gives alike list items one marker layout, whose brush names
the first of them. A marker's runs are painted as its own item. Needs that
patch.

Remove with blitz-dom's 0016.

### 0010 SVG pictures drawn again

`src/svg_budget.rs`, `Budget::take_svg` and `draw_svg_image`. Every use of an
SVG puts its whole tree into the scene again, so small messages could take
gigabytes. A picture that isn't shown is passed over. Its first drawing in a paint is free; each one after
takes a unit of 0004's budget for four shapes, where path segments, gradient
stops and the pixels of embedded pictures weigh too, and is left out once the
budget is short. Needs 0004.

Picacho's `display/html/svg_budget_tests.rs` checks this.

Remove when upstream bounds what one scene may record.

### 0011 Clip paths and filters

`clip_path_shape` in `src/render/clip_path.rs`, and `paid_filters` in
`src/filters.rs`. A clip path and a filter are made anew for every element's
layer, so small messages could take gigabytes. Neither is made where no layer is left. A clip path takes a unit
of 0004's budget for 32 points and a filter one for each function; one that
can't be paid for is left out, as is a filter of more than 100 functions.
`backdrop-filter` and `clip-path: path()` go the same way. Needs 0004.

Picacho's `display/html/svg_budget_tests.rs` checks this.

Remove when upstream bounds what one scene may record.

### 0012 Dashes in SVG pictures

`src/svg_dashes.rs`, round the scene `render_svg_image` draws into. A stroke is
cut into all its dashes before anything is cut to what is painted, so small
messages could take gigabytes. A stroke that comes to more than 20,000 dashes, or to none that can be counted, is drawn
solid; the others take a unit of 0004's budget for four dashes, and are solid
once it is short. Patterns' strokes go the same way. Needs 0004.

Picacho's `display/html/svg_budget_tests.rs` checks this.

Remove when anyrender_svg or kurbo bounds dashes.

### 0013 What SVG pictures record

`src/svg_budget.rs` and `Budget::take_svg`. anyrender_svg draws an SVG's clip
paths, masks and patterns anew for everything that names them, and what a shape
or a layer keeps grows with the length of its edges, so small messages could
take gigabytes at a picture's first drawing. The first drawings of a paint now
come out of one allowance of a million shapes; a picture that doesn't fit is
left out, and what is left of the allowance halved. A shape counts once more
for each 64 pixels of edge, at the size it is drawn, in first drawings and in
those 0004's budget pays for. Needs 0010.

Picacho's `display/html/svg_budget_tests.rs` checks this.

Remove when anyrender_svg bounds what one SVG records.

### 0014 SVG counting: each axis, clip bounds, counting again

`src/svg_budget.rs`, `src/budget.rs`, `src/svg_dashes.rs`. A picture squeezed
along one axis is counted by each axis's own scale; a clip path's parts by the
bounds of what they clip, which they are drawn with; counting a picture again at
another scale goes no further than what is left of the budget, and halves it
when the count doesn't fit; and whether a pattern holds a dashed stroke is found
once for each pattern. Needs 0010, 0012 and 0013.

Remove when upstream bounds what one scene may record.

### 0015 Lines far from what is painted

`src/reach.rs`, `stroke_text` and `draw_inline_backgrounds` in
`src/text/parley.rs`. A block's lines were all recorded each time any part of
it was painted, so a long log or patch in one block cost each strip and each
printed page its whole length. A line is now passed over when it is further
from what is painted than its own height and 192 units, widened by what the
block's text shadows and decorations reach. Stacked marks that reach further
than that from their line are cut where the line itself is out of view.

Picacho's `display/html/long_text_tests.rs` checks this.

Remove when upstream paints a block's lines only where they show.

### 0016 A watch over painting

`render_element` and `paint_scene` in `src/render.rs`: a document's watch
(blitz-dom's 0021) is asked at each element painted, and a document given up,
whose boxes have no layout, isn't painted.

Picacho's `display/html/watch_tests.rs` checks this.

Remove with blitz-dom's 0021.

## Upgrading

```sh
scripts/vendor.sh rebuild blitz-paint <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
