// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How much reading and drawing an SVG may take.
//!
//! What an SVG takes to read and draw needn't be in proportion to its size. A
//! caller that reads files it can't trust makes a [`Budget`] and
//! [enters](Budget::enter) it. Until the scope is dropped, what usvg, resvg and
//! `anyrender_svg` do on this thread is paid for from it, where the work is done.
//! Once it is spent, parsing returns
//! [`Error::BudgetExceeded`](crate::Error::BudgetExceeded) and rendering stops.
//! Without a budget nothing is counted or bounded.
//!
//! One budget may be entered again, for the next file of the same whole (the
//! pictures of one document): it stays spent.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// What a [`Budget`] allows.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Units of work. One is roughly a node visited or some hundred bytes made.
    pub work: u64,
    /// Pixels of raster pictures referred to by a tree or decoded to draw it.
    pub pictures: u64,
    /// Pixels drawn, filtered and composited while rendering, weighted by what
    /// is done with each.
    pub pixels: u64,
    /// Pixels of the pixmaps held at the same time while rendering.
    pub held: u64,
    /// How deep elements, and the resources they name, may nest.
    pub depth: u32,
}

/// What a [`Budget`] has been charged so far.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spent {
    /// See [`Limits::work`].
    pub work: u64,
    /// See [`Limits::pictures`].
    pub pictures: u64,
    /// See [`Limits::pixels`].
    pub pixels: u64,
}

/// A budget shared by everything read and drawn while it is entered.
#[derive(Debug)]
pub struct Budget {
    limits: Limits,
    work: AtomicU64,
    pictures: AtomicU64,
    pixels: AtomicU64,
    held: AtomicU64,
    exceeded: AtomicBool,
}

#[derive(Default)]
struct Depths {
    now: Cell<u32>,
    peak: Cell<u32>,
}

/// Steps along the tree that make one unit of work: each takes a few
/// nanoseconds, and there is one for every level above an element for every
/// property it inherits.
const STEPS_PER_UNIT: u32 = 8;

thread_local! {
    static STEPS: Cell<u32> = const { Cell::new(0) };
    static CURRENT: RefCell<Option<Arc<Budget>>> = const { RefCell::new(None) };
    static DEPTHS: Depths = Depths::default();
}

/// Keeps a budget entered on this thread. See [`Budget::enter`].
#[derive(Debug)]
pub struct Scope {
    previous: Option<Arc<Budget>>,
    // Of this thread alone.
    _thread: std::marker::PhantomData<*const ()>,
}

impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.with(|c| *c.borrow_mut() = self.previous.take());
    }
}

impl Budget {
    /// A budget with nothing spent.
    pub fn new(limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            limits,
            work: AtomicU64::new(0),
            pictures: AtomicU64::new(0),
            pixels: AtomicU64::new(0),
            held: AtomicU64::new(0),
            exceeded: AtomicBool::new(false),
        })
    }

    /// Charges what is done on this thread to this budget until the scope is dropped.
    pub fn enter(self: &Arc<Self>) -> Scope {
        let previous = CURRENT.with(|c| c.borrow_mut().replace(Arc::clone(self)));
        Scope {
            previous,
            _thread: std::marker::PhantomData,
        }
    }

    /// Whether it is spent: something was refused.
    pub fn exceeded(&self) -> bool {
        self.exceeded.load(Ordering::Relaxed)
    }

    /// What was charged.
    pub fn spent(&self) -> Spent {
        Spent {
            work: self.work.load(Ordering::Relaxed),
            pictures: self.pictures.load(Ordering::Relaxed),
            pixels: self.pixels.load(Ordering::Relaxed),
        }
    }

    fn take(&self, meter: &AtomicU64, amount: u64, limit: u64) -> bool {
        let before = meter.fetch_add(amount, Ordering::Relaxed);
        if before.saturating_add(amount) > limit || before > limit {
            // Kept at the limit, so that it can't wrap around.
            meter.store(limit.saturating_add(1), Ordering::Relaxed);
            self.exceeded.store(true, Ordering::Relaxed);
        }
        !self.exceeded()
    }
}

