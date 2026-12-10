//! Shared iOS utility helpers.

use objc2::runtime::AnyObject;
use objc2::{class, msg_send};

/// Create an autoreleased `NSString` from a Rust `&str`.
///
/// Uses `alloc + initWithBytes:length:encoding:` (NSUTF8StringEncoding = 4)
/// followed by `autorelease`, so callers never need to manually `release` the
/// returned pointer.
///
/// # Safety
/// Must be called from an Objective-C thread that has an active autorelease
/// pool (guaranteed by any UIKit entry-point or GCD-dispatched block).
pub unsafe fn nsstring(s: &str) -> *mut AnyObject {
    let ns: *mut AnyObject = msg_send![class!(NSString), alloc];
    let ns: *mut AnyObject = msg_send![ns,
        initWithBytes: s.as_ptr() as *const std::ffi::c_void,
        length: s.len(),
        encoding: 4u64 // NSUTF8StringEncoding
    ];
    msg_send![ns, autorelease]
}

/// The window input goes to: the key window of a scene in front (an iPad
/// shows several scenes; the one the person is using is key), else of a
/// scene on screen, else UIKit's app-wide key window. Null if there is none.
///
/// # Safety
/// Main thread only.
pub unsafe fn key_window() -> *mut AnyObject {
    unsafe {
        let app: *mut AnyObject = msg_send![class!(UIApplication), sharedApplication];
        if app.is_null() {
            return std::ptr::null_mut();
        }
        let scenes: *mut AnyObject = msg_send![app, connectedScenes];
        let scenes: *mut AnyObject = if scenes.is_null() {
            std::ptr::null_mut()
        } else {
            msg_send![scenes, allObjects]
        };
        let count: usize = if scenes.is_null() {
            0
        } else {
            msg_send![scenes, count]
        };
        let window_scene = class!(UIWindowScene);
        let mut on_screen: *mut AnyObject = std::ptr::null_mut();
        let mut in_front: *mut AnyObject = std::ptr::null_mut();
        for i in 0..count {
            let scene: *mut AnyObject = msg_send![scenes, objectAtIndex: i];
            let is_window_scene: objc2::runtime::Bool =
                msg_send![scene, isKindOfClass: window_scene];
            if !is_window_scene.as_bool() {
                continue;
            }
            let key: *mut AnyObject = msg_send![scene, keyWindow];
            if key.is_null() {
                continue;
            }
            // UISceneActivationState: 0 foreground active, 1 foreground
            // inactive, 2 background, -1 unattached.
            let state: isize = msg_send![scene, activationState];
            match state {
                0 => {
                    let is_key: objc2::runtime::Bool = msg_send![key, isKeyWindow];
                    if is_key.as_bool() {
                        return key;
                    }
                    if in_front.is_null() {
                        in_front = key;
                    }
                }
                1 if on_screen.is_null() => on_screen = key,
                _ => {}
            }
        }
        if !in_front.is_null() {
            return in_front;
        }
        if !on_screen.is_null() {
            return on_screen;
        }
        msg_send![app, keyWindow]
    }
}

/// Refuse a call that blocks until the main run loop completes some work.
///
/// On the main thread such a wait can never end, so `what` fails at once
/// instead of after its timeout.
#[cfg(any(feature = "file_selector", feature = "video_player"))]
pub(crate) fn ensure_off_main_thread(what: &str) -> Result<(), String> {
    if objc2::MainThreadMarker::new().is_some() {
        return Err(format!(
            "Call {what} off the main thread; it waits on the main run loop, which cannot turn while it blocks"
        ));
    }
    Ok(())
}

/// Refuse a UIKit call made off the main thread, where UIKit aborts the app.
pub(crate) fn ensure_main_thread(what: &str) -> Result<(), String> {
    if objc2::MainThreadMarker::new().is_none() {
        return Err(format!(
            "Call {what} on the main thread; UIKit is main-thread only"
        ));
    }
    Ok(())
}
