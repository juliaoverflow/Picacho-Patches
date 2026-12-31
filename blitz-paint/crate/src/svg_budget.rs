//! Picacho patch: what drawing an SVG picture records.
//!
//! Every use of a picture puts its whole tree into the scene again, and its
//! clip paths, masks and patterns are drawn anew for everything naming them.
//! What is recorded grows with the shapes and with the length of their edges.

use std::collections::HashSet;

use anyrender_svg::usvg;
use usvg::tiny_skia_path::{PathSegment, Point};

use kurbo::Affine;

/// Shapes a unit of the paint budget pays for: each is recorded with its path.
const SHAPES_PER_UNIT: usize = 4;
/// Path segments, gradient stops and dashes that weigh as much as a shape.
const PARTS_PER_SHAPE: usize = 16;
/// Pixels that weigh as much as a shape: an embedded picture is decoded anew
/// each time.
const PIXELS_PER_SHAPE: usize = 64;
/// Pixels of edge that weigh as much as a shape: the rasterizer keeps what a
/// fill, a line or a layer covers along its edges.
const EDGE_PIXELS_PER_SHAPE: f64 = 64.0;
/// No screen is longer: what an edge covers past it isn't kept.
const LONGEST_EDGE: f64 = 2048.0;

/// The units all first drawings of a paint may come to together: a million
/// shapes. One picture without parts that multiply, within the 8 MiB Picacho
/// takes of a mail's pictures, stays well under.
pub(crate) const FREE_UNITS: usize = 1_000_000 / SHAPES_PER_UNIT;

/// What one drawing of a picture records.
#[derive(Clone, Copy)]
pub(crate) struct Cost {
    shapes: usize,
    /// The edges along the two axes, in the picture's own units.
    across: f64,
    down: f64,
}

impl Cost {
    /// The units for drawing it through `transform`.
    pub(crate) fn units(self, transform: Affine) -> usize {
        let [a, b, c, d, _, _] = transform.as_coeffs();
        let pixels = (a.abs() + b.abs()) * self.across + (c.abs() + d.abs()) * self.down;
        let edges = if pixels.is_finite() {
            (pixels / EDGE_PIXELS_PER_SHAPE) as usize
        } else {
            usize::MAX
        };
        self.shapes.saturating_add(edges) / SHAPES_PER_UNIT
    }
}

/// The power of two `transform` enlarges each axis by, at most: a [`Cost`]
/// holds for all transforms of one pair.
pub(crate) fn scale_step(transform: Affine) -> (i32, i32) {
    let [a, b, c, d, _, _] = transform.as_coeffs();
    let step = |scale: f64| (scale.log2().ceil() as i32).clamp(-20, 20);
    (step(a.hypot(b)), step(c.hypot(d)))
}

/// What `tree` records at scales of `step`. No more of it is looked at than
/// `most` units of shapes.
pub(crate) fn cost(tree: &usvg::Tree, step: (i32, i32), most: usize) -> Cost {
    let mut count = Count {
        cost: Cost {
            shapes: 0,
            across: 0.0,
            down: 0.0,
        },
        most: most.saturating_mul(SHAPES_PER_UNIT),
        longest: (
            LONGEST_EDGE / 2f64.powi(step.0),
            LONGEST_EDGE / 2f64.powi(step.1),
        ),
        clipping: None,
        patterns: HashSet::new(),
    };
    count.group(tree.root(), Affine::IDENTITY);
    count.cost
}

fn to_affine(t: usvg::Transform) -> Affine {
    Affine::new([t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].map(f64::from))
}

struct Count {
    cost: Cost,
    most: usize,
    /// [`LONGEST_EDGE`] in the picture's own units, along each axis.
    longest: (f64, f64),
    /// While a clip path is counted: the bounds of what it clips, which the
    /// layers inside it are made with, not their own.
    clipping: Option<(Affine, usvg::NonZeroRect)>,
    /// A pattern is made once for a drawing, for each opacity it is used at.
    patterns: HashSet<(*const usvg::Pattern, u32)>,
}

impl Count {
    fn add(&mut self, shapes: usize) {
        self.cost.shapes = self.cost.shapes.saturating_add(shapes);
    }

    fn over(&self) -> bool {
        self.cost.shapes > self.most
    }

    /// An edge going `x` and `y`, under `at`.
    fn edge(&mut self, at: Affine, x: f64, y: f64) {
        let [a, b, c, d, _, _] = at.as_coeffs();
        self.cost.across += (a * x + c * y).abs().min(self.longest.0);
        self.cost.down += (b * x + d * y).abs().min(self.longest.1);
    }

    fn rect(&mut self, at: Affine, width: f32, height: f32) {
        for _ in 0..2 {
            self.edge(at, width.into(), 0.0);
            self.edge(at, 0.0, height.into());
        }
    }

    /// A layer is clipped to its rectangle and put onto what is below.
    fn layer(&mut self, at: Affine, rect: usvg::NonZeroRect) {
        for _ in 0..2 {
            self.rect(at, rect.width(), rect.height());
        }
    }

