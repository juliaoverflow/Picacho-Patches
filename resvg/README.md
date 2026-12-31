# resvg

Upstream: [`resvg`](https://crates.io/crates/resvg) 0.51.0, from
[linebender/resvg](https://github.com/linebender/resvg).
License: Apache-2.0 OR MIT (`LICENSE-APACHE`, `LICENSE-MIT`). Copyright belongs
to the Resvg authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Drawing is charged to the budget

`src/cost.rs` and the drawing code. Needs usvg's 0001 and charges its budget,
before it is done: each pixmap made (its pixels, drawn and held), each fill and
stroke by the pixels of its box on the canvas, its edges, their length and its
dashes, each picture decoded, each mask and clip, and each filter step by what
its kernel does for a pixel. Once the budget is spent nothing more is drawn;
`Budget::exceeded` then says the picture is incomplete. Without a budget
nothing changes.

The unit is about a pixel filled with a plain color.

Picacho's `sync/svg_budget_tests.rs` checks this.

Remove when resvg bounds what one render takes.

## Upgrading

```sh
scripts/vendor.sh rebuild resvg <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
