# anyrender_svg

Upstream: [`anyrender_svg`](https://crates.io/crates/anyrender_svg) 0.17.0, from
[DioxusLabs/anyrender](https://github.com/dioxuslabs/anyrender).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`; the release carries
neither file). Copyright belongs to the Vello authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Recording a scene is charged to the budget

`src/render.rs`, `src/util.rs`, `src/filter.rs`. A scene keeps every command and
every picture it is given, and clip paths, masks and pictures are recorded anew
for each shape that names them. Each command with its path, each gradient's
stops, each filter and each picture decoded is charged to usvg's budget (its
0001) before the scene grows; once it is spent nothing more is added, which
`Budget::exceeded` says. Without a budget nothing changes.

Picacho's `display/html/svg_limits_tests.rs` checks this.

Remove when anyrender_svg bounds what one SVG records.

### 0002 Copies

The path that clips a layer and a picture's data are charged too.

### 0003 Stroked segments

A segment of a stroked path costs what the renderer keeps of its outline.

## Upgrading

```sh
scripts/vendor.sh rebuild anyrender_svg <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
