//! Deal with several changes in events, batching them together.
//!
//! Preferably, changes should be kept to a minimum.
//! Sometimes, it’s needed to change the list of events, because parsing can be
//! messy, and it helps to expose a cleaner interface of events to the compiler
//! and other users.
//! It can also help to merge many adjacent similar events.
//! And, in other cases, it’s needed to parse subcontent: pass some events
//! through another tokenizer and inject the result.

use crate::event::Event;
use alloc::{collections::BTreeMap, vec::Vec};

/// Shift `previous` and `next` links according to `jumps`.
///
/// This fixes links in case there are events removed or added between them.
fn shift_links(events: &mut [Event], jumps: &[(usize, usize, usize)]) {
    let mut jump_index = 0;
    let mut index = 0;
    let mut add = 0;
    let mut rm = 0;

    while index < events.len() {
        let rm_curr = rm;

        while jump_index < jumps.len() && jumps[jump_index].0 <= index {
            add = jumps[jump_index].2;
            rm = jumps[jump_index].1;
            jump_index += 1;
        }

        // Ignore items that will be removed.
        if rm > rm_curr {
            index += rm - rm_curr;
        } else {
            if let Some(link) = &events[index].link {
                if let Some(next) = link.next {
                    events[next].link.as_mut().unwrap().previous = Some(index + add - rm);

                    while jump_index < jumps.len() && jumps[jump_index].0 <= next {
                        add = jumps[jump_index].2;
                        rm = jumps[jump_index].1;
                        jump_index += 1;
                    }

                    events[index].link.as_mut().unwrap().next = Some(next + add - rm);
                    index = next;
                    continue;
                }
            }

            index += 1;
        }
    }
}

/// Tracks a bunch of edits.
#[derive(Debug)]
pub struct EditMap {
    /// Record of changes.
    ///
    /// Keyed by place: there is an edit for every line of some documents, so
    /// going through those made before to find one takes quadratic time.
    map: BTreeMap<usize, (usize, Vec<Event>)>,
}

impl EditMap {
    /// Create a new edit map.
    pub fn new() -> EditMap {
        EditMap {
            map: BTreeMap::new(),
        }
    }
    /// Create an edit: a remove and/or add at a certain place.
    pub fn add(&mut self, index: usize, remove: usize, add: Vec<Event>) {
        add_impl(self, index, remove, add, false);
    }
    /// Create an edit: but insert `add` before existing additions.
    pub fn add_before(&mut self, index: usize, remove: usize, add: Vec<Event>) {
        add_impl(self, index, remove, add, true);
    }
    /// Done, change the events.
    pub fn consume(&mut self, events: &mut Vec<Event>) {
        if self.map.is_empty() {
            return;
        }

        // In the order of their places.
        let mut map = core::mem::take(&mut self.map)
            .into_iter()
            .map(|(at, (remove, add))| (at, remove, add))
            .collect::<Vec<_>>();

        // Calculate jumps: where items in the current list move to.
        let mut jumps = Vec::with_capacity(map.len());
        let mut index = 0;
        let mut add_acc = 0;
        let mut remove_acc = 0;
        while index < map.len() {
            let (at, remove, add) = &map[index];
            remove_acc += remove;
            add_acc += add.len();
            jumps.push((*at, remove_acc, add_acc));
            index += 1;
        }

        shift_links(events, &jumps);

        let len_before = events.len();
        let mut index = map.len();
        let mut vecs = Vec::with_capacity(index * 2 + 1);
        while index > 0 {
            index -= 1;
            vecs.push(events.split_off(map[index].0 + map[index].1));
            vecs.push(map[index].2.split_off(0));
            events.truncate(map[index].0);
        }
        vecs.push(events.split_off(0));

        events.reserve(len_before + add_acc - remove_acc);

        while let Some(mut slice) = vecs.pop() {
            events.append(&mut slice);
        }
    }
}

/// Create an edit.
fn add_impl(edit_map: &mut EditMap, at: usize, remove: usize, mut add: Vec<Event>, before: bool) {
    if remove == 0 && add.is_empty() {
        return;
    }

    let (removed, added) = edit_map.map.entry(at).or_default();
    *removed += remove;

    if before {
        add.append(added);
        *added = add;
    } else {
        added.append(&mut add);
    }
}

#[cfg(test)]
mod tests {
    use super::EditMap;
    use crate::event::{Event, Kind, Name, Point};
    use alloc::{vec, vec::Vec};

    fn event(index: usize) -> Event {
        Event {
            kind: Kind::Enter,
            name: Name::Data,
            point: Point {
                line: 1,
                column: 1,
                index,
                vs: 0,
            },
            link: None,
        }
    }

    fn places(events: &[Event]) -> Vec<usize> {
        events.iter().map(|event| event.point.index).collect()
    }

    /// Edits come in any order, often from the end, several to a place.
    #[test]
    fn edits_at_one_place_are_joined_and_applied_in_the_order_of_places() {
        let mut events = (0..6).map(event).collect::<Vec<_>>();
        let mut edits = EditMap::new();
        edits.add(4, 1, vec![event(40)]);
        edits.add(1, 0, vec![event(10)]);
        edits.add(4, 1, vec![event(41)]);
        edits.add_before(1, 0, vec![event(11)]);
        edits.add(3, 0, vec![]);
        edits.consume(&mut events);
        assert_eq!(places(&events), [0, 11, 10, 1, 2, 3, 40, 41]);

        // Nothing is kept for the next round.
        edits.consume(&mut events);
        assert_eq!(places(&events), [0, 11, 10, 1, 2, 3, 40, 41]);
    }
}
