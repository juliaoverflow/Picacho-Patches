//! Which scroll area a scroll belongs to. One area at a time scrolls: the
//! innermost one under the pointer with room in the scroll's direction when
//! the gesture begins, and that one until the gesture ends, at its own end
//! and while other areas pass under the pointer too.
use crate::{
    Axis, EntityId, Pixels, Point, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, px,
};
use gpui_scheduler::Instant;
use smallvec::SmallVec;
use std::time::Duration;

/// A wheel tells of no end: this long without a scroll is one, as in
/// Chromium (`kDefaultMouseWheelLatchingTransaction`).
const GESTURE_GAP: Duration = Duration::from_millis(500);
/// Momentum arrives every frame: this long a silence after a lift ends it.
const MOMENTUM_GAP: Duration = Duration::from_millis(250);
/// A pointer moved further than this points at something else, as in
/// Chromium (`kWheelLatchingSlopRegion`).
const POINTER_SLOP: f64 = 10.;
/// Less room than this is none: layouts are rounded.
const LEAST_ROOM: Pixels = px(0.5);
/// A movement this long and this much steeper across an area's own axis is
/// meant that way, as in [`crate::OngoingScroll`].
const TURN_LEAST: Pixels = px(6.);
const TURN_RATIO: f32 = 1.9;

/// Tells a scroll area from others, the same in every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollAreaId {
    key: u64,
    part: u32,
}

impl ScrollAreaId {
    /// `key` is something that lives as long as the area, such as the address
    /// of the state it keeps its offset in.
    pub fn new(key: u64) -> Self {
        Self { key, part: 0 }
    }

    /// One of several areas that one element draws, counted from 1.
    pub fn part(self, part: u32) -> Self {
        Self { part, ..self }
    }
}

impl From<EntityId> for ScrollAreaId {
    fn from(entity: EntityId) -> Self {
        Self::new(entity.as_u64())
    }
}

/// How far an area's content can still move, on each axis: toward its start
/// and toward its end. None on an axis it doesn't scroll.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollRoom {
    /// Up and down.
    pub vertical: Option<(Pixels, Pixels)>,
    /// To the left and to the right.
    pub horizontal: Option<(Pixels, Pixels)>,
}

impl ScrollRoom {
    fn along(&self, axis: Axis) -> Option<(Pixels, Pixels)> {
        match axis {
            Axis::Vertical => self.vertical,
            Axis::Horizontal => self.horizontal,
        }
    }
    fn overflows(room: Option<(Pixels, Pixels)>) -> bool {
        room.is_some_and(|(before, after)| before + after > LEAST_ROOM)
    }
    fn toward(room: Option<(Pixels, Pixels)>, delta: Pixels) -> bool {
        room.is_some_and(|(before, after)| {
            (if delta > px(0.) { before } else { after }) > LEAST_ROOM
        })
    }
}

/// What a gesture with phases (a finger, a trackpad that reports them) is
/// doing.
#[derive(Clone, Copy, PartialEq)]
enum Finger {
    Down,
    /// Lifted: what still arrives is momentum.
    Lifted,
}

struct Held {
    area: ScrollAreaId,
    at: Instant,
    position: Point<Pixels>,
    axis: Axis,
    /// It goes along the other axis too.
    both: bool,
    source: ScrollSource,
}

/// The areas under the pointer, as they say so while a scroll is captured,
/// and the one it goes to.
#[derive(Default)]
pub(crate) struct ScrollTurn {
    offered: SmallVec<[(ScrollAreaId, ScrollRoom); 4]>,
    /// Moved during this dispatch though nothing had room.
    taken: Option<ScrollAreaId>,
    held: Option<Held>,
    finger: Option<Finger>,
}

impl ScrollTurn {
    /// Before a scroll is dispatched. A gesture's start is heard here, as a
    /// listener may keep it from every area.
    pub(crate) fn begin(&mut self, event: &ScrollEvent) {
        self.offered.clear();
        self.taken = None;
        if event.touch_phase == TouchPhase::Started {
            self.held = None;
            self.finger = Some(Finger::Down);
        } else if matches!(event.delta, ScrollDelta::Lines(_)) {
            // A wheel, not the trackpad that was here before.
            self.finger = None;
        } else if self.held.is_none()
            && event.touch_phase == TouchPhase::Moved
            && event.delta.pixel_delta(px(1.)) == Point::default()
        {
            // macOS: fingers that rested and lifted without moving. What
            // comes next may be a mouse that tells of no phases.
            self.finger = None;
        }
    }

    /// After a scroll was dispatched.
    pub(crate) fn end(&mut self, event: &ScrollEvent, now: Instant) {
        let gesture = self.held(event, now);
        match self.area(event, now) {
            Some(area) if gesture == Some(area) => {
                if let Some(held) = &mut self.held {
                    held.at = now;
                }
            }
            Some(area) => {
                let axis = axis(event.delta.pixel_delta(px(20.)));
                let both = self
                    .offered
                    .iter()
                    .find(|(offered, _)| *offered == area)
                    .is_none_or(|(_, room)| ScrollRoom::overflows(room.along(across(axis))));
                self.held = Some(Held {
                    area,
                    at: now,
                    position: event.position,
                    axis,
                    both,
                    source: event.source,
                });
            }
            None => self.held = None,
        }
        if matches!(event.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.finger = self.finger.map(|_| Finger::Lifted);
        }
    }

