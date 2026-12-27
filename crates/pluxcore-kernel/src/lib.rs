//! `PluxCore` microkernel.
//!
//! The kernel does exactly five things: load plugins, manage their
//! lifecycle, run them in a Wasm sandbox, guard capabilities, and route
//! plugin communication. No business, no UI, no network — those are
//! plugins and hosts.
//!
//! Everything is a plugin, including the UI, everywhere.
//!
//! Host functions: a plugin may import from the `pluxcore` module —
//! `clock() -> i64` (milliseconds since the Unix epoch, needs
//! [`Capability::Clock`]) and `random() -> i64` (64 bits from the
//! host OS entropy source, needs [`Capability::Random`]). The kernel
//! links each one only when the manifest declares the capability and
//! the host granted it; importing one undeclared makes enable fail.
//! `storage_get`/`storage_set` give each plugin isolated key-value
//! storage ([`Capability::Storage`]); `notify` posts a code to the
//! host ([`Capability::Notify`]); `net_fetch` fetches a URL through
//! a host-injected handler ([`Capability::Network`]) — the kernel
//! itself never touches the network.

#![forbid(unsafe_code)]

pub mod package;
pub mod signing;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pluxcore_abstractions::{
    Capability, Event, HOST_CLOCK, HOST_MODULE, HOST_NET_FETCH, HOST_NOTIFY, HOST_RANDOM,
    HOST_STORAGE_GET, HOST_STORAGE_SET, Manifest, PluginKind, PluginState, ui::UiNode,
};
use wasmtime::{
    Cache, CacheConfig, Config, Engine, Instance, Linker, Module, PoolingAllocationConfig, Store,
    StoreLimits, StoreLimitsBuilder, TypedFunc,
};

/// Errors the kernel can return. Plugin failures are isolated: a failing
/// plugin becomes [`PluginState::Failed`] and never takes the host down.
#[derive(Debug, thiserror::Error)]
pub enum KernelError {
    /// Manifest failed validation.
    #[error("invalid manifest: {0}")]
    InvalidManifest(String),
    /// A plugin with this id is already installed.
    #[error("plugin already installed: {0}")]
    AlreadyInstalled(String),
    /// No plugin with this id.
    #[error("plugin not found: {0}")]
    NotFound(String),
    /// Plugin is not in a state that allows the operation.
    #[error("plugin {id} is {state:?}, operation not allowed")]
    BadState {
        /// Plugin id.
        id: String,
        /// Current state.
        state: PluginState,
    },
    /// A required dependency is missing or not active.
    #[error("plugin {id} requires {dependency}, which is not active")]
    MissingDependency {
        /// Plugin id.
        id: String,
        /// Missing dependency id.
        dependency: String,
    },
    /// The plugin requested a capability the host did not grant, or
    /// imported a host function whose capability it did not declare.
    #[error("plugin {id} requested ungranted capability {capability:?}")]
    CapabilityDenied {
        /// Plugin id.
        id: String,
        /// Denied capability.
        capability: Capability,
    },
    /// Another active plugin depends on this one.
    #[error("plugin {id} cannot stop: {dependent} depends on it")]
    HasDependents {
        /// Plugin id.
        id: String,
        /// Active dependent plugin id.
        dependent: String,
    },
    /// The plugin package is malformed or failed integrity checks.
    #[error("invalid plugin package: {message}")]
    Package {
        /// What is wrong with the package.
        message: String,
    },
    /// The Wasm module failed to compile, instantiate or run.
    #[error("plugin {id} runtime error: {message}")]
    Runtime {
        /// Plugin id.
        id: String,
        /// Underlying runtime message.
        message: String,
    },
}

/// Resource limits applied to every plugin instance.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// CPU fuel per call; exhaustion traps the call, not the host.
    pub fuel_per_call: u64,
    /// Maximum linear memory per plugin, in bytes.
    pub memory_bytes: usize,
    /// Maximum URL size accepted by `net_fetch`.
    pub net_url_bytes: usize,
    /// Maximum response body size materialized from the host handler.
    pub net_response_bytes: usize,
    /// Maximum entries in one plugin's isolated storage. Writing a
    /// new key past the cap is ignored (the ABI returns nothing);
    /// updating an existing key always works. Without a cap a
    /// plugin could grow host memory without bound, outside its
    /// linear-memory limit, one `storage_set` at a time.
    pub storage_entries: usize,
    /// Maximum notification codes queued for the host. Posting past
    /// the cap drops the new code; the host drains with
    /// [`Kernel::drain_notifications`]. Without a cap a plugin
    /// could grow the host queue without bound.
    pub notifications_queued: usize,
    /// Maximum compiled modules kept in the in-memory module cache.
    /// Eviction is FIFO; an evicted module is simply recompiled on
    /// its next install or upgrade, and plugins already holding it
    /// are unaffected. `0` disables the cache. Without a cap,
    /// installing and uninstalling many distinct plugins would keep
    /// every compiled module in host memory for the kernel's life.
    pub module_cache_entries: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel_per_call: 10_000_000,
            memory_bytes: 64 * 1024 * 1024,
            net_url_bytes: 8 * 1024,
            net_response_bytes: 1024 * 1024,
            storage_entries: 4096,
            notifications_queued: 1024,
            module_cache_entries: 128,
        }
    }
}

/// How plugin CPU time is bounded. Fuel (the default) meters every
/// instruction: precise, deterministic, and paid for on every call.
/// Epoch interruption instead checks a deadline the host advances on
/// a timer thread: cheaper per call, but a runaway plugin is stopped
/// at tick granularity, not instruction granularity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CpuMode {
    Fuel,
    Epoch { ticks_per_call: u64 },
}

/// Arm the CPU bound for one kernel entry (call, batch, or UI read).
fn arm_cpu<T>(
    store: &mut Store<T>,
    mode: CpuMode,
    fuel_per_call: u64,
) -> Result<(), wasmtime::Error> {
    match mode {
        CpuMode::Fuel => store.set_fuel(fuel_per_call),
        CpuMode::Epoch { ticks_per_call } => {
            store.set_epoch_deadline(ticks_per_call);
            Ok(())
        }
    }
}

fn fuel_error(id: &str, e: &wasmtime::Error) -> KernelError {
    KernelError::Runtime {
        id: id.into(),
        message: format!("failed to set fuel: {e}"),
    }
}

