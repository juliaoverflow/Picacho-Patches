//! What one [`paint_scene`](crate::paint_scene) may spend on gradients, box
//! shadows, text shadows, text decorations, SVG pictures drawn again, clip
//! paths and filters.
//!
//! Each of them is recorded for every box or run of text it applies to, so a
//! few hundred bytes of CSS (a thousand layers, on a thousand elements) would
//! take gigabytes and end the process. Past the budget they aren't painted;
//! everything else is.

use std::cell::Cell;
#[cfg(feature = "svg")]
use std::{cell::RefCell, collections::HashMap, collections::hash_map::Entry};

#[cfg(feature = "svg")]
use crate::svg_budget::{Cost, FREE_UNITS, cost, scale_step};
#[cfg(feature = "svg")]
use anyrender_svg::usvg;
use kurbo::{Affine, Rect};
use style::values::computed::Gradient as StyloGradient;
use style::values::generics::image::GenericGradient;

/// Units for one paint: one for each gradient layer, color stop and
/// [`AREA_PER_UNIT`] pixels it fills.
const LIMIT: usize = 100_000;
/// The work of painting grows with the pixels, not only with what's recorded.
const AREA_PER_UNIT: f64 = 10_000.0;
const TEXT_CLIP_UNITS: usize = 2;

pub(crate) struct Budget(
    Cell<usize>,
    /// The SVG pictures drawn so far, each with what drawing it again takes
    /// at each scale step it was counted for.
    #[cfg(feature = "svg")]
    RefCell<HashMap<usize, Vec<((i32, i32), Cost)>>>,
    /// What is left of [`FREE_UNITS`] for first drawings.
    #[cfg(feature = "svg")]
    Cell<usize>,
);

impl Default for Budget {
    fn default() -> Self {
        Self(
            Cell::new(LIMIT),
            #[cfg(feature = "svg")]
            Default::default(),
            #[cfg(feature = "svg")]
            Cell::new(FREE_UNITS),
        )
    }
}

impl Budget {
    /// Takes `units`, or says they aren't there. Nothing is left after that:
    /// what comes later isn't painted either, however cheap.
    pub(crate) fn take(&self, units: usize) -> bool {
        let left = self.0.get().checked_sub(units);
        self.0.set(left.unwrap_or(0));
        left.is_some()
    }

    /// Takes `units` if they are there; otherwise what is left stays, for
    /// what can be drawn more cheaply.
    pub(crate) fn take_if_there(&self, units: usize) -> bool {
        match self.0.get().checked_sub(units) {
            Some(left) => {
                self.0.set(left);
                true
            }
            None => false,
        }
    }

    /// Whether `tree` may be drawn through `transform`. Its first drawing
    /// takes from an allowance of its own, so a large picture is shown
    /// whatever else the paint holds; each one after that is paid for.
    #[cfg(feature = "svg")]
    pub(crate) fn take_svg(&self, tree: &usvg::Tree, transform: Affine) -> bool {
        let step = scale_step(transform);
        match self.1.borrow_mut().entry(std::ptr::from_ref(tree).addr()) {
            Entry::Vacant(first) => {
                first.insert(Vec::new());
                let free = self.2.get();
                let units = cost(tree, step, free + 1).units(transform);
                let left = free.checked_sub(units);
                // Halved when one doesn't fit, so that not many such are counted.
                self.2.set(left.unwrap_or(free / 2));
                left.is_some()
            }
            Entry::Occupied(mut drawn) => {
                let counted = drawn.get_mut();
                match counted.iter().find(|(at, _)| *at == step) {
                    Some(&(_, cost)) => self.take_if_there(cost.units(transform)),
                    None => {
                        // Counting is work too: no further than what is left,
                        // which is halved when the count doesn't fit, as for
                        // first drawings.
                        let cost = cost(tree, step, self.0.get() + 1);
                        counted.push((step, cost));
                        let paid = self.take_if_there(cost.units(transform));
                        if !paid {
                            self.0.set(self.0.get() / 2);
                        }
                        paid
                    }
                }
            }
        }
    }

    pub(crate) fn spent(&self) -> bool {
        self.0.get() == 0
    }
}

/// Whether nothing drawn in `rect` can show in `shown`, the part of the
/// scene that is looked at. With the rect's own height to spare on each side,
/// for what reaches past a line's box.
pub(crate) fn off_screen(rect: Rect, transform: Affine, shown: Rect) -> bool {
    let spare = rect.height().abs();
    let at = transform.transform_rect_bbox(rect.inflate(spare, spare));
    at.x1 < shown.x0 || at.x0 > shown.x1 || at.y1 < shown.y0 || at.y0 > shown.y1
}

/// The units for filling `rect`, clipped to a `width` × `height` viewport.
pub(crate) fn area_units(rect: Rect, width: u32, height: u32) -> usize {
    let area = rect.width().abs().min(width as f64) * rect.height().abs().min(height as f64);
    (area / AREA_PER_UNIT) as usize
}

/// The units for the two layers that clip a background to the text in `rect`,
/// which cost by their area.
pub(crate) fn text_clip_units(rect: Rect, width: u32, height: u32) -> usize {
    TEXT_CLIP_UNITS * (1 + 2 * area_units(rect, width, height))
}

/// The units for one fill with `gradient`, its area aside.
pub(crate) fn gradient_units(gradient: &StyloGradient) -> usize {
    let stops = match gradient {
        GenericGradient::Linear { items, .. } => items.len(),
        GenericGradient::Radial { items, .. } => items.len(),
        GenericGradient::Conic { items, .. } => items.len(),
    };
    stops + 1
}
