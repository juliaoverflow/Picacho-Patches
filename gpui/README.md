# gpui

Upstream: [`gpui`](https://crates.io/crates/gpui) 0.3.0, from
[zed-industries/gpui](https://github.com/zed-industries/gpui).
The patches were carried over from `gpui-pre` 0.3.16, the snapshot of Zed's
`gpui` crate Picacho used before.
License: Apache-2.0 (`LICENSE-APACHE`). Copyright belongs to Zed Industries
and the gpui authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Backdrop blur

A new scene primitive, `BackdropBlur`, and `Window::paint_backdrop_blur`,
which blurs what was painted before it within a rounded rectangle, as CSS's
`backdrop-filter: blur()` does. Picacho covers its window with it while it
closes.

`src/scene.rs`: blurs are kept in `Scene::backdrop_blurs`, sorted by draw
order like the other primitives, and replayed with cached views. A blur's
kind comes first, so what is painted over a blur shares its order and is
drawn after it. A layer holding a blur is inserted in parts around it, as
upstream does for native views, since a layer's primitives otherwise share
one order and the blur would take in what the layer paints after it. The batch
iterator stops batches at each blur's order but yields no batch for it, so
`PrimitiveBatch` is unchanged and renderers that know nothing of blurs (Metal,
DirectX) keep compiling and simply leave them out. A renderer that draws them
places each before the first batch of a greater or equal order
(`Scene::batch_order`). `src/window.rs`: `paint_backdrop_blur`.

Drawn by `gpui_renderer_wgpu` 0001 (Linux, and the BSDs).

Remove when upstream has a backdrop blur.

### 0002 Right-to-left layouts and bidirectional text

Picacho lays its whole interface out mirrored for Arabic, Hebrew, Persian
and Urdu. Upstream has no notion of direction: Taffy places every child
from its parent's left, and text was wrapped in the order it was laid out
for display, so a wrapped right-to-left paragraph showed its last words
first.

Layout. `LayoutDirection` (`src/style.rs`): `App::set_layout_direction`
sets every window's (`src/app.rs`), `Styled::layout_direction` (with
`layout_ltr`, `layout_rtl`) an element's and its descendants'
(`Style::layout_direction`). `TaffyLayoutEngine::layout_bounds`
(`src/taffy.rs`) mirrors each child within a right-to-left parent's border
box as absolute origins are computed (`parent_width - x - width`), so a
whole subtree is the mirror image of its left-to-right layout: flex order,
padding, margins, gaps and absolute insets reversed, sizes unchanged. A
node's direction is its style's, else its parent's, else (a node laid out
on its own: a window's root, a list's item, a deferred element) the one it
is drawn in, which `Window` keeps on a stack (`layout_direction`,
`with_layout_direction`, restored for deferred draws). Nothing is kept
while no element is right to left. Taffy's nodes outlive a frame;
the directions their styles chose are still recorded each frame they're
requested, and dropped with the frame's absolute bounds. `Interactivity`
pushes an element's
direction for its prepaint and paint and, right to left, paints its style
mirrored (`Style::mirror_horizontally`: borders, corner radii, shadow
offsets, gradient angles). `Window::text_style` aligns text as laid out:
left (the default) is the line's start, on the right in a right-to-left
layout; `Text` keeps that alignment for hit testing too
(`TextLayout::index_for_position` and `position_for_index` now follow
centered and right-aligned rows, through `WrappedLineLayout`'s
`aligned_index_for_position` and `aligned_position_for_index`). A
scroll offset counts from the content's start, its right edge right to
left (`mirror_scroll_offset`: wheel deltas, `scroll_to_item` and
`uniform_list` follow). `Anchored` places a right-to-left element as the
mirror image of where it would go (anchor corners and offsets flipped,
where it is laid out and positions relative to it taken from its right).
`Svg::mirror_in_rtl` draws an icon that points the way text reads
mirrored, its transformation with it (`Transformation::mirrored`).

