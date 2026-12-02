# mac-notification-sys

Upstream: [`mac-notification-sys`](https://crates.io/crates/mac-notification-sys)
0.6.15, from [h4llow3En/mac-notification-sys](https://github.com/h4llow3En/mac-notification-sys).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to Felix Döring, Hendrik Sollich and the mac-notification-sys contributors.

`crate/` is the crates.io release with `patches/` applied in order. The crate
builds only for macOS; its tests run there (`cargo test` in a copy of
`crate/`). On another system, `DOCS_RS=1 cargo check --target
aarch64-apple-darwin` checks its Rust without compiling the Objective-C.

## Patches

### 0001 Handlers

`send_notification_with_handler` (and `Notification::send_with_handler`)
delivers a notification without waiting for it: the handler given is called
once with its response (a click, a button, its close button) from the
notification center's delegate, on the main thread. Upstream, hearing a
notification's response meant a thread blocked on it until it was clicked
or dismissed, and a 0.5 s timer on the main run loop polling the delivered
notifications for each; Picacho capped how many waited (32), so later
notifications couldn't be clicked.

The handler is kept in the same table the waiting path uses (`PENDING`), and
`complete_notification` takes it out and calls it outside the table's lock.
A notification that leaves Notification Center without calling back would
keep its handler forever, so at most `MAX_HANDLERS` (1024) are kept: past
them the oldest are dropped uncalled.

Remove this patch when Picacho moves to an upstream release that answers
notifications by callback (or to UNUserNotificationCenter with a delegate of
its own).

## Upgrading

```sh
scripts/vendor.sh rebuild mac-notification-sys <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
