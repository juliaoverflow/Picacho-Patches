//! iOS Window implementation using UIWindow and UIViewController.
//!
//! iOS windows are fundamentally different from desktop windows:
//! - Always fullscreen (or split-screen on iPad)
//! - No title bar or window chrome
//! - Touch-based input
//! - Safe area insets for notch/home indicator
//!
//! The window is backed by a UIWindow containing a UIViewController
//! whose view hosts a CAMetalLayer. Rendering is performed by
//! `gpui_wgpu::WgpuRenderer` which drives wgpu over the Metal backend.

use super::events::*;
use super::IosDisplay;
use crate::fling_guard::FlingGuard;
use crate::frame_demand::FrameDemand;

use gpui::{
    point, px, size, AnyWindowHandle, AtlasKey, AtlasTextureId, AtlasTextureKind, AtlasTile,
    Bounds, Capslock, DevicePixels, DispatchEventResult, Edges, GpuSpecs, Modifiers, Pixels,
    PlatformAtlas, PlatformDisplay, PlatformInput, PlatformInputHandler, PlatformWindow, Point,
    PromptButton, PromptLevel, RequestFrameOptions, Scene, Size, TextInputStateChange, TileId,
    WindowAppearance, WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowInsets,
    WindowParams, WindowVisibility,
};
use gpui_wgpu::{wgpu, GpuContext, WgpuContext, WgpuRenderer, WgpuSurfaceConfig};
use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{class, msg_send, sel};

use super::cg_types::ObjcCGRect;
use parking_lot::Mutex;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, UiKitDisplayHandle, UiKitWindowHandle};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::c_void,
    ptr::{self, NonNull},
    rc::Rc,
    sync::Arc,
};

/// Lightweight window handle for wgpu surface creation.
/// Stores the raw UIView pointer needed by wgpu to create a Metal surface.
/// Implements the traits required by `WgpuRenderer::new`.
#[derive(Debug, Clone, Copy)]
struct RawIosWindow {
    view: *mut c_void,
}

unsafe impl Send for RawIosWindow {}
unsafe impl Sync for RawIosWindow {}

impl HasWindowHandle for RawIosWindow {
    fn window_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError>
    {
        let view = NonNull::new(self.view).ok_or(raw_window_handle::HandleError::Unavailable)?;
        let handle = UiKitWindowHandle::new(view);
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(handle.into()) })
    }
}

impl HasDisplayHandle for RawIosWindow {
    fn display_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError>
    {
        let handle = UiKitDisplayHandle::new();
        Ok(unsafe { raw_window_handle::DisplayHandle::borrow_raw(handle.into()) })
    }
}

/// UIKit's display handle, which carries nothing: what the Metal wgpu
/// instance is made with (no window of its own, which it would outlive).
#[derive(Debug, Clone, Copy)]
struct UiKitDisplay;

impl HasDisplayHandle for UiKitDisplay {
    fn display_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError>
    {
        let handle = UiKitDisplayHandle::new();
        Ok(unsafe { raw_window_handle::DisplayHandle::borrow_raw(handle.into()) })
    }
}

/// A renderer for `raw_window`'s view. Every window shares one GPU
/// context (device, queue, pipelines), made with the first window:
/// `gpui_wgpu::WgpuContext::instance()` enables only Vulkan and GL, so the
/// first window makes a Metal instance and a surface for its view, and the
/// context from them; later windows' renderers make their surfaces from
/// that context's instance.
fn create_renderer(
    raw_window: RawIosWindow,
    config: WgpuSurfaceConfig,
) -> anyhow::Result<WgpuRenderer> {
    let shared = GPU_CONTEXT.with(|c| c.borrow().clone());
    if let Some(context) = shared.filter(|c| c.borrow().is_some()) {
        return WgpuRenderer::new(context, &raw_window, config, None);
    }
    let metal_instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        flags: wgpu::InstanceFlags::default(),
        backend_options: wgpu::BackendOptions::default(),
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
        // Surfaces made without a raw display handle use the instance's.
        display: Some(Box::new(UiKitDisplay)),
    });
    // A surface for adapter selection, which needs one to test against.
    let window_handle = raw_window
        .window_handle()
        .map_err(|e| anyhow::anyhow!("iOS window handle unavailable: {e}"))?;
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: None,
        raw_window_handle: window_handle.as_raw(),
    };
    // Safety: the view outlives the surface, which is dropped below.
    let surface = unsafe { metal_instance.create_surface_unsafe(target) }
        .map_err(|e| anyhow::anyhow!("Failed to create the iOS wgpu Metal surface: {e}"))?;
    let context = WgpuContext::new(metal_instance, &surface, &config, None)?;
    // The renderer makes its own, from the context's instance.
    drop(surface);
    let gpu_context: GpuContext = Rc::new(RefCell::new(Some(context)));
    let renderer = WgpuRenderer::new(gpu_context.clone(), &raw_window, config, None)?;
    GPU_CONTEXT.with(|c| *c.borrow_mut() = Some(gpu_context));
    Ok(renderer)
}

static METAL_VIEW_CLASS_REGISTERED: std::sync::Once = std::sync::Once::new();
static VC_CLASS_REGISTERED: std::sync::Once = std::sync::Once::new();
static TEXT_INPUT_VIEW_CLASS_REGISTERED: std::sync::Once = std::sync::Once::new();

/// Global storage for the current status bar style.
/// 0 = default (dark content), 1 = light content.
/// Accessed from the main thread only.
static STATUS_BAR_STYLE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Register a custom UIViewController subclass that allows overriding
/// `preferredStatusBarStyle` at runtime.
fn register_view_controller_class() -> &'static AnyClass {
    VC_CLASS_REGISTERED.call_once(|| {
        let superclass = class!(UIViewController);
        let mut decl = ClassBuilder::new(c"GPUIViewController", superclass).unwrap();

        // Override preferredStatusBarStyle
        extern "C" fn preferred_status_bar_style(_this: *mut AnyObject, _sel: Sel) -> isize {
            let style = STATUS_BAR_STYLE.load(std::sync::atomic::Ordering::Relaxed);
            if style == 1 {
                1 // UIStatusBarStyleLightContent
            } else {
                3 // UIStatusBarStyleDarkContent (iOS 13+)
            }
        }

        // Override viewDidLayoutSubviews — called by UIKit on rotation,
        // split-screen changes, and any other layout pass.
        extern "C" fn view_did_layout_subviews(this: *mut AnyObject, _sel: Sel) {
            // Call super
            unsafe {
                let superclass = class!(UIViewController);
                let _: () = msg_send![super(this, superclass), viewDidLayoutSubviews];
            }

            // Only this controller's window: each window has its own (an
            // iPad shows several, each sized by its scene).
            unsafe {
                let view: *mut AnyObject = msg_send![this, view];
                if let Some(window) = window_of_view(view) {
                    window.handle_layout_change();
                }
            }
        }

        unsafe {
            decl.add_method(
                sel!(preferredStatusBarStyle),
                preferred_status_bar_style as extern "C" fn(*mut AnyObject, Sel) -> isize,
            );
            decl.add_method(
                sel!(viewDidLayoutSubviews),
                view_did_layout_subviews as extern "C" fn(*mut AnyObject, Sel),
            );
        }

        decl.register();
    });

    class!(GPUIViewController)
}

/// Set the iOS status bar content style (light or dark text/icons).
///
/// This updates the stored style and asks the root view controller
/// to re-query `preferredStatusBarStyle`.
pub fn set_status_bar_style(style: crate::StatusBarContentStyle) {
    use crate::StatusBarContentStyle;

    let value = match style {
        StatusBarContentStyle::Light => 1,
        StatusBarContentStyle::Dark => 0,
    };
    STATUS_BAR_STYLE.store(value, std::sync::atomic::Ordering::Relaxed);

    // Ask UIKit to re-query the status bar style, in every window: the
    // style is the app's (its theme), whichever scene shows it.
    super::ffi::for_each_window(|window| {
        let vc = window.view_controller;
        if !vc.is_null() {
            unsafe {
                let _: () = msg_send![vc, setNeedsStatusBarAppearanceUpdate];
            }
        }
    });
}

/// Register a custom UIView subclass that uses CAMetalLayer as its backing layer.
/// This is required for Metal rendering on iOS.
fn register_metal_view_class() -> &'static AnyClass {
    METAL_VIEW_CLASS_REGISTERED.call_once(|| {
        let superclass = class!(UIView);
        let mut decl = ClassBuilder::new(c"GPUIMetalView", superclass).unwrap();

        // Add ivar to store window pointer for touch handling
        decl.add_ivar::<*mut std::ffi::c_void>(c"gpui_window_ptr");

        // Override layerClass to return CAMetalLayer
        extern "C" fn layer_class(_self: *const AnyClass, _sel: Sel) -> *const AnyClass {
            class!(CAMetalLayer) as *const AnyClass
        }

        // Touch handling methods
        extern "C" fn touches_began(
            this: *mut AnyObject,
            _sel: Sel,
            touches: *mut AnyObject,
            event: *mut AnyObject,
        ) {
            handle_touches(this, touches, event);
        }

        extern "C" fn touches_moved(
            this: *mut AnyObject,
            _sel: Sel,
            touches: *mut AnyObject,
            event: *mut AnyObject,
        ) {
            handle_touches(this, touches, event);
        }

        extern "C" fn touches_ended(
            this: *mut AnyObject,
            _sel: Sel,
            touches: *mut AnyObject,
            event: *mut AnyObject,
        ) {
            handle_touches(this, touches, event);
        }

        extern "C" fn touches_cancelled(
            this: *mut AnyObject,
            _sel: Sel,
            touches: *mut AnyObject,
            event: *mut AnyObject,
        ) {
            handle_touches(this, touches, event);
        }

        unsafe {
            // Add class method for layerClass
            decl.add_class_method(
                sel!(layerClass),
                layer_class as extern "C" fn(*const AnyClass, Sel) -> *const AnyClass,
            );

            // Add touch handling instance methods
            decl.add_method(
                sel!(touchesBegan:withEvent:),
                touches_began as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            );
            decl.add_method(
                sel!(touchesMoved:withEvent:),
                touches_moved as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            );
            decl.add_method(
                sel!(touchesEnded:withEvent:),
                touches_ended as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            );
            decl.add_method(
                sel!(touchesCancelled:withEvent:),
                touches_cancelled
                    as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            );
            unsafe extern "C" fn pinch(
                this: *mut AnyObject,
                _sel: Sel,
                recognizer: *mut AnyObject,
            ) {
                let Some(window) = window_of_view(this) else {
                    return;
                };
                if window.is_closed() {
                    return;
                }
                let state: isize = msg_send![recognizer, state];
                let phase = match state {
                    1 => gpui::TouchPhase::Started,
                    2 => gpui::TouchPhase::Moved,
                    3 => gpui::TouchPhase::Ended,
                    4 | 5 => gpui::TouchPhase::Cancelled,
                    _ => return,
                };
                let center: super::cg_types::ObjcCGPoint =
                    msg_send![recognizer, locationInView: this];
                let scale: f64 = msg_send![recognizer, scale];
                let Some(delta) = step_pinch_delta(&window.last_pinch_scale, phase, scale as f32)
                else {
                    return;
                };
                window.dispatch_input(PlatformInput::Pinch(gpui::PinchEvent {
                    position: point(px(center.x as f32), px(center.y as f32)),
                    delta,
                    modifiers: window.modifiers.get(),
                    phase,
                }));
            }
            decl.add_method(
                sel!(gpuiPinch:),
                pinch as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
            );
        }

        decl.register();
    });

    class!(GPUIMetalView)
}

