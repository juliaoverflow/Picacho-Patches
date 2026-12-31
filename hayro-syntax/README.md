# hayro-syntax

Upstream: [`hayro-syntax`](https://crates.io/crates/hayro-syntax) 0.10.0, from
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

### 0001 Limits

A new module, `limits`, holds two process-wide limits (atomics, so an
application sets them once for every document):

- `max_decoded_stream` (default 256 MiB, at least 1 MiB): the most one filter
  of a stream may decode to. Flate (miniz_oxide's and, with the `unsafe`
  feature, zlib-rs's inflater, their output buffer grown no further), LZW
  and RunLength fail past it, as an undecodable stream does. Upstream, a few
  kilobytes of deflated zeros inflated to whatever they stood for, and a
  RunLength stream to 64 times its size. The limit is per filter: a chain
  of filters frees each output once the next has read it, so at most two
  are held at once. The default suits a computer; an application on a
  phone sets less (Picacho sets 64 MiB there, 128 MiB in its renderer
  process).
- `max_image_pixels` (default 100 million, at least one million): the most
  pixels one image may have. DCT (the dictionary's size and the JPEG's own,
  read from its headers before decoding), JPX (before decoding), JBIG2 (the
  page's size, before its output is allocated) and CCITT (columns × rows,
  and with no rows given, the rows decoded) fail past it. Upstream sized
  their output from these, up to 65,535 × 65,535 pixels (12 GB for a JPEG).
  It also sets what one JBIG2 decode may hold at once, four bytes a pixel
  (hayro-jbig2's `DecodeSettings::memory_limit`, new in 0.5.0, 1 GiB unless
  set): the page's size bounds only the page, not its symbol dictionaries
  and regions.

`image_allowed` and `image_samples_allowed` are for hayro-interpret's
checks (its patch 0001).

The three upstream tests `pdf::tests::pdf_version_catalog`,
`pdf_version_header` and `xref_stream_in_encrypted_pdf` need test files the
crates.io release doesn't include; they fail with or without this patch.

Remove this patch when upstream bounds decoding itself.

### 0002 A budget for a page

The limits above are for one filter and one picture; what a page keeps side
by side had none. A few kilobytes naming one stream many times (in
`/Contents`, in soft masks of saved states, as pictures, meshes or function
samples) took gigabytes. `limits::set_page_watch` gives the thread that
reads a page a function to ask, `limits::page_over(more)`, which says
whether the page is over, taking `more` more bytes. The application counts
what its renderer's thread holds (Picacho does, in the app's own process).
It is asked before every decode (which fails once the page is over), before
each stream joined into a page's contents, and by hayro-interpret and hayro
(their patches 0002) in the loops that keep things and before large
allocations. Without a watch nothing changes.

JPX is also held to `image_samples_allowed`, with its components, before it
is decoded: the decoder takes four bytes a sample of up to 255 components,
and the check in hayro-interpret came after.

Not covered: what is allocated between two questions (one stream up to
`max_decoded_stream`, one picture up to `max_image_pixels`, a list of the
renderer's that doubles), and what vello allocates to rasterize, so a page
can hold well over the budget: up to about 2.5 times it in the cases measured.

### 0003 A page given up on

The same function ends a page whose time is up: interpreting had limits on
depth and none on work (functions that name the next twice, forms drawn any
number of times, billions of tiles), so on a phone a late page's thread
never ended. The JPX, JBIG2 and CCITT decoders' `cancel` asks
`page_over(0)`, and so do the loops in hayro-interpret and hayro (their
patches 0003).

### 0004 Lists that double

Before a page's contents grow, what the growth takes is asked for: a list that doubles holds the old and the new at once.
Without it a page could reach two or three times its budget between two questions.

### 0005 Asked while rasterizing

`limits::page_abandoned` asks the watch only whether the page was already
over or is no longer wanted (it is given `None`), for hayro's patch 0005.

### 0006 Asked while a document is opened

The page tree, a cross-reference stream and an object stream's list of members
keep something for every few bytes of a decoded stream, and are read when the
document is opened, where nothing was asked: a 32 KB file took gigabytes.
Each now asks `page_over` in every turn and before its list or map doubles, and
ends there (the document is then refused, or the object stream read as empty).
The page tree also lists no more than a million pages, watch or not.

### 0007 Inline images

`src/content/mod.rs`. Reading one is a single operator, so the page watch
wasn't asked while it went on, and it searched all that was left anew each time
the data turned out not to have ended. It now asks each time and searches on
from where it was. Looking ahead at what follows an image no longer reads the
next one, which did the same in turn without a bound on the depth.

Picacho's `manage/preview/pdf/budget_tests.rs` checks this.

Remove when upstream bounds this.

## Upgrading

```sh
scripts/vendor.sh rebuild hayro-syntax <version>
```

Then update the version above and in Picacho's `Cargo.toml` (`hayro`,
`hayro-interpret` and `hayro-syntax` move together: they are released
together, at the same version).
