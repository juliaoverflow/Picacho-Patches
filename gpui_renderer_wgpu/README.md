# gpui_renderer_wgpu

Upstream: [`gpui_renderer_wgpu`](https://crates.io/crates/gpui_renderer_wgpu)
0.3.0, GPUI's wgpu renderer, from
[zed-industries/gpui](https://github.com/zed-industries/gpui).
License: Apache-2.0 (`LICENSE-APACHE`). Copyright belongs to Zed Industries
and the gpui authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Backdrop blur

Draws `gpui` 0001's `BackdropBlur` (`src/backdrop_blur.rs`,
`src/backdrop_blur.wgsl`). At each blur the main render pass ends; the
region, widened by the blur's reach, is copied out of the frame, scaled down
by a power of two that keeps the Gaussian within a few dozen taps, blurred
horizontally then vertically, and drawn back scaled up, clipped to its
rounded rectangle; the main pass then resumes over it. Pipelines and
textures are made when a frame first has a blur (on wgpu 31, with no
`texture_binding_view_dimension`).

The renderer draws every opaque rectangle first, front to back
with depths, and the rest of the frame tested against them. A rectangle
painted over a blur would then be in the frame before the blur and blurred
with it, so the opaque pass draws only the rectangles before the first blur,
and at each blur the resumed pass clears the depths and draws those up to
the next.

A benchmark's GPU queries (`bench-support`) measure each part
of the main pass; the blur's own passes aren't measured.

The window surface is configured with `COPY_SRC` where it supports it
(`surface_configuration`); without it, blurs are left out. `render_frame`
takes the frame's texture for the copy. The headless renderer's target
already allowed copies.

Tests (`wgpu_renderer.rs`, headless): content below a blur mixes across an
edge while what is drawn after it stays sharp; a scaled-down blur keeps to
its rounded rectangle.

Remove with `gpui` 0001.

### 0002 Which faces have which characters is read early

`prewarm_fonts` calls `FontSystem::prepare_fallback` of `cosmic-text` 0002
(of this repository), which reads the character maps on a background thread.
Text shaped meanwhile doesn't wait for them.

Remove with `cosmic-text` 0002.

### 0003 Shaped words are kept

cosmic-text shapes word by word; its `shape-run-cache` feature is turned on,
so a word that comes back isn't shaped again (340 KB of text: 65 ms of
shaping became 32 to 39). `ShapeRunCache::line_shaped` of `cosmic-text` 0003
keeps it to the words of the last 16 KB of text.

Remove when GPUI's own renderer does the same.

### 0004 Vulkan alone where it has a graphics card

The first window made one wgpu instance with Vulkan and OpenGL, which starts
every vendor's EGL library (Mesa's gallium with LLVM, NVIDIA's) though OpenGL
is only the way out where Vulkan fails: 44 ms and some 100 MiB of peak memory
at each start on a computer with one Intel card.

Now a Vulkan instance is made first, and a discrete or integrated card of it
that can draw the window is taken (`vulkan_card` in `src/wgpu_renderer.rs`).
Without one (no Vulkan, software or virtual devices only), and with
`GPUI_DEVICE_ID` set, all backends are asked as before. Recovery after a lost
device asks all backends.

With a second card whose Vulkan driver brings EGL and Mesa with it (NVIDIA's
on a laptop), those are still loaded, and little is gained.

Remove when GPUI's own renderer does the same.

### 0005 Whether the fonts are read

`CosmicTextSystem` answers `gpui` 0008's `poll_fallback` with that of
`cosmic-text` 0002.

Remove with `gpui` 0008.

### 0006 A line of many paragraphs

`shape_segment` in `src/cosmic_text_system.rs`. A line with paragraph
separators is shaped segment by segment, and each segment cut its font runs out
of the line's from the first, so a line with many of both cost time with their
product. The runs that end before a segment are now left behind.

Remove when GPUI's own renderer does the same.

### 0007 Colour faces by skrifa

`has_color_glyphs` reads a face's `COLR`, `CBDT` and `sbix` tables with skrifa,
not `ttf-parser`, which is unmaintained.

Remove when upstream no longer asks `ttf-parser` (4d53756b dropped the
question).

## Upgrading

```sh
scripts/vendor.sh rebuild gpui_renderer_wgpu <version>
```

Keep it in step with `gpui`.