/// UITextView supplies UIKit's complete UITextInput implementation, including
/// marked text, tokenizer and UTF-16 positions required by Chinese/Japanese IMEs.
/// Its small private document holds only the current composition; committed text
/// is forwarded to GPUI and then removed from the native scratch buffer.
fn register_text_input_view_class() -> &'static AnyClass {
    TEXT_INPUT_VIEW_CLASS_REGISTERED.call_once(|| {
        let mut decl = ClassBuilder::new(c"GPUITextInputView", class!(UITextView)).unwrap();
        decl.add_ivar::<*mut std::ffi::c_void>(c"gpui_window_ptr");
        decl.add_ivar::<usize>(c"gpui_edit_depth");
        decl.add_ivar::<Bool>(c"gpui_marked_text");

        #[allow(deprecated)]
        unsafe fn begin_edit(this: *mut AnyObject) {
            *(*this).get_mut_ivar::<usize>("gpui_edit_depth") += 1;
        }

        #[allow(deprecated)]
        unsafe fn end_edit(this: *mut AnyObject) {
            let depth = (*this).get_mut_ivar::<usize>("gpui_edit_depth");
            *depth -= 1;
            if *depth != 0 {
                return;
            }

            // GPUI updates may synchronously cause UIKit callbacks. Keep those
            // nested native edits from borrowing the input handler a second time.
            struct ForwardingGuard(*mut AnyObject);
            impl Drop for ForwardingGuard {
                fn drop(&mut self) {
                    #[allow(deprecated)]
                    unsafe {
                        *(*self.0).get_mut_ivar::<usize>("gpui_edit_depth") -= 1;
                    }
                }
            }
            begin_edit(this);
            let _forwarding = ForwardingGuard(this);

            // Held through the edit: what it sends GPUI may close the window.
            let Some(window) = window_of_view(this) else {
                return;
            };
            if window.is_closed() {
                return;
            }
            let marked: *mut AnyObject = msg_send![this, markedTextRange];
            let text: *mut AnyObject = msg_send![this, text];
            let utf8: *const i8 = msg_send![text, UTF8String];
            let text_string = if utf8.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(utf8)
                    .to_string_lossy()
                    .into_owned()
            };
            let was_marked = (*this).get_ivar::<Bool>("gpui_marked_text").as_bool();
            let is_marked = !marked.is_null();
            *(*this).get_mut_ivar::<Bool>("gpui_marked_text") = Bool::new(is_marked);

            if is_marked {
                let selected: super::text_input::ObjcNSRange = msg_send![this, selectedRange];
                if let Some(handler) = window.input_handler.borrow_mut().as_mut() {
                    handler.replace_and_mark_text_in_range(
                        None,
                        &text_string,
                        Some(selected.location..selected.location + selected.length),
                    );
                }
                // Legacy string callbacks receive only committed text. Sending
                // each pinyin update would otherwise append duplicate syllables.
            } else if was_marked || !text_string.is_empty() {
                // Clear before forwarding: GPUI callbacks can change focus.
                begin_edit(this);
                let empty: *mut AnyObject = msg_send![class!(NSString), new];
                let _: () = msg_send![this, setText: empty];
                let _: () = msg_send![empty, release];
                *(*this).get_mut_ivar::<usize>("gpui_edit_depth") -= 1;

                if was_marked {
                    if let Some(handler) = window.input_handler.borrow_mut().as_mut() {
                        handler.replace_text_in_range(None, &text_string);
                        handler.unmark_text();
                        return;
                    }
                }
                // Keep NSString alive across clearing the native document.
                let bytes = text_string.as_bytes();
                let committed: *mut AnyObject = msg_send![class!(NSString), alloc];
                let committed: *mut AnyObject = msg_send![committed,
                    initWithBytes: bytes.as_ptr().cast::<c_void>(), length: bytes.len(), encoding: 4_usize];
                window.handle_text_input(committed);
                let _: () = msg_send![committed, release];
            }
        }

        unsafe extern "C" fn has_text(_this: *mut AnyObject, _sel: Sel) -> Bool {
            // The GPUI document can contain text even when this scratchpad is empty.
            Bool::YES
        }

        unsafe extern "C" fn insert_text(this: *mut AnyObject, _sel: Sel, text: *mut AnyObject) {
            begin_edit(this);
            let _: () = msg_send![super(this, class!(UITextView)), insertText: text];
            end_edit(this);
        }

        unsafe extern "C" fn set_marked_text(
            this: *mut AnyObject,
            _sel: Sel,
            text: *mut AnyObject,
            selected: super::text_input::ObjcNSRange,
        ) {
            begin_edit(this);
            let _: () = msg_send![super(this, class!(UITextView)),
                setMarkedText: text, selectedRange: selected];
            end_edit(this);
        }

        unsafe extern "C" fn unmark_text(this: *mut AnyObject, _sel: Sel) {
            begin_edit(this);
            let _: () = msg_send![super(this, class!(UITextView)), unmarkText];
            end_edit(this);
        }

        // UIKit's attributed composition entry point does not call the plain
        // setMarkedText override. Modern IMEs can update exclusively through it.
        unsafe extern "C" fn set_attributed_marked_text(
            this: *mut AnyObject,
            _sel: Sel,
            text: *mut AnyObject,
            selected: super::text_input::ObjcNSRange,
        ) {
            begin_edit(this);
            let _: () = msg_send![super(this, class!(UITextView)),
                setAttributedMarkedText: text, selectedRange: selected];
            end_edit(this);
        }

        #[allow(deprecated)]
        unsafe extern "C" fn reset_composition(this: *mut AnyObject, _sel: Sel) {
            // Focus may already belong to another GPUI input by the time the
            // keyboard is hidden. Never forward this cleanup to that handler.
            begin_edit(this);
            let _: () = msg_send![super(this, class!(UITextView)), unmarkText];
            let empty: *mut AnyObject = msg_send![class!(NSString), new];
            let _: () = msg_send![this, setText: empty];
            let _: () = msg_send![empty, release];
            *(*this).get_mut_ivar::<Bool>("gpui_marked_text") = Bool::NO;
            *(*this).get_mut_ivar::<usize>("gpui_edit_depth") -= 1;
        }

        unsafe extern "C" fn replace_range(
            this: *mut AnyObject,
            _sel: Sel,
            range: *mut AnyObject,
            text: *mut AnyObject,
        ) {
            begin_edit(this);
            let _: () =
                msg_send![super(this, class!(UITextView)), replaceRange: range, withText: text];
            end_edit(this);
        }

        // Holding the software keyboard's Backspace runs a UIKit timer
        // (-[_UIKeyboardStateManager handleAutoDeleteWithExecutionContext:])
        // that asks the first responder `_selectionAtDocumentStart` before every
        // repeat and stops the moment the answer is YES. UITextView answers for
        // the scratch document, which is empty between compositions, so a held
        // key deleted exactly one character. Answer for the GPUI document while
        // the scratch document has nothing UIKit could delete natively.
        #[allow(deprecated)]
        unsafe extern "C" fn selection_at_document_start(this: *mut AnyObject, _sel: Sel) -> Bool {
            let text: *mut AnyObject = msg_send![this, text];
            let length: usize = msg_send![text, length];
            let native = length != 0 || (*this).get_ivar::<Bool>("gpui_marked_text").as_bool();
            let gpui = if native {
                None
            } else {
                window_of_view(this).and_then(|w| w.selection_at_document_start())
            };
            if let Some(at_start) = gpui {
                return Bool::new(at_start);
            }
            // UIKit only asks because UIResponder implements it; should that
            // ever change, an empty scratch document is the closest answer.
            if class!(UITextView).responds_to(sel!(_selectionAtDocumentStart)) {
                msg_send![super(this, class!(UITextView)), _selectionAtDocumentStart]
            } else {
                Bool::new(length == 0)
            }
        }

        #[allow(deprecated)]
        unsafe extern "C" fn delete_backward(this: *mut AnyObject, _sel: Sel) {
            let text: *mut AnyObject = msg_send![this, text];
            let length: usize = msg_send![text, length];
            let depth = *(*this).get_ivar::<usize>("gpui_edit_depth");
            if length == 0 && depth == 0 && !(*this).get_ivar::<Bool>("gpui_marked_text").as_bool()
            {
                if let Some(window) = window_of_view(this) {
                    window.handle_delete_backward();
                }
                return;
            }
            begin_edit(this);
            let _: () = msg_send![super(this, class!(UITextView)), deleteBackward];
            end_edit(this);
        }

        unsafe {
            decl.add_method(
                sel!(hasText),
                has_text as unsafe extern "C" fn(*mut AnyObject, Sel) -> Bool,
            );
            decl.add_method(
                sel!(insertText:),
                insert_text as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
            );
            decl.add_method(
                sel!(setMarkedText:selectedRange:),
                set_marked_text
                    as unsafe extern "C" fn(
                        *mut AnyObject,
                        Sel,
                        *mut AnyObject,
                        super::text_input::ObjcNSRange,
                    ),
            );
            decl.add_method(
                sel!(unmarkText),
                unmark_text as unsafe extern "C" fn(*mut AnyObject, Sel),
            );
            decl.add_method(
                sel!(setAttributedMarkedText:selectedRange:),
                set_attributed_marked_text
                    as unsafe extern "C" fn(
                        *mut AnyObject,
                        Sel,
                        *mut AnyObject,
                        super::text_input::ObjcNSRange,
                    ),
            );
            decl.add_method(
                sel!(gpuiResetComposition),
                reset_composition as unsafe extern "C" fn(*mut AnyObject, Sel),
            );
            decl.add_method(
                sel!(replaceRange:withText:),
                replace_range
                    as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            );
            decl.add_method(
                sel!(deleteBackward),
                delete_backward as unsafe extern "C" fn(*mut AnyObject, Sel),
            );
            decl.add_method(
                sel!(_selectionAtDocumentStart),
                selection_at_document_start as unsafe extern "C" fn(*mut AnyObject, Sel) -> Bool,
            );
        }
        decl.register();
    });
    class!(GPUITextInputView)
}