/// Which capability a `pluxcore` host function needs, if it exists.
fn host_capability(name: &str) -> Option<Capability> {
    match name {
        HOST_CLOCK => Some(Capability::Clock),
        HOST_RANDOM => Some(Capability::Random),
        HOST_STORAGE_GET | HOST_STORAGE_SET => Some(Capability::Storage),
        HOST_NOTIFY => Some(Capability::Notify),
        HOST_NET_FETCH => Some(Capability::Network),
        _ => None,
    }
}

/// `pluxcore.clock() -> i64`: wall-clock milliseconds since the Unix
/// epoch (UTC), negative before it, saturating at the `i64` bounds.
fn clock_millis() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX),
        Err(error) => {
            i64::try_from(error.duration().as_millis()).map_or(i64::MIN, |millis| -millis)
        }
    }
}

/// `pluxcore.random() -> i64`: 64 bits from the host operating
/// system's entropy source, reinterpreted as a signed integer.
///
/// # Errors
/// Traps the calling plugin function if the OS entropy source fails;
/// the host and other plugins are unaffected.
fn random_i64() -> wasmtime::Result<i64> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes)
        .map_err(|e| wasmtime::format_err!("host entropy unavailable: {e}"))?;
    Ok(i64::from_le_bytes(bytes))
}

/// Link exactly the host functions this plugin both declared in its
/// manifest and was granted by the host — nothing else enters the
/// sandbox. Each known capability is considered once, so duplicate
/// declarations cannot double-define a function.
///
/// # Errors
/// Returns an error if Wasmtime refuses a definition.
/// Host-injected network fetch handler. Receives a URL, returns the
/// response body or an error message. The host owns all policy:
/// allowlists, authentication, rate limits, caching.
pub type NetHandler = Arc<dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync>;

/// A native plugin: compile-time linked host code (renderers,
/// hardware access). Trusted and not sandboxed — the host registers
/// it explicitly with [`Kernel::register_native`].
pub trait NativePlugin: Send {
    /// Handle a call from the host or another plugin via the kernel.
    ///
    /// # Errors
    /// Return a message; the kernel surfaces it as a runtime error.
    fn call(&mut self, export: &str, arg: i64) -> Result<i64, String>;
}

/// Per-plugin store data: resource limits plus the plugin's isolated
/// storage and the host notification queue it may post to.
struct StoreData {
    limits: StoreLimits,
    net_url_bytes: usize,
    net_response_bytes: usize,
    storage: Arc<Mutex<HashMap<i64, i64>>>,
    notifications: Arc<Mutex<Vec<(String, i64)>>>,
    storage_entries: usize,
    notifications_queued: usize,
    plugin_id: String,
    net_handler: Option<NetHandler>,
}

fn link_host_functions(
    linker: &mut Linker<StoreData>,
    declared: &[Capability],
    granted: &HashSet<Capability>,
) -> wasmtime::Result<()> {
    let allowed =
        |capability: Capability| declared.contains(&capability) && granted.contains(&capability);
    if allowed(Capability::Clock) {
        linker.func_wrap(HOST_MODULE, HOST_CLOCK, clock_millis)?;
    }
    if allowed(Capability::Random) {
        linker.func_wrap(HOST_MODULE, HOST_RANDOM, random_i64)?;
    }
    if allowed(Capability::Storage) {
        linker.func_wrap(
            HOST_MODULE,
            HOST_STORAGE_GET,
            |caller: wasmtime::Caller<'_, StoreData>, key: i64| -> i64 {
                caller
                    .data()
                    .storage
                    .lock()
                    .map_or(0, |map| map.get(&key).copied().unwrap_or(0))
            },
        )?;
        linker.func_wrap(
            HOST_MODULE,
            HOST_STORAGE_SET,
            |caller: wasmtime::Caller<'_, StoreData>, key: i64, value: i64| {
                let data = caller.data();
                if let Ok(mut map) = data.storage.lock()
                    && (map.contains_key(&key) || map.len() < data.storage_entries)
                {
                    map.insert(key, value);
                }
            },
        )?;
    }
    if allowed(Capability::Notify) {
        linker.func_wrap(
            HOST_MODULE,
            HOST_NOTIFY,
            |caller: wasmtime::Caller<'_, StoreData>, code: i64| {
                let data = caller.data();
                if let Ok(mut queue) = data.notifications.lock()
                    && queue.len() < data.notifications_queued
                {
                    queue.push((data.plugin_id.clone(), code));
                }
            },
        )?;
    }
    if allowed(Capability::Network) {
        linker.func_wrap(HOST_MODULE, HOST_NET_FETCH, net_fetch)?;
    }
    Ok(())
}

/// `pluxcore.net_fetch`: read the URL from plugin memory, run the
/// host handler, write the body back. Negative return codes are
/// documented on `HOST_NET_FETCH`; this never traps the plugin.
/// Both memory ranges are validated before anything is allocated
/// or the handler runs, so a plugin cannot force a huge host
/// allocation with a bogus `url_len`, nor trigger the handler
/// (with its side effects) for a fetch whose output buffer is
/// out of bounds.
fn net_fetch(
    mut caller: wasmtime::Caller<'_, StoreData>,
    url_ptr: i32,
    url_len: i32,
    out_ptr: i32,
    out_cap: i32,
) -> i32 {
    let Some(handler) = caller.data().net_handler.clone() else {
        return -1;
    };
    let Some(memory) = caller
        .get_export("memory")
        .and_then(wasmtime::Extern::into_memory)
    else {
        return -3;
    };
    let (Ok(url_start), Ok(url_len), Ok(out_start), Ok(out_cap)) = (
        usize::try_from(url_ptr),
        usize::try_from(url_len),
        usize::try_from(out_ptr),
        usize::try_from(out_cap),
    ) else {
        return -3;
    };
    let memory_len = memory.data_size(&caller);
    let in_bounds =
        |start: usize, len: usize| start.checked_add(len).is_some_and(|end| end <= memory_len);
    if !in_bounds(url_start, url_len) || !in_bounds(out_start, out_cap) {
        return -3;
    }
    if url_len > caller.data().net_url_bytes {
        return -4;
    }
    let mut url_bytes = vec![0u8; url_len];
    if memory.read(&caller, url_start, &mut url_bytes).is_err() {
        return -3;
    }
    let Ok(url) = std::str::from_utf8(&url_bytes) else {
        return -3;
    };
    let Ok(body) = handler(url) else {
        return -2;
    };
    if body.len() > caller.data().net_response_bytes {
        return -5;
    }
    let write_len = body.len().min(out_cap);
    if memory
        .write(&mut caller, out_start, &body[..write_len])
        .is_err()
    {
        return -3;
    }
    i32::try_from(write_len).unwrap_or(i32::MAX)
}

