# parley_engine

Upstream: [`parley_engine`](https://crates.io/crates/parley_engine) 0.14.0, from
[linebender/parley](https://github.com/linebender/parley).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to the Parley Authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Bounded reshaping at line edges

`reshape_line_start` and `reshape_line_end` in `src/shape/reshape.rs`. A line
edge is reshaped up to the next cluster that is safe to break before. A word of
joining or kerning letters has none, so each line of a long one shaped the
whole word again: 100,000 such letters took 5 to 14 s in a release build, and
four times that for twice the length. The search now stops after 256 shaped
clusters and splices at a grapheme boundary there; the fragment gets the text
around it as context, so letters still join. `SpliceMode::Exact`
(`make_exact`) is unchanged.

The test `a_long_joined_word_is_reshaped_in_part` needs the fonts of the
parley repository: copy `crate/src/shape/reshape.rs` into a checkout of the
release's commit (`crate/.cargo_vcs_info.json`) and run
`cargo test -q -p parley_engine --lib reshape`.

Remove when upstream bounds this.

## Upgrading

```sh
scripts/vendor.sh rebuild parley_engine <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