/// Handle touch events from the GPUIMetalView
fn handle_touches(view: *mut AnyObject, touches: *mut AnyObject, event: *mut AnyObject) {
    unsafe {
        // Held through every touch: one may close the window (its close
        // button), which GPUI then destroys while this still runs.
        let Some(window) = window_of_view(view) else {
            log::warn!("GPUI iOS: Touch event but no window pointer set");
            return;
        };

        // Get all touches from the set
        let all_touches: *mut AnyObject = msg_send![touches, allObjects];
        let count: usize = msg_send![all_touches, count];

        for i in 0..count {
            let touch: *mut AnyObject = msg_send![all_touches, objectAtIndex: i];
            window.handle_touch(touch, event);
        }
    }
}

/// The window a GPUI view (the Metal view or its text input view) belongs
/// to, if it is still open, held for as long as the caller keeps it.
///
/// # Safety
/// Main thread only; `view` is null or a live object.
unsafe fn window_of_view(view: *mut AnyObject) -> Option<Rc<IosWindow>> {
    if view.is_null() {
        return None;
    }
    let object = unsafe { &*view };
    // Only GPUI's own views carry the pointer; anything else has none.
    let ivar = object.class().instance_variable(c"gpui_window_ptr")?;
    let ptr: *mut c_void = unsafe { *ivar.load::<*mut c_void>(object) };
    super::ffi::window_rc(ptr)
}

/// Sets (or, with null, clears) the window pointer a GPUI view carries.
///
/// # Safety
/// Main thread only; `view` is null or a live GPUI view.
unsafe fn set_window_of_view(view: *mut AnyObject, window: *const IosWindow) {
    if view.is_null() {
        return;
    }
    let object = unsafe { &mut *view };
    if let Some(ivar) = object.class().instance_variable(c"gpui_window_ptr") {
        unsafe { *ivar.load_mut::<*mut c_void>(object) = window as *mut c_void };
    }
}

/// Puts a callback taken out for a call back, unless one was set meanwhile.
fn restore<T: ?Sized>(slot: &RefCell<Option<Box<T>>>, callback: Box<T>) {
    if let Ok(mut slot) = slot.try_borrow_mut() {
        if slot.is_none() {
            *slot = Some(callback);
        }
    }
}

/// UIEdgeInsets { top, left, bottom, right }.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct UIEdgeInsets {
    top: f64,
    left: f64,
    bottom: f64,
    right: f64,
}

unsafe impl Encode for UIEdgeInsets {
    const ENCODING: Encoding = Encoding::Struct(
        "UIEdgeInsets",
        &[
            Encoding::Double,
            Encoding::Double,
            Encoding::Double,
            Encoding::Double,
        ],
    );
}

