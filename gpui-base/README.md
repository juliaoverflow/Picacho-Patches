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

## Upgrading

```sh
scripts/vendor.sh rebuild gpui-base <version>
```

Keep it in step with `gpui-component`, then update the version above and in
Picacho's `Cargo.toml`.
