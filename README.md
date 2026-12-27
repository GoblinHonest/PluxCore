# PluxCore

**A plugin microkernel, adapted to each host platform.**

English | [简体中文](README.zh-CN.md)

PluxCore is only the core: a general-purpose plugin microkernel.
Business features, UI renderers (miuix included) and host capabilities
are supplied by plugins or hosts. Wasm packages are reusable across
platforms; actual support depends on the runtime backend, target
architecture and host integration.

Rust kernel + Wasm plugins (sandboxed, capability permissions,
hot install/uninstall) + UniFFI bridge + Kotlin Compose Multiplatform.
Desktop and server are the first validation targets. Android, iOS and
Web remain experimental until their full host paths are built and verified.

> Status: kernel v0.1 working (50 tests, clippy clean). The client
> host shell is scaffolded but **not yet wired to the kernel**:
> `composeApp` has only the `KernelBridge` interface and an
> `UnboundKernelBridge` placeholder that throws; the UniFFI-generated
> Kotlin bindings have not been generated or dropped in, and the
> Kotlin client compile is **not yet verified**. APIs may change
> before 1.0.

## Layout
- `crates/pluxcore-abstractions` — contracts: manifest, capabilities,
  lifecycle, events. Plugin authors depend only on this.
- `crates/pluxcore-kernel` — microkernel: Wasmtime sandbox, lifecycle,
  capability guard, fuel/memory limits, event bus, service registry,
  `.ppkg` package format with SHA-256 integrity.
- `crates/pluxcore-host-server` — server host: HTTP routes for
  install/enable/disable/uninstall/call/UI/resource, Docker image.
- `crates/pluxcore-ffi` — C ABI for embedding the kernel (the only
  crate where `unsafe` is allowed, at the FFI boundary).
- `crates/pluxcore-pack` — pack/sign/keygen tool for `.ppkg` packages.
- `composeApp` — client host shell scaffold (Kotlin Compose
  Multiplatform, miuix renderer code, `KernelBridge` interface with
  an unbound placeholder). Not yet wired to the kernel; Kotlin
  compile not yet verified.
- `rust/core` — UniFFI-exported `KernelHandle` wrapping the kernel.
  The generated Kotlin bindings are not yet dropped into
  `composeApp`, so this does not yet connect the client shell.

## Quick start
```bash
cd crates
cargo test                       # lifecycle / capability / sandbox / package
cargo run --example server_host  # hot-install a plugin, call it, hot-uninstall
```

Architecture: [docs/architecture.md](docs/architecture.md) ·
[中文架构说明](docs/architecture.zh-CN.md)

## Host functions (capability-gated)

Plugins import host functions from the `pluxcore` module. The kernel
links each one only when the manifest declares the matching capability
**and** the host granted it; importing one undeclared fails enable
(plugin marked `Failed`, others unaffected).

| Import | Signature | Capability | Semantics |
| --- | --- | --- | --- |
| `pluxcore.clock` | `() -> i64` | `clock` | Wall-clock milliseconds since the Unix epoch (UTC) |
| `pluxcore.random` | `() -> i64` | `random` | 64 bits from the host OS entropy source, as a signed integer (full `i64` range) |
| `pluxcore.storage_get` | `(i64) -> i64` | `storage` | Read this plugin's isolated in-memory key-value storage; missing keys read as 0 |
| `pluxcore.storage_set` | `(i64, i64) -> ()` | `storage` | Write this plugin's isolated in-memory key-value storage (survives disable/enable and upgrade within the process; not persisted to disk; capped at `Limits::storage_entries`, default 4096 keys — a new key past the cap is ignored) |
| `pluxcore.notify` | `(i64) -> ()` | `notify` | Post a notification code to the host (`Kernel::drain_notifications`; queue capped at `Limits::notifications_queued`, default 1024 — posting past the cap drops the code) |
| `pluxcore.net_fetch` | `(i32,i32,i32,i32) -> i32` | `network` | Fetch a URL through the host-injected handler; body written to plugin memory |

