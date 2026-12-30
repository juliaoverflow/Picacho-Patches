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

### 0004 One path or tile

vello takes a whole path at once, and nothing is asked in between, so a
page under a kilobyte took gigabytes in one operator.
Before a fill, stroke, clip or glyph reaches it:

- a dashed line that would be cut into more than a million dashes (gaps not
  counted) is drawn whole;
- a curve (or a stroke with round joins or caps) reaching past 10 million
  pixels is left out, and a clip path past the bounds becomes its box;
- a path estimated past 8 MiB is asked about like any large allocation, and
  ends the page where there's no room for it;
- a pattern's tile of more than 64 million pixels, or one there is no room
  for, is left blank.

The estimate is rough, from the path's segments, the tiles they cross, and,
for each dash and segment, what a round cap and the two ends of a wide line
take, which go by its width.
Glyph runs are asked about between glyphs.

### 0005 Bands

A watched page is rasterized in bands of rows, sized to take about 200 ms
each, and `limits::page_abandoned` is asked between them: a page already
over, or no longer wanted, ends there. What the page holds isn't looked at
again, so a page read whole within its budget is still drawn.

Not held to the budget: what vello itself allocates to rasterize (it sorts
every draw into every row of tiles it covers, again for each band), so a
page of very many large layers can hold several hundred MiB above the
budget while it is drawn (measured: 660 MB for 10,000 transparency
groups). The first band's sorting can't be interrupted.

The budget is an estimate, not an exact limit: measured, a page can pass it by up to 2.5 times.

## Upgrading

```sh
scripts/vendor.sh rebuild hayro <version>
```

Then update the version above and in Picacho's `Cargo.toml` (`hayro`,
`hayro-interpret` and `hayro-syntax` move together: they are released
together, at the same version).
