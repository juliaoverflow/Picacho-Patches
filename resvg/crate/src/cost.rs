// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What drawing costs, charged to the entered `usvg::budget::Budget` before it
//! is done. Without a budget these cost a test and do nothing.
//!
//! The unit is a pixel filled with a plain color; other work is weighted
//! against it.

use usvg::budget;

/// The pixels of `bounds`, drawn with `transform`, that lie on a canvas of
/// `width` by `height`, after `outset` more on each side.
fn covered(
    bounds: tiny_skia::Rect,
    transform: tiny_skia::Transform,
    outset: f32,
    width: u32,
    height: u32,
) -> u64 {
    let Some(rect) = bounds.transform(transform) else {
        // Not known where it lands: all of the canvas.
        return u64::from(width) * u64::from(height);
    };
    let side = |low: f32, high: f32, most: u32| {
        let low = (low - outset).clamp(0.0, most as f32);
        let high = (high + outset).clamp(0.0, most as f32);
        // A line has no height of its own and still covers a row.
        ((high - low).ceil() as u64 + 1).min(u64::from(most))
    };
    // Each row costs its setting up, however narrow.
    side(rect.left(), rect.right(), width).max(16) * side(rect.top(), rect.bottom(), height)
}

/// The lengths of a path's control polygons on the canvas, and in its own
/// units: no curve is longer than its polygon. A segment counts for no more
/// than the canvas is wide and high on the canvas.
fn lengths(
    path: &tiny_skia::Path,
    transform: tiny_skia::Transform,
    width: u32,
    height: u32,
) -> (f64, f64) {
    use tiny_skia::PathSegment;

    let most = f64::from(width) + f64::from(height);
    let (mut shown, mut own) = (0.0, 0.0);
    let mut last = tiny_skia::Point::zero();
    let mut start = last;
    let mut step = |from: tiny_skia::Point, to: tiny_skia::Point| {
        let dx = f64::from(to.x) - f64::from(from.x);
        let dy = f64::from(to.y) - f64::from(from.y);
        own += dx.hypot(dy);
        let x = dx * f64::from(transform.sx) + dy * f64::from(transform.kx);
        let y = dx * f64::from(transform.ky) + dy * f64::from(transform.sy);
        let length = x.hypot(y);
        shown += if length < most { length } else { most };
    };
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                start = p;
                last = p;
            }
            PathSegment::LineTo(p) => {
                step(last, p);
                last = p;
            }
            PathSegment::QuadTo(a, p) => {
                step(last, a);
                step(a, p);
                last = p;
            }
            PathSegment::CubicTo(a, b, p) => {
                step(last, a);
                step(a, b);
                step(b, p);
                last = p;
            }
            PathSegment::Close => {
                step(last, start);
                last = start;
            }
        }
    }
    (shown, own)
}

fn paint_weight(paint: &usvg::Paint) -> u64 {
    match paint {
        usvg::Paint::Color(_) => 1,
        usvg::Paint::LinearGradient(g) => 8 + g.stops().len() as u64 / 64,
        usvg::Paint::RadialGradient(g) => 10 + g.stops().len() as u64 / 64,
        usvg::Paint::Pattern(_) => 8,
    }
}

/// Charges a fill: the pixels of its box, and its edges.
pub(crate) fn fill(
    path: &usvg::Path,
    paint: &usvg::Paint,
    transform: tiny_skia::Transform,
    width: u32,
    height: u32,
) -> bool {
    if !budget::active() {
        return true;
    }
    let data = path.data();
    if !budget::work(1 + data.len() as u64 / 4) {
        return false;
    }
    let area = covered(data.bounds(), transform, 1.0, width, height);
    let (shown, _) = lengths(data, transform, width, height);
    budget::pixels(
        (area * paint_weight(paint))
            .saturating_add(32 * data.len() as u64)
            .saturating_add(16 * shown as u64),
    )
}

/// Charges a stroke: the pixels of its box, its edges and its dashes.
pub(crate) fn stroke(
    path: &usvg::Path,
    stroke: &usvg::Stroke,
    transform: tiny_skia::Transform,
    width: u32,
    height: u32,
) -> bool {
    if !budget::active() {
        return true;
    }
    let data = path.data();
    if !budget::work(1 + data.len() as u64 / 2) {
        return false;
    }
    let (sx, sy) = transform.get_scale();
    // How far joins and caps reach past the path.
    let reach = stroke.width().get() / 2.0 * stroke.miterlimit().get().max(1.5);
    let outset = 1.0 + reach * sx.abs().max(sy.abs());
    let area = covered(data.bounds(), transform, outset, width, height);
    let (shown, own) = lengths(data, transform, width, height);
    let dashes = stroke.dasharray().map_or(0.0, |dashes| {
        let period: f64 = dashes.iter().map(|d| f64::from(*d)).sum();
        own / period * dashes.len() as f64 / 2.0
    });
    budget::pixels(
        (area * paint_weight(stroke.paint()))
            .saturating_add(64 * data.len() as u64)
            .saturating_add(16 * shown as u64)
            .saturating_add((dashes.min(1e18) as u64).saturating_mul(128)),
    )
}

/// Charges drawing something of `bounds` over the canvas, `weight` a pixel.
pub(crate) fn draw(
    bounds: tiny_skia::Rect,
    transform: tiny_skia::Transform,
    weight: u64,
    width: u32,
    height: u32,
) -> bool {
    !budget::active()
        || budget::pixels(covered(bounds, transform, 1.0, width, height).saturating_mul(weight))
}

/// Charges a filter's steps on `pixels` pixels, each by what its kernel does
/// for a pixel.
pub(crate) fn filter(filter: &usvg::filter::Filter, pixels: u64) -> bool {
    use usvg::filtra_types::Primitive;

    if !budget::active() {
        return true;
    }
    let mut each: u64 = 4;
    for node in filter.nodes() {
        let weight = match &node.primitive {
            Primitive::ConvolveMatrix(c) => 4 + 2 * c.kernel.len() as u64,
            Primitive::Merge(_) => 2 + 2 * node.inputs.len() as u64,
            Primitive::Turbulence(t) => 16 * u64::from(t.num_octaves.clamp(1, 9) as u32),
            Primitive::GaussianBlur(_) | Primitive::Morphology(_) => 16,
            Primitive::DropShadow(_) => 24,
            Primitive::DiffuseLighting(_) | Primitive::SpecularLighting(_) => 16,
            Primitive::DisplacementMap(_) => 8,
            _ => 4,
        };
        // A step may also convert between color spaces.
        each = each.saturating_add(weight + 2);
    }
    budget::work(filter.nodes().len() as u64) && budget::pixels(pixels.saturating_mul(each))
}
