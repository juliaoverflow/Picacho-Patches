# gpui-base

Upstream: [`gpui-base`](https://crates.io/crates/gpui-base) 1.1.0, from
[longbridge/gpui-kit](https://github.com/longbridge/gpui-kit).
License: Apache-2.0 (`LICENSE-APACHE`). Copyright belongs to Longbridge and the
gpui-kit authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Arrow keys follow the text's direction

`arrows_mirrored` in `src/input/base/movement.rs`. Upstream mirrored Left
and Right by its global `LayoutDirection` alone, which Picacho leaves left
to right (GPUI mirrors its windows, `gpui` 0002). They now follow the
direction of the line the active caret is on, by its first strong character (its
first 4,096 characters read), so they move the way they point in Hebrew
text in a left-to-right window and in English text in a right-to-left one;
a line of digits or punctuation alone is laid out left to right, so its arrows
are too. Only an empty line takes the layout's direction (the global one, or
the window's: `App::layout_direction`, from `gpui` 0002, which this patch
needs), so the arrows cross it the way the text around it reads. Code editors
stay left to right.

Two of upstream's tests change with it: `test_rtl_arrow_keys_move_visually`
expected the arrows to turn around in Arabic text when only the layout becomes
left to right, though the text is drawn the same; and a layout in
`src/text_selection.rs` is filled in field by field, as `gpui` 0002 gives it a
private one. To run the crate's tests, point `gpui` at its folder here (a
`[patch.crates-io]` in a copy) and use `--features test-support`.

Remove when upstream follows the text's direction.

### 0002 Monospace defaults on iOS and Android

`default_mono_font_family` in `src/theme_tokens.rs`: Menlo on iOS too (as
on macOS), Droid Sans Mono on Android. Both fell to DejaVu Sans Mono, which
neither ships, so code was set in the proportional fallback.

Remove when upstream names a family for each.

### 0003 Rows out of view aren't measured

`Inline::text_line_bounds` (`src/text/inline.rs`) measured every row of every
paragraph, walking its glyphs from the start, and then dropped those outside
the content mask: on every frame, for a long text mostly scrolled away. A
paragraph or a row with none of it in the mask is now passed over before it is
measured. The boxes are the same.

Test: `a_mask_anywhere_keeps_the_rows_it_would_clip_to`.

### 0004 Link targets only where they are needed

`Inline::prepaint_link_targets` (`src/text/inline.rs`) placed every link of a
text on every frame, going through the text's lines and the link's line from
the start each time, and made a focusable element for it. Lines are now gone
through once (`LinePositions`), and only these links get a target: those
within a view's height of what shows, the first and the last (where Tab comes
into the text), and the focused one with its neighbors (where Tab goes on).
Tab still walks every link in order, and each target tells the scroll
containers around it where it is, so a link out of view is scrolled to
(`reveal_tab_focus::control_on`). While a screen reader is connected
(`Window::is_a11y_active`) all links get a target, since it reads them from
there; that takes time in proportion to their number.

Needs `gpui` 0009 for the positions to be found quickly in a long line.

Tests in `src/text/inline/link_target_tests.rs`.

### 0005 html5ever 0.40

`html5ever` 0.27 and `markup5ever_rcdom` 0.3.0 were the only users of a dozen
old crates (`phf` 0.11, `string_cache` 0.8, `tendril` 0.4, `xml5ever` and
others). HTML is read with 0.40 and 0.40.1, as the HTML standard reads it now:
what a `select` may hold has changed, and unclosed formatting before `svg` or
`math` is reopened.

`Cargo.toml` and three type hints in `src/text/format/html5minify/mod.rs`.

Remove when gpui-base takes them.

### 0006 One scroll area at a time

What scrolls without `gpui`'s own elements asks it which area a gesture belongs
to (`gpui` 0016, which this needs): text fields (`src/input/base/`),
`ScrollBounce`, `VirtualList` and `ScrollableMask`. `ScrollbarHandle` names its
area (`scroll_area_id`). A vertical wheel over a sideways strip now turns it
only where nothing goes up and down.

Upstream's tests of a box handing its wheel on in mid-gesture now pause between
gestures.

Remove with `gpui` 0016.

### 0007 Text isn't scaled twice

`src/text/`. `Window::text_style` counts `gpui` 0019's text scale, so a size
taken from it is divided by the scale before it goes back into a style: a text
view's base font size (headings, code blocks and indents are worked out from
it), and the styles pushed for inline code, subscripts, pictures and what
stands for a broken one.

Remove with `gpui` 0019.

## Upgrading

```sh
scripts/vendor.sh rebuild gpui-base <version>
```

Keep it in step with `gpui-component`, then update the version above and in
Picacho's `Cargo.toml`.
