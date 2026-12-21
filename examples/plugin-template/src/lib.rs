//! PluxCore plugin template.
//!
//! Build: `cargo build --release --target wasm32-unknown-unknown`
//! Then pack the `.wasm` with a manifest into a `.ppkg`
//! (see docs/plugin-guide.md).

#![no_std]

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

// Host functions: declare the matching capability in the manifest
// or the kernel refuses to enable this plugin.
#[link(wasm_import_module = "pluxcore")]
unsafe extern "C" {
    fn clock() -> i64;
    fn storage_get(key: i64) -> i64;
    fn storage_set(key: i64, value: i64);
    fn notify(code: i64);
}

/// Exported entry point: the host calls `run(arg) -> i64`.
/// Counts invocations in isolated storage and notifies the host.
#[unsafe(no_mangle)]
pub extern "C" fn run(_arg: i64) -> i64 {
    // SAFETY: host functions are provided by the kernel when the
    // manifest declares clock/storage/notify and the host grants them.
    unsafe {
        let count = storage_get(1) + 1;
        storage_set(1, count);
        notify(count);
        let _now_ms = clock();
        count
    }
}
