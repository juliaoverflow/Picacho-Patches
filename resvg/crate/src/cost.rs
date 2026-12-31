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

/// What stroking a path's curves costs: each is offset to both sides and cut
/// until the offsets fit.
fn curves(path: &tiny_skia::Path) -> u64 {
    use tiny_skia::PathSegment;

    path.segments()
        .map(|segment| match segment {
            PathSegment::QuadTo(..) => 256,
            PathSegment::CubicTo(..) => 1024,
            PathSegment::MoveTo(_) | PathSegment::LineTo(_) | PathSegment::Close => 0,
        })
        .sum()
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

fn gradient(paint: &usvg::Paint) -> Option<&usvg::BaseGradient> {
    match paint {
        usvg::Paint::LinearGradient(g) => Some(g),
        usvg::Paint::RadialGradient(g) => Some(g),
        usvg::Paint::Color(_) | usvg::Paint::Pattern(_) => None,
    }
}

/// What a pixel of a picture or a tile costs: taken as it lies where it is only
/// moved, and else weighed from the sixteen around it.
pub(crate) fn sampled(moved_only: bool) -> u64 {
    if moved_only { 8 } else { 32 }
}

/// Whether a pattern's tile, drawn with `transform`, is only moved.
fn moved_only(pattern: &usvg::Pattern, transform: tiny_skia::Transform) -> bool {
    let transform = transform.pre_concat(pattern.transform());
    let (sx, sy) = transform.get_scale();
    let (width, height) = (pattern.rect().width() * sx, pattern.rect().height() * sy);
    !transform.has_skew()
        && transform.sx > 0.0
        && transform.sy > 0.0
        && width.fract() == 0.0
        && height.fract() == 0.0
}

fn paint_weight(paint: &usvg::Paint, transform: tiny_skia::Transform) -> u64 {
    // The rasterizer goes through a gradient's stops for each pixel.
    let stops = gradient(paint).map_or(0, |g| g.stops().len() as u64 / 4);
    match paint {
        usvg::Paint::Color(_) => 1,
        usvg::Paint::LinearGradient(_) => 8 + stops,
        usvg::Paint::RadialGradient(_) => 10 + stops,
        usvg::Paint::Pattern(p) => sampled(moved_only(p, transform)),
    }
}

/// What making a gradient's shader costs, each time it is drawn with.
fn shader(paint: &usvg::Paint) -> u64 {
    gradient(paint).map_or(0, |g| {
        // In linear RGB up to 256 stops are made between each two.
        let each = if g.color_interpolation() == usvg::ColorInterpolation::LinearRGB {
            2048
        } else {
            16
        };
        g.stops().len() as u64 * each
    })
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
        (area * paint_weight(paint, transform))
            .saturating_add(shader(paint))
            .saturating_add(32 * data.len() as u64)
            .saturating_add(16 * shown as u64),
    )
}

/// The most dashes one path may be cut into: all of their outlines are held.
const MOST_DASHES: f64 = (1 << 19) as f64;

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
    // Huge curves are cut into any number of pieces, each held.
    let pieces = budget::curve_pieces(data, stroke.width().get(), transform);
    if pieces > budget::MOST_PIECES {
        budget::exceed();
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
    // A line a pixel wide or less is blended pixel by pixel along its length.
    let wide = stroke.width().get() * sx.abs().max(sy.abs());
    let along = if wide <= 1.0 { 64 } else { 16 };
    // Round caps and joins are curves of their own.
    let each_dash = if stroke.linecap() == usvg::LineCap::Round {
        512
    } else {
        128
    };
    let each_segment = if stroke.linejoin() == usvg::LineJoin::Round
        || stroke.linecap() == usvg::LineCap::Round
    {
        128
    } else {
        64
    };
    if dashes > MOST_DASHES {
        budget::exceed();
        return false;
    }
    // Each dash has two sides, as long as the line is wide.
    let sides = 2.0 * dashes * f64::from(wide).min(f64::from(width) + f64::from(height));
    budget::pixels(
        (area * paint_weight(stroke.paint(), transform))
            .saturating_add(shader(stroke.paint()))
            .saturating_add(128 * pieces)
            .saturating_add(each_segment * data.len() as u64)
            .saturating_add(curves(data))
            .saturating_add(along * shown as u64)
            .saturating_add((dashes as u64).saturating_mul(each_dash))
            .saturating_add((sides as u64).saturating_mul(16)),
    )
}

/// The pixels one step of the rasterizer costs as much as: it follows an edge
/// from where it lies to where it belongs. Dearer among many edges, which are
/// no longer all at hand.
fn step(segments: usize) -> u64 {
    if segments > 4096 { 16 } else { 4 }
}

/// Lets the rasterizer go as far as the budget allows until dropped, then
/// charges how far it went. It alone finds out how the edges of a path cross.
pub(crate) struct Walk(Option<(u64, u64, u64)>);

impl Walk {
    /// For filling or stroking `path`.
    pub(crate) fn start(path: &tiny_skia::Path) -> Self {
        Walk(budget::active().then(|| {
            let step = step(path.len());
            let allowed = budget::pixels_left() / step;
            (step, allowed, tiny_skia::steps::set_limit(allowed))
        }))
    }
}

impl Drop for Walk {
    fn drop(&mut self) {
        if let Some((step, allowed, before)) = self.0.take() {
            let left = tiny_skia::steps::left();
            tiny_skia::steps::set_limit(before);
            budget::pixels((allowed - left.min(allowed)).saturating_mul(step));
            // Stopped short of the end.
            if left == 0 {
                budget::exceed();
            }
        }
    }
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
    // What a step takes however few the pixels.
    let mut steps: u64 = 0;
    let mut setup: u64 = 0;
    for node in filter.nodes() {
        steps = steps.saturating_add(8 + node.inputs.len() as u64);
        match &node.primitive {
            // A table of noise is made first.
            Primitive::Turbulence(_) => setup = setup.saturating_add(16_384),
            Primitive::ComponentTransfer(t) => {
                for function in [&t.red, &t.green, &t.blue, &t.alpha] {
                    use usvg::filtra_types::TransferFunction;
                    if let TransferFunction::Table(v) | TransferFunction::Discrete(v) = function {
                        steps = steps.saturating_add(v.len() as u64 / 8);
                    }
                }
            }
            Primitive::ConvolveMatrix(c) => {
                steps = steps.saturating_add(c.kernel.len() as u64 / 8)
            }
            _ => {}
        }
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
    budget::work(steps) && budget::pixels(pixels.saturating_mul(each).saturating_add(setup))
}
