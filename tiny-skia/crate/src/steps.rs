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
