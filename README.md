# PluxCore (placeholder name)

Rust core + UniFFI bridge + Kotlin Compose Multiplatform + miuix UI.
Targets: Android / iOS / macOS / Windows / Linux / Web (Wasm).

## Layout
- `rust/core` — business logic & hot paths. Release profile is maxed
  (fat LTO, codegen-units=1, panic=abort, mimalloc).
- `composeApp` — shared UI. miuix theme, Scaffold, navigation.
  Platform entries: androidMain / iosMain / desktopMain / wasmJsMain.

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