/// Check a module's `pluxcore` imports against declared+granted
/// capabilities before anything is linked, so an undeclared import is
/// a typed capability denial rather than an opaque link error.
fn check_host_imports(
    id: &str,
    module: &Module,
    declared: &[Capability],
    granted: &HashSet<Capability>,
) -> Option<KernelError> {
    for import in module.imports() {
        if import.module() != HOST_MODULE {
            continue;
        }
        match host_capability(import.name()) {
            Some(capability) if declared.contains(&capability) && granted.contains(&capability) => {
            }
            Some(capability) => {
                return Some(KernelError::CapabilityDenied {
                    id: id.into(),
                    capability,
                });
            }
            None => {
                return Some(KernelError::Runtime {
                    id: id.into(),
                    message: format!("unknown host function {HOST_MODULE}.{}", import.name()),
                });
            }
        }
    }
    None
}

type Subscriber = (String, Box<dyn FnMut(&Event) + Send>);

struct Plugin {
    manifest: Manifest,
    state: PluginState,
    module: Module,
    store: Option<Store<StoreData>>,
    instance: Option<Instance>,
    /// Isolated key-value storage; survives disable/enable and upgrade.
    storage: Arc<Mutex<HashMap<i64, i64>>>,
    /// Resource payload for `PluginKind::Resource`; empty otherwise.
    payload: Vec<u8>,
    /// Cached exported functions: the call hot path never re-resolves
    /// exports by name. Cleared on disable.
    funcs: HashMap<String, TypedFunc<i64, i64>>,
}

/// The `PluxCore` kernel. Embed one per host process.
pub struct Kernel {
    engine: Engine,
    limits: Limits,
    granted: HashSet<Capability>,
    plugins: HashMap<String, Plugin>,
    /// Service name -> active providers in enable order. The last one
    /// is the current provider; disabling it restores the previous.
    services: HashMap<String, Vec<String>>,
    subscribers: Vec<Subscriber>,
    /// Notification codes posted by plugins via `pluxcore.notify`.
    notifications: Arc<Mutex<Vec<(String, i64)>>>,
    /// Host-injected network fetch handler, if any.
    net_handler: Option<NetHandler>,
    /// Registered native plugins by id.
    natives: HashMap<String, Box<dyn NativePlugin>>,
    /// Compiled-module cache keyed by SHA-256 of the Wasm bytes:
    /// installing the same plugin twice (or many copies) compiles
    /// once. Bounded by `Limits::module_cache_entries` with FIFO
    /// eviction tracked in `module_cache_order`.
    module_cache: HashMap<[u8; 32], Module>,
    module_cache_order: VecDeque<[u8; 32]>,
    cpu_mode: CpuMode,
    /// Epoch ticker thread (epoch mode only) and its stop flag.
    epoch_stop: Option<Arc<AtomicBool>>,
    epoch_ticker: Option<JoinHandle<()>>,
}

impl Drop for Kernel {
    fn drop(&mut self) {
        if let Some(stop) = &self.epoch_stop {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(ticker) = self.epoch_ticker.take() {
            let _ = ticker.join();
        }
    }
}

impl Kernel {
    /// Create a kernel granting no capabilities.
    ///
    /// # Errors
    /// Returns an error if the Wasm engine cannot be created.
    pub fn new() -> Result<Self, KernelError> {
        Self::with_grants(HashSet::new(), Limits::default())
    }

    /// Create a kernel with host-granted capabilities and limits.
    ///
    /// # Errors
    /// Returns an error if the Wasm engine cannot be created.
    pub fn with_grants(granted: HashSet<Capability>, limits: Limits) -> Result<Self, KernelError> {
        Self::build(granted, limits, false, None, CpuMode::Fuel)
    }

    /// Create a kernel with an on-disk AOT compilation cache at `dir`.
    ///
    /// The first install of a plugin compiles it and stores the
    /// compiled artifact under `dir`; later kernels (cold starts,
    /// restarts, other processes sharing the directory) load the
    /// artifact instead of recompiling, so install drops from
    /// compile time to file-read time. Cache entries are keyed by
    /// the Wasm bytes and the engine configuration, and stale or
    /// incompatible entries are ignored and rebuilt — the cache is
    /// an optimization only, never a correctness input. The
    /// directory is created if missing and must be host-private:
    /// treat it with the same trust as the plugin directory itself.
    ///
    /// # Errors
    /// Returns an error if the directory cannot be created or the
    /// Wasm engine cannot be created.
    pub fn with_aot_cache(dir: impl AsRef<Path>) -> Result<Self, KernelError> {
        Self::build(
            HashSet::new(),
            Limits::default(),
            false,
            Some(dir.as_ref().to_path_buf()),
            CpuMode::Fuel,
        )
    }

    /// Create a kernel with host-granted capabilities, limits and an
    /// on-disk AOT compilation cache. See [`Kernel::with_aot_cache`].
    ///
    /// # Errors
    /// Returns an error if the directory cannot be created or the
    /// Wasm engine cannot be created.
    pub fn with_grants_and_aot_cache(
        granted: HashSet<Capability>,
        limits: Limits,
        dir: impl AsRef<Path>,
    ) -> Result<Self, KernelError> {
        Self::build(
            granted,
            limits,
            false,
            Some(dir.as_ref().to_path_buf()),
            CpuMode::Fuel,
        )
    }

    /// Create a kernel on the Pulley interpreter instead of the JIT.
    /// This is the backend for platforms that forbid JIT compilation
    /// (iOS, Web): same plugins, same sandbox, roughly an order of
    /// magnitude slower execution.
    ///
    /// # Errors
    /// Returns an error if the Wasm engine cannot be created.
    pub fn interpreter() -> Result<Self, KernelError> {
        Self::build(HashSet::new(), Limits::default(), true, None, CpuMode::Fuel)
    }

