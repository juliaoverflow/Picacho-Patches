# hayro-jbig2

Upstream: [`hayro-jbig2`](https://crates.io/crates/hayro-jbig2) 0.4.0, from
[LaurenzV/hayro](https://github.com/LaurenzV/hayro).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to Laurenz Stampfl and the hayro contributors.

`crate/` is the crates.io release with `patches/` applied in order.
[hayro-syntax](../hayro-syntax) decodes the JBIG2 images of PDF attachments
with it, in Picacho's attachment preview; the PDFs come from mail.

## Patches

### 0001 Limits

A new module, `limits`, holds a process-wide limit, `max_decode_bytes`
(default 256 MiB, at least 1 MiB), on what one decode may allocate:
`Globals::new`, or `Page::decode` with the globals it decodes. Every bitmap
(regions, symbols, patterns, gray-scale planes, the page), the gray-scale
value arrays, the halftone skip mask, the shifted pattern copies, the
symbol lists and the arithmetic contexts a symbol dictionary may keep for
the next are charged to it; past it, the decode fails with
`OverflowError::MemoryLimit`. Copies of symbols a dictionary exports are
charged too (dictionaries can export one another's symbols over and over).
What is charged isn't given back as bitmaps are freed, so the budget bounds
all a decode allocates. Short-lived working arrays that the crate's own caps
already bound (a million symbols) aren't charged. The budget is counted per
thread (`std`); without `std` each allocation is held to the limit alone.
hayro-syntax's `limits::set_max_image_pixels` sets it, to four bytes a
pixel.

Upstream held each bitmap to 65,535 × 65,535 pixels (half a gigabyte), but
a stream of a few hundred bytes could ask for many of them: its page size,
which hayro-syntax checks, bounds only the page. In lenient decoding, an
immediate region that fails is left out of the page; one stopped by the
limit now ends the decode instead.

Two symbol dictionaries upstream decoded without end (CPU, not memory) now
fail with `SymbolError::Invalid`: height classes without symbols are taken
no more often than there are symbols, and export runs no more often than
twice the symbols and two. The lists of symbols are set aside for no more
symbols than the segment has bytes, where upstream set aside room for as
many as the header claimed (up to a million) before decoding any.

The streams in `tests/streams/` come from hayro's own test suite (after
0.4.0); `limits`' tests decode them. All the streams of that suite that
0.4.0 decodes come out the same with this patch.

Remove this patch when Picacho moves to an upstream release that bounds
decoding memory (upstream's `DecodeSettings::memory_limit`, after 0.4.0)
and ends these dictionaries. hayro-syntax's patch then sets that instead.

## Upgrading

```sh
scripts/vendor.sh rebuild hayro-jbig2 <version>
```

Then update the version above and in Picacho's `Cargo.toml` (and its
`[patch.crates-io]`, next to hayro-syntax's).
