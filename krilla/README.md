# krilla

Upstream: [`krilla`](https://crates.io/crates/krilla) 0.8.2, from
[LaurenzV/krilla](https://github.com/LaurenzV/krilla).
License: MIT or Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`); `NOTICE.md`
names the code taken from others. Both and the notice are the repository's, as
the release carries none. Copyright belongs to Laurenz Stampfl and the krilla
authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Subset tags per font

`src/text/cid.rs`. The six letters before an embedded font's name were a hash
of its glyph set alone, so two fonts of one PostScript name with the same
glyphs (a mail's own "Noto Serif" and the system's) got one `BaseFont` name.
A viewer draws each with its own outlines; a printer or converter that keeps
fonts by name could draw one with the other's. The hash now takes the font too.

Picacho's `display/html/pdf_font_tests.rs` checks this.

Remove when upstream's tag depends on the font.

## Upgrading

```sh
scripts/vendor.sh rebuild krilla <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