fn with<T>(without: T, f: impl FnOnce(&Budget) -> T) -> T {
    CURRENT.with(|c| match c.borrow().as_deref() {
        Some(budget) => f(budget),
        None => without,
    })
}

/// Whether a budget is entered.
pub fn active() -> bool {
    with(false, |_| true)
}

/// Whether the entered budget is spent.
pub fn exceeded() -> bool {
    with(false, Budget::exceeded)
}

/// Charges units of work. `false` once the budget is spent.
pub fn work(units: u64) -> bool {
    with(true, |b| b.take(&b.work, units, b.limits.work))
}

/// Charges one step up, down or along the tree.
pub(crate) fn step() {
    let steps = STEPS.get() + 1;
    if steps < STEPS_PER_UNIT {
        STEPS.set(steps);
    } else {
        STEPS.set(0);
        work(1);
    }
}

/// Charges the pixels of a raster picture. `false` once the budget is spent.
pub fn pictures(pixels: u64) -> bool {
    with(true, |b| b.take(&b.pictures, pixels, b.limits.pictures))
}

/// Charges pixels drawn. `false` once the budget is spent.
pub fn pixels(pixels: u64) -> bool {
    with(true, |b| b.take(&b.pixels, pixels, b.limits.pixels))
}

/// What is left of [`Limits::pixels`]; all there is without a budget.
pub fn pixels_left() -> u64 {
    with(u64::MAX, |b| {
        b.limits
            .pixels
            .saturating_sub(b.pixels.load(Ordering::Relaxed))
    })
}

/// The most pieces the curves of one path may be cut into.
pub const MOST_PIECES: u64 = 1 << 18;

/// The longest curve, with the width of its line, in pixels on the canvas,
/// that is stroked or dashed. Past some such size the stroker's `f32` can't meet
/// its tolerance any more, and it cuts a curve into pieces without end.
const LONGEST_CURVE: f64 = (1 << 20) as f64;

/// How far from the origin of its path, in pixels, a point can still be told
/// from its neighbours as finely as the stroker asks.
const FARTHEST: f64 = (1 << 19) as f64;
/// The most pieces one curve farther than that was seen cut into, about.
const MOST_FAR_PIECES: u64 = 1 << 14;

/// Into how many pieces stroking or dashing `path`, `width` wide and drawn
/// with `transform`, cuts its curves, beyond the few a curve of an ordinary
/// size makes. They grow with the square root of the size on the canvas,
/// without end, and each is held in memory.
pub fn curve_pieces(path: &tiny_skia_path::Path, width: f32, transform: tiny_skia_path::Transform) -> u64 {
    use tiny_skia_path::PathSegment;

    let (sx, sy) = transform.get_scale();
    let scale = f64::from(sx.abs().max(sy.abs()));
    let pieces = |points: &[tiny_skia_path::Point]| {
        let mut length = f64::from(width);
        for pair in points.windows(2) {
            let dx = f64::from(pair[1].x) - f64::from(pair[0].x);
            let dy = f64::from(pair[1].y) - f64::from(pair[0].y);
            length += dx.hypot(dy);
        }
        if length * scale > LONGEST_CURVE {
            return u64::MAX;
        }
        // A cast of what isn't a number is zero.
        let fitting = ((length * scale).sqrt() as u64).saturating_sub(8);
        // Far from the origin the steps of an `f32` are wider than the
        // tolerance, and the curve is cut down to them.
        let far = points
            .iter()
            .map(|p| f64::from(p.x.abs().max(p.y.abs())))
            .fold(f64::from(width), f64::max);
        if far * scale > FARTHEST {
            fitting.max(((length / (far * f64::from(f32::EPSILON))) as u64).min(MOST_FAR_PIECES))
        } else {
            fitting
        }
    };
    let mut total: u64 = 0;
    let mut last = tiny_skia_path::Point::zero();
    for segment in path.segments() {
        total = total.saturating_add(match segment {
            PathSegment::MoveTo(p) | PathSegment::LineTo(p) => {
                last = p;
                0
            }
            PathSegment::QuadTo(a, p) => {
                let n = pieces(&[last, a, p]);
                last = p;
                n
            }
            PathSegment::CubicTo(a, b, p) => {
                let n = pieces(&[last, a, b, p]);
                last = p;
                n
            }
            PathSegment::Close => 0,
        });
    }
    total
}

