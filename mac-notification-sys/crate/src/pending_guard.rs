use crate::notification::NotificationResponse;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Condvar, LazyLock, Mutex, atomic::AtomicBool},
};

/// What a notification sent with a handler (`send_notification_with_handler`)
/// calls with its response.
pub(crate) type Handler = Box<dyn FnOnce(NotificationResponse) + Send + 'static>;

pub(crate) struct PendingEntry {
    pub(crate) result: Mutex<NotificationResponse>,

    /// Set to true once a response callback fires (first-wins).
    pub(crate) done: AtomicBool,

    /// Wakes `rust_wait_for_notification` when `done` becomes true.
    pub(crate) condvar: Condvar,

    /// Set to true once `didDeliverNotification:` fires.
    /// Kept in a separate Mutex+Condvar so the delivery path does not borrow
    /// `result`'s lock and the two wait conditions stay independent.
    pub(crate) delivered: Mutex<bool>,
    pub(crate) delivered_cv: Condvar,

    /// Called (once) with the response instead of waking a waiting thread:
    /// a notification sent with `send_notification_with_handler`, which
    /// nothing waits on.
    pub(crate) handler: Mutex<Option<Handler>>,
}

impl PendingEntry {
    pub(crate) fn new(done: bool, handler: Option<Handler>) -> Self {
        Self {
            result: Mutex::new(NotificationResponse::None),
            done: AtomicBool::new(done),
            condvar: Condvar::new(),
            delivered: Mutex::new(false),
            delivered_cv: Condvar::new(),
            handler: Mutex::new(handler),
        }
    }

    /// Whether this entry answers through a handler rather than a waiting thread.
    pub(crate) fn has_handler(&self) -> bool {
        self.handler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }
}

pub(crate) static PENDING: LazyLock<Mutex<HashMap<[u8; 16], Arc<PendingEntry>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) fn pending() -> &'static Mutex<HashMap<[u8; 16], Arc<PendingEntry>>> {
    &PENDING
}

/// The most notifications whose handlers are kept at once. A notification
/// the system drops without telling (it left Notification Center, or the
/// person cleared it) never calls back, so its handler would otherwise stay
/// forever; past this many, the oldest are forgotten (their notifications
/// still show, and a click on one does nothing).
pub const MAX_HANDLERS: usize = 1024;

/// The ids of notifications sent with handlers, oldest first (at most
/// `MAX_HANDLERS`): which to forget when another is sent.
static HANDLER_ORDER: LazyLock<Mutex<VecDeque<[u8; 16]>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));

/// Records `id` as sent with a handler, forgetting the oldest past
/// `MAX_HANDLERS`. Entries already answered are gone from `PENDING`; their
/// ids leave this queue in turn.
pub(crate) fn remember_handler(id: [u8; 16]) {
    let evicted: Vec<[u8; 16]> = {
        let mut order = HANDLER_ORDER.lock().unwrap_or_else(|e| e.into_inner());
        order.push_back(id);
        let excess = order.len().saturating_sub(MAX_HANDLERS);
        order.drain(..excess).collect()
    };
    if evicted.is_empty() {
        return;
    }
    // Handlers are dropped outside the lock: a handler's captures may do
    // anything as they drop.
    let dropped: Vec<Arc<PendingEntry>> = {
        let mut pending = pending().lock().unwrap_or_else(|e| e.into_inner());
        evicted
            .iter()
            .filter_map(|id| pending.remove(id))
            .collect()
    };
    drop(dropped);
}

/// How many notifications' handlers are kept (for tests).
#[cfg(test)]
pub(crate) fn remembered_handlers() -> usize {
    HANDLER_ORDER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .len()
}

/// RAII guard — removes the `PENDING` entry for `id` on drop.
/// Ensures the entry is cleaned up even when `send_notification` panics between
/// the `insert` and the explicit `remove`.
pub(crate) struct PendingGuard {
    pub(crate) id: [u8; 16],
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        pending()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}
