# wasm_thread

Upstream: [`wasm_thread`](https://crates.io/crates/wasm_thread) 0.3.3, from
[chemicstry/wasm_thread](https://github.com/chemicstry/wasm_thread).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to its authors.

`crate/` is the crates.io release with `patches/` applied.

## Patches

### 0001 No `eval`

GPUI's web platform, and Picacho in the browser, run background work in
Web Workers through `wasm_thread`, which calls `eval` to reach the global
scope, to find its JavaScript shim's URL and to load a module-worker
polyfill. A strict content security policy (mail.pinal.tech's) refuses
`eval`, so this copy uses `js_sys::global()`, reads the shim's URL from an
error's stack in Rust, and leaves out the polyfill (every browser GPUI's
web platform supports has module workers).