Text. `LineLayoutCache::layout_wrapped_line` (`src/text_system/
line_layout.rs`) wraps a line with right-to-left text in the text's order
(`wrap_bidi`: by each character's width in the line laid out whole, at the
line's break opportunities, spaces hanging), then lays each row out on its
own with a mark of the paragraph's direction in front (RLM or LRM, its
glyph removed), so the platform reorders it for display; the rows' glyphs
follow one another in the unwrapped layout, as a wrapped line's do, and
`WrappedLineLayout::rows` (with the private `BidiRows`) says where each
starts in the text. Carets in visually ordered text (`BidiCarets`):
`LineLayout::x_for_index` and `closest_index_for_x`, and wrapped lines'
positions, put a character's leading edge on its right in right-to-left
runs. Glyphs of bidirectional formatting characters (isolates, embeddings,
marks) are removed with the space they took (`remove_bidi_controls`, in
time linear but for sorting): some fonts drew them as boxes. A
right-to-left line's glyphs are put left to right
(`sort_glyphs_left_to_right`), and painting decorations no longer assumes
glyphs in the text's order (`paint_line`, `paint_line_background`).

Tests in `src/elements/layout_direction_tests.rs` and
`src/text_system/line_layout.rs` (a text system laying characters out with
`unicode-bidi`, added as a dependency, with its line in `Cargo.lock`).

Remove when upstream has layout directions and wraps bidirectional text in
logical order.

### 0003 Nested synthetic accessibility nodes; test windows as a screen reader

An element's synthetic accessibility children (`a11y_synthetic_children`)
could only be a flat list of leaves under its node. Picacho's HTML reader
paints each email into strips and gives screen readers the email's
structure as synthetic nodes: headings, paragraphs with their links, lists
of items, tables of rows and cells, which nest.

`src/window/a11y.rs`: `A11ySubtreeBuilder::push_child_of(parent, id, node)`
appends a synthetic node as the last child of the element's node or of a
synthetic node the same builder pushed earlier (parents before children);
any other parent is refused (`false`, and a debug assertion). The builder
remembers where each node it pushed sits in the frame's node list
(`pushed`), so nesting costs a lookup, and `A11yNodeBuilder::push_nested_leaf`
adds the child to that finished node. Tests: `synthetic_children_nest`,
`synthetic_children_nest_only_under_their_own` (the crate's own tests don't
build outside Zed's workspace; Picacho's test of its reader exercises them).

`src/platform/test/window.rs`, `src/app/test_context.rs`: upstream's test windows keep the accessibility callbacks GPUI gives them
and a test can connect a screen reader
(`VisualTestContext::simulate_accessibility_activation`), then see the
window's accessibility tree (`Window::debug_a11y_tree_json`). This patch
lets it act as one too: `VisualTestContext::simulate_a11y_deactivation` and
`simulate_a11y_action` (with the `TestWindow` methods behind them), which
call the kept callbacks as upstream's activation does.

Remove when upstream nests synthetic children and its test windows can
disconnect a screen reader and take its actions.

### 0004 Live regions

