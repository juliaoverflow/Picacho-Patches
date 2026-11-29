# gpui-mobile

Upstream: [itsbalamurali/gpui-mobile](https://github.com/itsbalamurali/gpui-mobile)
at commit `5f6afdb` (see `UPSTREAM`); its crates.io release only reserves
the name. GPUI's platform for Android (wgpu over Vulkan, or GL ES) and iOS.
License: Apache-2.0 (`LICENSE-APACHE`; upstream also offers GPL-3.0 and
AGPL-3.0, in `crate/`). Copyright belongs to Balamurali Pandranki and the
gpui-mobile authors.

`crate/` is that commit's `Cargo.toml`, `src`, licenses and README with
`patches/` applied in order. Picacho uses it on Android and iOS.

## Patches

### 0001 gpui-pre 0.3.14

`Cargo.toml`. Upstream builds against gpui-pre 0.3.12 and wgpu 29; Picacho
uses 0.3.14, the release gpui-component 0.11.0 pins, which builds without
other changes. iOS takes wgpu 30, the version gpui-pre-wgpu builds its
context from (its instance and surface are this crate's).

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

## Upgrading

Change `commit` in `UPSTREAM`, then:

```sh
scripts/vendor.sh rebuild gpui-mobile
```
