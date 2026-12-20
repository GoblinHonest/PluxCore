# PluxCore

**Everything is a plugin, including the UI, everywhere.**

English | [简体中文](README.zh-CN.md)

PluxCore is only the core: a general-purpose plugin microkernel.
Business features, UI renderers (miuix included) and host capabilities
are all plugins. The same plugin runs on client and server.

Rust kernel + Wasm plugins (sandboxed, capability permissions,
hot install/uninstall) + UniFFI bridge + Kotlin Compose Multiplatform.
Targets: Android / iOS / macOS / Windows / Linux / Web (Wasm) / Docker.

## Layout
- `crates/pluxcore-abstractions` — contracts: manifest, capabilities,
  lifecycle, events. Plugin authors depend only on this.
- `crates/pluxcore-kernel` — microkernel: Wasmtime sandbox, lifecycle,
  capability guard, fuel/memory limits, event bus, service registry,
  `.ppkg` package format with SHA-256 integrity.
- `composeApp` — client host shell. Kotlin Compose Multiplatform,
  miuix as the default renderer plugin.
- `rust/core` — native performance core & UniFFI bridge.

## Quick start
```bash
cd crates
cargo test                       # lifecycle / capability / sandbox / package
cargo run --example server_host  # hot-install a plugin, call it, hot-uninstall
```

Architecture: [docs/architecture.md](docs/architecture.md) ·
[中文架构说明](docs/architecture.zh-CN.md)

## Performance rules
1. Coarse-grained bridge APIs: one call = one whole job, batched data.
2. No chatty per-item FFI calls in loops.
3. Large buffers: zero-copy shared memory on hot paths.
4. Rust thread pool does the work; UI thread never blocks.
5. UI state updates are incremental; lists are lazy.

## Build
- Android: `./gradlew :composeApp:assembleRelease`
- Desktop: `./gradlew :composeApp:run`
- Web: `./gradlew :composeApp:wasmJsBrowserDevelopmentRun`
- iOS: open the generated Xcode project / use the iosArm64 framework.
- Rust core: `cargo build --release` in `rust/core`, then generate
  Kotlin bindings with UniFFI and drop them into commonMain.

Versions are pinned in `gradle/libs.versions.toml`
(Kotlin 2.5.0 / Compose Multiplatform 1.14.0-alpha01 / miuix 0.9.5-rc06).
miuix is experimental; upgrade deliberately, not automatically.
