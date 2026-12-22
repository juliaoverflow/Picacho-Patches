//! FFI (Foreign Function Interface) module for iOS.
//!
//! This module exposes C-compatible functions that can be called from
//! Objective-C code in the iOS app delegate to initialize and control
//! the GPUI application lifecycle.
//!
//! ## Typical call sequence from Obj-C
//!
//! ```text
//! gpui_ios_run_demo()          // sets up platform + invokes finish-launching
//! gpui_ios_get_window()        // retrieve the GPUI window pointer
//! gpui_ios_set_frame_waker(ptr, waker, ctx) // optional: lets the host pause its display link
//! gpui_ios_request_frame(ptr)  // called every CADisplayLink tick; returns whether GPUI wants another
//! ```
//!
//! ## Several windows (iPad scenes)
//!
//! A host that shows each GPUI window in a scene of its own registers a
//! window host with [`gpui_ios_set_window_host`]: it is told when GPUI opens
//! a window (to find it a scene), when a window is gone (to let its scene
//! go), and when GPUI asks for a window to come forward. Each window then
//! gets its scene's state through [`gpui_ios_window_set_visible`] and
//! [`gpui_ios_window_set_active`], and [`gpui_ios_close_window`] closes one
//! whose scene the person closed.
//!
//! Every function taking a window pointer checks that it is one of the
//! windows still open: a stale pointer is ignored rather than followed.

use gpui::{App, AppContext, Application, RequestFrameOptions, TaskExt as _, WindowOptions};
use std::cell::Cell;
use std::ffi::c_void;
use std::rc::Rc;
use std::rc::Weak;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};

use super::window::IosWindow;

/// Global storage for the GPUI application state.
/// This is set during initialization and used by FFI callbacks.
static IOS_APP_STATE: OnceLock<IosAppState> = OnceLock::new();

/// Holds the state needed for iOS FFI callbacks.
/// Note: On iOS, all UI code runs on the main thread, so we use a RefCell
/// instead of Mutex and don't require Send.
struct IosAppState {
    /// The callback to invoke when the app finishes launching.
    /// This is the closure passed to Application::run().
    /// Using std::cell::UnsafeCell since this is only accessed from the main thread.
    finish_launching: std::cell::UnsafeCell<Option<Box<dyn FnOnce()>>>,
}

// Safety: On iOS, all GPUI operations happen on the main thread.
// The FFI functions are only called from the iOS app delegate which runs on main thread.
// We implement both Send and Sync because OnceLock requires Send for its value type,
// and we need Sync for the static. The actual access is always single-threaded.
unsafe impl Send for IosAppState {}
unsafe impl Sync for IosAppState {}

// Safety wrapper for window list - only accessed from main thread
pub(crate) struct WindowListWrapper(pub(crate) std::cell::UnsafeCell<Vec<Weak<IosWindow>>>);
unsafe impl Send for WindowListWrapper {}
unsafe impl Sync for WindowListWrapper {}

/// The open windows, oldest first. Weak: GPUI owns each window (through
/// `IosPlatformWindow`); a window leaves this list as GPUI lets it go.
pub(crate) static IOS_WINDOW_LIST: OnceLock<WindowListWrapper> = OnceLock::new();

/// Windows that have left `IOS_WINDOW_LIST`, kept as `Weak`s for the
/// process's life: a `Weak` keeps the window's allocation (not the window,
/// which is dropped), so no later window is ever made at an address a host
/// may still hold. A stale pointer then matches no open window, rather than
/// a new one that happens to live where the old one did. Each costs its
/// allocation, a few hundred bytes, for as many windows as are closed.
static RETIRED_WINDOWS: OnceLock<WindowListWrapper> = OnceLock::new();

fn window_list() -> &'static WindowListWrapper {
    IOS_WINDOW_LIST.get_or_init(|| WindowListWrapper(std::cell::UnsafeCell::new(Vec::new())))
}

