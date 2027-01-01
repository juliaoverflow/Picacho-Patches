// synchronously, using the browser, import wasm_bindgen shim JS scripts
import init, {wasm_thread_entry_point} from "WASM_BINDGEN_SHIM_URL";

// Wait for the main thread to send us the shared module/memory and work context.
// Once we've got it, initialize it all with the `wasm_bindgen` global we imported via
// `importScripts`.
self.onmessage = event => {
    let [ module, memory, work, stack_size ] = event.data;

    init({ module_or_path: module, memory, thread_stack_size: stack_size }).catch(err => {
        console.log(err);

        // Propagate to main `onerror`:
        setTimeout(() => {
            throw err;
        });
        // Rethrow to keep promise rejected and prevent execution of further commands:
        throw err;
    }).then(wasm => {
        // Where the thread's own TLS and stack are, read before anything
        // runs on them.
        const tls = wasm.__tls_base?.value;
        const stack = wasm.__stack_alloc?.value;

        // Enter rust code by calling entry point defined in `lib.rs`.
        // This executes closure defined by work context.
        // A thread that panics traps here, and what it had is kept.
        wasm_thread_entry_point(work);

        // A timer runs once no microtask is left (a `spawn_local` on this
        // thread, say), and after `close()` no task runs: this is the last
        // code of this thread. The main thread can then free its memory.
        setTimeout(() => {
            postMessage(tls === undefined || stack === undefined ? [] : [tls, stack, stack_size]);
            close();
        });
    });
};