All five capabilities now have host functions. The kernel itself never
touches the network: `net_fetch` runs the handler the host injected
(`Kernel::set_net_handler`), and the host owns policy — allowlists,
auth, rate limits. No handler means fetches return -1. The URL and
output ranges are validated against the plugin's memory before
anything is allocated or the handler runs; out-of-bounds ranges
return -3 without invoking the handler. URL and response sizes are
capped by `Limits` (defaults 8 KiB / 1 MiB; over-limit returns
-4 / -5).

## Performance rules
1. Coarse-grained bridge APIs: one call = one whole job, batched data.
2. No chatty per-item FFI calls in loops.
3. Large buffers cross the bridge once, not per item (net_fetch and
   declared UI already move through plugin memory).
4. Wasm plugin calls are synchronous and CPU-bounded (fuel by
   default, optional epoch deadline); hosts run them off the UI
   thread. Native plugins are trusted host code and are not
   CPU-bounded by the kernel, and a `net_fetch` handler can block
   for as long as the host lets it.
5. UI state updates are incremental; lists are lazy.

## Platform status

| Platform | Status | Constraint |
| --- | --- | --- |
| Linux / Windows / macOS | First Wasmtime JIT targets | Build per target architecture |
| Android | In progress | Validate NDK, ABI and Wasmtime build configuration |
| iOS | In progress | Validate Pulley backend, static library and signing |
| Web | Design validation | Browser plugin runtime and host bridge are not connected end to end |
| Docker | Server-host deployment | Inherits base image architecture and system dependencies |

## Roadmap
- [x] Kernel: lifecycle, sandbox, capabilities, event bus, services
- [x] `.ppkg` package format with integrity checks
- [x] UI declaration protocol (Rust, tested) + miuix renderer code
      in the client shell scaffold (Kotlin compile not yet verified)
- [ ] Client shell wired to the kernel via generated UniFFI bindings
      (Rust `KernelHandle` export and the Kotlin `KernelBridge`
      interface exist; `composeApp` only has the
      `UnboundKernelBridge` placeholder — interface ready is not
      wired)
- [x] Plugin signing (Ed25519, trusted publisher keys)
- [x] Hot upgrade with rollback; dependency-ordered enable/disable-all
- [x] Server host (HTTP + Docker) + C FFI (C ABI; .NET/Go/Swift can
      embed through it, no language bindings shipped)
- [x] Host functions: all five capabilities (`clock` / `random` / `storage` / `notify` / `network`)
- [x] Performance budgets (`cargo run --release --example bench`)
- [x] Hot-path performance: exported-function cache, compiled-module
      cache (same plugin compiles once; bounded by
      `Limits::module_cache_entries`, default 128, FIFO eviction), pooling allocator,
      batch calls, on-disk AOT cache (`Kernel::with_aot_cache`;
      cold starts load compiled artifacts instead of recompiling)
- [x] Plugin template + developer guide (EN/ZH)
- [x] `pluxcore-pack` tool (pack/sign/keygen) + Counter reference
      plugin, end-to-end verified over HTTP
- [x] Plugin-declared UI served by the kernel (`call_ui`) and the
      server host (`GET /plugins/{id}/ui`) — declarations as APIs
- [x] All three plugin forms: Wasm, native (host-registered),
      resource (payload served verbatim)
- [x] Pulley interpreter backend (`Kernel::interpreter`) for
      JIT-forbidden platforms (iOS/Web); same plugins, slower
- [x] Optional epoch-deadline CPU bound (`Kernel::with_epoch_deadline`):
      wall-clock deadline per call instead of fuel metering; faster
      on compute-heavy plugins, coarser runaway cutoff. Fuel stays
      the default

## Build (client shell scaffold, experimental)
Not yet compile-verified: these are the scaffold's Gradle entry
points, and the shell is not wired to the kernel yet (see Status).
- Android: `./gradlew :composeApp:assembleRelease`
- Desktop: `./gradlew :composeApp:run`
- Web: `./gradlew :composeApp:wasmJsBrowserDevelopmentRun`
- iOS: open the generated Xcode project / use the iosArm64 framework.
- Rust core: `cargo build --release` in `rust/core`, then generate
  Kotlin bindings with UniFFI and drop them into commonMain.

Versions are pinned in `gradle/libs.versions.toml`
(Kotlin 2.5.0 / Compose Multiplatform 1.14.0-alpha01 / miuix 0.9.5-rc06).
miuix is experimental; upgrade deliberately, not automatically.