/// Moves the windows `leaving` picks from the open list to
/// `RETIRED_WINDOWS`.
///
/// Main thread only.
fn retire_windows(leaving: impl Fn(&Weak<IosWindow>) -> bool) {
    let retired =
        RETIRED_WINDOWS.get_or_init(|| WindowListWrapper(std::cell::UnsafeCell::new(Vec::new())));
    // Safety: main thread only; the two lists are distinct, and neither
    // borrow outlives this call.
    unsafe {
        let list = &mut *window_list().0.get();
        let retired = &mut *retired.0.get();
        let mut index = 0;
        while index < list.len() {
            if leaving(&list[index]) {
                // `remove`, not `swap_remove`: the list stays oldest first.
                retired.push(list.remove(index));
            } else {
                index += 1;
            }
        }
    }
}

/// The open windows, oldest first, each held for as long as the caller
/// keeps it: GPUI may close a window from a callback run meanwhile (its
/// close button, tapped), and a window held here outlives that call.
///
/// Main thread only.
pub(crate) fn windows() -> Vec<Rc<IosWindow>> {
    // Safety: only touched on the main thread, and the borrow ends here.
    unsafe {
        (*window_list().0.get())
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }
}

/// Whether `window` is one of the windows still open.
///
/// Main thread only.
pub(crate) fn registered(window: *const IosWindow) -> bool {
    // Safety: as `windows`.
    !window.is_null()
        && unsafe {
            (*window_list().0.get())
                .iter()
                .any(|w| Weak::as_ptr(w) == window)
        }
}

/// `ptr` as a window, if it is one still open, held for as long as the
/// caller keeps it (see `windows`).
///
/// Main thread only.
pub(crate) fn window_rc(ptr: *const c_void) -> Option<Rc<IosWindow>> {
    if ptr.is_null() {
        return None;
    }
    let window = ptr as *const IosWindow;
    // Safety: as `windows`.
    unsafe {
        (*window_list().0.get())
            .iter()
            .find(|w| Weak::as_ptr(w) == window)
            .and_then(Weak::upgrade)
    }
}

/// Calls `f` with each open window, each held through the call and skipped
/// if an earlier call closed it.
pub(crate) fn for_each_window(mut f: impl FnMut(&Rc<IosWindow>)) {
    for window in windows() {
        if registered(Rc::as_ptr(&window)) {
            f(&window);
        }
    }
}

/// The window input goes to: the one active most recently, else the newest.
///
/// Main thread only.
pub(crate) fn focused_window() -> Option<Rc<IosWindow>> {
    let mut all = windows();
    let active = all
        .iter()
        .filter(|w| w.is_active_now())
        .max_by_key(|w| w.activation_serial())
        .cloned();
    active.or_else(|| all.pop())
}

/// The GPUI window `ptr` shows, if `ptr` is a window still open: for hosts
/// that keep more about their windows than this crate does.
///
/// Main thread only.
pub fn window_handle_of(ptr: *mut c_void) -> Option<gpui::AnyWindowHandle> {
    window_rc(ptr).map(|w| w.handle())
}

/// The native window showing the GPUI window `handle`, if it is open: what
/// the host's functions here take.
///
/// Main thread only.
pub fn window_ptr_for(handle: gpui::AnyWindowHandle) -> *mut c_void {
    let id = handle.window_id();
    windows()
        .into_iter()
        .find(|w| w.handle().window_id() == id)
        .map_or(std::ptr::null_mut(), |w| Rc::as_ptr(&w) as *mut c_void)
}

/// What the host is told about windows: see [`gpui_ios_set_window_host`].
#[derive(Clone, Copy)]
struct WindowHost {
    opened: Option<WindowHostFn>,
    closed: Option<WindowHostFn>,
    activate: Option<WindowHostFn>,
    context: *mut c_void,
}

/// A window host callback: the window, its id ([`gpui_ios_window_id`]) and
/// the host's context.
pub type WindowHostFn = unsafe extern "C" fn(*mut c_void, u64, *mut c_void);

thread_local! {
    static WINDOW_HOST: Cell<Option<WindowHost>> = const { Cell::new(None) };
}