/// Marks the budget spent.
pub fn exceed() {
    with((), |b| b.exceeded.store(true, Ordering::Relaxed));
}

/// Pixels counted as held until dropped.
#[derive(Debug)]
pub struct Held(Option<(Arc<Budget>, u64)>);

impl Drop for Held {
    fn drop(&mut self) {
        if let Some((budget, pixels)) = self.0.take() {
            budget.held.fetch_sub(pixels, Ordering::Relaxed);
        }
    }
}

const PIXMAP_COST: u64 = 1024;

/// Counts a pixmap about to be made: its pixels as drawn, and as held until the
/// returned guard is dropped. `None` if the budget doesn't allow it.
pub fn pixmap(width: u32, height: u32) -> Option<Held> {
    let size = u64::from(width).saturating_mul(u64::from(height));
    let Some(budget) = CURRENT.with(|c| c.borrow().clone()) else {
        return Some(Held(None));
    };
    // Making one costs something however small it is.
    let drawn = size.saturating_add(PIXMAP_COST);
    if !budget.take(&budget.pixels, drawn, budget.limits.pixels) {
        return None;
    }
    let held = budget.held.fetch_add(size, Ordering::Relaxed);
    let guard = Held(Some((Arc::clone(&budget), size)));
    if held.saturating_add(size) > budget.limits.held {
        budget.exceeded.store(true, Ordering::Relaxed);
        return None;
    }
    Some(guard)
}

/// One level further down, until dropped.
#[derive(Debug)]
pub struct Depth(bool);

impl Drop for Depth {
    fn drop(&mut self) {
        if self.0 {
            DEPTHS.with(|d| d.now.set(d.now.get().saturating_sub(1)));
        }
    }
}

/// Goes one level down. `None` if that is deeper than allowed, or the budget is
/// spent already: the caller stops there.
pub fn descend() -> Option<Depth> {
    let Some((limit, spent)) = with(None, |b| Some((b.limits.depth, b.exceeded()))) else {
        return Some(Depth(false));
    };
    if spent {
        return None;
    }
    DEPTHS.with(|d| {
        let now = d.now.get() + 1;
        if now > limit {
            exceed();
            return None;
        }
        d.now.set(now);
        d.peak.set(d.peak.get().max(now));
        Some(Depth(true))
    })
}

/// How deep the tree of a resource made now goes below this level.
///
/// A resource shared by several elements is converted once but drawn under each,
/// so its height counts again wherever it is used.
#[derive(Debug, Clone, Copy)]
pub struct Height {
    outer_peak: u32,
    base: u32,
}

/// Starts measuring a height. Finish it with [`Height::finish`].
pub fn measure() -> Height {
    DEPTHS.with(|d| Height {
        outer_peak: d.peak.replace(d.now.get()),
        base: d.now.get(),
    })
}

impl Height {
    /// The levels reached since [`measure`].
    pub fn finish(self) -> u32 {
        DEPTHS.with(|d| {
            let peak = d.peak.get();
            d.peak.set(peak.max(self.outer_peak));
            peak.saturating_sub(self.base)
        })
    }
}

/// Whether a tree `height` levels high may be used here.
pub fn reuse(height: u32) -> bool {
    with(true, |b| {
        let fits = DEPTHS.with(|d| {
            let reached = d.now.get().saturating_add(height);
            d.peak.set(d.peak.get().max(reached));
            reached <= b.limits.depth
        });
        if !fits {
            b.exceeded.store(true, Ordering::Relaxed);
        }
        !b.exceeded()
    })
}
