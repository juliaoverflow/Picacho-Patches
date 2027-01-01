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

### 0002 Threads get the stack asked for, and give it back

`Builder::stack_size` was kept and not used, so every thread had
wasm-bindgen's 2 MiB, and a finished thread kept its stack and TLS, so the
module's memory grew with each thread. A thread now gets the size asked for
(rounded up to 64 KiB, at most 16 MiB; 2 MiB if none), and the main thread
frees its stack and TLS once it has ended.

The ending thread's script drains its microtasks (a `spawn_local` left
pending), says where its stack and TLS are, and runs no more wasm. Another
thread has to free them: `__wbindgen_thread_destroy` on the ending thread
frees the TLS first, and a global allocator that reads a `thread_local!`
then reads freed memory as it frees the stack.

The module has to export where they are:
`-C link-arg=--export=__tls_base` (wasm-bindgen exports `__stack_alloc` itself).
Without it nothing is freed, as before.

A thread that panics (`panic = "abort"`) or that never returns keeps its
memory, and `thread_local!` destructors don't run, as before.
