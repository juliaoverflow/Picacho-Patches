# parley

Upstream: [`parley`](https://crates.io/crates/parley) 0.14.0, from
[linebender/parley](https://github.com/linebender/parley).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to the Parley Authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Long atoms walked once

`find_atom_style` and `GlyphRunIter` in `src/layout/line.rs`. A glyph run
takes each cluster's style from the first cluster of its atom, found by walking
back from it. An atom is as long as the text makes it (some letters join the
next into one grapheme), so walking a line's glyph runs, as painting does, grew
with the square of its length, to seconds for one line. The atom last looked up is
kept while a run is scanned.

The module `atom_style_tests` counts the clusters looked at.
Picacho's `display/html/long_word_tests.rs` checks how painting grows.

Remove when upstream bounds this.

### 0002 More styles than are numbered

Styles are numbered with 16 bits and one more panicked. Past the limit the
last style is used again, so the text is laid out, its end styled as the
65,536th piece is.

Remove when upstream bounds this without a panic.

## Upgrading

```sh
scripts/vendor.sh rebuild parley <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
