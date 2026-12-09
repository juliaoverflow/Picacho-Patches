# gpui-pre-windows

Upstream: [`gpui-pre-windows`](https://crates.io/crates/gpui-pre-windows)
0.3.16, a snapshot of Zed's `gpui_windows` crate (zed@344bcda) from
[zed-industries/zed](https://github.com/zed-industries/zed).
License: Apache-2.0 (`LICENSE-APACHE`). Copyright belongs to Zed Industries
and the gpui authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Right-to-left text

`src/direct_write.rs`. Since 0.3.16 upstream lays a right-to-left run (an
odd bidi level) out leftwards from its baseline origin and puts the runs
and glyphs left to right, which this patch used to do. What it still does:
a paragraph whose first strong character reads right to left
(`unicode-bidi`, added as a dependency, with its line in `Cargo.lock`) is
laid out right to left, as Core Text and cosmic-text lay it out, its first
word on the right, and as wide as its text so it isn't aligned to an
endless line. Upstream lays every paragraph out left to right.

Remove when upstream takes a paragraph's direction from its text.

## Upgrading

```sh
scripts/vendor.sh rebuild gpui-pre-windows <version>
```

Keep it in step with `gpui-pre`, then update the version above and in
Picacho's `Cargo.toml`.
