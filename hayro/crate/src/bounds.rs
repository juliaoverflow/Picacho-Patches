//! What one fill, stroke or clip would take, looked at before vello is given
//! it: vello cuts up and flattens the whole path at once, however long or
//! large, and nothing is asked in between.

use crate::Renderer;
use hayro_interpret::hayro_syntax::limits::page_over;
use kurbo::{Affine, BezPath, Cap, Join, PathEl, Point, Rect, Stroke};

/// The most dashes one path is cut into; past it the line is drawn whole.
const MAX_DASHES: f64 = 1_000_000.0;
/// Curves reaching further than this, in pixels, are left out: flattening
/// them takes segments without bound.
const MAX_CURVE_REACH: f64 = 1e7;
/// A path estimated to take less than this isn't asked about.
const ASK_FROM: f64 = (8 << 20) as f64;
/// About what a flattened segment and a tile it crosses take.
const SEGMENT_BYTES: f64 = 64.0;
const TILE_BYTES: f64 = 48.0;
const DASH_BYTES: f64 = 600.0;
/// The width, in pixels, past which the two ends of a segment or a dash are
/// counted by the tiles they cross.
const WIDE: f64 = 16.0;

impl Renderer<'_> {
    /// Whether to fill `path` with the current transform.
    pub(crate) fn admits_fill(&self, path: &BezPath) -> bool {
        let shape = Shape::of(path, *self.ctx.transform(), 0.0, self.viewport());
        !(shape.curved && shape.out_of_reach()) && affordable(shape.bytes)
    }

    /// Whether to stroke `path` with the current transform and stroke, whose
    /// dashes are dropped where there would be too many.
    pub(crate) fn admits_stroke(&mut self, path: &BezPath) -> bool {
        let transform = *self.ctx.transform();
        let mut dashes = dash_count(path, self.ctx.stroke());
        if dashes.is_some_and(|d| !(d <= MAX_DASHES)) {
            let mut stroke = self.ctx.stroke().clone();
            stroke.dash_pattern = kurbo::Dashes::new();
            self.ctx.set_stroke(stroke);
            dashes = None;
        }
        let stroke = self.ctx.stroke();
        let round_caps = stroke.start_cap == Cap::Round || stroke.end_cap == Cap::Round;
        let round = stroke.join == Join::Round || round_caps;
        let scale = scale_of(transform);
        let half = stroke.width / 2.0 * scale;
        // A round cap is flattened by its size, and each dash has its own.
        let caps = if round_caps && half > 1.0 {
            4.0 * half.sqrt() * SEGMENT_BYTES
        } else {
            0.0
        };
        // Every dash's two ends may cross the page: a wide line's dashes can
        // fan out from it, or lie closer than the largest scale says.
        let ends = end_tiles(half, self.viewport()) * TILE_BYTES;
        let shape = Shape::of(
            path,
            transform,
            half.max(f64::MIN_POSITIVE),
            self.viewport(),
        );
        !((shape.curved || round) && shape.out_of_reach())
            && affordable(shape.bytes + dashes.unwrap_or(0.0) * (DASH_BYTES + caps + ends))
    }

    /// The path to clip to: `path`, or its box where `path` itself would take
    /// too much.
    pub(crate) fn clip_within_bounds<'p>(
        &self,
        path: &'p BezPath,
    ) -> std::borrow::Cow<'p, BezPath> {
        if self.admits_fill(path) {
            return std::borrow::Cow::Borrowed(path);
        }
        let reach = Rect::new(
            -MAX_CURVE_REACH,
            -MAX_CURVE_REACH,
            MAX_CURVE_REACH,
            MAX_CURVE_REACH,
        );
        let bbox = self
            .ctx
            .transform()
            .transform_rect_bbox(path.control_box())
            .intersect(reach);
        let inverse = self.ctx.transform().inverse();
        let corners = [
            Point::new(bbox.x0, bbox.y0),
            Point::new(bbox.x1, bbox.y0),
            Point::new(bbox.x1, bbox.y1),
            Point::new(bbox.x0, bbox.y1),
        ]
        .map(|p| inverse * p);
        let mut rect = BezPath::new();
        rect.move_to(corners[0]);
        corners[1..].iter().for_each(|p| rect.line_to(*p));
        rect.close_path();
        std::borrow::Cow::Owned(rect)
    }

    fn viewport(&self) -> Rect {
        Rect::new(
            0.0,
            0.0,
            f64::from(self.ctx.width()),
            f64::from(self.ctx.height()),
        )
    }
}

/// Whether `bytes` more may be taken (the page is over where not).
pub(crate) fn affordable(bytes: f64) -> bool {
    !(bytes >= ASK_FROM && page_over(bytes as usize))
}