    /// Create a kernel bounding plugin CPU by wall-clock deadline
    /// instead of fuel metering: each kernel entry (call, batch, UI
    /// read) gets `deadline` of execution, enforced by epoch
    /// interruption at 1 ms tick granularity from a host timer thread
    /// the kernel owns and stops on drop.
    ///
    /// This is the performance option: no per-instruction metering
    /// on the call hot path. The trade-off is precision — a runaway
    /// plugin is stopped within about a tick of the deadline, not at
    /// an exact instruction budget, and the budget is time, not work,
    /// so it varies with host speed. Fuel (the default) stays the
    /// right choice when deterministic limits matter more than call
    /// overhead. `limits.fuel_per_call` is ignored in this mode;
    /// `limits.memory_bytes` still applies.
    ///
    /// # Errors
    /// Returns an error if the Wasm engine cannot be created.
    pub fn with_epoch_deadline(
        granted: HashSet<Capability>,
        limits: Limits,
        deadline: Duration,
    ) -> Result<Self, KernelError> {
        let ticks = u64::try_from(deadline.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        Self::build(
            granted,
            limits,
            false,
            None,
            CpuMode::Epoch {
                ticks_per_call: ticks,
            },
        )
    }

    fn build(
        granted: HashSet<Capability>,
        limits: Limits,
        interpreter: bool,
        aot_cache_dir: Option<PathBuf>,
        cpu_mode: CpuMode,
    ) -> Result<Self, KernelError> {
        let mut config = Config::new();
        if let Some(dir) = aot_cache_dir {
            std::fs::create_dir_all(&dir).map_err(|e| KernelError::Runtime {
                id: "kernel".into(),
                message: format!("cannot create AOT cache directory {}: {e}", dir.display()),
            })?;
            // Wasmtime requires an absolute cache directory.
            let dir = std::fs::canonicalize(&dir).map_err(|e| KernelError::Runtime {
                id: "kernel".into(),
                message: format!("cannot resolve AOT cache directory {}: {e}", dir.display()),
            })?;
            let mut cache_config = CacheConfig::new();
            cache_config.with_directory(dir);
            let cache = Cache::new(cache_config).map_err(|e| KernelError::Runtime {
                id: "kernel".into(),
                message: e.to_string(),
            })?;
            config.cache(Some(cache));
        }
        match cpu_mode {
            CpuMode::Fuel => {
                config.consume_fuel(true);
            }
            CpuMode::Epoch { .. } => {
                config.epoch_interruption(true);
            }
        }
        // Compile for speed, in parallel: install latency is paid
        // once, call latency is paid forever.
        config.cranelift_opt_level(wasmtime::OptLevel::Speed);
        config.parallel_compilation(true);
        // Pooling allocator: pre-reserved instance slots make
        // instantiation and memory setup near-free on the hot path.
        let mut pooling = PoolingAllocationConfig::default();
        pooling
            .total_core_instances(1024)
            .total_memories(1024)
            .max_memory_size(limits.memory_bytes);
        config.allocation_strategy(wasmtime::InstanceAllocationStrategy::Pooling(pooling));
        if interpreter {
            let target = if cfg!(target_pointer_width = "64") {
                "pulley64"
            } else {
                "pulley32"
            };
            config.target(target).map_err(|e| KernelError::Runtime {
                id: "kernel".into(),
                message: e.to_string(),
            })?;
        }
        let engine = Engine::new(&config).map_err(|e| KernelError::Runtime {
            id: "kernel".into(),
            message: e.to_string(),
        })?;
        let (epoch_stop, epoch_ticker) = match cpu_mode {
            CpuMode::Fuel => (None, None),
            CpuMode::Epoch { .. } => {
                let stop = Arc::new(AtomicBool::new(false));
                let flag = Arc::clone(&stop);
                let ticker_engine = engine.clone();
                let ticker = std::thread::spawn(move || {
                    while !flag.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(1));
                        ticker_engine.increment_epoch();
                    }
                });
                (Some(stop), Some(ticker))
            }
        };
        Ok(Self {
            engine,
            limits,
            granted,
            plugins: HashMap::new(),
            services: HashMap::new(),
            subscribers: Vec::new(),
            notifications: Arc::new(Mutex::new(Vec::new())),
            net_handler: None,
            natives: HashMap::new(),
            module_cache: HashMap::new(),
            module_cache_order: VecDeque::new(),
            cpu_mode,
            epoch_stop,
            epoch_ticker,
        })
    }

    /// Compile Wasm bytes, reusing the bounded module cache when the
    /// same bytes were compiled before. Cache hits do not refresh
    /// eviction order (FIFO, not LRU): the cache exists to make
    /// repeat installs cheap, not to guess which modules stay hot.
    fn compile_cached(&mut self, id: &str, wasm: &[u8]) -> Result<Module, KernelError> {
        use sha2::Digest;
        let cap = self.limits.module_cache_entries;
        let key: [u8; 32] = sha2::Sha256::digest(wasm).into();
        if cap > 0
            && let Some(cached) = self.module_cache.get(&key)
        {
            return Ok(cached.clone());
        }
        let module = Module::new(&self.engine, wasm).map_err(|e| KernelError::Runtime {
            id: id.to_string(),
            message: e.to_string(),
        })?;
        if cap > 0 {
            while self.module_cache.len() >= cap {
                match self.module_cache_order.pop_front() {
                    Some(oldest) => {
                        self.module_cache.remove(&oldest);
                    }
                    None => break,
                }
            }
            self.module_cache.insert(key, module.clone());
            self.module_cache_order.push_back(key);
        }
        Ok(module)
    }

    /// Number of compiled modules currently held in the module
    /// cache, at most `Limits::module_cache_entries`.
    #[must_use]
    pub fn module_cache_len(&self) -> usize {
        self.module_cache.len()
    }

