//! PluxCore core: all business logic and hot paths live here.
//! UI (Kotlin + miuix) calls in through UniFFI with coarse-grained,
//! batched interfaces; results stream back over channels.

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

uniffi::setup_scaffolding!();

/// Smoke-test entry point proving the bridge works end to end.
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// Example coarse-grained batch API: one call, whole job.
/// Replace with real business logic; keep this shape.
#[uniffi::export]
pub fn process_batch(input: Vec<u8>) -> Vec<u8> {
    input
}