/// How many tiles of the page the edges across a wide line's two ends cross.
fn end_tiles(half: f64, viewport: Rect) -> f64 {
    let across = (2.0 * half - WIDE)
        .max(0.0)
        .min(viewport.width().max(viewport.height()));
    2.0 * across / 4.0
}

/// Pixels to a unit of user space, at most.
fn scale_of(transform: Affine) -> f64 {
    let [a, b, c, d, _, _] = transform.as_coeffs();
    a.abs().max(b.abs()).max(c.abs()).max(d.abs())
}

/// How many dashes, not counting the gaps, `stroke` cuts a unit of length
/// into (infinite or not a number: not dashed).
fn dashes_per_unit(stroke: &Stroke) -> f64 {
    // As kurbo takes them: negative ones count as none, and an odd number of
    // lengths is gone through twice.
    let period: f64 = stroke.dash_pattern.iter().map(|d| d.max(0.0)).sum();
    stroke.dash_pattern.len() as f64 / 2.0 / period
}

/// How many dashes `stroke` cuts `path` into, about (`None`: not dashed).
fn dash_count(path: &BezPath, stroke: &Stroke) -> Option<f64> {
    let per_unit = dashes_per_unit(stroke);
    if !per_unit.is_finite() {
        return None;
    }
    let mut length = 0.0;
    let (mut start, mut last) = (Point::ZERO, Point::ZERO);
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => (start, last) = (p, p),
            PathEl::LineTo(p) => {
                length += last.distance(p);
                last = p;
            }
            PathEl::QuadTo(a, p) => {
                length += last.distance(a) + a.distance(p);
                last = p;
            }
            PathEl::CurveTo(a, b, p) => {
                length += last.distance(a) + a.distance(b) + b.distance(p);
                last = p;
            }
            PathEl::ClosePath => {
                length += last.distance(start);
                last = start;
            }
        }
    }
    Some(length * per_unit)
}

/// A path as vello would see it, in pixels.
struct Shape {
    curved: bool,
    /// The furthest any point of it lies from the origin, either way.
    reach: f64,
    /// About what filling or stroking it takes.
    bytes: f64,
}

impl Shape {
    /// `half`: half the stroke's width in pixels, 0 for a fill.
    fn of(path: &BezPath, transform: Affine, half: f64, viewport: Rect) -> Self {
        let mut shape = Shape {
            curved: false,
            reach: half,
            bytes: 0.0,
        };
        let sides = if half > 0.0 { 2.0 } else { 1.0 };
        let joins = if half > 1.0 { 2.0 * half.sqrt() } else { 0.0 };
        let end_tiles = end_tiles(half, viewport);
        let (mut start, mut last) = (Point::ZERO, Point::ZERO);
        for el in path.elements() {
            let (points, n, curve): ([Point; 3], usize, bool) = match transform * *el {
                PathEl::MoveTo(p) => {
                    (start, last) = (p, p);
                    shape.reaches(p, half);
                    continue;
                }
                PathEl::LineTo(p) => ([p, p, p], 1, false),
                PathEl::QuadTo(a, p) => ([a, p, p], 2, true),
                PathEl::CurveTo(a, b, p) => ([a, b, p], 3, true),
                PathEl::ClosePath => ([start, start, start], 1, false),
            };
            let mut bbox = Rect::from_points(last, last);
            let mut length = 0.0;
            for p in &points[..n] {
                shape.reaches(*p, half);
                length += last.distance(*p);
                bbox = bbox.union_pt(*p);
                last = *p;
            }
            shape.curved |= curve;
            let segments = if curve { 1.0 + length.sqrt() } else { 1.0 };
            let visible = bbox.inflate(half + 1.0, half + 1.0).intersect(viewport);
            let tiles = if visible.width() > 0.0 && visible.height() > 0.0 {
                ((visible.width() + visible.height()) / 4.0).min(length / 4.0) + 1.0
            } else {
                0.0
            };
            shape.bytes += (segments * sides + joins) * SEGMENT_BYTES + tiles * sides * TILE_BYTES;
            if tiles > 0.0 {
                shape.bytes += end_tiles * TILE_BYTES;
            }
        }
        shape
    }

    fn reaches(&mut self, p: Point, half: f64) {
        let far = p.x.abs().max(p.y.abs()) + half;
        // Not a number reaches furthest of all.
        if !(far <= self.reach) {
            self.reach = if far.is_nan() { f64::INFINITY } else { far };
        }
    }

    fn out_of_reach(&self) -> bool {
        self.reach > MAX_CURVE_REACH
    }
}
