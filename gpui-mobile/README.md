# gpui-mobile

Upstream: [itsbalamurali/gpui-mobile](https://github.com/itsbalamurali/gpui-mobile)
at commit `391d8b5` (see `UPSTREAM`); its crates.io release only reserves
the name. GPUI's platform for Android (wgpu over Vulkan, or GL ES) and iOS.
License: Apache-2.0 (`LICENSE-APACHE`; upstream also offers GPL-3.0 and
AGPL-3.0, in `crate/`). Copyright belongs to Balamurali Pandranki and the
gpui-mobile authors.

`crate/` is that commit's `Cargo.toml`, `src`, licenses and README with
`patches/` applied in order. Picacho uses it on Android and iOS.

## Patches

### 0001 gpui-pre 0.3.16

`Cargo.toml`, `src/android/window.rs`, `src/ios/window.rs`, `src/ios/ffi.rs`
and `src/ios/text_system.rs`. Upstream builds against gpui-pre 0.3.12 and
wgpu 29; Picacho uses 0.3.16, the release gpui-component 0.13.0 pins. iOS
takes wgpu 30, the version gpui-pre-wgpu builds its context from (its
instance and surface are this crate's). For 0.3.16: the fallback atlases
implement `remove_where` and `texture_bytes` (none: they keep no pixels);
the default window iOS opens without an app callback is opened by the task
`App::open_window` now returns, its error logged; iOS runs collect their
glyphs in `ShapedGlyphs`.

Remove when upstream builds against the gpui-pre release Picacho uses.

### 0002 iOS refresh interval

`src/ios/display.rs`. Displays report the screen's refresh interval
(`maximumFramesPerSecond`, 120 on ProMotion screens) rather than none;
frames follow CADisplayLink either way.

Remove when upstream reports the refresh interval.

### 0003 Password keyboard

`src/lib.rs`, `src/android/jni.rs`, `src/ios/window.rs` and
`src/ios/text_input.rs`. `KeyboardType::Password`, for passwords, PINs and
passphrases. On Android it is the host activity's keyboard type 6, which
Picacho's `GpuiInputActivity` shows as a password field without suggestions
and with `IME_FLAG_NO_PERSONALIZED_LEARNING`, so the keyboard doesn't learn
(or sync) what is typed. On iOS the text view gets secure text entry, no
spell checking and the password content type, so QuickType keeps nothing
and AutoFill may offer a saved password. Other keyboard types turn those
off again.

Remove when upstream has a password keyboard type.

### 0004 iOS strings

`src/ios/platform.rs`, `src/ios/window.rs` and `src/ios/text_input.rs`.
Rust strings handed to UIKit (an opened URL, the clipboard's text, a
prompt's title, message and buttons) become NSStrings from their bytes and
length (`util::nsstring`), rather than `stringWithUTF8String:`, which read
past them looking for the NUL byte Rust strings don't have. Also drops the
nested `unsafe` blocks 0003 left in `text_input.rs`, which warned.

Remove when upstream makes its NSStrings from a length.

### 0005 iOS multiple windows

`src/ios/ffi.rs`, `src/ios/window.rs`, `src/ios/platform.rs`,
`src/ios/display.rs`, `src/ios/util.rs`, `src/ios/document_picker.rs`,
`src/ios/platform_view.rs` and `src/lib.rs`. Several windows, each in a
scene of its own (iPad multitasking and Stage Manager), for a host app
that keeps the scenes (Picacho's `packaging/ios/main.m`):

- The host registers a window host (`gpui_ios_set_window_host`), told when
  GPUI opens a window (to find it a scene), when one is destroyed (to stop
  drawing it and let its scene go) and when GPUI asks one forward
  (`Window::activate_window`). It closes a window whose scene was closed
  with `gpui_ios_close_window`, which asks GPUI first.
- Each window has its own visibility and activity, from its scene
  (`gpui_ios_window_set_visible`, `gpui_ios_window_set_active`); an id
  (`gpui_ios_window_id`, `gpui_ios_window_for_id`); a minimum size for its
  scene (`gpui_ios_window_min_size`); a title its scene shows; its own safe
  area and the part of it the keyboard covers (`Window::insets`, the
  keyboard's frame converted into each window, which Stage Manager places
  anywhere, or on another screen); and its screen's scale and display.
  `Platform::active_window` and `window_stack` report the window in front.
- GPUI owns an `IosPlatformWindow` that shares the window (`Rc`) with
  whatever is running in it: GPUI drops a window it closes at the end of
  that update, which can be a touch on the window's own close button. The
  window's views, FFI calls and keyboard observers hold it through their
  calls, and every function taking a window pointer checks it is one still
  open. A closed window's allocation is kept (a `Weak` of it, a few hundred
  bytes each), so no later window is made at its address: a host's stale
  pointer matches no window rather than a new one. Windows release their
  UIKit objects and renderer once closed.
- Windows share one GPU context (one Metal device), made with the first.
- `viewDidLayoutSubviews` lays out its own window only; the status bar
  style goes to every window. Keyboard and safe-area calls that name no
  window go to the window in front; `show_keyboard_in`, `hide_keyboard_in`
  and `set_automatic_keyboard` (GPUI's text focus raising the keyboard, for
  windows the app doesn't manage it in) take one. Text arriving forces a
  render in each window, not only the first to draw.

The app-wide lifecycle functions (`gpui_ios_did_become_active` and the
rest) still work for a host with one window.

Remove when upstream supports several windows on iOS.

### 0006 accesskit 0.25

`Cargo.toml` and `src/android/a11y.rs`. Upstream's Android accessibility
adapter (AccessKit, for TalkBack and UiAutomator) takes accesskit_android
0.7.5, on the accesskit 0.24 of gpui-pre 0.3.12. gpui-pre 0.3.16 is on
accesskit 0.25, so this takes accesskit_android 0.10.0, whose `TreeUpdate`
is the same type. 0.10.0 re-exports jni 0.22 rather than 0.21, so
`install` and `describe_pending_exception` use jni 0.22's API (the
crate's own `with_env` and `activity`).

Remove with 0001, when upstream builds against gpui-pre 0.3.16.

## Upgrading

Change `commit` in `UPSTREAM`, then:

```sh
scripts/vendor.sh rebuild gpui-mobile
```
