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

Picacho's `svg_budget_tests.rs` checks this.

Remove when resvg bounds what one render takes.

### 0002 What the first patch charged too little or not at all

Curves as the stroker and dasher cut them, lines a pixel wide, gradients by
their stops, filter steps by what each takes to set up, a picture's data each
time it is decoded, and the rasterizer's own steps, through tiny-skia's 0001,
which resvg needs from here on. `filtra` 0.1.1 is required, for `Plan`.

### 0003 Prices

Round caps and joins, the two sides of each dash, and tiles and pictures that
are resampled when drawn are charged what they take; one path is cut into a
bounded number of dashes.

## Upgrading

```sh
scripts/vendor.sh rebuild resvg <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
