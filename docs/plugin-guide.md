# Plugin developer guide

Everything is a plugin, including the UI, everywhere. This guide
takes you from zero to a signed, hot-installable `.ppkg`.

## 1. Write the plugin

Copy `examples/plugin-template/` and rename it. A plugin is a Wasm
module exporting `fn(i64) -> i64` entry points; any language that
compiles to Wasm works (Rust, Go, C, AssemblyScript, ...).

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown
```

## 2. Declare capabilities

`manifest.json` declares what the plugin needs. The host decides
what to grant; undeclared host-function imports fail enable.

| Capability | Host functions |
| --- | --- |
| `clock` | `pluxcore.clock() -> i64` |
| `random` | `pluxcore.random() -> i64` |
| `storage` | `pluxcore.storage_get/set` (isolated per plugin) |
| `notify` | `pluxcore.notify(code)` |
| `network` | `pluxcore.net_fetch(...)` via the host handler |

Pure compute needs no capability at all.

## 3. Pack and sign

A `.ppkg` is manifest + Wasm + SHA-256 integrity; signed packages
add an Ed25519 signature the host verifies against trusted
publisher keys. Use `pluxcore_kernel::package::pack` and
`pluxcore_kernel::signing::sign_package`, or the server host's
install endpoint for unsigned development packages.

## 4. Install and hot-upgrade

- Server: `POST /plugins/install` with the `.ppkg` body — no restart.
- Embedded: `Kernel::install_package`, then `enable`.
- Upgrade: `Kernel::upgrade_package` validates the new version
  first and rolls back automatically if it fails to start.
  Plugin storage survives upgrades.

## Rules of the sandbox

- Fuel (CPU) and memory limits per plugin; exhaustion traps the
  call, never the host.
- No filesystem, process, or hardware access — ever. Network only
  through the host handler, which owns policy.
- Plugins never talk directly; use the event bus and service
  registry through the host.
