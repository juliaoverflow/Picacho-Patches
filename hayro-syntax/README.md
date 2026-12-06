# hayro-syntax

Upstream: [`hayro-syntax`](https://crates.io/crates/hayro-syntax) 0.9.0, from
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
  of a stream may decode to. Flate (both flate2's path, through `take`, and
  the pure-Rust fallback, checked before each write), LZW and RunLength fail
  past it, as an undecodable stream does. Upstream, a few kilobytes of
  deflated zeros inflated to whatever they stood for (`read_to_end`), and a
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
  `set_max_image_pixels` also sets what one JBIG2 decode may allocate in
  all, four bytes a pixel (hayro-jbig2's `limits::set_max_decode_bytes`):
  the page's size bounds only the page, not its symbol dictionaries and
  regions. This needs [hayro-jbig2](../hayro-jbig2)'s patch 0001, so that
  crate is patched wherever this one is.

`image_allowed` and `image_samples_allowed` are for hayro-interpret's
checks (its patch 0001).

To run the crate's tests, add `hayro-jbig2 = { path = "../hayro-jbig2/crate" }`
(adjusted to where `crate/` is copied) under `[patch.crates-io]`.

The two upstream tests `pdf::tests::pdf_version_catalog` and
`pdf_version_header` need test files the crates.io release doesn't include;
they fail with or without this patch.

Remove this patch when upstream bounds decoding itself.

## Upgrading

```sh
scripts/vendor.sh rebuild hayro-syntax <version>
```

Then update the version above and in Picacho's `Cargo.toml` (`hayro`,
`hayro-interpret` and `hayro-syntax` move together: they are released
together, at the same version).
