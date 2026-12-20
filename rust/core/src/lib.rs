//! PluxCore native core: the kernel, exposed to Kotlin/Swift via UniFFI.
//!
//! Coarse-grained bridge APIs only: one call, one whole job.
//! The kernel itself lives in `pluxcore-kernel`; this crate is the
//! client-host binding layer.

use std::sync::Mutex;

use pluxcore_kernel::Kernel;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

uniffi::setup_scaffolding!();

/// Errors crossing the UniFFI bridge.
#[derive(Debug, uniffi::Error)]
pub enum CoreError {
    /// Kernel operation failed; message is human-readable.
    Kernel { message: String },
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::Kernel { message } => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for CoreError {}

impl From<pluxcore_kernel::KernelError> for CoreError {
    fn from(e: pluxcore_kernel::KernelError) -> Self {
        CoreError::Kernel {
            message: e.to_string(),
        }
    }
}

/// Smoke-test entry point proving the bridge works end to end.
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// A live PluxCore kernel handle for the client host.
#[derive(uniffi::Object)]
pub struct KernelHandle {
    inner: Mutex<Kernel>,
}

#[uniffi::export]
impl KernelHandle {
    /// Create a kernel with no granted capabilities.
    #[uniffi::constructor]
    pub fn new() -> Result<Self, CoreError> {
        Ok(Self {
            inner: Mutex::new(Kernel::new()?),
        })
    }

    /// Hot-install a `.ppkg` plugin package; returns the plugin id.
    pub fn install_package(&self, package: Vec<u8>) -> Result<String, CoreError> {
        Ok(self.lock()?.install_package(&package)?)
    }

    /// Enable an installed plugin.
    pub fn enable(&self, id: String) -> Result<(), CoreError> {
        Ok(self.lock()?.enable(&id)?)
    }

    /// Disable a plugin.
    pub fn disable(&self, id: String) -> Result<(), CoreError> {
        Ok(self.lock()?.disable(&id)?)
    }

    /// Uninstall a plugin.
    pub fn uninstall(&self, id: String) -> Result<(), CoreError> {
        Ok(self.lock()?.uninstall(&id)?)
    }

    /// Call an exported `fn(i64) -> i64` on an active plugin.
    pub fn call_i64(&self, id: String, export: String, arg: i64) -> Result<i64, CoreError> {
        Ok(self.lock()?.call_i64(&id, &export, arg)?)
    }

    /// Installed plugins as `id:State` lines, sorted by id.
    pub fn list_plugins(&self) -> Result<Vec<String>, CoreError> {
        Ok(self
            .lock()?
            .list()
            .iter()
            .map(|(id, state)| format!("{id}:{state:?}"))
            .collect())
    }
}

impl KernelHandle {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Kernel>, CoreError> {
        self.inner.lock().map_err(|_| CoreError::Kernel {
            message: "kernel lock poisoned".into(),
        })
    }
}
