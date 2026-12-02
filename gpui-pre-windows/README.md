# gpui-pre-windows

Upstream: [`gpui-pre-windows`](https://crates.io/crates/gpui-pre-windows)
0.3.14, a snapshot of Zed's `gpui_windows` crate (zed@f126950) from
[zed-industries/zed](https://github.com/zed-industries/zed).
License: Apache-2.0 (`LICENSE-APACHE`). Copyright belongs to Zed Industries
and the gpui authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Right-to-left text

`src/direct_write.rs`. Upstream placed every glyph run's glyphs left to
right after what was drawn before, in the order DirectWrite gives them,
which for a right-to-left run (an odd bidi level) is the text's: Arabic and
Hebrew words came out reversed, their marks offset the wrong way. A run
now starts at its baseline origin (its right edge when right to left), its
glyphs placed leftwards and offset in the direction they read, then put
left to right as GPUI expects; tabs go where the layout hit-tests them. A
paragraph whose first strong character reads right to left
(`unicode-bidi`, added as a dependency) is laid out right to left, as Core
Text and cosmic-text lay it out, as wide as its text so it isn't aligned to
an endless line. The index converter starts over when a run comes before
the last one in the text.

Remove when upstream lays right-to-left runs out from their origin.

## Upgrading

```sh
scripts/vendor.sh rebuild gpui-pre-windows <version>
```

Keep it in step with `gpui-pre`, then update the version above and in
Picacho's `Cargo.toml`.
