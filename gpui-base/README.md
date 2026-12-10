# gpui-base

Upstream: [`gpui-base`](https://crates.io/crates/gpui-base) 0.13.0, from
[longbridge/gpui-kit](https://github.com/longbridge/gpui-kit).
License: Apache-2.0 (`LICENSE-APACHE`). Copyright belongs to Longbridge and the
gpui-kit authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Arrow keys follow the text's direction

`arrows_mirrored` in `src/input/base/movement.rs`. Upstream mirrored Left
and Right by its global `LayoutDirection` alone, which Picacho leaves left
to right (GPUI mirrors its windows, `gpui-pre` 0002). They now follow the
direction of the line the caret is on, by its first strong character (its
first 4,096 characters read), so they move the way they point in Hebrew
text in a left-to-right window and in English text in a right-to-left one;
a line without letters takes the layout's direction (the global one, or the
window's: `App::layout_direction`, from `gpui-pre` 0002, which this patch
needs). Code editors stay left to right.

Remove when upstream follows the text's direction.

### 0002 Monospace defaults on iOS and Android

`default_mono_font_family` in `src/theme_tokens.rs`: Menlo on iOS too (as
on macOS), Droid Sans Mono on Android. Both fell to DejaVu Sans Mono, which
neither ships, so code was set in the proportional fallback.

Remove when upstream names a family for each.

## Upgrading

```sh
scripts/vendor.sh rebuild gpui-base <version>
```

Keep it in step with `gpui-component`, then update the version above and in
Picacho's `Cargo.toml`.
