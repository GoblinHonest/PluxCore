# PluxCore Architecture

**A plugin microkernel, adapted to each host platform.**

PluxCore is a general-purpose plugin microkernel. Wasm packages are
reusable across platforms; actual support depends on the Wasmtime
backend, target architecture and host integration. Desktop and server
are first validation targets. Android, iOS and Web remain experimental
until their full build and host paths pass end-to-end validation.

## Layers

| Crate | Role |
| --- | --- |
| `pluxcore-abstractions` | Contracts: manifest, capabilities, lifecycle states, events. Plugin authors depend only on this. No runtime, no I/O. |
| `pluxcore-kernel` | Microkernel: Wasm loading (Wasmtime), lifecycle, sandbox limits, capability guard, event bus, service registry. |

Dependency direction is one-way: plugins → abstractions ← kernel ← host.

`rust/core` is an experimental UniFFI bridge crate, not a second kernel.
Generated bindings and `composeApp` integration are unfinished. The
`crates/` workspace is the canonical Rust build entry point.

## Kernel duties (exactly five)

1. **Load** — validate manifest, check granted capabilities, compile Wasm.
2. **Lifecycle** — `Off → Pending → Active → Failed → Disposed`;
   dependencies must be active before enable; disable revokes the
   instance and every registration; one plugin's failure never
   affects others. Hot upgrade compiles the new module before
   touching the old one and rolls back if the new version cannot
   start; `enable_all` reports missing dependencies and cycles
   instead of silently leaving plugins unstarted.
3. **Sandbox** — Wasmtime with CPU and memory limits per plugin.
   CPU is fuel-metered by default (precise, deterministic);
   `Kernel::with_epoch_deadline` switches to epoch interruption
   (1 ms host ticker, wall-clock deadline per call) for hosts that
   prefer lower metering overhead on compute-heavy plugins over
   exact instruction budgets;
   exhaustion traps the call, never the host.
4. **Capabilities** — declared in the manifest, granted by the host;
   undeclared or ungranted means denied. Enforcement is at link time:
   the kernel defines host functions in the `pluxcore` import module
   only for capabilities the plugin both declared and was granted,
   and enable pre-checks the module's imports so an undeclared (or
   unknown) `pluxcore.*` import fails with a typed error and marks
   the plugin `Failed`, isolated from other plugins.

   | Import | Signature | Capability | Semantics |
   | --- | --- | --- | --- |
   | `pluxcore.clock` | `() -> i64` | `clock` | Wall-clock milliseconds since the Unix epoch (UTC), saturating at the `i64` bounds |
   | `pluxcore.random` | `() -> i64` | `random` | 64 bits from the host OS entropy source (`getrandom`; std has no entropy API), reinterpreted as signed; entropy failure traps the call, not the host |
   | `pluxcore.storage_get` | `(i64) -> i64` | `storage` | Read the plugin's isolated key-value storage; missing keys read as 0 |
   | `pluxcore.storage_set` | `(i64, i64) -> ()` | `storage` | Write the plugin's isolated key-value storage (capped keys, default 4096) |
   | `pluxcore.notify` | `(i64) -> ()` | `notify` | Post a notification code to the host queue (capped queue, default 1024) |
   | `pluxcore.net_fetch` | `(i32,i32,i32,i32) -> i32` | `network` | Fetch a URL via the host-injected handler into plugin memory |

   `net_fetch` defaults to an 8 KiB URL limit and a 1 MiB response-body
   limit, configurable through `Limits`. Return code `-3` means a memory
   range was out of bounds (rejected before the handler runs), `-4`
   means URL too large, and `-5` means the handler returned an oversized
   body. The kernel bounds copied data, while handlers must also enforce
   network policy, connect/read timeouts and upstream response limits.

   The instance and store live for the plugin's whole active life
   (calls reuse them), so linked host functions stay callable.
   Storage is per-plugin, survives disable/enable and upgrade, and
   is dropped on uninstall. Notifications queue in posting order;
   the host drains them with `Kernel::drain_notifications`.
   All five capabilities have host functions. The kernel never
   touches the network itself: `net_fetch` delegates to the
   handler injected with `Kernel::set_net_handler`; the host owns
   policy (allowlists, auth, rate limits), and with no handler
   fetches return -1 without trapping the plugin.
5. **Communication** — plugins never talk directly; event bus for
   broadcast, service registry for provided capabilities.

## Plugin forms

- **Wasm plugin** (primary): sandboxed, hot install/uninstall, reusable
  package format. Desktop and server are first validation targets;
  Android / iOS / Web need platform-specific end-to-end validation. Any
  language that compiles to Wasm (Rust, Go, C, .NET, JS/TS).
- **Native plugin**: compile-time linked, for extreme performance or
  hardware access (e.g. the miuix renderer). No hot update.
- **Resource plugin**: themes, language packs, static assets.

## UI as a plugin

Business plugins declare UI structure; a renderer plugin draws it.
miuix is the default renderer and can be swapped (Material, iOS style)
or omitted entirely on the server, where declarations become APIs.

## Honest boundaries

- The kernel does not make slow business logic fast; it provides the
  top-performance foundation (Rust + Wasm JIT + on-demand loading).
- Wasm plugins never get system capabilities (files, processes,
  hardware); those belong to native plugins and hosts.
- Native code runs in the host trust domain and does not inherit Wasm
  sandbox guarantees. Fuel bounds each Wasm call; hosts still govern
  lock contention, thread counts, event queues, native execution time
  and network-handler resources.
- Marketplace, storage, config, telemetry are not kernel duties;
  they belong to hosts or official plugins.

## Quality bar

- `clippy` all + pedantic, zero warnings; `unsafe` forbidden.
- Lifecycle, capability and sandbox boundaries covered by tests.
- Contracts only grow; breaking changes require a major version.