    /// A press or a key: what a wheel was scrolling may be covered or gone,
    /// so the next scroll chooses anew. A finger that is still down keeps its
    /// area.
    pub(crate) fn interrupt(&mut self) {
        let touch = |held: &Held| held.source == ScrollSource::Touch;
        if self.finger != Some(Finger::Down) && !self.held.as_ref().is_some_and(touch) {
            self.held = None;
            self.finger = None;
        }
    }

    pub(crate) fn offer(&mut self, area: ScrollAreaId, room: ScrollRoom) {
        self.offered.push((area, room));
    }

    pub(crate) fn take(&mut self, area: ScrollAreaId) {
        self.taken = Some(area);
    }

    /// The area the gesture already belongs to, if `event` goes on with it.
    pub(crate) fn held(&self, event: &ScrollEvent, now: Instant) -> Option<ScrollAreaId> {
        let held = self.held.as_ref()?;
        let delta = event.delta.pixel_delta(px(20.));
        let precise = event.delta.precise();
        let within = |gap| now.saturating_duration_since(held.at) < gap;
        let goes_on = held.source == event.source
            && match (event.source, self.finger) {
                (ScrollSource::Touch, _) => true,
                (ScrollSource::Pointer, Some(Finger::Down)) => precise,
                // Momentum stays, wherever the pointer goes meanwhile.
                (ScrollSource::Pointer, Some(Finger::Lifted)) => precise && within(MOMENTUM_GAP),
                (ScrollSource::Pointer, None) => {
                    within(GESTURE_GAP)
                        && (event.position - held.position).magnitude() <= POINTER_SLOP
                        && (precise || delta == Point::default() || held.axis == axis(delta))
                }
            };
        (goes_on && !self.turned(held, delta)).then_some(held.area)
    }

    /// Whether a trackpad moves decidedly across the axis of an area that
    /// only goes along it, where another one goes that way: a first jitter,
    /// or another swipe, as some platforms tell of no gesture's start.
    fn turned(&self, held: &Held, delta: Point<Pixels>) -> bool {
        let new = across(held.axis);
        let (along, aside) = match held.axis {
            Axis::Vertical => (delta.y.abs(), delta.x.abs()),
            Axis::Horizontal => (delta.x.abs(), delta.y.abs()),
        };
        held.source == ScrollSource::Pointer
            && !held.both
            && aside >= TURN_LEAST
            && aside >= along * TURN_RATIO
            && self
                .offered
                .iter()
                .any(|(_, room)| ScrollRoom::overflows(room.along(new)))
    }

    /// The area `event` goes to, of those offered so far.
    pub(crate) fn area(&self, event: &ScrollEvent, now: Instant) -> Option<ScrollAreaId> {
        if let Some(area) = self.held(event, now).or(self.taken) {
            return Some(area);
        }
        let delta = event.delta.pixel_delta(px(20.));
        if delta == Point::default() {
            return None;
        }
        self.innermost(axis(delta), delta)
    }

    fn innermost(&self, axis: Axis, delta: Point<Pixels>) -> Option<ScrollAreaId> {
        let along = |room: &ScrollRoom| room.along(axis);
        let (moved, aside) = match axis {
            Axis::Vertical => (delta.y, delta.x),
            Axis::Horizontal => (delta.x, delta.y),
        };
        let inner = || self.offered.iter().rev();
        if let Some((area, _)) = inner().find(|(_, room)| ScrollRoom::toward(along(room), moved)) {
            return Some(*area);
        }
        // Where nothing at all scrolls that way, a plain wheel turns a strip
        // that only goes sideways (and the other way round).
        if inner().any(|(_, room)| ScrollRoom::overflows(along(room))) {
            return None;
        }
        // It moves by what the scroll has on its own axis, if anything.
        let moved = if aside == px(0.) { moved } else { aside };
        inner()
            .find(|(_, room)| {
                room.along(axis).is_none() && ScrollRoom::toward(room.along(across(axis)), moved)
            })
            .map(|(area, _)| *area)
    }
}

fn across(axis: Axis) -> Axis {
    match axis {
        Axis::Vertical => Axis::Horizontal,
        Axis::Horizontal => Axis::Vertical,
    }
}

fn axis(delta: Point<Pixels>) -> Axis {
    if delta.x.abs() > delta.y.abs() {
        Axis::Horizontal
    } else {
        Axis::Vertical
    }
}

/// The room of an area whose content, `max` larger than it, is at `offset`
/// (from zero down to `-max`).
pub(crate) fn room(
    offset: Point<Pixels>,
    max: Point<Pixels>,
    scrolls: Point<bool>,
    right_to_left: bool,
) -> ScrollRoom {
    let along = |offset: Pixels, max: Pixels| {
        let before = (-offset).clamp(px(0.), max);
        (before, max - before)
    };
    let (mut left, mut right) = along(offset.x, max.x);
    if right_to_left {
        std::mem::swap(&mut left, &mut right);
    }
    ScrollRoom {
        vertical: scrolls.y.then(|| along(offset.y, max.y)),
        horizontal: scrolls.x.then_some((left, right)),
    }
}
