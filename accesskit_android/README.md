# accesskit_android

Upstream: [`accesskit_android`](https://crates.io/crates/accesskit_android)
0.7.5, from [AccessKit/accesskit](https://github.com/AccessKit/accesskit)
(the version gpui-mobile pins).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`), with code
derived from Flutter under `LICENSE.chromium`. Copyright belongs to the
AccessKit Authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Events with no accessibility service

`QueuedEvents::raise` and `send_completed_event` in `src/event.rs`. Events
are posted to Android's UI thread while a service reads the screen. If the
last one went off before they ran,
`requestSendAccessibilityEvent` threw
`IllegalStateException: Accessibility off`, and the `unwrap` on it panicked
in a function Java called, which aborts the process. Events are now left out
while `AccessibilityManager.isEnabled()` is false, and an exception or a
missing parent view when sending one is cleared and passed over.

Remove with accesskit_android 0.10.0 or later, which no longer unwraps the
answer: this needs gpui-mobile to take it.

## Upgrading

```sh
scripts/vendor.sh rebuild accesskit_android <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
