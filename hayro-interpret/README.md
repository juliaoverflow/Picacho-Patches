# hayro-interpret

Upstream: [`hayro-interpret`](https://crates.io/crates/hayro-interpret) 0.10.0, from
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

### 0001 Image limits

An image larger than `hayro_syntax::limits::max_image_pixels` (that crate's
patch 0001) isn't decoded: checked by its dictionary's width and height
when the image is read (`ImageXObject::new_inner`), and again by the size
its filter decoded it to with its color space's samples
(`decode_context`, `image_samples_allowed`: samples beyond four a pixel
count as more pixels). Upstream sized buffers from these
(`width × height × components`, padded out when the data was short), so a
few bytes claiming a 60,000 × 60,000 image allocated gigabytes. Such an
image is reported as `InterpreterWarning::ImageDecodeFailure` and left
out; the rest of the page is drawn.

Builds only against the patched hayro-syntax (Picacho's `[patch]` gives
both).

Remove this patch with hayro-syntax's.

### 0002 A budget for a page

With hayro-syntax's patch 0002 (`limits::page_over`): the interpreter stops
at the next operator or string of text once a page is over, mesh shadings
stop reading triangles and patches, and a sampled function's samples are
asked for before they are read.

### 0003 A page given up on

With hayro-syntax's patch 0003: building stitching functions, sampled
functions of many inputs, and drawing mesh and function shadings stop once a
page is over.

### 0004 Streams that draw themselves

A form, tiling pattern or Type3 glyph that draws itself, directly or through
others, is skipped, as upstream does since
[#2171](https://github.com/LaurenzV/hayro/pull/2171) (commit `77ebc12`, not
in a release yet; the same license). The depth limit alone let a stream with
two such calls run 2^50 times.

Remove this patch at the release after 0.10.0.

### 0005 Lists that double

Before a mesh's list of triangles or patches grows, what the growth takes is asked for.
Without it a page could reach two or three times its budget between two questions.

## Upgrading

```sh
scripts/vendor.sh rebuild hayro-interpret <version>
```

Then update the version above and in Picacho's `Cargo.toml` (`hayro`,
`hayro-interpret` and `hayro-syntax` move together: they are released
together, at the same version).
