# markdown

Upstream: [`markdown`](https://crates.io/crates/markdown) 1.0.0, from
[wooorm/markdown-rs](https://github.com/wooorm/markdown-rs).
License: MIT (`LICENSE`). Copyright belongs to Titus Wormer.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Edits are found by their place

The parser collects edits to its events, several to a place joined into one,
and looked for each new one among all before it (`EditMap`,
`src/util/edit_map.rs`), so the time a paragraph took could grow with the
square of its edits. The edits are now kept in a `BTreeMap` by place, and it
grows in proportion to them. The events that come out are the same.

`cargo test -q --lib edit_map` (the release's dev-dependencies are large; a copy
without them runs it).

Small enough to offer upstream; not yet offered.

## Upgrading

```sh
scripts/vendor.sh rebuild markdown <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