    /// Install a plugin from its manifest and Wasm bytes (binary or WAT).
    /// The plugin starts [`PluginState::Off`]; call [`Kernel::enable`].
    ///
    /// # Errors
    /// Invalid manifest, duplicate id, ungranted capability, or a module
    /// that fails to compile.
    pub fn install(&mut self, manifest: Manifest, wasm: &[u8]) -> Result<(), KernelError> {
        manifest.validate().map_err(KernelError::InvalidManifest)?;
        if self.plugins.contains_key(&manifest.id) {
            return Err(KernelError::AlreadyInstalled(manifest.id));
        }
        for capability in &manifest.capabilities {
            if !self.granted.contains(capability) {
                return Err(KernelError::CapabilityDenied {
                    id: manifest.id.clone(),
                    capability: *capability,
                });
            }
        }
        if manifest.kind == PluginKind::Native {
            return Err(KernelError::Runtime {
                id: manifest.id.clone(),
                message: "native plugins register via register_native, not install".into(),
            });
        }
        let (module, payload) = if manifest.kind == PluginKind::Resource {
            let module =
                Module::new(&self.engine, "(module)").map_err(|e| KernelError::Runtime {
                    id: manifest.id.clone(),
                    message: e.to_string(),
                })?;
            (module, wasm.to_vec())
        } else {
            let module = self.compile_cached(&manifest.id.clone(), wasm)?;
            (module, Vec::new())
        };
        self.plugins.insert(
            manifest.id.clone(),
            Plugin {
                manifest,
                state: PluginState::Off,
                module,
                store: None,
                instance: None,
                storage: Arc::new(Mutex::new(HashMap::new())),
                payload,
                funcs: HashMap::new(),
            },
        );
        Ok(())
    }

    /// Install a plugin from verified `.ppkg` package bytes.
    ///
    /// # Errors
    /// Malformed/tampered package, or any [`Kernel::install`] error.
    pub fn install_package(&mut self, bytes: &[u8]) -> Result<String, KernelError> {
        let package = package::unpack(bytes)?;
        let id = package.manifest.id.clone();
        self.install(package.manifest, &package.wasm)?;
        Ok(id)
    }

    /// Install a signed `.ppkg` package, verifying the publisher
    /// signature against trusted keys first.
    ///
    /// # Errors
    /// Untrusted signer, invalid signature, or any install error.
    pub fn install_signed_package(
        &mut self,
        signed: &[u8],
        trusted: &[ed25519_dalek::VerifyingKey],
    ) -> Result<String, KernelError> {
        let package = signing::verify_package(signed, trusted)?;
        self.install_package(package)
    }

    fn store_data(
        &self,
        id: &str,
        limits: StoreLimits,
        storage: Arc<Mutex<HashMap<i64, i64>>>,
    ) -> StoreData {
        StoreData {
            limits,
            net_url_bytes: self.limits.net_url_bytes,
            net_response_bytes: self.limits.net_response_bytes,
            storage,
            notifications: Arc::clone(&self.notifications),
            storage_entries: self.limits.storage_entries,
            notifications_queued: self.limits.notifications_queued,
            plugin_id: id.into(),
            net_handler: self.net_handler.clone(),
        }
    }

    /// Enable an installed plugin: dependencies must already be active,
    /// then the module is instantiated inside its sandbox. Host
    /// functions (`pluxcore.clock`, `pluxcore.random`) are linked only
    /// for capabilities the manifest declares and the host granted;
    /// importing one undeclared — or any unknown `pluxcore` name —
    /// fails enable and marks the plugin [`PluginState::Failed`],
    /// leaving other plugins unaffected. The instance and store are
    /// kept for the plugin's whole active life, so host functions
    /// stay callable through [`Kernel::call_i64`].
    ///
    /// # Errors
    /// Unknown id, wrong state, inactive dependency,
    /// [`KernelError::CapabilityDenied`] for an undeclared host
    /// function import, or instantiation failure (the plugin is
    /// marked [`PluginState::Failed`]).
    pub fn enable(&mut self, id: &str) -> Result<(), KernelError> {
        let plugin = self
            .plugins
            .get(id)
            .ok_or_else(|| KernelError::NotFound(id.into()))?;
        if plugin.state != PluginState::Off {
            return Err(KernelError::BadState {
                id: id.into(),
                state: plugin.state,
            });
        }
        for dependency in &plugin.manifest.requires {
            let active = self
                .plugins
                .get(dependency)
                .is_some_and(|p| p.state == PluginState::Active);
            if !active {
                return Err(KernelError::MissingDependency {
                    id: id.into(),
                    dependency: dependency.clone(),
                });
            }
        }
        if plugin.manifest.kind != PluginKind::Wasm {
            let provides = plugin.manifest.provides.clone();
            if let Some(plugin) = self.plugins.get_mut(id) {
                plugin.state = PluginState::Active;
            }
            for service in &provides {
                let owners = self.services.entry(service.clone()).or_default();
                if !owners.iter().any(|p| p == id) {
                    owners.push(id.into());
                }
            }
            return Ok(());
        }
        let declared = plugin.manifest.capabilities.clone();
        if let Some(error) = check_host_imports(id, &plugin.module, &declared, &self.granted) {
            if let Some(plugin) = self.plugins.get_mut(id) {
                plugin.state = PluginState::Failed;
            }
            return Err(error);
        }
        let limits = StoreLimitsBuilder::new()
            .memory_size(self.limits.memory_bytes)
            .build();
        let storage = self.plugins.get(id).map_or_else(
            || Arc::new(Mutex::new(HashMap::new())),
            |plugin| Arc::clone(&plugin.storage),
        );
        let mut store = Store::new(&self.engine, self.store_data(id, limits, storage));
        store.limiter(|data| &mut data.limits);
        arm_cpu(&mut store, self.cpu_mode, self.limits.fuel_per_call)
            .map_err(|e| fuel_error(id, &e))?;
        let mut linker = Linker::new(&self.engine);
        if let Err(e) = link_host_functions(&mut linker, &declared, &self.granted) {
            if let Some(plugin) = self.plugins.get_mut(id) {
                plugin.state = PluginState::Failed;
            }
            return Err(KernelError::Runtime {
                id: id.into(),
                message: e.to_string(),
            });
        }
        let plugin = self
            .plugins
            .get_mut(id)
            .ok_or_else(|| KernelError::NotFound(id.into()))?;
        plugin.state = PluginState::Pending;
        match linker.instantiate(&mut store, &plugin.module) {
            Ok(instance) => {
                plugin.store = Some(store);
                plugin.instance = Some(instance);
                plugin.state = PluginState::Active;
                for service in &plugin.manifest.provides.clone() {
                    let providers = self.services.entry(service.clone()).or_default();
                    if !providers.iter().any(|p| p == id) {
                        providers.push(id.into());
                    }
                }
                Ok(())
            }
            Err(e) => {
                plugin.state = PluginState::Failed;
                Err(KernelError::Runtime {
                    id: id.into(),
                    message: e.to_string(),
                })
            }
        }
    }