unsafe impl RefEncode for UIEdgeInsets {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

/// `view`'s safe area insets, `(top, bottom, left, right)` in points.
///
/// # Safety
/// Main thread only; `view` is a live UIView.
unsafe fn view_safe_area(view: *mut AnyObject) -> (f32, f32, f32, f32) {
    let insets: UIEdgeInsets = unsafe { msg_send![view, safeAreaInsets] };
    let clean = |v: f64| {
        if v.is_finite() {
            v.max(0.0) as f32
        } else {
            0.0
        }
    };
    (
        clean(insets.top),
        clean(insets.bottom),
        clean(insets.left),
        clean(insets.right),
    )
}

/// The software keyboard as UIKit last said it would be.
#[derive(Clone, Copy)]
struct KeyboardFrame {
    /// Its end frame, in its screen's coordinates.
    frame: ObjcCGRect,
    /// The screen it is on (the notification's object, when it is one):
    /// only compared, never followed.
    screen: *mut AnyObject,
}

impl KeyboardFrame {
    /// How far the keyboard covers `view` from its bottom edge, in points: 0
    /// when it is on another screen, beside the view, or floating (not
    /// docked to the bottom of the view).
    ///
    /// # Safety
    /// Main thread only; `view` is a live UIView.
    unsafe fn overlap_in(&self, view: *mut AnyObject) -> f32 {
        unsafe {
            let host: *mut AnyObject = msg_send![view, window];
            if host.is_null() {
                return 0.0;
            }
            let screen: *mut AnyObject = msg_send![host, screen];
            if screen.is_null() || (!self.screen.is_null() && self.screen != screen) {
                return 0.0;
            }
            // In Stage Manager a window is anywhere on the screen: the
            // frame is converted from the screen's space to the view's.
            let space: *mut AnyObject = msg_send![screen, coordinateSpace];
            let frame: ObjcCGRect =
                msg_send![view, convertRect: self.frame, fromCoordinateSpace: space];
            let bounds: ObjcCGRect = msg_send![view, bounds];
            let left = frame.x.max(bounds.x);
            let right = (frame.x + frame.width).min(bounds.x + bounds.width);
            let top = frame.y.max(bounds.y);
            let bottom = (frame.y + frame.height).min(bounds.y + bounds.height);
            if !(right > left && bottom > top) {
                return 0.0;
            }
            // Docked: it reaches the view's bottom edge.
            if (bounds.y + bounds.height) - bottom > 1.0 {
                return 0.0;
            }
            let overlap = bottom - top;
            if overlap.is_finite() {
                overlap.clamp(0.0, bounds.height.max(0.0)) as f32
            } else {
                0.0
            }
        }
    }
}

thread_local! {
    /// The software keyboard, while it is up (or on its way up).
    static KEYBOARD: Cell<Option<KeyboardFrame>> = const { Cell::new(None) };
}

static KEYBOARD_OBSERVERS: std::sync::Once = std::sync::Once::new();

/// Watches the software keyboard once for the process: each window works
/// out how much of it the keyboard covers (`IosWindow::update_insets`),
/// as windows are anywhere on the screen in Stage Manager, or on another
/// screen.
fn ensure_keyboard_observers() {
    KEYBOARD_OBSERVERS.call_once(|| unsafe {
        let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
        let change = block2::RcBlock::new(move |notification: *mut AnyObject| {
            if notification.is_null() {
                return;
            }
            let info: *mut AnyObject = msg_send![notification, userInfo];
            if info.is_null() {
                return;
            }
            let key = crate::ios::util::nsstring("UIKeyboardFrameEndUserInfoKey");
            let value: *mut AnyObject = msg_send![info, objectForKey: key];
            if value.is_null() {
                return;
            }
            let frame: ObjcCGRect = msg_send![value, CGRectValue];
            let object: *mut AnyObject = msg_send![notification, object];
            let is_screen = !object.is_null() && {
                let screen_class = class!(UIScreen);
                let is: Bool = msg_send![object, isKindOfClass: screen_class];
                is.as_bool()
            };
            KEYBOARD.with(|k| {
                k.set(Some(KeyboardFrame {
                    frame,
                    screen: if is_screen { object } else { ptr::null_mut() },
                }))
            });
            keyboard_moved();
        });
        let hide = block2::RcBlock::new(move |_notification: *mut AnyObject| {
            KEYBOARD.with(|k| k.set(None));
            keyboard_moved();
        });
        let names = [
            ("UIKeyboardWillShowNotification", &change),
            ("UIKeyboardWillChangeFrameNotification", &change),
            ("UIKeyboardWillHideNotification", &hide),
        ];
        for (name, block) in names {
            let name = crate::ios::util::nsstring(name);
            let _: *mut AnyObject = msg_send![center,
                addObserverForName: name,
                object: ptr::null::<AnyObject>(),
                queue: ptr::null::<AnyObject>(),
                usingBlock: &**block
            ];
        }
        // Observing for the app's lifetime.
        std::mem::forget(change);
        std::mem::forget(hide);
    });
}

/// The keyboard moved: every window lays its insets out again, and the
/// legacy keyboard height follows the window input goes to.
fn keyboard_moved() {
    super::ffi::for_each_window(|window| window.update_insets());
    let height = super::ffi::focused_window().map_or(0.0, |w| w.keyboard_overlap.get());
    crate::set_keyboard_height(height);
}

/// The most characters of a window's title its scene shows.
const MAX_SCENE_TITLE: usize = 256;

/// Window ids handed out (see [`IosWindow::id`]); 0 is never one.
static NEXT_WINDOW_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

thread_local! {
    /// Bumped each time a window becomes active, so the one active last
    /// is known (see `ffi::focused_window`).
    static ACTIVATION_SERIAL: Cell<u64> = const { Cell::new(0) };
    /// The GPU context every window renders with: one Metal device for
    /// the process, however many scenes show windows.
    static GPU_CONTEXT: RefCell<Option<GpuContext>> = const { RefCell::new(None) };
}

/// What GPUI owns of an iOS window. The window itself is shared
/// (`Rc<IosWindow>`) with whatever is running in it: GPUI drops this at
/// the end of the update that closed the window, which may be a callback
/// the window is still running (a touch on a close button). The native
/// window goes away here; the rest once that call has returned.
pub(crate) struct IosPlatformWindow(pub(crate) Rc<IosWindow>);

impl std::ops::Deref for IosPlatformWindow {
    type Target = IosWindow;
    fn deref(&self) -> &IosWindow {
        &self.0
    }
}

impl Drop for IosPlatformWindow {
    fn drop(&mut self) {
        self.0.close_natively();
    }
}

/// iOS Window backed by UIWindow + UIViewController.

#[allow(clippy::type_complexity)]
pub(crate) struct IosWindow {
    /// Never reused while the process runs (see [`IosWindow::id`]).
    id: u64,
    /// The GPUI window this is.
    handle: AnyWindowHandle,
    /// The title, which the scene showing the window takes (App Exposé,
    /// Stage Manager).
    title: RefCell<String>,
    /// The smallest size the window wants, which its scene is held to.
    min_size: Option<Size<Pixels>>,
    /// The window's scene is on screen (foreground).
    visible: Cell<bool>,
    /// The window is the one in front (its scene active, its UIWindow key).
    active: Cell<bool>,
    /// `ACTIVATION_SERIAL` when the window last became active.
    activation_serial: Cell<u64>,
    /// GPUI has let the window go (`IosPlatformWindow` dropped).
    closed: Cell<bool>,
    /// The safe area, `(top, bottom, left, right)` in points, as last laid out.
    safe_area: Cell<(f32, f32, f32, f32)>,
    /// How much of the window the docked software keyboard covers, from
    /// the bottom, in points.
    keyboard_overlap: Cell<f32>,
    /// The next frame renders even if no view changed: the safe area or
    /// keyboard moved, or text arrived (see `text_generation`).
    force_render: Cell<bool>,
    /// `TEXT_INPUT_GENERATION` as of this window's last frame.
    text_generation: Cell<u64>,
    /// GPUI's text focus raises and lowers the software keyboard (see
    /// [`IosWindow::set_automatic_keyboard`]).
    automatic_keyboard: Cell<bool>,
    /// The UIWindow object
    window: *mut AnyObject,
    /// The UIViewController
    view_controller: *mut AnyObject,
    /// The Metal-backed UIView
    view: *mut AnyObject,
    /// The hidden text input view for keyboard input
    text_input_view: *mut AnyObject,
    /// Current bounds in pixels
    bounds: Cell<Bounds<Pixels>>,
    /// Scale factor
    scale_factor: Cell<f32>,
    /// Input handler for text input
    input_handler: RefCell<Option<PlatformInputHandler>>,
    /// Callback for frame requests
    /// Note: pub(super) to allow ffi.rs to access this for the display link callback
    pub(super) request_frame_callback: RefCell<Option<Box<dyn FnMut(RequestFrameOptions)>>>,
    /// Whether GPUI wants a frame; see [`FrameDemand`].
    pub(super) frame_demand: Rc<FrameDemand>,
    /// Callback for input events
    input_callback: RefCell<Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>>,
    /// Callback for active status changes
    active_status_callback: RefCell<Option<Box<dyn FnMut(bool)>>>,
    visibility_callback: RefCell<Option<Box<dyn FnMut(WindowVisibility)>>>,
    /// Callback for hover status changes (not really applicable on iOS)
    hover_status_callback: RefCell<Option<Box<dyn FnMut(bool)>>>,
    /// Callback for resize events
    resize_callback: RefCell<Option<Box<dyn FnMut(Size<Pixels>, f32)>>>,
    /// Callback for move events (not applicable on iOS)
    moved_callback: RefCell<Option<Box<dyn FnMut()>>>,
    /// Callback for should close
    should_close_callback: RefCell<Option<Box<dyn FnMut() -> bool>>>,
    /// Callback for hit test
    hit_test_callback: RefCell<Option<Box<dyn FnMut() -> Option<WindowControlArea>>>>,
    /// Callback for close
    close_callback: RefCell<Option<Box<dyn FnOnce()>>>,
    /// Callback for appearance changes
    appearance_changed_callback: RefCell<Option<Box<dyn FnMut()>>>,
    /// Current mouse position (from touch)
    mouse_position: Cell<Point<Pixels>>,
    /// Current modifiers
    modifiers: Cell<Modifiers>,
    /// Stable, non-reused GPUI IDs for UIKit's live touch objects.
    active_touches: RefCell<HashMap<usize, gpui::TouchId>>,
    next_touch_id: Cell<u64>,
    fling_guard: RefCell<FlingGuard>,
    last_pinch_scale: Cell<Option<f32>>,
    /// The wgpu renderer (Metal backend on iOS).
    /// Wrapped in a `Mutex<Option<…>>` so that `draw()` (called from the
    /// `request_frame` callback) can acquire a mutable reference without
    /// conflicting with the outer `&self` borrow.
    renderer: Mutex<Option<WgpuRenderer>>,
}

// Required for raw_window_handle
unsafe impl Send for IosWindow {}
unsafe impl Sync for IosWindow {}

impl Drop for IosWindow {
    fn drop(&mut self) {
        // Normally done as GPUI let the window go; done here otherwise.
        self.close_natively();
        // The surface draws into the view's layer: it goes first.
        drop(self.renderer.lock().take());
        unsafe {
            if !self.text_input_view.is_null() {
                let _: () = msg_send![self.text_input_view, removeFromSuperview];
                let _: () = msg_send![self.text_input_view, release];
            }
            if !self.view.is_null() {
                let _: () = msg_send![self.view, release];
            }
            if !self.view_controller.is_null() {
                let _: () = msg_send![self.view_controller, release];
            }
            if !self.window.is_null() {
                let _: () = msg_send![self.window, setHidden: true];
                let _: () = msg_send![self.window, release];
            }
        }
    }
}

impl IosWindow {
    pub fn new(handle: AnyWindowHandle, params: WindowParams) -> anyhow::Result<Self> {
        // The keyboard's frame, for every window (once for the process).
        ensure_keyboard_observers();
        let title = params
            .titlebar
            .as_ref()
            .and_then(|t| t.title.as_ref())
            .map(|t| t.to_string())
            .unwrap_or_default();
        // Created on the main screen; laid out again for its scene's screen
        // once a scene shows it (`handle_layout_change`).
        let screen = IosDisplay::main();
        let screen_bounds = screen.bounds();
        let scale_factor = screen.scale();

        unsafe {
            // Create UIWindow
            let screen_obj: *mut AnyObject = msg_send![class!(UIScreen), mainScreen];
            let screen_bounds_cg: ObjcCGRect = msg_send![screen_obj, bounds];
            let window: *mut AnyObject = if super::ffi::is_embedded() {
                ptr::null_mut()
            } else {
                let window: *mut AnyObject = msg_send![class!(UIWindow), alloc];
                msg_send![window, initWithFrame: screen_bounds_cg]
            };

            // Create our custom UIViewController subclass that supports
            // dynamic `preferredStatusBarStyle` overrides.
            let vc_class = register_view_controller_class();
            let view_controller: *mut AnyObject = msg_send![vc_class, alloc];
            let view_controller: *mut AnyObject = msg_send![view_controller, init];

            // Create our custom Metal view using the registered class
            let metal_view_class = register_metal_view_class();
            let view: *mut AnyObject = msg_send![metal_view_class, alloc];
            let view: *mut AnyObject = msg_send![view, initWithFrame: screen_bounds_cg];

            // Configure the Metal layer — wgpu will use it for rendering but
            // we still need to set contentsScale so the drawable size is correct.
            let layer: *mut AnyObject = msg_send![view, layer];
            let scale: core_graphics::base::CGFloat = msg_send![screen_obj, scale];
            let _: () = msg_send![layer, setContentsScale: scale];
            // UIKit animates the view's bounds (keyboard layout guide, split
            // view, rotation) while `viewDidLayoutSubviews` reports only the
            // final size, so the drawable is already rendered at the final
            // size while Core Animation is still interpolating the presented
            // bounds. With the default `resize` gravity that stretches the
            // last drawable to every intermediate size — text and controls
            // visibly deform for the length of the animation. Pinning the
            // contents to the top-left keeps them at their true scale; the
            // band the animation has not reached yet stays blank (behind the
            // keyboard) instead. Core Animation's gravity names use its own
            // y-up coordinate space, so the visual top-left of a UIKit view is
            // `kCAGravityBottomLeft`.
            let visual_top_left = crate::ios::util::nsstring("bottomLeft");
            let _: () = msg_send![layer, setContentsGravity: visual_top_left];

            // Auto-resize the Metal view when the parent view changes size
            // (e.g. rotation). UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight
            let _: () = msg_send![view, setAutoresizingMask: 18_usize]; // 0x02 | 0x10

            // Enable user interaction on the Metal view for touch handling
            let _: () = msg_send![view, setUserInteractionEnabled: true];
            let _: () = msg_send![view, setMultipleTouchEnabled: true];
            let recognizer: *mut AnyObject = msg_send![class!(UIPinchGestureRecognizer), alloc];
            let recognizer: *mut AnyObject =
                msg_send![recognizer, initWithTarget: view, action: sel!(gpuiPinch:)];
            let _: () = msg_send![recognizer, setCancelsTouchesInView: false];
            let _: () = msg_send![recognizer, setDelaysTouchesEnded: false];
            let _: () = msg_send![view, addGestureRecognizer: recognizer];
            let _: () = msg_send![recognizer, release];

            // Set the view as the view controller's view
            let _: () = msg_send![view_controller, setView: view];

            // Set the root view controller
            if !window.is_null() {
                let _: () = msg_send![window, setRootViewController: view_controller];
            }

            // Make the window visible
            if !window.is_null() {
                let _: () = msg_send![window, makeKeyAndVisible];
            }

            // UIKit owns the IME composition in a native UITextView; GPUI owns
            // the visible document.
            let text_input_class = register_text_input_view_class();
            let text_input_view: *mut AnyObject = msg_send![text_input_class, alloc];
            let text_input_frame = ObjcCGRect::new(0.0, 0.0, 1.0, 1.0);
            let text_input_view: *mut AnyObject =
                msg_send![text_input_view, initWithFrame: text_input_frame];
            let _: () = msg_send![text_input_view, setAlpha: 0.01_f64];
            let _: () = msg_send![text_input_view, setUserInteractionEnabled: true];
            let _: () = msg_send![text_input_view, setScrollEnabled: false];
            let _: () = msg_send![view, addSubview: text_input_view];

            // --- Initialise the wgpu renderer (Metal backend) ---------------
            let pixel_w = (screen_bounds_cg.width * scale) as i32;
            let pixel_h = (screen_bounds_cg.height * scale) as i32;

            let ios_window = Self {
                id: NEXT_WINDOW_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                handle,
                title: RefCell::new(title),
                min_size: params.window_min_size,
                visible: Cell::new(false),
                active: Cell::new(false),
                activation_serial: Cell::new(0),
                closed: Cell::new(false),
                safe_area: Cell::new((0.0, 0.0, 0.0, 0.0)),
                keyboard_overlap: Cell::new(0.0),
                force_render: Cell::new(false),
                text_generation: Cell::new(super::ffi::text_input_generation()),
                automatic_keyboard: Cell::new(false),
                window,
                view_controller,
                view,
                text_input_view,
                bounds: Cell::new(screen_bounds),
                scale_factor: Cell::new(scale_factor),
                input_handler: RefCell::new(None),
                request_frame_callback: RefCell::new(None),
                frame_demand: Rc::new(FrameDemand::default()),
                input_callback: RefCell::new(None),
                active_status_callback: RefCell::new(None),
                visibility_callback: RefCell::new(None),
                hover_status_callback: RefCell::new(None),
                resize_callback: RefCell::new(None),
                moved_callback: RefCell::new(None),
                should_close_callback: RefCell::new(None),
                hit_test_callback: RefCell::new(None),
                close_callback: RefCell::new(None),
                appearance_changed_callback: RefCell::new(None),
                mouse_position: Cell::new(Point::default()),
                modifiers: Cell::new(Modifiers::default()),
                active_touches: RefCell::new(HashMap::new()),
                next_touch_id: Cell::new(0),
                fling_guard: RefCell::new(FlingGuard::new()),
                last_pinch_scale: Cell::new(None),
                renderer: Mutex::new(None),
            };

            // The wgpu renderer, on the Metal backend (see `create_renderer`).
            let config = WgpuSurfaceConfig {
                size: size(DevicePixels(pixel_w), DevicePixels(pixel_h)),
                transparent: false,
                preferred_present_mode: None,
            };

            let raw_window = RawIosWindow {
                view: ios_window.view as *mut c_void,
            };

            match create_renderer(raw_window, config) {
                Ok(renderer) => {
                    log::info!("iOS wgpu renderer created (Metal)");
                    *ios_window.renderer.lock() = Some(renderer);
                }
                Err(e) => log::error!("Failed to create the iOS wgpu renderer: {e:#}"),
            }

            Ok(ios_window)
        }
    }

