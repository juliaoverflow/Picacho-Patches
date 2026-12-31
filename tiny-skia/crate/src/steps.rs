// SPDX-License-Identifier: BSD-3-Clause

//! How far filling may walk on a thread.
//!
//! Filling goes down the rows with the edges that cross each one kept in order,
//! and every edge that passes another has to be moved. What that takes depends
//! on how the edges of a path cross, which only the rasterizer finds out, so a
//! caller that draws paths it can't trust sets a limit here. One step is one
//! edge looked at or passed. A fill that reaches the limit is left incomplete.

use core::cell::Cell;

std::thread_local! {
    static LEFT: Cell<u64> = const { Cell::new(u64::MAX) };
}

/// Lets this thread's fills take `steps` more, and returns what was left of the
/// limit before. Without a call there is no limit.
pub fn set_limit(steps: u64) -> u64 {
    LEFT.with(|left| left.replace(steps))
}

/// The most segments one path filled under a limit may have: the edges of all
/// of them are held at once, and stroking makes many of each curve.
const MOST_SEGMENTS: usize = 1 << 21;

/// Whether a fill of `segments` is left out: too many under a limit, which is
/// then spent.
pub(crate) fn refuses(segments: usize) -> bool {
    LEFT.with(|left| {
        let refused = left.get() != u64::MAX && segments > MOST_SEGMENTS;
        if refused {
            left.set(0);
        }
        refused
    })
}

/// What is left of the limit.
pub fn left() -> u64 {
    LEFT.with(Cell::get)
}

/// Takes `steps` from the limit. `false` once there is none left.
pub(crate) fn take(steps: u64) -> bool {
    LEFT.with(|left| {
        let now = left.get().saturating_sub(steps);
        left.set(now);
        now > 0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_of_very_many_segments_is_left_out_under_a_limit() {
        assert!(!refuses(MOST_SEGMENTS + 1));
        set_limit(1 << 40);
        assert!(!refuses(MOST_SEGMENTS));
        assert!(refuses(MOST_SEGMENTS + 1));
        assert_eq!(left(), 0);
        set_limit(u64::MAX);
    }
}