/// Registers the host's window callbacks (main thread only; null for none):
///
/// - `opened(window, id, context)`: GPUI opened a window, which the host
///   shows in a scene. Called while GPUI is opening it: the host must not
///   call back into GPUI before returning (defer to the main queue).
/// - `closed(window, id, context)`: the window is being destroyed. The
///   pointer is invalid once this returns: the host stops ticking it and
///   clears its frame waker before returning, and lets its scene go
///   later. Called while GPUI is updating: nothing may call back into GPUI
///   synchronously.
/// - `activate(window, id, context)`: GPUI asked for the window to come
///   forward (`Window::activate_window`). Also called during GPUI updates.
///
/// `context` must stay valid until the host is replaced.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_set_window_host(
    opened: Option<WindowHostFn>,
    closed: Option<WindowHostFn>,
    activate: Option<WindowHostFn>,
    context: *mut c_void,
) {
    WINDOW_HOST.with(|host| {
        host.set(Some(WindowHost {
            opened,
            closed,
            activate,
            context,
        }))
    });
}

fn call_host(
    pick: impl Fn(&WindowHost) -> Option<WindowHostFn>,
    window: *const IosWindow,
    id: u64,
) {
    let Some(host) = WINDOW_HOST.with(Cell::get) else {
        return;
    };
    if let Some(callback) = pick(&host) {
        // Safety: the host promised the callback and context stay valid.
        unsafe { callback(window as *mut c_void, id, host.context) };
    }
}

/// Tells the host GPUI opened `window`.
pub(crate) fn host_opened(window: &IosWindow) {
    call_host(|h| h.opened, window, window.id());
}

/// Tells the host `window` is being destroyed.
pub(crate) fn host_closed(window: *const IosWindow, id: u64) {
    call_host(|h| h.closed, window, id);
}

/// Asks the host to bring `window` forward. Returns whether a host took it.
pub(crate) fn host_activate(window: &IosWindow) -> bool {
    let has_host = WINDOW_HOST.with(|h| h.get().is_some_and(|h| h.activate.is_some()));
    call_host(|h| h.activate, window, window.id());
    has_host
}

/// Initialize the GPUI iOS application.
///
/// This should be called from `application:didFinishLaunchingWithOptions:`
/// in the iOS app delegate, before any other GPUI functions.
///
/// Returns a pointer to the app state that should be passed to other FFI functions.
/// Returns null if initialization fails.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_initialize() -> *mut c_void {
    log::info!("GPUI iOS: Initializing");

    // Initialize the app state
    let state = IosAppState {
        finish_launching: std::cell::UnsafeCell::new(None),
    };

    if IOS_APP_STATE.set(state).is_err() {
        log::error!("GPUI iOS: Already initialized");
        return std::ptr::null_mut();
    }

    // Initialize the window list
    let _ = window_list();

    // Return a non-null pointer to indicate success
    // The actual state is stored in the static
    std::ptr::dangling_mut::<c_void>()
}

/// Register a window with the FFI layer.
///
/// This is called internally when a new IosWindow is created.
/// The window pointer can then be retrieved by Objective-C code.
///
/// # Safety
/// This must only be called from the main thread.
pub(crate) fn register_window(window: &Rc<IosWindow>) {
    // Windows GPUI dropped without deregistering (none should) go too.
    retire_windows(|w| w.strong_count() == 0);
    // Safety: main thread only.
    unsafe {
        let list = &mut *window_list().0.get();
        if !list.iter().any(|w| Weak::as_ptr(w) == Rc::as_ptr(window)) {
            list.push(Rc::downgrade(window));
        }
    }
    log::info!("GPUI iOS: Registered window {:p}", Rc::as_ptr(window));
}

/// Deregister a window from the FFI layer.
///
/// Called from `IosWindow::drop` so the raw pointer never outlives the window:
/// `gpui_ios_get_window` returns `windows.last()`, and the app-lifecycle handlers
/// (`gpui_ios_did_become_active` etc.) iterate this list and dereference every
/// entry — a stale pointer would be use-after-free. Multi-window hosts that
/// open/close windows at runtime rely on this cleanup.
///
/// # Safety
/// This must only be called from the main thread.
pub(crate) fn deregister_window(window: *const IosWindow) {
    retire_windows(|w| Weak::as_ptr(w) == window || w.strong_count() == 0);
    log::info!("GPUI iOS: Deregistered window {:p}", window);
}