    /// Get the raw pointer to the UIViewController.
    pub fn view_controller_ptr(&self) -> *mut AnyObject {
        self.view_controller
    }

    /// Get the raw pointer to the GPUIMetalView.
    pub fn metal_view_ptr(&self) -> *mut AnyObject {
        self.view
    }

    /// Registers the window with the FFI layer once GPUI's `IosPlatformWindow`
    /// holds it, and points its views at it so touches and typing find it.
    pub(crate) fn register(window: &Rc<Self>) {
        super::ffi::register_window(window);
        let ptr = Rc::as_ptr(window);
        // Safety: both are this window's live GPUI views.
        unsafe {
            set_window_of_view(window.view, ptr);
            set_window_of_view(window.text_input_view, ptr);
        }
    }

    /// GPUI let the window go: it leaves the FFI layer (the host is told,
    /// and stops drawing it), its views stop reaching it, and a keyboard it
    /// raised goes down. Its UIKit objects and renderer go once nothing is
    /// running in it any more (`Drop`). Safe to call more than once.
    pub(crate) fn close_natively(&self) {
        if self.closed.replace(true) {
            return;
        }
        let ptr = self as *const Self;
        super::ffi::deregister_window(ptr);
        // The host's waker goes before the host is told: it lets go of the
        // waker's context then, and nothing may call it afterwards.
        self.frame_demand.set_host_waker(None);
        super::ffi::host_closed(ptr, self.id);
        // Safety: main thread; these are this window's own views.
        unsafe {
            set_window_of_view(self.view, ptr::null());
            set_window_of_view(self.text_input_view, ptr::null());
            if !self.text_input_view.is_null() {
                // A deferred becomeFirstResponder (show_keyboard) must not
                // raise the keyboard for a window that is gone.
                let _: () = msg_send![class!(NSObject),
                    cancelPreviousPerformRequestsWithTarget: self.text_input_view];
                let first: Bool = msg_send![self.text_input_view, isFirstResponder];
                if first.as_bool() {
                    // Next turn of the run loop: resigning posts keyboard
                    // notifications, and GPUI may be mid-update here.
                    let _: () = msg_send![self.text_input_view,
                        performSelector: sel!(resignFirstResponder),
                        withObject: ptr::null::<AnyObject>(),
                        afterDelay: 0.0_f64
                    ];
                }
            }
        }
    }

    /// The window's id: never 0, never another window's (see
    /// `gpui_ios_window_id`).
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// The GPUI window this is.
    pub(crate) fn handle(&self) -> AnyWindowHandle {
        self.handle
    }

    /// The smallest size the window asked for.
    pub(crate) fn min_size(&self) -> Option<Size<Pixels>> {
        self.min_size
    }

    /// Whether GPUI has let the window go.
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.get()
    }

    /// Whether the window is active now (see `set_active`).
    pub(crate) fn is_active_now(&self) -> bool {
        self.active.get() && !self.closed.get()
    }

    /// When the window last became active, as a count (higher: later).
    pub(crate) fn activation_serial(&self) -> u64 {
        self.activation_serial.get()
    }

    /// The window's scene came on screen, or left it.
    pub(crate) fn set_visible(&self, visible: bool) {
        if self.closed.get() || self.visible.replace(visible) == visible {
            return;
        }
        log::info!("GPUI iOS: window {} visible: {visible}", self.id);
        if visible {
            // Laid out while away (a resize, a rotation): drawn afresh.
            self.force_render.set(true);
            self.frame_demand.wake();
        }
        let callback = self.visibility_callback.borrow_mut().take();
        if let Some(mut callback) = callback {
            callback(if visible {
                WindowVisibility::Visible
            } else {
                WindowVisibility::Hidden
            });
            restore(&self.visibility_callback, callback);
        }
    }

    /// The window became the one in front, or stopped being it.
    pub(crate) fn set_active(&self, active: bool) {
        if self.closed.get() || self.active.replace(active) == active {
            return;
        }
        log::info!("GPUI iOS: window {} active: {active}", self.id);
        if active {
            let serial = ACTIVATION_SERIAL.with(|s| {
                let next = s.get() + 1;
                s.set(next);
                next
            });
            self.activation_serial.set(serial);
        }
        let callback = self.active_status_callback.borrow_mut().take();
        if let Some(mut callback) = callback {
            callback(active);
            restore(&self.active_status_callback, callback);
        }
    }

    /// Closes the window as its close button would (`gpui_ios_close_window`):
    /// GPUI is asked first, then told to close it unless it refused and
    /// `force` is false. Returns whether the window is closing.
    pub(crate) fn request_close(&self, force: bool) -> bool {
        if self.closed.get() {
            return true;
        }
        let should_close = self.should_close_callback.borrow_mut().take();
        let allowed = match should_close {
            Some(mut callback) => {
                let allowed = callback();
                restore(&self.should_close_callback, callback);
                allowed
            }
            None => true,
        };
        if !allowed && !force {
            return false;
        }
        // GPUI removes the window later (it may be mid-update elsewhere).
        let close = self.close_callback.borrow_mut().take();
        if let Some(close) = close {
            close();
        }
        true
    }

    /// Gives the window's title to the scene showing it, if one does: App
    /// Exposé and Stage Manager show it under the window.
    pub(crate) fn apply_scene_title(&self) {
        if self.closed.get() || self.view.is_null() {
            return;
        }
        // Safety: main thread; the view is this window's.
        unsafe {
            let host: *mut AnyObject = msg_send![self.view, window];
            if host.is_null() {
                return;
            }
            let scene: *mut AnyObject = msg_send![host, windowScene];
            if scene.is_null() {
                return;
            }
            // App Exposé shows a line of it: a subject of any length is
            // cut, at a character's edge.
            let full = self.title.borrow();
            let cut = full
                .char_indices()
                .nth(MAX_SCENE_TITLE)
                .map_or(full.as_str(), |(end, _)| &full[..end]);
            let title = crate::ios::util::nsstring(cut);
            let _: () = msg_send![scene, setTitle: title];
        }
    }

    /// Whether the next frame must render even if no view changed, which
    /// it then will (the flag is cleared).
    pub(crate) fn take_forced_render(&self) -> bool {
        let generation = super::ffi::text_input_generation();
        let text = self.text_generation.replace(generation) != generation;
        self.force_render.replace(false) || text
    }

