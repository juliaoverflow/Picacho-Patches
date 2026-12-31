# simplecss

Upstream: [`simplecss`](https://crates.io/crates/simplecss) 0.2.2, from
[linebender/simplecss](https://github.com/linebender/simplecss).
License: Apache-2.0 OR MIT (`LICENSE-APACHE`, `LICENSE-MIT`). Copyright belongs
to the SimpleCSS authors.

`crate/` is the crates.io release with `patches/` applied in order. usvg reads
SVG's style sheets and `style` attributes with it.

## Patches

### 0001 Bounded parsing

- An error with a line and column, counted from the start of the text, was made
  for most values read, though the caller went on: a long `style` attribute
  took the square of its length. The values are now read without one, and a
  position past 4,096 bytes is given as 0:0.
- A selector of more than 64 parts is skipped: matching goes one call deeper
  for each.
- A sheet's rules hold at most 2^20 declarations together: each selector of a
  list gets a copy of all of them.

### 0002 Selectors

- The selector tokenizer loops where it called itself, so its stack doesn't
  grow with the sheet.
- A selector whose parts hold more than 256 conditions together is skipped.

Remove when simplecss does the same.

## Upgrading

```sh
scripts/vendor.sh rebuild simplecss <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
