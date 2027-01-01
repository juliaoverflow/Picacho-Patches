//! Dynamic Type: the person's text size, and when they change it.

use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use std::{cell::RefCell, ptr};

thread_local! {
    static CHANGED: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
}

/// How much larger than by default body text is (17 points as shipped).
pub(super) fn factor() -> f32 {
    unsafe {
        let metrics: *mut AnyObject = msg_send![class!(UIFontMetrics), defaultMetrics];
        let scaled: f64 = msg_send![metrics, scaledValueForValue: 17.0_f64];
        (scaled / 17.0) as f32
    }
}

/// Calls `callback`, on the main thread, when the content size category changes.
pub(super) fn watch(callback: Box<dyn FnMut()>) {
    static OBSERVE: std::sync::Once = std::sync::Once::new();
    CHANGED.with(|changed| *changed.borrow_mut() = Some(callback));
    OBSERVE.call_once(|| unsafe {
        let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
        let block = block2::RcBlock::new(|_: *mut AnyObject| {
            let callback = CHANGED.with(|changed| changed.borrow_mut().take());
            if let Some(mut callback) = callback {
                callback();
                CHANGED.with(|changed| {
                    changed.borrow_mut().get_or_insert(callback);
                });
            }
        });
        let name = crate::ios::util::nsstring("UIContentSizeCategoryDidChangeNotification");
        let _: *mut AnyObject = msg_send![center,
            addObserverForName: name,
            object: ptr::null::<AnyObject>(),
            queue: ptr::null::<AnyObject>(),
            usingBlock: &*block
        ];
        // Observing for the app's lifetime.
        std::mem::forget(block);
    });
}