    /// Whether text arrived since this window's last frame began.
    pub(crate) fn text_input_pending(&self) -> bool {
        self.text_generation.get() != super::ffi::text_input_generation() || self.force_render.get()
    }

    /// Whether GPUI's text focus raises the software keyboard (when a text
    /// field takes focus) and lowers it (when none has it): for windows
    /// whose app doesn't manage the keyboard itself.
    pub fn set_automatic_keyboard(&self, on: bool) {
        self.automatic_keyboard.set(on);
    }

    /// Sends `event` to GPUI, unless the window was closed (an earlier
    /// event in the same batch may have closed it).
    pub(crate) fn dispatch_input(&self, event: PlatformInput) {
        if self.closed.get() {
            return;
        }
        let callback = self.input_callback.borrow_mut().take();
        if let Some(mut callback) = callback {
            callback(event);
            restore(&self.input_callback, callback);
        }
    }

    /// Lays the window's safe area and keyboard out again, from its view and
    /// the keyboard's last known frame. A change renders the next frame.
    fn update_insets(&self) {
        if self.sample_insets() {
            self.force_render.set(true);
            self.frame_demand.wake();
        }
    }

    /// Reads the window's safe area and keyboard overlap again; returns
    /// whether either changed.
    fn sample_insets(&self) -> bool {
        if self.closed.get() || self.view.is_null() {
            return false;
        }
        // Safety: main thread; the view is this window's.
        let (safe_area, overlap) = unsafe {
            (
                view_safe_area(self.view),
                KEYBOARD
                    .with(|k| k.get())
                    .map_or(0.0, |k| k.overlap_in(self.view)),
            )
        };
        let safe_area_moved = self.safe_area.replace(safe_area) != safe_area;
        let keyboard_moved = (self.keyboard_overlap.replace(overlap) - overlap).abs() > 0.5;
        safe_area_moved || keyboard_moved
    }

    /// The next of the stable, non-reused GPUI contact IDs.
    fn next_touch_id(&self) -> gpui::TouchId {
        let id = gpui::TouchId(self.next_touch_id.get());
        self.next_touch_id
            .set(id.0.checked_add(1).expect("touch ID exhausted"));
        id
    }

    /// Forward raw contacts to GPUI's gesture recognizer. It owns tap synthesis,
    /// long press, claimed control drags, pan scrolling, and scroll momentum;
    /// [`FlingGuard`] keeps a contact that stops a fling from inheriting its axis.
    pub fn handle_touch(&self, touch: *mut AnyObject, _event: *mut AnyObject) {
        let position = touch_location_in_view(touch, self.view);
        let phase = match touch_phase(touch) {
            UITouchPhase::Began => gpui::TouchPhase::Started,
            UITouchPhase::Moved => gpui::TouchPhase::Moved,
            UITouchPhase::Ended => gpui::TouchPhase::Ended,
            UITouchPhase::Cancelled => gpui::TouchPhase::Cancelled,
            UITouchPhase::Stationary => return,
        };
        let key = touch as usize;
        let id = if phase == gpui::TouchPhase::Started {
            // Finish the old input's composition before this contact can move
            // GPUI focus (including taps between two text fields).
            unsafe {
                let _: () = msg_send![self.text_input_view, unmarkText];
            }
            // UIKit may reuse UITouch addresses, so assign a fresh ID per contact.
            let id = self.next_touch_id();
            self.active_touches.borrow_mut().insert(key, id);
            id
        } else {
            let Some(id) = self.active_touches.borrow().get(&key).copied() else {
                return;
            };
            id
        };

        self.mouse_position.set(position);
        // Taken out for the call (GPUI may set another); none once closed.
        let callback = if self.closed.get() {
            None
        } else {
            self.input_callback.borrow_mut().take()
        };
        if let Some(mut callback) = callback {
            let event = gpui::TouchEvent {
                id,
                phase,
                position,
                predicted_position: None,
                force: None,
            };
            self.fling_guard.borrow_mut().relay(
                event,
                || self.next_touch_id(),
                |event| {
                    callback(PlatformInput::Touch(event));
                },
            );
            restore(&self.input_callback, callback);
        }
        if matches!(phase, gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled) {
            self.active_touches.borrow_mut().remove(&key);
        }
    }

    /// Query the safe area insets from the UIView.
    ///
    /// Returns `(top, bottom, left, right)` in logical points.
    /// These represent the areas occupied by system UI (status bar,
    /// home indicator, camera notch) that content should avoid.
    pub fn safe_area_insets(&self) -> (f32, f32, f32, f32) {
        if self.view.is_null() || self.closed.get() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        // Safety: main thread; the view is this window's.
        unsafe { view_safe_area(self.view) }
    }

    /// Show the software keyboard with the specified keyboard type.
    ///
    /// The actual `becomeFirstResponder` call is deferred to the next run-loop
    /// iteration via `performSelector:withObject:afterDelay:` to avoid re-entering
    /// GPUI's event dispatch while an entity lease is active (UIKit's keyboard
    /// presentation can synchronously trigger layout callbacks).
    pub fn show_keyboard_with_type(&self, keyboard_type: crate::KeyboardType) {
        if self.closed.get() {
            return;
        }
        log::info!("GPUI iOS: Showing keyboard (type={:?})", keyboard_type);
        unsafe {
            let kb_type = super::text_input::ui_keyboard_type(keyboard_type);
            log::info!(
                "GPUI iOS: text_input_view={:p}, setKeyboardType: {}",
                self.text_input_view,
                kb_type
            );
            if self.text_input_view.is_null() {
                log::error!("GPUI iOS: text_input_view is NULL!");
                return;
            }
            super::text_input::configure_keyboard_traits(
                self.text_input_view,
                kb_type,
                keyboard_type == crate::KeyboardType::Password,
            );
            log::info!("GPUI iOS: scheduling becomeFirstResponder");

            // Defer becomeFirstResponder to the next run-loop iteration.
            let _: () = msg_send![self.text_input_view,
                performSelector: sel!(becomeFirstResponder),
                withObject: ptr::null::<AnyObject>(),
                afterDelay: 0.0_f64
            ];
            log::info!("GPUI iOS: show_keyboard_with_type done");
        }
    }

    /// Show the software keyboard with the traits the text input view already
    /// has (see [`set_keyboard_input`](Self::set_keyboard_input)).
    ///
    /// Deferred like `show_keyboard_with_type`.
    pub fn show_keyboard_as_configured(&self) {
        if self.closed.get() || self.text_input_view.is_null() {
            return;
        }
        unsafe {
            let _: () = msg_send![self.text_input_view,
                performSelector: sel!(becomeFirstResponder),
                withObject: ptr::null::<AnyObject>(),
                afterDelay: 0.0_f64
            ];
        }
    }

    /// Set what the focused field asks of the keyboard: its type, secure entry
    /// and return key. A keyboard that is already up is reloaded in place.
    pub fn set_keyboard_input(
        &self,
        keyboard_type: crate::KeyboardType,
        secure: bool,
        action: gpui::TextInputAction,
    ) {
        if self.closed.get() || self.text_input_view.is_null() {
            return;
        }
        unsafe {
            super::text_input::configure_field_traits(
                self.text_input_view,
                keyboard_type,
                secure,
                action,
            );
        }
    }

    /// Hide the software keyboard.
    ///
    /// Deferred to the next run-loop iteration (like `show_keyboard_with_type`)
    /// to avoid re-entering GPUI event dispatch.
    pub fn hide_keyboard(&self) {
        if self.closed.get() || self.text_input_view.is_null() {
            return;
        }
        log::info!("GPUI iOS: Hiding keyboard");
        unsafe {
            let _: () = msg_send![self.text_input_view, gpuiResetComposition];
            let _: () = msg_send![self.text_input_view,
                performSelector: sel!(resignFirstResponder),
                withObject: ptr::null::<AnyObject>(),
                afterDelay: 0.0_f64
            ];
        }
    }

    /// Lowers the software keyboard on the next turn of the run loop,
    /// composition and all: for GPUI's own focus changes, which arrive in
    /// the middle of a frame, where the text view's callbacks into GPUI
    /// must not run.
    fn hide_keyboard_later(&self) {
        if self.closed.get() || self.text_input_view.is_null() {
            return;
        }
        unsafe {
            let _: () = msg_send![class!(NSObject),
                cancelPreviousPerformRequestsWithTarget: self.text_input_view,
                selector: sel!(becomeFirstResponder),
                object: ptr::null::<AnyObject>()
            ];
            let _: () = msg_send![self.text_input_view,
                performSelector: sel!(gpuiResetComposition),
                withObject: ptr::null::<AnyObject>(),
                afterDelay: 0.0_f64
            ];
            let _: () = msg_send![self.text_input_view,
                performSelector: sel!(resignFirstResponder),
                withObject: ptr::null::<AnyObject>(),
                afterDelay: 0.0_f64
            ];
        }
    }

    /// Handle text input from the software keyboard
    pub fn handle_text_input(&self, text: *mut AnyObject) {
        if text.is_null() {
            return;
        }

        unsafe {
            // Convert NSString to Rust String
            let utf8: *const i8 = msg_send![text, UTF8String];
            if utf8.is_null() {
                return;
            }

            let text_str = std::ffi::CStr::from_ptr(utf8)
                .to_string_lossy()
                .into_owned();

            log::info!("GPUI iOS: Text input: {:?}", text_str);

            // Try the global text input callback (for our TextInput components).
            // The text is captured in PENDING_TEXT regardless of whether we also
            // send key events below.
            let dispatched = crate::dispatch_text_input(&text_str);

            // Try the input handler (for GPUI's built-in text fields)
            if !dispatched {
                if let Some(handler) = self.input_handler.borrow_mut().as_mut() {
                    handler.replace_text_in_range(None, &text_str);
                    return;
                }
            }

            // Send key events through GPUI's input callback.
            // Even if dispatch_text_input captured the text, we still send key
            // events so GPUI triggers a re-render cycle (which runs
            // drain_pending_text and updates the UI).
            for c in text_str.chars() {
                let keystroke = gpui::Keystroke {
                    modifiers: Modifiers::default(),
                    key: c.to_string(),
                    key_char: Some(c.to_string()),
                };

                let event = PlatformInput::KeyDown(gpui::KeyDownEvent {
                    keystroke,
                    is_held: false,
                    prefer_character_input: true,
                });

                self.dispatch_input(event);
            }
        }
    }

