# PluxCore Architecture

**Everything is a plugin, including the UI, everywhere.**

PluxCore is only the core: a general-purpose plugin microkernel usable
on client and server. It contains no business logic, no UI and no
network stack. Those are plugins and hosts.

## Layers

| Crate | Role |
| --- | --- |
| `pluxcore-abstractions` | Contracts: manifest, capabilities, lifecycle states, events. Plugin authors depend only on this. No runtime, no I/O. |
| `pluxcore-kernel` | Microkernel: Wasm loading (Wasmtime), lifecycle, sandbox limits, capability guard, event bus, service registry. |

Dependency direction is one-way: plugins → abstractions ← kernel ← host.

## Kernel duties (exactly five)

1. **Load** — validate manifest, check granted capabilities, compile Wasm.
2. **Lifecycle** — `Off → Pending → Active → Failed → Disposed`;
   dependencies must be active before enable; disable revokes the
   instance and every registration; one plugin's failure never
   affects others. Hot upgrade compiles the new module before
   touching the old one and rolls back if the new version cannot
   start; `enable_all` reports missing dependencies and cycles
   instead of silently leaving plugins unstarted.
3. **Sandbox** — Wasmtime with fuel (CPU) and memory limits per plugin;
   exhaustion traps the call, never the host.
4. **Capabilities** — declared in the manifest, granted by the host;
   undeclared or ungranted means denied.
5. **Communication** — plugins never talk directly; event bus for
   broadcast, service registry for provided capabilities.

## Plugin forms

- **Wasm plugin** (primary): sandboxed, hot install/uninstall, one
  package for Android / iOS / desktop / Web / server / Docker. Any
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
- Marketplace, storage, config, telemetry are not kernel duties;
  they belong to hosts or official plugins.

## Quality bar

- `clippy` all + pedantic, zero warnings; `unsafe` forbidden.
- Lifecycle, capability and sandbox boundaries covered by tests.
- Contracts only grow; breaking changes require a major version.
