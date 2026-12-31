# usvg

Upstream: [`usvg`](https://crates.io/crates/usvg) 0.51.0, from
[linebender/resvg](https://github.com/linebender/resvg).
License: Apache-2.0 OR MIT (`LICENSE-APACHE`, `LICENSE-MIT`). Copyright belongs
to the Resvg authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 A budget for what reading and drawing take

`src/budget.rs`, and the places in the parser and the text layout that do work.
A small SVG can ask for any amount of it: elements copied by `<use>`, clip
paths, masks and patterns used by one another, markers on each point of a path,
a pattern copied for each letter, style rules tried on each element.

A caller makes a `Budget` with its `Limits` and enters it; what usvg then does
on that thread is charged where it is done, and resvg's and anyrender_svg's
patches charge the same budget. Once it is spent, parsing returns
`Error::BudgetExceeded` and rendering stops. Without a budget nothing is
counted, and nothing changes.

Charged: each element made or copied, with its attributes and declarations;
each value parsed, each time; each rule tried on an element and each step the
matching takes; each step up, down or along the tree
(eight of them a unit); each node converted, each
path segment, marker, filter primitive, gradient stop and copy of a paint
server; each letter, span and chunk of text and each look for a fallback font;
the pixels of each raster picture referred to. Nesting, of elements and of the
resources they name, is held to `Limits::depth`, also where a shared resource
is used further down than it was made.

Also, with or without a budget, the same trees come out of less work:
equal gradient stops are dropped in one pass, and the walks that collect a
tree's clip paths, masks, filters and paint servers visit a shared one once.

With a budget, a dash list of more than 1024 entries is drawn solid.

Picacho's `svg_budget_tests.rs` checks this.

Remove when usvg bounds what one tree takes.

### 0002 What each face covers

`src/text/fontdb.rs`. For a character its font lacks, `FontdbResolver` opened
and read every face again, some milliseconds each time. Each face's characters
are now read once and kept while the resolver is. The same face is chosen.

### 0003 Work that was charged too little

In the parser, the text layout and the tree: more of what reading does is
charged to the budget, and what one file may have of some things is bounded.
Arcs made of circles and rectangles are bounded as svgtypes' 0001 bounds them
in paths.

The budget also gains what resvg needs: the pixels left, and into how many
pieces stroking a path cuts it.

### 0004 Boxes, curves, pictures and fonts

- A filter's, mask's or pattern's box too large to be one is an invalid region,
  not a panic.
- A curve longer on the canvas, with its line's width, than the stroker can
  meet its tolerance for is refused; one path's pieces are held to fewer.
- Path segments are charged more: an arc makes many of a few bytes.
- Under a budget a PNG is held with only the chunks its pixels come from, and a
  GIF only if its first frame fits its canvas, so that decoding one takes what
  its size and data say each time it is drawn.
- The faces of one file of fonts share one copy of it.
- A debug assertion on a text decoration without letters is gone.

### 0005 Far and empty curves, and two panics

- Measuring a curve without length ends at once.
- A curve far from the origin of its path is counted by the pieces the
  stroker's `f32` cuts it into.
- A picture's box too large to fit its ratio into is kept, not a panic.
- Fewer letters from a second font at the end of a text don't panic.

## Upgrading

```sh
scripts/vendor.sh rebuild usvg <version>
```

The budget is charged at many places: after an upgrade, read the new release's
changes for work that asks nothing, and run Picacho's tests. resvg and
anyrender_svg must take the same usvg. Then update the version above and in
Picacho's `Cargo.toml`.