/// Get the most recently created window pointer.
///
/// Returns the pointer to the IosWindow that was most recently registered,
/// or null if no windows have been created.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_get_window() -> *mut c_void {
    match windows().last() {
        Some(window) => Rc::as_ptr(window) as *mut c_void,
        None => {
            log::warn!("GPUI iOS: No windows registered");
            std::ptr::null_mut()
        }
    }
}

/// The window's id: never 0, and never given to another window for as long
/// as the process runs. 0 for a pointer that is no window still open.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_window_id(window: *mut c_void) -> u64 {
    window_rc(window).map_or(0, |w| w.id())
}

/// The open window with id `id` ([`gpui_ios_window_id`]), or null.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_window_for_id(id: u64) -> *mut c_void {
    if id == 0 {
        return std::ptr::null_mut();
    }
    windows()
        .into_iter()
        .find(|w| w.id() == id)
        .map_or(std::ptr::null_mut(), |w| Rc::as_ptr(&w) as *mut c_void)
}

/// The window's scene is on screen (`true`: foreground, active or not) or
/// not (`false`: background, or no scene shows it).
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_window_set_visible(window: *mut c_void, visible: bool) {
    if let Some(window) = window_rc(window) {
        window.set_visible(visible);
    }
}

/// The window is the one in front, taking input (`true`: its scene is
/// active and its UIWindow is the key window), or no longer is.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_window_set_active(window: *mut c_void, active: bool) {
    if let Some(window) = window_rc(window) {
        window.set_active(active);
    }
}

/// Closes the window, as its close button would: GPUI is asked first (its
/// `on_window_should_close`), then the window closes, unless it refused and
/// `force` is false. Returns whether it is closing (or already gone). The
/// window is destroyed later, once GPUI has removed it; the host's `closed`
/// callback tells when.
///
/// Main thread only, outside GPUI updates (a scene delegate's callback).
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_close_window(window: *mut c_void, force: bool) -> bool {
    // `request_close` leaves GPUI's removal for later.
    match window_rc(window) {
        Some(window) => window.request_close(force),
        None => true,
    }
}

/// The smallest size the window wants, in points, through `width` and
/// `height`. Returns false (leaving them alone) if it asked for none.
///
/// # Safety
/// `width` and `height` are null or valid for writing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gpui_ios_window_min_size(
    window: *mut c_void,
    width: *mut f64,
    height: *mut f64,
) -> bool {
    let Some(min) = window_rc(window).and_then(|w| w.min_size()) else {
        return false;
    };
    // Safety: as the caller promises.
    unsafe {
        if !width.is_null() {
            *width = f64::from(f32::from(min.width));
        }
        if !height.is_null() {
            *height = f64::from(f32::from(min.height));
        }
    }
    true
}

/// Store the finish launching callback.
///
/// This is called internally by IosPlatform::run() to store the callback
/// that will be invoked when the app finishes launching.
///
/// # Safety
/// This must only be called from the main thread.
pub(crate) fn set_finish_launching_callback(callback: Box<dyn FnOnce()>) {
    if let Some(state) = IOS_APP_STATE.get() {
        // Safety: Only called from main thread
        unsafe {
            *state.finish_launching.get() = Some(callback);
        }
    }
}

/// Called when the iOS app has finished launching.
///
/// This should be called from `application:didFinishLaunchingWithOptions:`
/// in the iOS app delegate, after `gpui_ios_initialize()` returns.
///
/// This invokes the callback passed to Application::run().
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_did_finish_launching(_app_ptr: *mut c_void) {
    log::info!("GPUI iOS: Did finish launching");

    if let Some(state) = IOS_APP_STATE.get() {
        // Safety: Only called from main thread
        let callback = unsafe { (*state.finish_launching.get()).take() };
        if let Some(callback) = callback {
            log::info!("GPUI iOS: Invoking finish launching callback");
            // As `run_app`: hosts call `gpui_ios_get_window()` next.
            super::dispatcher::run_with_main_thread_work(callback);
        } else {
            log::warn!("GPUI iOS: No finish launching callback registered");
        }
    } else {
        log::error!("GPUI iOS: Not initialized");
    }
}

