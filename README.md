# PluxCore

**Everything is a plugin, including the UI, everywhere.**

English | [简体中文](README.zh-CN.md)

PluxCore is only the core: a general-purpose plugin microkernel.
Business features, UI renderers (miuix included) and host capabilities
are all plugins. The same plugin runs on client and server.

Rust kernel + Wasm plugins (sandboxed, capability permissions,
hot install/uninstall) + UniFFI bridge + Kotlin Compose Multiplatform.
Targets: Android / iOS / macOS / Windows / Linux / Web (Wasm) / Docker.

> Status: kernel v0.1 working (43 tests, clippy clean). Client host
> shell is scaffolded, not yet wired to the kernel. APIs may change
> before 1.0.

## Layout
- `crates/pluxcore-abstractions` — contracts: manifest, capabilities,
  lifecycle, events. Plugin authors depend only on this.
- `crates/pluxcore-kernel` — microkernel: Wasmtime sandbox, lifecycle,
  capability guard, fuel/memory limits, event bus, service registry,
  `.ppkg` package format with SHA-256 integrity.
- `composeApp` — client host shell scaffold (Kotlin Compose
  Multiplatform, miuix renderer). Not yet wired to the kernel.
- `rust/core` — native performance core scaffold & UniFFI bridge.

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
| `pluxcore.storage_get` | `(i64) -> i64` | `storage` | Read this plugin's isolated key-value storage; missing keys read as 0 |
| `pluxcore.storage_set` | `(i64, i64) -> ()` | `storage` | Write this plugin's isolated key-value storage (survives disable/enable and upgrade) |
| `pluxcore.notify` | `(i64) -> ()` | `notify` | Post a notification code to the host (`Kernel::drain_notifications`) |
| `pluxcore.net_fetch` | `(i32,i32,i32,i32) -> i32` | `network` | Fetch a URL through the host-injected handler; body written to plugin memory |

All five capabilities now have host functions. The kernel itself never
touches the network: `net_fetch` runs the handler the host injected
(`Kernel::set_net_handler`), and the host owns policy — allowlists,
auth, rate limits. No handler means fetches return -1.

## Performance rules
1. Coarse-grained bridge APIs: one call = one whole job, batched data.
2. No chatty per-item FFI calls in loops.
3. Large buffers cross the bridge once, not per item (net_fetch and
   declared UI already move through plugin memory).
4. Kernel calls are synchronous and fuel-bounded; hosts run them off
   the UI thread.
5. UI state updates are incremental; lists are lazy.

## Roadmap
- [x] Kernel: lifecycle, sandbox, capabilities, event bus, services
- [x] `.ppkg` package format with integrity checks
- [x] UI declaration protocol + miuix renderer plugin (client shell)
- [x] Kernel wired into native core via UniFFI (Kotlin bridge interface ready)
- [x] Plugin signing (Ed25519, trusted publisher keys)
- [x] Hot upgrade with rollback; dependency-ordered enable/disable-all
- [x] Server host (HTTP + Docker) + C FFI for .NET/Go/Swift embedding
- [x] Host functions: all five capabilities (`clock` / `random` / `storage` / `notify` / `network`)
- [x] Performance budgets (`cargo run --release --example bench`)
- [x] Hot-path performance: exported-function cache, compiled-module
      cache (same plugin compiles once), pooling allocator,
      batch calls, on-disk AOT cache (`Kernel::with_aot_cache`;
      cold starts load compiled artifacts instead of recompiling)
- [x] Plugin template + developer guide (EN/ZH)
- [x] Plugin-declared UI served by the kernel (`call_ui`) and the
      server host (`GET /plugins/{id}/ui`) — declarations as APIs
- [x] All three plugin forms: Wasm, native (host-registered),
      resource (payload served verbatim)
- [x] Pulley interpreter backend (`Kernel::interpreter`) for
      JIT-forbidden platforms (iOS/Web); same plugins, slower

## Build (client shell scaffold, experimental)
- Android: `./gradlew :composeApp:assembleRelease`
- Desktop: `./gradlew :composeApp:run`
- Web: `./gradlew :composeApp:wasmJsBrowserDevelopmentRun`
- iOS: open the generated Xcode project / use the iosArm64 framework.
- Rust core: `cargo build --release` in `rust/core`, then generate
  Kotlin bindings with UniFFI and drop them into commonMain.

Versions are pinned in `gradle/libs.versions.toml`
(Kotlin 2.5.0 / Compose Multiplatform 1.14.0-alpha01 / miuix 0.9.5-rc06).
miuix is experimental; upgrade deliberately, not automatically.
