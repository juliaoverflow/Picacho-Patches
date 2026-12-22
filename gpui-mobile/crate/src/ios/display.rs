//! iOS display handling using UIScreen.
//!
//! iOS has a simpler display model than macOS - typically just the main screen
//! and possibly an external display via AirPlay or USB-C.

use anyhow::Result;
use gpui::{px, size, Bounds, DisplayId, Pixels, PlatformDisplay};
use objc2::{class, msg_send};

use super::cg_types::ObjcCGRect;
use std::time::Duration;
use uuid::Uuid;

/// Represents an iOS display (UIScreen).
#[derive(Debug)]
pub(crate) struct IosDisplay {
    /// The UIScreen object, retained: GPUI may keep a display after its
    /// screen was disconnected (an external display unplugged).
    screen: *mut objc2::runtime::AnyObject,
}

impl Drop for IosDisplay {
    fn drop(&mut self) {
        if !self.screen.is_null() {
            unsafe {
                let _: () = msg_send![self.screen, release];
            }
        }
    }
}

unsafe impl Send for IosDisplay {}
unsafe impl Sync for IosDisplay {}

impl IosDisplay {
    /// Get the main screen.
    pub fn main() -> Self {
        unsafe {
            let screen: *mut objc2::runtime::AnyObject = msg_send![class!(UIScreen), mainScreen];
            Self::retaining(screen)
        }
    }

    /// The display of `screen` (a UIScreen), or the main screen's for null.
    pub fn for_screen(screen: *mut objc2::runtime::AnyObject) -> Self {
        if screen.is_null() {
            Self::main()
        } else {
            Self::retaining(screen)
        }
    }

    /// Holds `screen` (null stays null: every message to it is a no-op).
    fn retaining(screen: *mut objc2::runtime::AnyObject) -> Self {
        if screen.is_null() {
            return Self { screen };
        }
        unsafe {
            let screen: *mut objc2::runtime::AnyObject = msg_send![screen, retain];
            Self { screen }
        }
    }

    /// Get all connected screens.
    pub fn all() -> impl Iterator<Item = Self> {
        unsafe {
            let screens: *mut objc2::runtime::AnyObject = msg_send![class!(UIScreen), screens];
            let count: usize = msg_send![screens, count];

            (0..count).map(move |i| {
                let screen: *mut objc2::runtime::AnyObject = msg_send![screens, objectAtIndex: i];
                Self::retaining(screen)
            })
        }
    }

    /// Get the screen bounds in points.
    fn bounds_in_points(&self) -> ObjcCGRect {
        unsafe { msg_send![self.screen, bounds] }
    }

    /// Get the native scale factor of this screen.
    pub fn native_scale(&self) -> f32 {
        unsafe {
            let scale: f64 = msg_send![self.screen, nativeScale];
            scale as f32
        }
    }

    /// Get the current scale factor (may differ from native if zoomed).
    pub fn scale(&self) -> f32 {
        unsafe {
            let scale: f64 = msg_send![self.screen, scale];
            scale as f32
        }
    }
}

impl PlatformDisplay for IosDisplay {
    fn refresh_interval(&self) -> Option<Duration> {
        // `maximumFramesPerSecond` is an NSInteger: 60 on most iPhones, 120 on
        // ProMotion models. It is the display's maximum, which is what GPUI
        // expects from a variable refresh rate display.
        let max_fps: isize = unsafe { msg_send![self.screen, maximumFramesPerSecond] };
        (max_fps > 0).then(|| Duration::from_secs_f64(1.0 / max_fps as f64))
    }

    fn id(&self) -> DisplayId {
        // iOS doesn't have display IDs like macOS, so we use the screen pointer as an ID
        DisplayId::new(self.screen as u64)
    }

    fn uuid(&self) -> Result<Uuid> {
        // iOS doesn't provide persistent UUIDs for displays like macOS does.
        // We generate a deterministic UUID based on the screen properties.
        let bounds = self.bounds_in_points();
        let scale = self.native_scale();

        // Create a deterministic UUID from screen properties
        let bytes = format!(
            "ios-screen-{}-{}-{}",
            bounds.width as u32,
            bounds.height as u32,
            (scale * 100.0) as u32
        );

        Ok(Uuid::new_v5(&Uuid::NAMESPACE_OID, bytes.as_bytes()))
    }

    fn bounds(&self) -> Bounds<Pixels> {
        let bounds = self.bounds_in_points();

        Bounds {
            origin: Default::default(),
            size: size(px(bounds.width as f32), px(bounds.height as f32)),
        }
    }
}
