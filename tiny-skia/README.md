# tiny-skia

Upstream: [`tiny-skia`](https://crates.io/crates/tiny-skia) 0.12.0, from
[linebender/tiny-skia](https://github.com/linebender/tiny-skia).
License: BSD-3-Clause (`LICENSE`). Copyright belongs to Google Inc. and Yevhenii
Reizner.

`crate/` is the crates.io release with `patches/` applied in order. resvg draws
with it.

## Patches

### 0001 A limit on filling, and spans held to their row

- What filling a path takes depends on how its edges cross, which only the
  rasterizer finds out. `steps::set_limit` lets a caller bound how many edges
  this thread's fills may look at and pass; a fill that reaches it is left
  incomplete. resvg's 0002 charges what was used to usvg's budget. Without a
  limit nothing changes.
- A span is held to the row it is drawn in, whatever the coordinates.

Remove when tiny-skia does both.

### 0002 Spans, rows and segments

- A span within one pixel moves the place its row is added to on from there.
- A path whose rows all lie past the picture draws nothing.
- Under a limit, a path of more than 2^21 segments, whose edges are all held at
  once, isn't filled.

Remove when tiny-skia does these.

### 0003 Clipping a curve

- A curve cut at one of its ends is clipped, not a panic.

Remove when tiny-skia does this.

## Upgrading

```sh
scripts/vendor.sh rebuild tiny-skia <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