/// Called when the iOS app will enter the foreground.
///
/// For hosts with a single window: every window becomes visible. Hosts
/// with scenes of their own use [`gpui_ios_window_set_visible`] instead.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_will_enter_foreground(_app_ptr: *mut c_void) {
    log::info!("GPUI iOS: Will enter foreground");
    for_each_window(|window| window.set_visible(true));
}

/// Called when the iOS app did become active.
///
/// For hosts with a single window: every window becomes active (and
/// visible). Hosts with scenes of their own use
/// [`gpui_ios_window_set_active`] instead.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_did_become_active(_app_ptr: *mut c_void) {
    log::info!("GPUI iOS: Did become active");
    for_each_window(|window| {
        window.set_visible(true);
        window.set_active(true);
    });
}

/// Called when the iOS app will resign active.
///
/// For hosts with a single window: no window is active any more.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_will_resign_active(_app_ptr: *mut c_void) {
    log::info!("GPUI iOS: Will resign active");
    for_each_window(|window| window.set_active(false));
}

/// Called when the iOS app did enter the background.
///
/// For hosts with a single window: no window is visible any more.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_did_enter_background(_app_ptr: *mut c_void) {
    log::info!("GPUI iOS: Did enter background");
    for_each_window(|window| {
        window.set_active(false);
        window.set_visible(false);
    });
}

/// Called when the iOS app will terminate.
///
/// This should be called from `applicationWillTerminate:` in the app delegate.
/// This is a good place to save any unsaved data.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_will_terminate(_app_ptr: *mut c_void) {
    log::info!("GPUI iOS: Will terminate");

    // Quit callbacks would be invoked here if registered.
}

/// Called when a touch event occurs.
///
/// This bridges UIKit touch events to GPUI's input system.
/// Parameters:
/// - `window_ptr`: Pointer to the IosWindow
/// - `touch_ptr`: Pointer to the UITouch object
/// - `event_ptr`: Pointer to the UIEvent object
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_handle_touch(
    window_ptr: *mut c_void,
    touch_ptr: *mut c_void,
    event_ptr: *mut c_void,
) {
    if touch_ptr.is_null() {
        return;
    }
    let Some(window) = window_rc(window_ptr) else {
        return;
    };
    window.handle_touch(
        touch_ptr as *mut objc2::runtime::AnyObject,
        event_ptr as *mut objc2::runtime::AnyObject,
    );
}

