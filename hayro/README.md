# hayro

Upstream: [`hayro`](https://crates.io/crates/hayro) 0.10.0, from
[LaurenzV/hayro](https://github.com/LaurenzV/hayro).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to Laurenz Stampfl and the hayro contributors.

`crate/` is the crates.io release with `patches/` applied in order. Picacho
renders PDF attachments with hayro in its attachment preview
(`src/manage/preview/pdf.rs`); the PDFs come from mail, so what decoding
one may allocate is held to limits, as below. On a computer the pages are
drawn in a process of Picacho's own with a memory limit as well; on a phone
these limits are what stand between a hostile PDF and the app.

## Patches

### 0001 Cache limits

The renderer's caches are kept to a number of entries, each emptied when
full:

- soft masks, at most 16 per page render (`MAX_CACHED_SOFT_MASKS`) and at
  most 64 MiB of them (`MAX_CACHED_SOFT_MASK_BYTES`; a mask takes a byte a
  pixel of the page, so at high resolutions fewer fit, and one larger than
  that is drawn but not kept): each is as large as the page's pixmap, and a
  page with thousands of distinct soft masks kept one for each;
- rasterized glyphs, at most 8,192 per `RenderCache` (`MAX_CACHED_GLYPHS`,
  each at most 128 × 128 pixels);
- glyph outlines, at most 65,536 per `RenderCache` (`MAX_CACHED_OUTLINES`).

Upstream they grew for as long as a page (or a document, for the glyph
caches) went on asking for new entries.

Remove this patch when upstream bounds its caches.

### 0002 A budget for a page

With hayro-syntax's patch 0002 (`limits::page_over`): a picture resized to
be drawn is asked for before the pixels are made, as a transform can make
one side far longer than the picture's.

### 0003 A page given up on

With hayro-syntax's patch 0003: drawing the copies of a tiling pattern
stops once a page is over.

## Upgrading

```sh
scripts/vendor.sh rebuild hayro <version>
```

Then update the version above and in Picacho's `Cargo.toml` (`hayro`,
`hayro-interpret` and `hayro-syntax` move together: they are released
together, at the same version).