    /// Goes through `group` as anyrender_svg draws it, its children under `at`.
    fn group(&mut self, group: &usvg::Group, at: Affine) {
        for node in group.children() {
            if self.over() {
                return;
            }
            self.add(1);
            match node {
                usvg::Node::Group(group) => self.inner(group, at * to_affine(group.transform())),
                usvg::Node::Path(path) => self.path(path, at),
                usvg::Node::Image(image) => match image.kind() {
                    usvg::ImageKind::SVG(tree) => self.group(tree.root(), at),
                    _ => {
                        let size = image.size();
                        let pixels = size.width() as usize * size.height() as usize;
                        self.add(pixels / PIXELS_PER_SHAPE);
                        self.rect(at, size.width(), size.height());
                    }
                },
                usvg::Node::Text(text) => {
                    let text = text.flattened();
                    self.group(text, at * to_affine(text.transform()));
                }
            }
        }
    }

    fn inner(&mut self, group: &usvg::Group, at: Affine) {
        let layered = group.clip_path().is_some()
            || group.mask().is_some()
            || group.isolate()
            || group.blend_mode() != usvg::BlendMode::Normal
            || group.opacity().get() < 1.0;
        let bounds = group.layer_bounding_box();
        let clipped = self.clipping.or(bounds.map(|bounds| (at, bounds)));
        if let Some((at, bounds)) = clipped.filter(|_| layered) {
            self.layer(at, bounds);
        }
        if let Some(region) = group.filters_bounding_box() {
            self.layer(at, region);
        }
        for filter in group.filters() {
            self.add(filter.nodes().len());
        }
        for mask in std::iter::successors(group.mask(), |mask| mask.mask()) {
            if self.over() {
                return;
            }
            self.add(1);
            self.layer(at, mask.rect());
            self.group(mask.root(), at);
        }
        for clip in std::iter::successors(group.clip_path(), |clip| clip.clip_path()) {
            if self.over() {
                return;
            }
            self.add(1);
            if let Some((at, bounds)) = clipped {
                self.layer(at, bounds);
            }
            let outer = std::mem::replace(&mut self.clipping, clipped);
            self.group(clip.root(), at * to_affine(clip.transform()));
            self.clipping = outer;
        }
        self.group(group, at);
    }

    fn path(&mut self, path: &usvg::Path, at: Affine) {
        self.add(path.data().len() / PARTS_PER_SHAPE);
        if let Some(stroke) = path.stroke() {
            let dashes = stroke.dasharray().map_or(0, <[f32]>::len);
            self.add(dashes / PARTS_PER_SHAPE);
        }
        self.edges(path, at);
        let paints = [
            path.fill().map(|fill| (fill.paint(), fill.opacity())),
            path.stroke()
                .map(|stroke| (stroke.paint(), stroke.opacity())),
        ];
        for (paint, opacity) in paints.into_iter().flatten() {
            match paint {
                usvg::Paint::Color(_) => {}
                usvg::Paint::LinearGradient(gradient) => {
                    self.add(gradient.stops().len() / PARTS_PER_SHAPE);
                }
                usvg::Paint::RadialGradient(gradient) => {
                    self.add(gradient.stops().len() / PARTS_PER_SHAPE);
                }
                usvg::Paint::Pattern(pattern) => {
                    let made = (std::sync::Arc::as_ptr(pattern), opacity.get().to_bits());
                    if self.patterns.insert(made) {
                        self.group(pattern.root(), at * to_affine(pattern.transform()));
                    }
                }
            }
        }
    }

    /// A fill has the path's edges, a line has them on both sides and is as
    /// wide as that at its ends. A clip path's shapes are filled either way.
    fn edges(&mut self, path: &usvg::Path, at: Affine) {
        let width = path.stroke().map(|stroke| f64::from(stroke.width().get()));
        let filled = path.fill().is_some() || width.is_none();
        let times = usize::from(filled) + 2 * usize::from(width.is_some());
        let (mut start, mut last) = (Point::zero(), Point::zero());
        let to = |count: &mut Self, from: Point, to: Point| {
            let (x, y) = (f64::from(to.x - from.x), f64::from(to.y - from.y));
            for _ in 0..times {
                count.edge(at, x, y);
            }
        };
        for segment in path.data().segments() {
            let points: &[Point] = match segment {
                PathSegment::MoveTo(point) => {
                    // An open part is closed where it is filled.
                    to(self, last, start);
                    (start, last) = (point, point);
                    continue;
                }
                PathSegment::LineTo(a) => &[a],
                PathSegment::QuadTo(a, b) => &[a, b],
                PathSegment::CubicTo(a, b, c) => &[a, b, c],
                PathSegment::Close => &[start],
            };
            for &point in points {
                to(self, last, point);
                last = point;
            }
            if let Some(width) = width {
                self.edge(at, width, 0.0);
                self.edge(at, 0.0, width);
            }
        }
        to(self, last, start);
    }
}
