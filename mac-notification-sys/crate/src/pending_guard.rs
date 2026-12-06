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

/// The most notifications whose handlers are kept at once, of those shown
/// now and, separately, of those scheduled for later. A notification the
/// system drops without telling (it left Notification Center, or the person
/// cleared it) never calls back, so its handler would otherwise stay
/// forever; past this many, the oldest are forgotten (their notifications
/// still show, and a click on one does nothing). Scheduled notifications
/// keep their own count, so that many shown now don't forget the handlers
/// of those still to come.
pub const MAX_HANDLERS: usize = 1024;

/// The ids of notifications sent with handlers, oldest first (at most
/// `MAX_HANDLERS`): which to forget when another is sent. Those shown now,
/// then those scheduled.
static HANDLER_ORDER: LazyLock<Mutex<[VecDeque<[u8; 16]>; 2]>> =
    LazyLock::new(|| Mutex::new([VecDeque::new(), VecDeque::new()]));

/// Records `id` as sent with a handler (`scheduled` for later, or shown
/// now), forgetting the oldest of its kind past `MAX_HANDLERS`. Entries
/// already answered are gone from `PENDING`; their ids leave this queue in
/// turn.
pub(crate) fn remember_handler(id: [u8; 16], scheduled: bool) {
    let evicted: Vec<[u8; 16]> = {
        let mut orders = HANDLER_ORDER.lock().unwrap_or_else(|e| e.into_inner());
        let order = &mut orders[usize::from(scheduled)];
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

/// How many notifications' handlers are kept, of those shown now or
/// scheduled (for tests).
#[cfg(test)]
pub(crate) fn remembered_handlers(scheduled: bool) -> usize {
    HANDLER_ORDER.lock().unwrap_or_else(|e| e.into_inner())[usize::from(scheduled)].len()
}

/// Calls `handler` with `response` on the main queue's next turn, once the
/// notification center's callback (on the main thread) has returned. A
/// panic in the handler is caught: it would otherwise unwind into libdispatch.
///
/// Tests call it at once: nothing drains the main queue under the test
/// harness.
pub(crate) fn call_later(handler: Handler, response: NotificationResponse) {
    #[cfg(not(test))]
    {
        use std::ffi::c_void;

        /// libdispatch's queue type, only pointed to.
        #[repr(C)]
        struct DispatchQueue {
            _opaque: [u8; 0],
        }

        unsafe extern "C" {
            /// The main queue (`dispatch_get_main_queue()` is a macro for
            /// its address). libdispatch is part of libSystem.
            static _dispatch_main_q: DispatchQueue;
            fn dispatch_async_f(
                queue: *const DispatchQueue,
                context: *mut c_void,
                work: extern "C" fn(*mut c_void),
            );
        }

        type Job = (Handler, NotificationResponse);

        extern "C" fn run(context: *mut c_void) {
            // Safety: `context` is the `Box<Job>` leaked below, run once.
            let job = unsafe { Box::from_raw(context.cast::<Job>()) };
            let (handler, response) = *job;
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || handler(response)))
                .is_err()
            {
                log::error!("a notification handler panicked");
            }
        }

        let job: *mut Job = Box::into_raw(Box::new((handler, response)));
        // Safety: the main queue lives as long as the process; `run` takes
        // the job back exactly once.
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, job.cast(), run) };
    }
    #[cfg(test)]
    handler(response);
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