/// Give GPUI a frame. Returns whether GPUI wants another one.
///
/// Call this from the `CADisplayLink` callback. GPUI draws only if something
/// changed; the return value says whether more frames are wanted (a view was
/// notified during this one, an animation asked for the next frame, text
/// input is waiting). A host that registered a waker with
/// [`gpui_ios_set_frame_waker`] can pause its display link on `false` and
/// resume it from the waker; a host that ticks unconditionally may ignore
/// the return value. A pointer that is no window still open (null, or one
/// closed meanwhile) returns `false`: there is no window to draw, so a
/// pausing host stays paused until it registers a real one.
///
/// The host owns the frame rate. To render at 120 Hz on ProMotion iPhones,
/// set `preferredFrameRateRange` on the display link (for example
/// `CAFrameRateRangeMake(60, max, max)` with `max` from
/// `UIScreen.maximumFramesPerSecond`) and add
/// `CADisableMinimumFrameDurationOnPhone = YES` to the app's Info.plist;
/// without the key iPhones are capped at 60 Hz.
///
/// The window_ptr should be the value returned by gpui_ios_get_window().
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_request_frame(window_ptr: *mut c_void) -> bool {
    // Held through the frame: GPUI may close this window from it (a close
    // button tapped), and destroys it once its update is over.
    let Some(window) = window_rc(window_ptr) else {
        return false;
    };

    // Text input arrived since this window's last frame (the keyboard, a
    // change of keyboard or safe area): render even if no view changed, so
    // drain_pending_text() runs and the UI updates. Each window keeps its
    // own count, so the first window to tick doesn't take another's.
    let force_render = window.take_forced_render();

    // Demand raised during the frame (a view notified mid-draw, an animation
    // asking for its next frame) must survive into the return value, so the
    // slate is cleared before the frame, not after.
    window.frame_demand.clear();

    // Taken out for the call: the callback may borrow the same RefCell.
    let callback = window.request_frame_callback.borrow_mut().take();
    if let Some(mut cb) = callback {
        cb(RequestFrameOptions {
            force_render,
            ..Default::default()
        });
        // Closed by the frame: nothing more to draw.
        if window.is_closed() {
            return false;
        }
        // Restored for the next frame, unless GPUI set a new one meanwhile.
        let mut slot = window.request_frame_callback.borrow_mut();
        if slot.is_none() {
            *slot = Some(cb);
        }
    }

    window.frame_demand.is_pending() || window.text_input_pending()
}

/// Register the host callback that resumes frame delivery.
///
/// GPUI calls `waker(context)` on the main thread whenever it wants a frame
/// and the host may have stopped ticking: after `gpui_ios_request_frame`
/// returned `false`, a notified view, an animation, arriving text input.
/// Typically the callback un-pauses the `CADisplayLink`. Pass a null `waker`
/// to clear it; the host must keep `context` valid until then (or until the
/// window is destroyed: the window host's `closed` callback).
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_set_frame_waker(
    window_ptr: *mut c_void,
    waker: Option<unsafe extern "C" fn(*mut c_void)>,
    context: *mut c_void,
) {
    if let Some(window) = window_rc(window_ptr) {
        window
            .frame_demand
            .set_host_waker(waker.map(|waker| (waker, context)));
    }
}

/// Ask every registered window for a frame. Used for demand that arrives
/// outside GPUI, such as text from the software keyboard.
pub(crate) fn wake_windows() {
    for_each_window(|window| window.frame_demand.wake());
}

/// Show the software keyboard.
///
/// Call this when a text input field gains focus.
/// The window_ptr should be the value returned by gpui_ios_get_window().
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_show_keyboard(window_ptr: *mut c_void) {
    if let Some(window) = window_rc(window_ptr) {
        log::info!("GPUI iOS: Show keyboard requested");
        window.show_keyboard_with_type(crate::KeyboardType::Default);
    }
}

/// Hide the software keyboard.
///
/// Call this when a text input field loses focus.
/// The window_ptr should be the value returned by gpui_ios_get_window().
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_hide_keyboard(window_ptr: *mut c_void) {
    if let Some(window) = window_rc(window_ptr) {
        log::info!("GPUI iOS: Hide keyboard requested");
        window.hide_keyboard();
    }
}

/// Handle text input from the software keyboard.
///
/// This is called when the user types on the keyboard.
/// Parameters:
/// - `window_ptr`: Pointer to the IosWindow
/// - `text_ptr`: Pointer to NSString with the entered text
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_handle_text_input(window_ptr: *mut c_void, text_ptr: *mut c_void) {
    if text_ptr.is_null() {
        return;
    }
    if let Some(window) = window_rc(window_ptr) {
        window.handle_text_input(text_ptr as *mut objc2::runtime::AnyObject);
    }
}

/// Handle a key event from an external keyboard.
///
/// Parameters:
/// - `window_ptr`: Pointer to the IosWindow
/// - `key_code`: The key code from UIKeyboardHIDUsage
/// - `modifiers`: Modifier flags from UIKeyModifierFlags
/// - `is_key_down`: true for key down, false for key up
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_handle_key_event(
    window_ptr: *mut c_void,
    key_code: u32,
    modifiers: u32,
    is_key_down: bool,
) {
    if let Some(window) = window_rc(window_ptr) {
        window.handle_key_event(key_code, modifiers, is_key_down);
    }
}