    /// Disable a plugin: its instance and registrations are revoked.
    /// Other plugins are unaffected.
    ///
    /// # Errors
    /// Unknown id.
    pub fn disable(&mut self, id: &str) -> Result<(), KernelError> {
        let dependent = self.plugins.values().find(|p| {
            p.state == PluginState::Active && p.manifest.requires.iter().any(|r| r == id)
        });
        if let Some(dependent) = dependent {
            return Err(KernelError::HasDependents {
                id: id.into(),
                dependent: dependent.manifest.id.clone(),
            });
        }
        let plugin = self
            .plugins
            .get_mut(id)
            .ok_or_else(|| KernelError::NotFound(id.into()))?;
        plugin.instance = None;
        plugin.store = None;
        plugin.funcs.clear();
        plugin.state = PluginState::Off;
        for providers in self.services.values_mut() {
            providers.retain(|owner| owner != id);
        }
        self.services.retain(|_, providers| !providers.is_empty());
        Ok(())
    }

    /// Uninstall a plugin completely.
    ///
    /// # Errors
    /// Unknown id.
    pub fn uninstall(&mut self, id: &str) -> Result<(), KernelError> {
        self.disable(id)?;
        self.plugins.remove(id);
        self.natives.remove(id);
        Ok(())
    }

    /// Enable every installed plugin in dependency order.
    /// Plugins whose dependencies fail stay `Off`; the first error
    /// is returned after attempting all that can start.
    ///
    /// # Errors
    /// The first enable error encountered, if any.
    pub fn enable_all(&mut self) -> Result<(), KernelError> {
        let mut first_error = None;
        loop {
            let ready: Vec<String> = self
                .plugins
                .values()
                .filter(|p| p.state == PluginState::Off)
                .filter(|p| {
                    p.manifest.requires.iter().all(|r| {
                        self.plugins
                            .get(r)
                            .is_some_and(|d| d.state == PluginState::Active)
                    })
                })
                .map(|p| p.manifest.id.clone())
                .collect();
            if ready.is_empty() {
                break;
            }
            for id in ready {
                if let Err(e) = self.enable(&id)
                    && first_error.is_none()
                {
                    first_error = Some(e);
                }
            }
        }
        if let Some(e) = first_error {
            return Err(e);
        }
        // Anything still Off can never start: a dependency is missing
        // or the dependency graph has a cycle. Report it instead of
        // silently succeeding with plugins left unstarted.
        let mut stuck: Vec<&Plugin> = self
            .plugins
            .values()
            .filter(|p| p.state == PluginState::Off)
            .collect();
        stuck.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        if let Some(plugin) = stuck.first() {
            let dependency = plugin
                .manifest
                .requires
                .iter()
                .find(|r| {
                    !self
                        .plugins
                        .get(*r)
                        .is_some_and(|d| d.state == PluginState::Active)
                })
                .cloned()
                .unwrap_or_default();
            return Err(KernelError::MissingDependency {
                id: plugin.manifest.id.clone(),
                dependency,
            });
        }
        Ok(())
    }

    /// Disable every active plugin, dependents before dependencies
    /// (the reverse of [`Kernel::enable_all`]).
    ///
    /// # Errors
    /// Only if active plugins form a dependency cycle, which enable
    /// order makes impossible through the public API; the first
    /// stuck plugin is reported rather than looping forever.
    pub fn disable_all(&mut self) -> Result<(), KernelError> {
        loop {
            let stoppable: Vec<String> = self
                .plugins
                .values()
                .filter(|p| p.state == PluginState::Active)
                .filter(|p| {
                    !self.plugins.values().any(|other| {
                        other.state == PluginState::Active
                            && other.manifest.requires.iter().any(|r| r == &p.manifest.id)
                    })
                })
                .map(|p| p.manifest.id.clone())
                .collect();
            if stoppable.is_empty() {
                break;
            }
            for id in stoppable {
                self.disable(&id)?;
            }
        }
        if let Some(plugin) = self
            .plugins
            .values()
            .find(|p| p.state == PluginState::Active)
        {
            let dependent = self
                .plugins
                .values()
                .find(|p| {
                    p.state == PluginState::Active
                        && p.manifest.requires.iter().any(|r| r == &plugin.manifest.id)
                })
                .map_or_else(String::new, |p| p.manifest.id.clone());
            return Err(KernelError::HasDependents {
                id: plugin.manifest.id.clone(),
                dependent,
            });
        }
        Ok(())
    }

    /// Hot-upgrade an installed plugin to a new manifest and module.
    ///
    /// The new module is validated and compiled before the old one is
    /// touched, so a bad package leaves the running plugin alone. An
    /// active plugin is stopped, swapped and restarted; if the new
    /// version fails to start, the old version is restored and
    /// restarted (rollback) and the error is returned. An inactive
    /// plugin is simply replaced and left [`PluginState::Off`].
    ///
    /// # Errors
    /// Unknown id, invalid manifest, ungranted capability, a module
    /// that fails to compile, active dependents blocking the swap,
    /// or the new version failing to enable (after rollback).
    pub fn upgrade(&mut self, manifest: Manifest, wasm: &[u8]) -> Result<(), KernelError> {
        manifest.validate().map_err(KernelError::InvalidManifest)?;
        let id = manifest.id.clone();
        let was_active = match self.plugins.get(&id) {
            Some(plugin) => plugin.state == PluginState::Active,
            None => return Err(KernelError::NotFound(id)),
        };
        for capability in &manifest.capabilities {
            if !self.granted.contains(capability) {
                return Err(KernelError::CapabilityDenied {
                    id: id.clone(),
                    capability: *capability,
                });
            }
        }
        // Compile first: nothing below may fail for a bad module.
        // Goes through the same bounded cache as install, so
        // upgrading to already-seen bytes does not recompile.
        let module = self.compile_cached(&id.clone(), wasm)?;
        if was_active {
            // Refuses while dependents are active, before any change.
            self.disable(&id)?;
        }
        let plugin = self
            .plugins
            .get_mut(&id)
            .ok_or_else(|| KernelError::NotFound(id.clone()))?;
        let old_manifest = std::mem::replace(&mut plugin.manifest, manifest);
        let old_module = std::mem::replace(&mut plugin.module, module);
        plugin.instance = None;
        plugin.store = None;
        plugin.funcs.clear();
        plugin.state = PluginState::Off;
        if !was_active {
            return Ok(());
        }
        match self.enable(&id) {
            Ok(()) => Ok(()),
            Err(e) => {
                // Roll back to the previous version and restart it.
                if let Some(plugin) = self.plugins.get_mut(&id) {
                    plugin.manifest = old_manifest;
                    plugin.module = old_module;
                    plugin.instance = None;
                    plugin.store = None;
                    plugin.state = PluginState::Off;
                }
                let _ = self.enable(&id);
                Err(e)
            }
        }
    }