    /// Handle the delete-backward action from the software keyboard.
    ///
    /// This is called by the `GPUITextInputView` when the user taps the
    /// backspace key.  We dispatch a special sentinel ("\x08") through the
    /// global text input callback so the active TextInput component can
    /// remove the last character.
    pub fn handle_delete_backward(&self) {
        log::info!("GPUI iOS: deleteBackward");

        // Try the global callback first (backspace = "\x08")
        crate::dispatch_text_input("\x08");

        // Always send a Backspace KeyDown event through GPUI to trigger
        // a re-render cycle (which runs drain_pending_text).
        let keystroke = gpui::Keystroke {
            modifiers: Modifiers::default(),
            key: "backspace".to_string(),
            key_char: None,
        };
        let event = PlatformInput::KeyDown(gpui::KeyDownEvent {
            keystroke,
            is_held: false,
            prefer_character_input: false,
        });
        self.dispatch_input(event);
    }

    /// Whether the focused GPUI document has nothing before its caret, so a
    /// repeated Backspace would have nothing left to delete.
    ///
    /// `None` when nobody can say: no GPUI input handler is installed and no
    /// legacy text callback is registered, or the handler is already borrowed
    /// by an edit in progress. A legacy callback cannot report its content, so
    /// it answers `false` and keeps the repeat going; each extra Backspace on
    /// an empty field is a no-op for it.
    fn selection_at_document_start(&self) -> Option<bool> {
        if let Ok(mut handler) = self.input_handler.try_borrow_mut() {
            if let Some(handler) = handler.as_mut() {
                return Some(handler.selected_text_range(false)?.range.start == 0);
            }
        }
        crate::has_text_input_callback().then_some(false)
    }

    /// Handle a key event from an external keyboard
    pub fn handle_key_event(&self, key_code: u32, modifier_flags: u32, is_key_down: bool) {
        use super::text_input::{
            key_code_to_key_down, key_code_to_key_up, key_code_to_string,
            modifier_flags_to_modifiers,
        };

        let key = key_code_to_string(key_code);
        let modifiers = modifier_flags_to_modifiers(modifier_flags);

        log::info!(
            "GPUI iOS: Key event - key: {:?}, modifiers: {:?}, down: {}",
            key,
            modifiers,
            is_key_down
        );

        // On key-down, dispatch cursor-movement control codes through the
        // global text input callback so TextField-based components receive them.
        if is_key_down {
            match key_code {
                0x50 => {
                    crate::dispatch_text_input("\x1b[D");
                } // Left arrow
                0x4F => {
                    crate::dispatch_text_input("\x1b[C");
                } // Right arrow
                0x4A => {
                    crate::dispatch_text_input("\x1b[H");
                } // Home
                0x4D => {
                    crate::dispatch_text_input("\x1b[F");
                } // End
                _ => {}
            }
        }

        let event = if is_key_down {
            key_code_to_key_down(key_code, modifier_flags)
        } else {
            key_code_to_key_up(key_code, modifier_flags)
        };

        self.dispatch_input(event);
    }

    /// Handle a layout change (e.g. rotation, split-screen resize).
    ///
    /// Called from `viewDidLayoutSubviews` on the GPUIViewController.
    /// Queries the current UIView bounds, updates the stored bounds/scale,
    /// reconfigures the Metal layer + wgpu surface, and fires the resize callback.
    pub fn handle_layout_change(&self) {
        if self.closed.get() || self.view.is_null() {
            return;
        }
        // The safe area moves without the size changing (the status bar, a
        // window's controls in Stage Manager), and the keyboard's share
        // with it.
        self.update_insets();
        unsafe {
            let view_bounds: ObjcCGRect = msg_send![self.view, bounds];
            let scale = self.screen_scale();

            let new_w = view_bounds.width as f32;
            let new_h = view_bounds.height as f32;
            if new_w <= 0.0 || new_h <= 0.0 {
                return;
            }
            let new_scale = scale as f32;
            if !(new_w.is_finite() && new_h.is_finite() && new_scale.is_finite()) {
                return;
            }

            let old_bounds = self.bounds.get();
            let old_scale = self.scale_factor.get();

            let new_size = size(px(new_w), px(new_h));

            // Only process if something actually changed.
            if old_bounds.size == new_size && (old_scale - new_scale).abs() < 0.01 {
                return;
            }

            log::info!(
                "GPUI iOS: Layout changed — {:?} @{:.1}x → {:?} @{:.1}x",
                old_bounds.size,
                old_scale,
                new_size,
                new_scale,
            );

            // Update stored bounds (in logical pixels, matching GPUI convention).
            let new_bounds = Bounds {
                origin: Default::default(),
                size: new_size,
            };
            self.bounds.set(new_bounds);
            self.scale_factor.set(new_scale);

            // Update the Metal layer's contentsScale so the drawable has the
            // correct pixel dimensions.
            let layer: *mut AnyObject = msg_send![self.view, layer];
            let _: () = msg_send![layer, setContentsScale: scale];

            // Update the wgpu renderer's surface configuration.
            let pixel_w = (new_w * new_scale) as i32;
            let pixel_h = (new_h * new_scale) as i32;
            {
                let mut guard = self.renderer.lock();
                if let Some(renderer) = guard.as_mut() {
                    renderer
                        .update_drawable_size(size(DevicePixels(pixel_w), DevicePixels(pixel_h)));
                }
            }

            // Fire the resize callback so GPUI re-layouts at the new size.
            let cb = self.resize_callback.borrow_mut().take();
            if let Some(mut cb) = cb {
                cb(new_size, new_scale);
                // Restore the callback for future resize events.
                restore(&self.resize_callback, cb);
            }
        }
    }

    /// The scale of the screen the window is on: its scene's (an external
    /// display's in Stage Manager), or the main screen's before a scene
    /// shows it.
    ///
    /// # Safety
    /// Main thread only.
    unsafe fn screen_scale(&self) -> f64 {
        unsafe {
            let traits: *mut AnyObject = msg_send![self.view, traitCollection];
            if !traits.is_null() {
                let scale: f64 = msg_send![traits, displayScale];
                if scale.is_finite() && scale > 0.0 {
                    return scale;
                }
            }
            let screen = self.screen();
            let scale: f64 = msg_send![screen, scale];
            if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            }
        }
    }

    /// The screen the window is on: its scene's, or the main screen.
    ///
    /// # Safety
    /// Main thread only.
    unsafe fn screen(&self) -> *mut AnyObject {
        unsafe {
            if !self.view.is_null() {
                let host: *mut AnyObject = msg_send![self.view, window];
                if !host.is_null() {
                    let scene: *mut AnyObject = msg_send![host, windowScene];
                    if !scene.is_null() {
                        let screen: *mut AnyObject = msg_send![scene, screen];
                        if !screen.is_null() {
                            return screen;
                        }
                    }
                }
            }
            msg_send![class!(UIScreen), mainScreen]
        }
    }
}

impl HasWindowHandle for IosWindow {
    fn window_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError>
    {
        let view = NonNull::new(self.view as *mut c_void)
            .ok_or(raw_window_handle::HandleError::Unavailable)?;
        let handle = UiKitWindowHandle::new(view);
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(handle.into()) })
    }
}

impl HasDisplayHandle for IosWindow {
    fn display_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError>
    {
        let handle = UiKitDisplayHandle::new();
        Ok(unsafe { raw_window_handle::DisplayHandle::borrow_raw(handle.into()) })
    }
}

impl HasWindowHandle for IosPlatformWindow {
    fn window_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError>
    {
        self.0.window_handle()
    }
}

impl HasDisplayHandle for IosPlatformWindow {
    fn display_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError>
    {
        self.0.display_handle()
    }
}

impl PlatformWindow for IosPlatformWindow {
    fn on_display_changed(&self, _: Box<dyn FnMut() + 'static>) {
        // No-op: display configuration changes are managed by iOS.
    }

    fn bounds(&self) -> Bounds<Pixels> {
        self.bounds.get()
    }

    fn is_maximized(&self) -> bool {
        true // iOS windows are always "maximized"
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Fullscreen(self.bounds.get())
    }

    fn content_size(&self) -> Size<Pixels> {
        self.bounds.get().size
    }

    fn resize(&mut self, _size: Size<Pixels>) {
        // iOS windows cannot be resized programmatically
    }

    fn scale_factor(&self) -> f32 {
        self.scale_factor.get()
    }

    fn appearance(&self) -> WindowAppearance {
        unsafe {
            let trait_collection: *mut AnyObject = msg_send![self.view, traitCollection];
            let style: i64 = msg_send![trait_collection, userInterfaceStyle];
            match style {
                2 => WindowAppearance::Dark,
                _ => WindowAppearance::Light,
            }
        }
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        // The scene's screen: an external display's, in Stage Manager.
        // Safety: main thread.
        let screen = unsafe { self.screen() };
        Some(Rc::new(IosDisplay::for_screen(screen)))
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.mouse_position.get()
    }

    fn modifiers(&self) -> Modifiers {
        self.modifiers.get()
    }

