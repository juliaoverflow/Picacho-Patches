//! Rasterizing a page or one of its layers in bands of rows: a scene of many
//! large layers takes minutes, and whether the page is still wanted is asked
//! between the bands.

use hayro_interpret::hayro_syntax::limits::{page_abandoned, page_watched};
use std::time::{Duration, Instant};
use vello_cpu::{Pixmap, PixmapMut, RasterizerSettings, RenderContext, Resources};

/// About how long a band takes: they grow or shrink to it.
const BAND_TIME: Duration = Duration::from_millis(200);
const FIRST_ROWS: u16 = 16;
const MIN_ROWS: u16 = 4;
const MAX_ROWS: u16 = 256;

/// Rasterizes `ctx` into `pixmap`, of the same size. What is left once the
/// page isn't wanted stays as it was.
pub(crate) fn rasterize(ctx: &RenderContext, pixmap: &mut Pixmap, settings: RasterizerSettings) {
    if !page_watched() {
        ctx.render_with(pixmap, &mut Resources::default(), settings);
        return;
    }
    let width = pixmap.width();
    let stride = usize::from(width) * 4;
    if stride == 0 {
        return;
    }
    let mut data = pixmap.data_as_u8_slice_mut();
    let mut top = 0_u16;
    let mut rows = FIRST_ROWS;
    while !data.is_empty() && !page_abandoned() {
        let size = (stride * usize::from(rows)).min(data.len());
        let (band, rest) = data.split_at_mut(size);
        data = rest;
        let height = (size / stride) as u16;
        let Some(target) = PixmapMut::new(width, height, band) else {
            return;
        };
        let since = Instant::now();
        ctx.render_with(
            target,
            &mut Resources::default(),
            RasterizerSettings {
                offset: (0, -i32::from(top)),
                ..settings
            },
        );
        let fit = u128::from(rows) * BAND_TIME.as_micros() / since.elapsed().as_micros().max(1);
        // Whole strips, so a band's edge falls between them.
        rows = (fit.min(u128::from(MAX_ROWS)) as u16).max(MIN_ROWS) / MIN_ROWS * MIN_ROWS;
        top = top.saturating_add(height);
    }
}