    /// Hot-upgrade from verified `.ppkg` package bytes.
    ///
    /// # Errors
    /// Malformed/tampered package, or any [`Kernel::upgrade`] error.
    pub fn upgrade_package(&mut self, bytes: &[u8]) -> Result<String, KernelError> {
        let package = package::unpack(bytes)?;
        let id = package.manifest.id.clone();
        self.upgrade(package.manifest, &package.wasm)?;
        Ok(id)
    }

    /// Hot-upgrade from a signed `.ppkg` package, verifying the
    /// publisher signature against trusted keys first.
    ///
    /// # Errors
    /// Untrusted signer, invalid signature, or any upgrade error.
    pub fn upgrade_signed_package(
        &mut self,
        signed: &[u8],
        trusted: &[ed25519_dalek::VerifyingKey],
    ) -> Result<String, KernelError> {
        let package = signing::verify_package(signed, trusted)?;
        self.upgrade_package(package)
    }

    /// All installed plugins with their states, sorted by id.
    #[must_use]
    pub fn list(&self) -> Vec<(&str, PluginState)> {
        let mut out: Vec<(&str, PluginState)> = self
            .plugins
            .values()
            .map(|p| (p.manifest.id.as_str(), p.state))
            .collect();
        out.sort_by_key(|(id, _)| *id);
        out
    }

    /// Current state of a plugin, if installed.
    #[must_use]
    pub fn state(&self, id: &str) -> Option<PluginState> {
        self.plugins.get(id).map(|p| p.state)
    }

    /// Which active plugin provides a service, if any.
    #[must_use]
    pub fn service_provider(&self, service: &str) -> Option<&str> {
        self.services
            .get(service)
            .and_then(|providers| providers.last())
            .map(String::as_str)
    }

    /// Call an exported `fn(i64) -> i64` on an active plugin.
    /// Fuel and memory limits apply; a trap fails the call only.
    ///
    /// # Errors
    /// Unknown id, plugin not active, missing export, or a trap
    /// (including fuel exhaustion).
    /// Register a native plugin (compile-time linked host code).
    /// Its manifest kind is forced to [`PluginKind::Native`]; it then
    /// follows the same lifecycle as any plugin.
    ///
    /// # Errors
    /// Invalid manifest, duplicate id, or ungranted capability.
    pub fn register_native(
        &mut self,
        mut manifest: Manifest,
        plugin: Box<dyn NativePlugin>,
    ) -> Result<(), KernelError> {
        manifest.kind = PluginKind::Native;
        manifest.validate().map_err(KernelError::InvalidManifest)?;
        if self.plugins.contains_key(&manifest.id) {
            return Err(KernelError::AlreadyInstalled(manifest.id));
        }
        for capability in &manifest.capabilities {
            if !self.granted.contains(capability) {
                return Err(KernelError::CapabilityDenied {
                    id: manifest.id.clone(),
                    capability: *capability,
                });
            }
        }
        let module = Module::new(&self.engine, "(module)").map_err(|e| KernelError::Runtime {
            id: manifest.id.clone(),
            message: e.to_string(),
        })?;
        self.natives.insert(manifest.id.clone(), plugin);
        self.plugins.insert(
            manifest.id.clone(),
            Plugin {
                manifest,
                state: PluginState::Off,
                module,
                store: None,
                instance: None,
                storage: Arc::new(Mutex::new(HashMap::new())),
                payload: Vec::new(),
                funcs: HashMap::new(),
            },
        );
        Ok(())
    }

    /// Resource payload of an active resource plugin, verbatim.
    #[must_use]
    pub fn get_resource(&self, id: &str) -> Option<&[u8]> {
        self.plugins.get(id).and_then(|plugin| {
            (plugin.manifest.kind == PluginKind::Resource && plugin.state == PluginState::Active)
                .then_some(plugin.payload.as_slice())
        })
    }

    /// Ask an active Wasm plugin for its declared UI. The plugin
    /// exports `memory`, `ui_ptr() -> i32` and `ui_len() -> i32`
    /// pointing at a JSON [`UiNode`] in its memory. Renderers draw
    /// it; servers serve it as an API response.
    ///
    /// # Errors
    /// Unknown/inactive plugin, missing exports, or invalid JSON.
    pub fn call_ui(&mut self, id: &str) -> Result<UiNode, KernelError> {
        let fuel = self.limits.fuel_per_call;
        let cpu_mode = self.cpu_mode;
        let plugin = self
            .plugins
            .get_mut(id)
            .ok_or_else(|| KernelError::NotFound(id.into()))?;
        if plugin.state != PluginState::Active || plugin.manifest.kind != PluginKind::Wasm {
            return Err(KernelError::BadState {
                id: id.into(),
                state: plugin.state,
            });
        }
        let bad_state = || KernelError::BadState {
            id: id.into(),
            state: PluginState::Active,
        };
        let instance = plugin.instance.ok_or_else(bad_state)?;
        let store = plugin.store.as_mut().ok_or_else(bad_state)?;
        let runtime = |e: wasmtime::Error| KernelError::Runtime {
            id: id.into(),
            message: e.to_string(),
        };
        arm_cpu(store, cpu_mode, fuel).map_err(|e| fuel_error(id, &e))?;
        let ptr = instance
            .get_typed_func::<(), i32>(&mut *store, "ui_ptr")
            .map_err(runtime)?
            .call(&mut *store, ())
            .map_err(runtime)?;
        let len = instance
            .get_typed_func::<(), i32>(&mut *store, "ui_len")
            .map_err(runtime)?
            .call(&mut *store, ())
            .map_err(runtime)?;
        let memory =
            instance
                .get_memory(&mut *store, "memory")
                .ok_or_else(|| KernelError::Runtime {
                    id: id.into(),
                    message: "plugin does not export memory".into(),
                })?;
        let (Ok(start), Ok(len)) = (usize::try_from(ptr), usize::try_from(len)) else {
            return Err(KernelError::Runtime {
                id: id.into(),
                message: "ui_ptr/ui_len out of range".into(),
            });
        };
        if len > 1_048_576 {
            return Err(KernelError::Runtime {
                id: id.into(),
                message: "declared UI too large".into(),
            });
        }
        let mut bytes = vec![0u8; len];
        memory
            .read(&*store, start, &mut bytes)
            .map_err(|e| KernelError::Runtime {
                id: id.into(),
                message: e.to_string(),
            })?;
        serde_json::from_slice(&bytes).map_err(|e| KernelError::Runtime {
            id: id.into(),
            message: format!("invalid UiNode JSON: {e}"),
        })
    }