Upstream's elements could set most of an AccessKit node's properties
(`aria_label`, `aria_value`, …) but not `live`, so nothing a GPUI app
showed on its own (a notice, a sync's progress, an error) reached a screen
reader unless focus moved to it. Picacho announces those through live
regions.

`src/elements/div.rs`: `StatefulInteractiveElement::aria_live`
(`accesskit::Live`), `aria_atomic` and `aria_busy`, kept in
`AriaProperties` and written by `Interactivity::write_a11y_info`
(`set_live`; `set_live_atomic`/`clear_live_atomic`;
`set_busy`/`clear_busy`). `src/window/a11y/debug.rs`: the tree's JSON
(`Window::debug_a11y_tree_json`) shows `live`, `atomic` and `busy`.
`src/gpui.rs` re-exports `accesskit::Live` beside `Role`. AccessKit's adapters do the rest: a live node
added with a name, or whose name changes, raises macOS's announcement
notification, UIA's `LiveRegionChanged` or AT-SPI's `Announcement`. Tests:
`test_live_region_builders_write_live_atomic_and_busy`,
`test_elements_without_live_settings_leave_them_unset` (built in Zed's
workspace, as 0003's; Picacho's `display::announce` tests read the live
regions from a test window's accessibility tree).

Remove when upstream's elements can set `live`.

### 0005 Roboto in the fallback stack

`TextSystem::new` (`src/text_system.rs`): Roboto, Android's system font,
ends the fallback stack. A family not installed resolves through that
stack, and GPUI panics when none of it is installed either: none of
upstream's desktop families ships with Android, so the first lookup of a
missing family (gpui-component's probe of the default monospace font
included) brought Picacho down at start.

Remove when upstream's stack has a family Android ships, or platforms set
their own fallbacks.

### 0006 Glyphs held to a budget

A glyph is rasterized for each size and each of four places within a pixel
and stayed in its window's atlas until the scale changed: a few thousand
Chinese or Japanese characters held 80 MB at a scale of 2. Once a window's
glyphs take more than 32 MiB, those the last frame didn't draw are removed
(`WindowGlyphCache::trim` in `src/window.rs`); they are rasterized again
when next drawn.

Test: `glyphs_over_the_budget_leave_only_those_drawn`.

### 0007 Lines out of view aren't painted

`TextLayout::paint_lines` (`src/elements/text.rs`) painted every line of a
text, glyph by glyph, on every frame, and left it to the content mask to drop
them: with a long plain mail open, a frame took 10 ms where 4 are usual. A
line that ends more than a line's height above the mask, or begins as far
below it, is passed over.

Test: `lines_in_view_keep_their_places_and_decorations`.

### 0008 Text laid out while fonts are read is laid out again

`cosmic-text` 0002 (of this repository) reads which fonts have which
characters on a thread, and text shaped meanwhile may lack glyphs.
`PlatformTextSystem::poll_fallback` and `TextSystem::poll_fallback` say when
that read is done and whether any text does.
`add_fonts`, with no fonts, then forgets the lines laid out, and now the widths
measured for truncation and wrapping too: those kept a box's width for a
character, so a title was cut off mid-letter.

Test: `measured_widths_are_forgotten_when_fonts_change`.

Remove with `cosmic-text` 0002.

### 0009 A long line's carets are kept with it

A line with right-to-left text read all its glyphs and sorted them for one
position (`LineLayout::x_for_index`, `closest_index_for_x`, a wrapped row's
carets). gpui-base asks for two on every row in view, on every frame. The
carets are now made on the first question and kept with the line
(`src/text_system/line_layout.rs`: on a whole line's first run of glyphs,
since `LineLayout` is built by name in platform crates that aren't patched;
on a wrapped line's `BidiRows`, one for each row), and let go with it.

Positions in left-to-right text are found by binary search, in the glyphs and
in the wrap boundaries, and a line says it is in logical order from the order
its runs already record.

Test: `the_carets_of_a_line_are_made_once`.

### 0010 Mixed text doesn't start over for each style run

Painting a line went back to its first style run whenever a glyph lay before
the current one, as right-to-left text does (`paint_line`,
`paint_line_background`), and wrapping such text read the line's font runs from
the first for each row (`wrap_bidi`). Both now go on from where they are: time
grows in proportion to the line, and what is painted is the same.

Tests: `a_mixed_line_is_painted_as_its_runs_say`,
`a_right_to_left_line_doesnt_start_over_for_each_run`,
`wrapping_many_runs_doesnt_start_over_for_each_row`.

### 0019 A text scale

`src/window.rs` and `src/app.rs`. Phones have a text size setting, which GPUI
reports (`App::text_scale_factor`) and leaves to the app. `App::set_text_scale`
enlarges every window's `text_style()`: font sizes, and line heights given as
lengths. Spacing and other sizes stay. The platform's change now reaches the
observers as an update, so what they change takes effect. A size read from `text_style()` already
counts it (`Window::text_scale` to divide by), and one given to the text system
directly doesn't.

Remove when upstream scales text itself.

## Upgrading

```sh
scripts/vendor.sh rebuild gpui <version>
```

Keep it in step with `gpui_renderer_wgpu` and `gpui_platform_windows`, then update the version above and in
Picacho's `Cargo.toml`.

### 0011 Decoders that fail

A picture from anywhere reaches `image`'s decoders and the SVG renderer on a
background thread. A panic there ended the task, and then the window's
thread, which awaits it.

`src/platform.rs`: `contain_decoder_panic` turns it into an error like any
other; `Image::to_image_data` runs in it, and so does `ImageAssetLoader`
(`src/elements/img.rs`). Without unwinding (`panic = "abort"`) it changes
nothing.

An animation also stops at its first frame that can't be decoded and shows
those before it, as browsers do, instead of asking for the next one: a
decoder may give the same error without end.

Remove when upstream does both.

### 0012 SVG fallback by skrifa

Which faces have a character is asked of skrifa, not `ttf-parser`, which is
unmaintained. Upstream 892ab5540, the part in `src/svg_renderer.rs`.

Remove at the release after 0.3.0.

### 0013 usvg and resvg 0.51

`usvg` 0.51 asks a `FontResolver` for a face and then for its bytes, so the
font database is no longer changed after it is read, and the bytes are kept by
file. skrifa 0.50. Upstream f797b64ac, the part in `src/svg_renderer.rs`
(without its test of format 13 character maps and that test's font).

Upstream's later work on SVG fonts (e537e1873, 9c5131f48) takes them from the
platform's text system, with another `SvgRenderer::new`; it isn't here.

Remove at the release after 0.3.0.

### 0014 SVGs are held to a budget and read no files

An SVG may be a stranger's: a `data:` picture in HTML, drawn through `img()`.
What reading and drawing it takes needn't be in proportion to its size.
`SvgRenderer` enters a budget for each (`usvg::budget`: `usvg` 0001 and
`resvg` 0001 of this repository, which this crate now needs), on a thread with
the stack the deepest tree taken needs; a picture refused is an error, not a
part of one. It also no longer reads the file an `<image href>` names, which
usvg's default does for any path; `data:` URLs are read as before. e537e1873
does that for SVGs from memory too.

Picacho's `gpui_svg_tests.rs` checks this.

Remove when upstream bounds what one SVG takes (the file part: with e537e1873).

### 0015 Fonts for an SVG's text are charged to its budget

GPUI brings a font resolver of its own, which 0014 left uncharged: a small SVG
could look through every installed font for each character no font has, and
read a font anew for each picture inside it. Both count towards the budget now.
The search for a font that has a character is usvg's own, which reads each
face's characters once; one that the budget ended isn't remembered.

Remove with 0014.

### 0016 One scroll area at a time

Upstream gives a wheel or a finger's pan to every scrolling element under the
pointer, innermost first, and each one moves: a box in a page moved the page
with it. Now a gesture belongs to one area, the innermost under the pointer
that can move that way when it begins, and stays with it until it ends, at that
area's end too and while other areas pass under the pointer. Up and down over a
strip that only goes sideways is the page's; where nothing goes up and down, a
plain wheel still turns the strip.

A gesture ends when a finger or trackpad says a new one starts. A wheel says
nothing: after 500 ms without a turn or once the pointer moved more than 10 px
(Chromium's numbers), or at a press or a key. Momentum after a lift stays with
its area until 250 ms pass without any.

`src/scroll_turn.rs` chooses. Areas offer themselves while a scroll is captured
(`Window::offer_scroll`) and move only if `Window::scroll_goes_to` them:
`src/elements/div.rs` (so `uniform_list` too) and `list.rs`. No event is
stopped, so `on_scroll` listeners hear every scroll as before. For code that
scrolls something itself: `scroll_area`, `scroll_held`, `take_scroll_gesture`,
`ScrollHandle::area_id`, `ListState::area_id`.

`gpui-base` 0006 needs this. Picacho's `scroll_rule_tests.rs` checks both.

Remove when upstream gives a gesture to one area.

### 0017 A scroll across its area is let go

With 0016 a precise scroll stayed with its area whichever way it went: a swipe
down over a wide table, begun a little sideways, scrolled nothing. A pointer's
gesture is let go when it moves decidedly across its area's axis (the numbers
of GPUI's own `OngoingScroll`), the area doesn't go that way and another under
the pointer does. Fingers that rest on a Mac's trackpad and lift no longer hold
what a mouse scrolls next, and a slanted start looks for room along the axis
the area will move.

Remove with 0016.

### 0018 A claimed pinch

`src/window.rs` and `src/gestures.rs`. The platforms send a pinch beside the
raw touches it comes from, so the first finger went on being a tap, a pan or a
long press: two fingers spread over a page scrolled it, and two resting on it
selected a word. When a listener calls `prevent_default` on `PinchEvent`
`Started`, the touch being recognized (and any fling) is cancelled, and it is
ignored until it lifts. A pinch nobody claims changes nothing. Picacho claims
pinches over an email and plain text.

Remove when upstream does so.