/// Called from ObjC when the app receives a URL to open.
///
/// Parameters:
/// - url_ptr: Pointer to an NSString containing the URL
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_handle_open_url(url_ptr: *mut c_void) {
    if url_ptr.is_null() {
        return;
    }

    let url_string = unsafe {
        use objc2::msg_send;
        let ns_str = url_ptr as *mut objc2::runtime::AnyObject;
        let cstr: *const std::ffi::c_char = msg_send![ns_str, UTF8String];
        if cstr.is_null() {
            return;
        }
        std::ffi::CStr::from_ptr(cstr)
            .to_string_lossy()
            .into_owned()
    };

    log::info!("GPUI iOS: Received deep link: {}", url_string);

    #[cfg(feature = "deeplink")]
    {
        crate::packages::deeplink::ios::handle_open_url(url_string);
    }
}

// ── App callback storage ─────────────────────────────────────────────────────

/// Wrapper around an `UnsafeCell<Option<Box<dyn FnOnce(&mut App)>>>`.
///
/// # Safety
/// On iOS all UI work happens on the main thread.  The FFI entry points
/// (`set_app_callback`, `run_app`, `gpui_ios_run_demo`) are only ever
/// called from the main thread, so interior-mutable access is safe.
#[allow(clippy::type_complexity)]
struct AppCallbackCell(std::cell::UnsafeCell<Option<Box<dyn FnOnce(&mut App)>>>);

// Safety: only accessed from the iOS main thread.
unsafe impl Send for AppCallbackCell {}
unsafe impl Sync for AppCallbackCell {}

static APP_CALLBACK: OnceLock<AppCallbackCell> = OnceLock::new();

/// Applied to the `Application` before `run_embedded`, so a host can register
/// things that must exist before the first frame — an asset source, most
/// importantly.
type Configure = Box<dyn FnOnce(Application) -> Application + Send>;

/// Set by [`set_app_callback_with_assets`], consumed by [`run_app`].
static CONFIGURE: Mutex<Option<Configure>> = Mutex::new(None);

thread_local! {
    // UIKit owns the run loop. Keep GPUI alive after the launch callback returns
    // so native window pointers and their callbacks remain valid.
    static IOS_APPLICATION: std::cell::RefCell<Option<gpui::ApplicationHandle>> = const {
        std::cell::RefCell::new(None)
    };
}

/// Register a callback that will be invoked inside `Application::run`.
///
/// This must be called **before** [`run_app`] so that the run-loop
/// has something to do (open a window, create views, etc.).
///
/// # Safety
/// Must be called from the main thread only.
pub fn set_app_callback(cb: Box<dyn FnOnce(&mut App)>) {
    let cell = APP_CALLBACK.get_or_init(|| AppCallbackCell(std::cell::UnsafeCell::new(None)));
    unsafe {
        *cell.0.get() = Some(cb);
    }
}

/// Like [`set_app_callback`], but also registers an [`gpui::AssetSource`] on
/// the `Application` that [`run_app`] builds.
///
/// `Application::with_assets` consumes the builder before `run_embedded`, so a
/// host that only gets `&mut App` in its callback has no way to install one —
/// anything resolved through the asset source (icons, SVGs) would silently come
/// back empty. This is the iOS counterpart of `android::host::start_with_assets`.
///
/// # Safety
/// Must be called from the main thread only.
pub fn set_app_callback_with_assets<A>(assets: A, cb: Box<dyn FnOnce(&mut App)>)
where
    A: gpui::AssetSource,
{
    *CONFIGURE.lock().expect("poisoned") = Some(Box::new(move |application: Application| {
        application.with_assets(assets)
    }));
    set_app_callback(cb);
}

#[allow(clippy::type_complexity)]
fn take_app_callback() -> Option<Box<dyn FnOnce(&mut App)>> {
    APP_CALLBACK
        .get()
        .and_then(|cell| unsafe { (*cell.0.get()).take() })
}