    /// Call an exported `fn(i64) -> i64` on an active plugin
    /// (Wasm or native). Fuel is refilled per call.
    ///
    /// # Errors
    /// Unknown/inactive plugin, missing export, or a trap.
    pub fn call_i64(&mut self, id: &str, export: &str, arg: i64) -> Result<i64, KernelError> {
        if self
            .plugins
            .get(id)
            .is_some_and(|p| p.manifest.kind == PluginKind::Native)
        {
            let state = self.plugins[id].state;
            if state != PluginState::Active {
                return Err(KernelError::BadState {
                    id: id.into(),
                    state,
                });
            }
            let native = self
                .natives
                .get_mut(id)
                .ok_or_else(|| KernelError::NotFound(id.into()))?;
            return native
                .call(export, arg)
                .map_err(|message| KernelError::Runtime {
                    id: id.into(),
                    message,
                });
        }
        let cpu_mode = self.cpu_mode;
        let fuel = self.limits.fuel_per_call;
        let plugin = self
            .plugins
            .get_mut(id)
            .ok_or_else(|| KernelError::NotFound(id.into()))?;
        if plugin.state != PluginState::Active {
            return Err(KernelError::BadState {
                id: id.into(),
                state: plugin.state,
            });
        }
        let bad_state = || KernelError::BadState {
            id: id.into(),
            state: plugin.state,
        };
        let instance = plugin.instance.ok_or_else(bad_state)?;
        if !plugin.funcs.contains_key(export) {
            let store = plugin.store.as_mut().ok_or_else(bad_state)?;
            let func = instance
                .get_typed_func::<i64, i64>(&mut *store, export)
                .map_err(|e| KernelError::Runtime {
                    id: id.into(),
                    message: e.to_string(),
                })?;
            plugin.funcs.insert(export.into(), func);
        }
        let func = plugin.funcs[export].clone();
        let store = plugin.store.as_mut().ok_or_else(bad_state)?;
        arm_cpu(store, cpu_mode, fuel).map_err(|e| fuel_error(id, &e))?;
        func.call(&mut *store, arg)
            .map_err(|e| KernelError::Runtime {
                id: id.into(),
                message: e.to_string(),
            })
    }

    /// Batch call: one kernel entry, many plugin invocations.
    /// Amortizes per-call overhead (fuel refill, dispatch) across
    /// the whole batch — the coarse-grained shape hosts should use
    /// on hot paths.
    ///
    /// # Errors
    /// Same as [`Kernel::call_i64`]; stops at the first failure.
    pub fn call_i64_batch(
        &mut self,
        id: &str,
        export: &str,
        args: &[i64],
    ) -> Result<Vec<i64>, KernelError> {
        if self
            .plugins
            .get(id)
            .is_some_and(|p| p.manifest.kind == PluginKind::Native)
        {
            let mut out = Vec::with_capacity(args.len());
            for arg in args {
                out.push(self.call_i64(id, export, *arg)?);
            }
            return Ok(out);
        }
        let cpu_mode = self.cpu_mode;
        let fuel = self.limits.fuel_per_call;
        let plugin = self
            .plugins
            .get_mut(id)
            .ok_or_else(|| KernelError::NotFound(id.into()))?;
        if plugin.state != PluginState::Active {
            return Err(KernelError::BadState {
                id: id.into(),
                state: plugin.state,
            });
        }
        let bad_state = || KernelError::BadState {
            id: id.into(),
            state: PluginState::Active,
        };
        let instance = plugin.instance.ok_or_else(bad_state)?;
        if !plugin.funcs.contains_key(export) {
            let store = plugin.store.as_mut().ok_or_else(bad_state)?;
            let func = instance
                .get_typed_func::<i64, i64>(&mut *store, export)
                .map_err(|e| KernelError::Runtime {
                    id: id.into(),
                    message: e.to_string(),
                })?;
            plugin.funcs.insert(export.into(), func);
        }
        let func = plugin.funcs[export].clone();
        let store = plugin.store.as_mut().ok_or_else(bad_state)?;
        arm_cpu(store, cpu_mode, fuel).map_err(|e| fuel_error(id, &e))?;
        let mut out = Vec::with_capacity(args.len());
        for arg in args {
            out.push(
                func.call(&mut *store, *arg)
                    .map_err(|e| KernelError::Runtime {
                        id: id.into(),
                        message: e.to_string(),
                    })?,
            );
        }
        Ok(out)
    }

    /// Subscribe the host to a topic on the event bus.
    /// Inject the host network fetch handler used by
    /// `pluxcore.net_fetch`. Without one, fetches return -1.
    /// Plugins enabled before this call keep the previous handler
    /// until re-enabled.
    pub fn set_net_handler(&mut self, handler: NetHandler) {
        self.net_handler = Some(handler);
    }

    /// Drain notification codes plugins posted via `pluxcore.notify`,
    /// as `(plugin_id, code)` pairs in posting order.
    pub fn drain_notifications(&mut self) -> Vec<(String, i64)> {
        self.notifications
            .lock()
            .map_or_else(|_| Vec::new(), |mut queue| std::mem::take(&mut *queue))
    }

    pub fn subscribe(&mut self, topic: &str, handler: impl FnMut(&Event) + Send + 'static) {
        self.subscribers.push((topic.into(), Box::new(handler)));
    }

    /// Publish an event to all subscribers of its topic.
    pub fn publish(&mut self, event: &Event) {
        for (topic, handler) in &mut self.subscribers {
            if *topic == event.topic {
                handler(event);
            }
        }
    }
}
