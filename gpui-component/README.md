# gpui-component

Upstream: [`gpui-component`](https://crates.io/crates/gpui-component) 1.1.0,
from [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit).
License: Apache-2.0 (`LICENSE-APACHE`). Copyright belongs to Longbridge and the
gpui-component authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Window resize edges over the content

`render` in `src/window_border.rs`. With client-side decorations (Linux and
BSD), upstream measured the resize edges against
`window.window_bounds().get_bounds()`. While the window is maximized those
are its restore bounds, smaller than the surface, so everything below (and
right of) the restored size counted as an edge: the pointer showed a resize
cursor there and a click started a window resize instead of reaching the
list, sidebar or reader. Edges are now measured against
`window.viewport_size()`. (Since 0.9, upstream itself skips tiled sides, but
a maximized Wayland window need not be tiled.)

Remove when upstream measures edges against the drawn surface.

### 0002 Inputs in right-to-left windows

`src/input/input.rs`. gpui-component's own right-to-left support swaps
logical styles by its global `LayoutDirection`, which Picacho leaves left
to right: GPUI (`gpui` 0002) mirrors right-to-left windows instead. An
input draws its own text unmirrored, so its alignment is now resolved
against the window's direction too (`window_text_align`): text aligned to
the start (the default) is on the right in a right-to-left window.

Remove when upstream resolves alignment against GPUI's layout direction.

### 0003 resvg 0.51

The Windows native menu's icons are drawn with the `resvg` that `gpui` 0013 uses.

Remove when gpui-component takes `resvg` 0.51.

### 0004 Tabs leave the page its wheel

A test only: with `gpui` 0016 and `gpui-base` 0006, a vertical wheel over tabs
in a page that scrolls is the page's.

Remove with `gpui` 0016.

## Upgrading

```sh
scripts/vendor.sh rebuild gpui-component <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
