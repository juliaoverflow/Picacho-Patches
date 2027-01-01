# blitz-dom

Upstream: [`blitz-dom`](https://crates.io/crates/blitz-dom) 0.3.0-beta.8, from
[DioxusLabs/blitz](https://github.com/DioxusLabs/blitz).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to the Blitz authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0002 Tables restacked for narrow screens

Emails restack their layout for narrow screens by giving tables or cells
another `display` in a media query, which upstream laid out wrongly:

- A row group or row outside a table (its table made `display: block`) is
  wrapped in an anonymous table in CSS. Upstream laid it out as a flex-like
  flow, putting its rows side by side. It is now laid out as a table of its
  own (`is_orphan_table_part` in `src/layout/construct.rs`; a row as the root
  in `build_table_context`, `src/layout/table.rs`).
- A block or inline box directly in a row (a cell made `display: block`) is
  wrapped in an anonymous cell in CSS. Upstream dropped it, so the row's
  content vanished. It is now laid out as that cell (`collect_table_cells`).
  Unlike CSS, consecutive inline boxes each get a cell rather than sharing one,
  and the anonymous table is as wide as its container, not shrink-to-fit.

Remove when upstream wraps orphaned table parts in anonymous boxes.

### 0004 Selection hits

`find_text_position` in `src/document.rs` and the text hit in
`Node::hit_inner` (`src/node/node.rs`). A press on a box inside an inline
root (an image) finds the text position in the inline root's coordinates
rather than the box's. And a text hit reports content-box coordinates, which
`text_offset_at_point` takes: upstream reported them less the line box's
vertical offset, which `text_offset_at_point` takes away again, so text in a
vertically centered cell was selected a line or more above the pointer.
(Since 0.3.0-beta.6 upstream hit-tests an inline root's children against its
border box itself, the rest of what this patch did.)

Remove when upstream finds text positions for boxes in inline roots and
takes the line's offset away once.

### 0005 Blocks in tables

`collect_table_cells` in `src/layout/table.rs`. Email templates (Klaviyo's
among them) lay columns out as `display: table-cell` divs in a
`display: table` div, and below 480 pixels make the columns
`display: block` to stack them. A block or inline box directly in a table or
row group is wrapped in an anonymous row and cell in CSS. Upstream dropped it,
so on a phone such an email showed almost nothing. Each such box now gets an
anonymous row of its own and is laid out as its cell (`TableRow::anonymous`,
whose `node_id` is the box), so restacked columns stack. Unlike CSS,
consecutive such boxes each get a row rather than sharing one. blitz-paint's
0002 depends on `TableRow::anonymous`.

Remove when upstream wraps blocks in tables in anonymous rows and cells.

### 0006 Email legacy attributes

`compute_presentational_hints` in `src/stylo/presentational_hints.rs`.
Email HTML is written with the presentational attributes of old HTML, which
upstream maps only partly (it maps `cellspacing`, `cellpadding`,
`valign`, `<font face size color>`, `<body text>` and `bgcolor` with the legacy
color rules itself, since 0.3.0-beta.8 the last three):

- `align` gave every element a `text-align`. On a table it centers or floats
  the table, not its content: `align="center"` now gives it auto margins
  (left and right float it, in the UA sheet) and its cells' text stays put.
  On an image (and other replaced elements) left and right float it and the
  other keywords set `vertical-align`. Keywords match case-insensitively, and
  `justify` justifies.
- `background` on the body and table parts is a background image.

Attribute values written into CSS are quoted, so an attribute can't add
declarations of its own.

Remove when upstream maps these attributes.

### 0007 Media device pixel ratio

`make_media_data` in `src/stylo/device.rs` and
`BaseDocument::set_media_device_pixel_ratio` in `src/document.rs`. Picacho
lays emails out in CSS pixels (a viewport scale of 1) and rasterizes them at
the screen's scale itself, so `resolution` and `-webkit-device-pixel-ratio`
media queries always saw 1, and emails' sharper images for HiDPI screens were
never used. The new setter gives `@media` rules the ratio to see without
changing the layout's scale; `None` keeps upstream's behavior.

Remove when upstream lets the media device pixel ratio differ from the
layout scale.

### 0008 Media preferences

`BaseDocument::set_media_preferences` (`src/document.rs`), with
`MediaPreferences` and `Contrast` (`src/stylo/device.rs`, exported): what
`prefers-reduced-motion` and `prefers-contrast` media queries see (Media
Queries 5 §11.3, §11.4), from the embedder's or the system's settings. They
are kept on the document and given to the device each time its media data
is updated, as 0007's pixel ratio is, through Stylo's own
`set_reduced_motion` and `set_contrast` (Stylo 0.25).

Remove when upstream passes these preferences to Stylo.

### 0009 SVG images stay inside

`parse_svg` in `src/util.rs` and `SvgImageData::from_data` in
`src/node/svg.rs`. usvg inflates gzip (SVGZ) to its end, so a few kilobytes
could stand for gigabytes: `from_data` refuses it, and an `<image>` inside
an SVG doesn't load a gzip-compressed `data:` picture. The embedder inflates
SVGZ itself, within its limits, before handing it over. usvg also no longer
reads files from disk (`resources_dir` is unset); since 0.3.0-beta.6
upstream resolves an `<image>`'s other addresses only from the document's
image cache, loaded through its net provider, rather than from disk.

Keep: Picacho relies on it for mail.

### 0010 SVG markup and pixel budget

`Node::svg_source` in `src/node/serialize.rs` and `parse_svg` in
`src/util.rs`:

- An inline `<svg>` is written out as XML for usvg, and the text of HTML's
  raw text elements (`<style>`, `<plaintext>`, `<xmp>`, …) was written
  unescaped, as HTML serialization does. Inside an `<svg>` they are reached
  through HTML integration points (`<desc>`, `<title>`, `<foreignObject>`),
  and what they hold is text in the DOM: written out raw, markup in it
  became elements of the SVG (an `<image>` the embedder never saw, and so
  never checked). XML output now escapes all text.
- Every picture an SVG holds (its `data:` pictures, those from the image
  cache, and those of SVGs inside it, read with the same options) is paid
  for from one budget: at most 40 megapixels each and 160 megapixels in all,
  read from the picture's header (`imagesize`, which usvg uses too) before
  usvg decodes it. A `data:` picture over 8 MiB, or whose size can't be read,
  is left out. Many pictures each within a limit could otherwise add up to
  gigabytes once decoded.

Keep: Picacho relies on it for mail.

### 0011 Table spans

`src/layout/table.rs`. Columns and rows are counted in `u16`: two cells with
`colspan=65535`, or 65,536 blocks in a `display: table` (0005), overflowed and
panicked. `colspan` and `<col span>` are held to 1,000, as HTML holds them,
`<col>` elements make at most 10,000 columns together (Taffy lays out no more),
and the counts saturate: what comes past the last row goes in it.

Remove when upstream counts them without overflow.

### 0012 Pictures kept no larger than shown

`src/net.rs`, `set_picture_limit` in `src/document.rs`, and `pixels` and
`source` of `RasterImageData`. Every picture was decoded and kept at its full
size: a photo from a phone, shown 600 pixels wide, took 15 to 46 MB. With
`BaseDocument::set_picture_limit`, the most pixels across the document is shown
at, a wider `<img>` is shrunk as it's decoded (to no less than half that many
down), and its file is kept to decode it again when a wider view asks for more.
Its own size stays its size for layout. blitz-paint's 0005 draws such a
picture; without a limit nothing changes.

A picture with alpha is shrunk with its colors multiplied by it, so the color
of what is see-through doesn't darken the edges.

Remove when upstream decodes pictures at the size they're shown.

### 0013 Image layers

`MAX_IMAGE_LAYERS` and `PendingImage` in `src/document.rs`,
`flush_image_layers_from_style` in `src/layout/damage.rs` and
`needs_style_image_flush` in `src/stylo/traversal.rs`. An element's
`background-image` and `mask-image` layers had no limit, and each element
waiting for a picture was looked for in the list of all the others: 47 KB of
HTML (300 layers on 1,000 elements) took 21 s to lay out in a debug build.
The first 16 layers of an element are loaded now (the others aren't painted),
and the waiting elements are kept in a set.

Remove when upstream bounds them.

### 0014 Pictures shrunk by the area each pixel covers

`src/net.rs`. 0012 shrank with `imageops::thumbnail`, which reads pixel by
pixel and takes whole pixels only: a photo cost more to shrink than to
decode, and at 1.5 to 1 came out with uneven edges. Each pixel is now the mean
of the area it covers, parts of pixels by their share; whole rows are added up
first, which the compiler vectorizes, and a photo's RGB is read as the decoder
left it. Six photos of 2400 by 1600: 135 ms to 47.
A grey picture is read as it is too, and one shrunk past 256 to 1 in height
goes in two steps, or some rows would weigh nothing.

Remove with 0012.

### 0015 Generated text budget

`src/layout/generated.rs`, used by `pe_content_text` (`src/layout/construct.rs`)
and `marker_for_style` (`src/layout/list.rs`). A `content` string is copied
for each `::before` and `::after`, and a `list-style-type` string or symbol for
each list item, then shaped letter by letter, so small messages could take
gigabytes. A document now holds at most 1,000,000 such letters; past that a string is cut,
and so are all after it. What is replaced is given back, so laying a document
out again uses nothing up. Numbers and bullets aren't counted. The first 256
items of a `content` list are read.

Picacho's `display/html/generated_text_tests.rs` checks this.

Remove when upstream bounds generated text.

### 0016 Shared marker layouts

`collect_list_item_children` in `src/layout/list.rs`. Every list item with an
outside marker kept a text layout of its own, which cost a long list much
memory. Neighbours whose
markers have the same text, shaping and inherited text style share one. Needs
blitz-paint's 0009, which looks styles up on each item's own node.

Remove when upstream lays markers out only as painted, or shares them.

### 0017 Wide pictures asked for

`BaseDocument::has_picture_wider_than` in `src/document.rs`: whether 0012's
limit says anything about any picture, so that Picacho doesn't search every
page for pictures shown wider than the limit. Needs 0012.

Picacho's `display/html/picture_tests.rs` checks what depends on it.

Remove with 0012.

### 0018 Sibling positions

`Node::child_index` in `src/node/node.rs`, which every step from a node to its
sibling goes through, searched the parent's child list from the start. Selector
matching takes such steps for `:first-child`, `:nth-child`, `+` and `~`, so an
element with many children cost time with their square or cube. A node's place
is kept and checked against the list, and noted again for all siblings once it
no longer holds.

Remove when upstream looks places up without searching.

### 0019 Nested numbering, lists from before one

`src/layout/list.rs`. Each container numbered the items in it and in its
items, and each item did so again for its own, at a marker's layout each time.
An item that is a container of its own is now only counted, once. A marker's
number is signed, so `<ol start="0">`, a negative start and the largest one no
longer overflow; letters before `a` are numbers, as in CSS.

Picacho's `display/html/long_text_tests.rs` checks this.

Remove when upstream numbers each item once.

### 0020 Reversed lists

`src/layout/construct.rs`, `src/layout/list.rs`. `<ol reversed>` was read as
`reversed="true"` alone, so the usual form counted up; and a `start` was taken
for the last item's number. The attribute now counts by being there, and the
numbers go down from `start`, or from the number of the list's items. Needs
0019.

Picacho's `display/html/generated_text_tests.rs` checks this.

Remove when upstream numbers reversed lists as HTML says.

### 0021 A watch over a document's work

`src/watch.rs`, `BaseDocument::set_watch`, `ask_watch` and `given_up`. Styling,
box construction and layout run inside one `resolve` call, which an embedder
had no way to end. With a watch set, it is asked at each element styled
(`src/stylo/traversal.rs`), each box built (`src/resolve.rs`,
`src/layout/list.rs`, `src/layout/inline/build.rs`), each picture layer
(`src/layout/damage.rs`), each box Taffy lays out (`cache_get` in
`src/layout/mod.rs`) and each line or float of a paragraph
(`src/layout/inline/layout.rs`), each element's transforms
(`src/resolve.rs`), and, during the style traversal, every 64th step to a
sibling or parent in selector matching (`src/stylo/dom.rs`), where one element can take
minutes.
(With debug assertions the walk goes on to the element's end.) Once it says to stop, what is left gets no
styles, boxes or size, nothing more is cached, `resolve` returns, and the
document stays given up: it neither resolves nor paints again and is only good
to be dropped. blitz-paint's 0016 asks at each element painted.

Picacho's `display/html/watch_tests.rs` checks this.

Remove when upstream lets an embedder end a `resolve`.

### 0022 Elements of a given-up document keep the parent they inherit from

`inheritance_parent` in `src/stylo/dom.rs`. Stylo's default asks
`parent_element`, which finds none once 0021's watch says to stop, and Stylo
unwraps it while it shares styles.

Remove with 0021.

### 0023 A bound on one paragraph

`BaseDocument::set_paragraph_limit` (`src/watch.rs`). A paragraph is shaped in
one call, which 0021's watch can't end. With a limit set, a paragraph
(`src/layout/inline/build.rs`) or a text field's content
(`src/layout/construct.rs`) that weighs more isn't shaped and the document is
given up: ASCII counts a byte each, any other character 8. Without a limit
nothing changes.

Picacho's `display/html/watch_tests.rs` checks this.

Remove when upstream bounds or interrupts shaping.

## Upgrading

```sh
scripts/vendor.sh rebuild blitz-dom <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