    fn capslock(&self) -> Capslock {
        // Would need to check UIKeyModifierFlags
        Capslock { on: false }
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        *self.input_handler.borrow_mut() = Some(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.input_handler.borrow_mut().take()
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<futures::channel::oneshot::Receiver<usize>> {
        // Would use UIAlertController
        let (_tx, rx) = futures::channel::oneshot::channel();

        unsafe {
            // Create UIAlertController
            let title = msg;
            let message = detail.unwrap_or("");

            let alert_style: i64 = 1; // UIAlertControllerStyleAlert

            // Rust strings carry no NUL: from their bytes and length.
            let title_str = crate::ios::util::nsstring(title);
            let message_str = crate::ios::util::nsstring(message);

            let alert: *mut AnyObject = msg_send![
                class!(UIAlertController),
                alertControllerWithTitle: title_str,
                message: message_str,
                preferredStyle: alert_style
            ];

            // Add buttons
            for button in answers.iter() {
                let button_title = crate::ios::util::nsstring(button.label().as_str());

                let action_style: i64 = if button.is_cancel() { 1 } else { 0 }; // UIAlertActionStyleCancel or Default

                // Note: In production, this would need a block that calls tx.send(index)
                let action: *mut AnyObject = msg_send![
                    class!(UIAlertAction),
                    actionWithTitle: button_title,
                    style: action_style,
                    handler: ptr::null::<AnyObject>()
                ];

                let _: () = msg_send![alert, addAction: action];
            }

            // Present the alert
            let _: () = msg_send![
                self.view_controller,
                presentViewController: alert,
                animated: true,
                completion: ptr::null::<AnyObject>()
            ];
        }

        Some(rx)
    }

    fn activate(&self) {
        if self.closed.get() {
            return;
        }
        if !self.window.is_null() {
            unsafe {
                let _: () = msg_send![self.window, makeKeyAndVisible];
            }
            return;
        }
        // Embedded: the host brings the scene showing it forward (or finds
        // it one).
        super::ffi::host_activate(&self.0);
    }

    fn is_active(&self) -> bool {
        self.0.is_active_now()
    }

    fn visibility(&self) -> WindowVisibility {
        if self.visible.get() && !self.closed.get() {
            WindowVisibility::Visible
        } else {
            WindowVisibility::Hidden
        }
    }

    fn is_hovered(&self) -> bool {
        // Hover isn't really applicable on iOS
        false
    }

    fn set_title(&mut self, title: &str) {
        // The scene's, which App Exposé and Stage Manager show.
        if *self.title.borrow() == title {
            return;
        }
        *self.title.borrow_mut() = title.to_owned();
        self.apply_scene_title();
    }

    fn get_title(&self) -> String {
        self.title.borrow().clone()
    }

    fn prepare_frame(&self) -> bool {
        // A window Stage Manager moved (to make room for the keyboard, say)
        // keeps its size: its insets are read again before each frame.
        self.sample_insets()
    }

    fn insets(&self) -> WindowInsets {
        let (top, bottom, left, right) = self.safe_area.get();
        WindowInsets {
            safe_area: Edges {
                top: px(top),
                bottom: px(bottom),
                left: px(left),
                right: px(right),
            },
            ime: Edges {
                bottom: px(self.keyboard_overlap.get()),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn text_input_state_changed(&self, change: TextInputStateChange) {
        if !self.automatic_keyboard.get() || !self.visible.get() {
            return;
        }
        match change {
            TextInputStateChange::FocusGained => {
                self.show_keyboard_with_type(crate::KeyboardType::Default)
            }
            TextInputStateChange::FocusLost => self.hide_keyboard_later(),
            TextInputStateChange::SelectionChanged | TextInputStateChange::ContentChanged => {}
        }
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }

    fn set_background_appearance(&self, _background_appearance: WindowBackgroundAppearance) {
        // Could adjust view background color
    }

    fn minimize(&self) {
        // iOS apps cannot be minimized
    }

    fn zoom(&self) {
        // iOS apps cannot be zoomed
    }

    fn toggle_fullscreen(&self) {
        // iOS apps are always fullscreen
    }

    fn is_fullscreen(&self) -> bool {
        true
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        *self.request_frame_callback.borrow_mut() = Some(callback);
    }

    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        // Weak: GPUI stores the waker in the window's invalidator for the
        // window's lifetime, and this window is boxed inside that window.
        let demand = Rc::downgrade(&self.frame_demand);
        Some(Rc::new(move || {
            if let Some(demand) = demand.upgrade() {
                demand.wake();
            }
        }))
    }

    fn schedule_frame(&self) {
        self.frame_demand.wake();
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        *self.input_callback.borrow_mut() = Some(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        *self.active_status_callback.borrow_mut() = Some(callback);
    }

    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        *self.visibility_callback.borrow_mut() = Some(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        *self.hover_status_callback.borrow_mut() = Some(callback);
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        *self.resize_callback.borrow_mut() = Some(callback);
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        *self.moved_callback.borrow_mut() = Some(callback);
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        *self.should_close_callback.borrow_mut() = Some(callback);
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        *self.hit_test_callback.borrow_mut() = Some(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        *self.close_callback.borrow_mut() = Some(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        *self.appearance_changed_callback.borrow_mut() = Some(callback);
    }

    fn draw(&self, scene: &Scene) {
        let mut guard = self.renderer.lock();
        if let Some(renderer) = guard.as_mut() {
            renderer.draw(scene);
        } else {
            log::trace!("GPUI iOS: draw called but no renderer available");
        }
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        let guard = self.renderer.lock();
        if let Some(renderer) = guard.as_ref() {
            renderer.sprite_atlas().clone()
        } else {
            // Fallback: return a dummy atlas so GPUI doesn't panic before
            // the renderer is initialised.
            Arc::new(FallbackAtlas::new())
        }
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        let guard = self.renderer.lock();
        guard
            .as_ref()
            .map(|r| r.supports_dual_source_blending())
            .unwrap_or(false)
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        let guard = self.renderer.lock();
        guard.as_ref().map(|r| r.gpu_specs())?
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {
        // iOS handles IME positioning automatically
    }
}

// ── Fallback atlas ────────────────────────────────────────────────────────────

/// A minimal fallback `PlatformAtlas` used until a real Blade/Metal renderer is
/// wired up.  It records tiles in memory but does not upload texture data to the
/// GPU — just enough to satisfy GPUI's atlas queries without panicking.
struct FallbackAtlas {
    state: Mutex<FallbackAtlasState>,
}

struct FallbackAtlasState {
    next_id: u32,
    tiles: HashMap<AtlasKey, AtlasTile>,
    /// Set when a glyph tile is dropped, so GPUI clears its glyph cache
    /// (mirrors the real wgpu atlas; see `PlatformAtlas::take_glyphs_invalidated`).
    glyphs_invalidated: bool,
}

impl FallbackAtlas {
    fn new() -> Self {
        Self {
            state: Mutex::new(FallbackAtlasState {
                next_id: 1,
                tiles: HashMap::new(),
                glyphs_invalidated: false,
            }),
        }
    }
}

impl PlatformAtlas for FallbackAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> anyhow::Result<
            Option<(Size<DevicePixels>, std::borrow::Cow<'a, [u8]>)>,
        >,
    ) -> anyhow::Result<Option<AtlasTile>> {
        let mut state = self.state.lock();

        if let Some(tile) = state.tiles.get(&key) {
            return Ok(Some(tile.clone()));
        }

        let data = build()?;
        if let Some((size, _pixels)) = data {
            let id = state.next_id;
            state.next_id += 1;

            let tile = AtlasTile {
                texture_id: AtlasTextureId {
                    index: 0,
                    kind: AtlasTextureKind::Monochrome,
                },
                tile_id: TileId(id),
                padding: 0,
                bounds: Bounds {
                    origin: point(DevicePixels(0), DevicePixels(0)),
                    size,
                },
            };

            state.tiles.insert(key, tile.clone());
            Ok(Some(tile))
        } else {
            Ok(None)
        }
    }

    fn remove(&self, key: &AtlasKey) {
        let mut state = self.state.lock();
        if state.tiles.remove(key).is_some() && matches!(key, AtlasKey::Glyph(_)) {
            state.glyphs_invalidated = true;
        }
    }

    fn remove_where(&self, predicate: &mut dyn FnMut(&AtlasKey) -> bool) {
        let mut state = self.state.lock();
        let mut removed_glyph = false;
        state.tiles.retain(|key, _| {
            if predicate(key) {
                removed_glyph |= matches!(key, AtlasKey::Glyph(_));
                false
            } else {
                true
            }
        });
        if removed_glyph {
            state.glyphs_invalidated = true;
        }
    }

    fn texture_bytes(&self, _texture_id: AtlasTextureId) -> usize {
        // The fallback only records tile metadata and never keeps pixel data.
        0
    }

    fn take_glyphs_invalidated(&self) -> bool {
        std::mem::take(&mut self.state.lock().glyphs_invalidated)
    }
}

fn step_pinch_delta(last: &Cell<Option<f32>>, phase: gpui::TouchPhase, scale: f32) -> Option<f32> {
    match phase {
        gpui::TouchPhase::Started => {
            if !scale.is_finite() || scale <= 0.0 {
                return None;
            }
            last.set(Some(scale));
            Some(0.0)
        }
        gpui::TouchPhase::Moved => {
            if !scale.is_finite() || scale <= 0.0 {
                return None;
            }
            let prev = last.get()?.max(1e-4);
            last.set(Some(scale));
            Some((scale / prev).clamp(0.2, 5.0).ln())
        }
        gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled => last.take().map(|_| 0.0),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::step_pinch_delta;

    #[test]
    fn step_pinch_delta_tracks_incremental_log_scale() {
        let last = Cell::new(None);
        assert_eq!(step_pinch_delta(&last, gpui::TouchPhase::Moved, 1.5), None);
        assert_eq!(
            step_pinch_delta(&last, gpui::TouchPhase::Started, 1.0),
            Some(0.0)
        );
        let d1 = step_pinch_delta(&last, gpui::TouchPhase::Moved, 1.25).unwrap();
        assert!((d1.exp() - 1.25).abs() < 1e-5);
        let d2 = step_pinch_delta(&last, gpui::TouchPhase::Moved, 1.5).unwrap();
        assert!((d2.exp() - 1.2).abs() < 1e-5);
        assert_eq!(
            step_pinch_delta(&last, gpui::TouchPhase::Ended, 1.5),
            Some(0.0)
        );
        assert_eq!(last.get(), None);
    }
}
