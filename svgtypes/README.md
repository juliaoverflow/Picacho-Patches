# svgtypes

Upstream: [`svgtypes`](https://crates.io/crates/svgtypes) 0.16.2, from
[linebender/svgtypes](https://github.com/linebender/svgtypes).
License: Apache-2.0 OR MIT (`LICENSE-APACHE`, `LICENSE-MIT`). Copyright belongs
to the SVG Types authors.

`crate/` is the crates.io release with `patches/` applied in order. usvg reads
path data and attribute values with it.

## Patches

### 0001 Bounded arcs

`src/path.rs`. The curves `SimplifyingPathParser` makes of one arc are bounded:
an arc that would take more than 1,024, far larger than any drawing, is the
line between its ends.
usvg's 0003 does the same for the arcs it makes of circles and rectangles.

Remove when svgtypes or kurbo bounds it.

### 0002 Segments that add nothing

`src/path.rs`. `SimplifyingPathParser` skips segments that add nothing in a
loop, where it called itself for each, and takes its segments from a queue.

Picacho's `src/svg_budget_tests.rs` checks this.

Remove when upstream's loops.

## Upgrading

```sh
scripts/vendor.sh rebuild svgtypes <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
