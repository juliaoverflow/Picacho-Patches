//! Picacho patch: an embedder's watch over one document's work.

use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::BaseDocument;

/// Asked between pieces of work whether to stop. Cheap: it is asked for each
/// element, box and line.
pub type WatchFn = Box<dyn Fn() -> bool + Send + Sync>;

#[derive(Default)]
pub(crate) struct Watch {
    ask: Option<WatchFn>,
    given_up: AtomicBool,
}

impl Watch {
    /// Whether to stop. Once it says so, the document stays given up: what
    /// was made of it is incomplete.
    #[inline]
    pub(crate) fn over(&self) -> bool {
        let Some(ask) = &self.ask else {
            return false;
        };
        if self.given_up.load(Ordering::Relaxed) {
            return true;
        }
        let over = ask();
        if over {
            self.given_up.store(true, Ordering::Relaxed);
        }
        over
    }
}

thread_local! {
    /// The watch of the document this thread styles, and the steps taken
    /// to siblings and parents since it began.
    static STYLING: Cell<(*const Watch, u32)> = const { Cell::new((ptr::null(), 0)) };
}

/// While it lives, this thread's selector matching asks `watch`: one element
/// can take very long to match, walking its siblings and ancestors.
pub(crate) struct Styling<'a>((*const Watch, u32), PhantomData<&'a Watch>);

impl<'a> Styling<'a> {
    pub(crate) fn of(watch: &'a Watch) -> Self {
        Self(STYLING.replace((watch, 0)), PhantomData)
    }
}

impl Drop for Styling<'_> {
    fn drop(&mut self) {
        STYLING.set(self.0);
    }
}

/// Asked at each step to a sibling or parent: whether to find no more. What is
/// matched then is wrong, in a document that is given up.
#[inline]
pub(crate) fn stop_matching() -> bool {
    /// Steps between asks.
    const EVERY: u32 = 64;
    let (watch, steps) = STYLING.get();
    if watch.is_null() {
        return false;
    }
    STYLING.set((watch, steps.wrapping_add(1)));
    // SAFETY: set only by `Styling`, which borrows the watch and takes it
    // away again as it is dropped.
    let watch = unsafe { &*watch };
    let over = if steps % EVERY == EVERY - 1 {
        watch.over()
    } else {
        watch.given_up.load(Ordering::Relaxed)
    };
    // `selectors`' debug assertions walk the elements twice and compare: a
    // walk cut short would panic there.
    over && !cfg!(debug_assertions)
}

impl BaseDocument {
    /// Has `watch` asked while the document is styled, laid out and painted.
    /// Once it answers `true` the calls under way return early, leaving what
    /// is left without styles, boxes or size, and the document is
    /// [`given_up`](Self::given_up): it neither resolves nor paints again,
    /// and is only good to be dropped.
    pub fn set_watch(&mut self, watch: Option<WatchFn>) {
        self.watch.ask = watch;
    }

    /// Asks the watch now, for an embedder's own long loops.
    #[inline]
    pub fn ask_watch(&self) -> bool {
        self.watch.over()
    }

    /// Whether the watch ended this document's work.
    pub fn given_up(&self) -> bool {
        self.watch.given_up.load(Ordering::Relaxed)
    }
}