/// C entry point called from `main.m`'s app delegate.
///
/// Consumer crates should call [`set_app_callback`] **before** this function
/// to register their root view.  If no callback is registered an empty
/// window is opened as a fallback.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_run_demo() {
    run_app();
}

/// Run the GPUI iOS application.
///
/// This initialises the platform, creates the `Application`, and enters the
/// GPUI run loop.  The actual UI is determined by a callback previously
/// registered via [`set_app_callback`].  If no callback was registered a
/// default empty window is opened so the app doesn't crash.
///
/// A window that the callback opens with `cx.open_window` exists when this
/// returns, so [`gpui_ios_get_window`] can be called right after it.
pub fn run_app() {
    log::info!("GPUI iOS: Starting application");

    // Initialise the FFI layer if not already done.
    if IOS_APP_STATE.get().is_none() {
        let state = IosAppState {
            finish_launching: std::cell::UnsafeCell::new(None),
        };
        let _ = IOS_APP_STATE.set(state);
        let _ = window_list();
    }

    let platform = Rc::new(super::IosPlatform::new());
    let mut application = Application::with_platform(platform);
    // Take it before calling it, so the lock is not held while the host's
    // configuration runs.
    let configure = CONFIGURE.lock().expect("poisoned").take();
    if let Some(configure) = configure {
        application = configure(application);
    }
    let application = application.run_embedded(|cx: &mut App| {
        if let Some(cb) = take_app_callback() {
            log::info!("GPUI iOS: Invoking user-provided app callback");
            cb(cx);
        } else {
            log::warn!("GPUI iOS: No app callback registered — opening default empty window");
            cx.open_window(
                WindowOptions {
                    window_bounds: None,
                    ..Default::default()
                },
                |_, cx| cx.new(|_| gpui::Empty),
            )
            // `open_window` returns a `Task`; dropping a pending one cancels
            // the request, so detach it and log a failure.
            .detach_and_log_err(cx);
            cx.activate(true);
        }
    });

    IOS_APPLICATION.with(|slot| *slot.borrow_mut() = Some(application));

    // On iOS, run_embedded() stores the callback and returns immediately.
    // The finish-launching callback is forwarded to set_finish_launching_callback
    // and invoked here synchronously (in a real app the app delegate does this).
    if let Some(state) = IOS_APP_STATE.get() {
        let callback = unsafe { (*state.finish_launching.get()).take() };
        if let Some(callback) = callback {
            log::info!("GPUI iOS: Invoking Application::run callback");
            // `cx.open_window` only queues the window as a main-thread task, so
            // run that work before returning: hosts call `gpui_ios_get_window()`
            // next.
            super::dispatcher::run_with_main_thread_work(callback);
        }
    }
}

// Embedded mode is configured on the UIKit main thread before startup.
thread_local! {
    static EMBEDDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn is_embedded() -> bool {
    EMBEDDED.with(|value| value.get())
}

/// Select view embedding before starting the application (main thread only).
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_set_embedded() {
    EMBEDDED.with(|value| value.set(true));
}

/// Borrow the GPUI controller for UIKit child-controller containment.
/// The application must remain alive while the host uses this controller.
/// Null for a pointer that is no window still open.
///
/// # Safety
/// Call on the main thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gpui_ios_view_controller(window: *mut c_void) -> *mut c_void {
    window_rc(window).map_or(std::ptr::null_mut(), |w| w.view_controller_ptr().cast())
}

/// Forward host layout changes after assigning the embedded view's bounds
/// (or putting it in a window: the window's scene takes its title then).
///
/// # Safety
/// Call on the main thread. Do not call re-entrantly from a GPUI update.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gpui_ios_layout_view(window: *mut c_void) {
    if let Some(window) = window_rc(window) {
        window.apply_scene_title();
        window.handle_layout_change();
    }
}

/// The text input count a window last rendered for (see
/// `crate::TEXT_INPUT_GENERATION`).
pub(crate) fn text_input_generation() -> u64 {
    crate::TEXT_INPUT_GENERATION.load(Ordering::Acquire)
}
