//! Picacho patch: an embedder's watch over one document's work.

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
