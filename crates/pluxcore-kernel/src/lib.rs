//! `PluxCore` microkernel.
//!
//! The kernel does exactly five things: load plugins, manage their
//! lifecycle, run them in a Wasm sandbox, guard capabilities, and route
//! plugin communication. No business, no UI, no network — those are
//! plugins and hosts.
//!
//! Everything is a plugin, including the UI, everywhere.

#![forbid(unsafe_code)]

pub mod package;
pub mod signing;

use std::collections::{HashMap, HashSet};

use pluxcore_abstractions::{Capability, Event, Manifest, PluginState};
use wasmtime::{Config, Engine, Instance, Linker, Module, Store, StoreLimits, StoreLimitsBuilder};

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
    /// The plugin requested a capability the host did not grant.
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
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel_per_call: 10_000_000,
            memory_bytes: 64 * 1024 * 1024,
        }
    }
}

type Subscriber = (String, Box<dyn FnMut(&Event) + Send>);

struct Plugin {
    manifest: Manifest,
    state: PluginState,
    module: Module,
    store: Option<Store<StoreLimits>>,
    instance: Option<Instance>,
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
        let mut config = Config::new();
        config.consume_fuel(true);
        let engine = Engine::new(&config).map_err(|e| KernelError::Runtime {
            id: "kernel".into(),
            message: e.to_string(),
        })?;
        Ok(Self {
            engine,
            limits,
            granted,
            plugins: HashMap::new(),
            services: HashMap::new(),
            subscribers: Vec::new(),
        })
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
        let module = Module::new(&self.engine, wasm).map_err(|e| KernelError::Runtime {
            id: manifest.id.clone(),
            message: e.to_string(),
        })?;
        self.plugins.insert(
            manifest.id.clone(),
            Plugin {
                manifest,
                state: PluginState::Off,
                module,
                store: None,
                instance: None,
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

    /// Enable an installed plugin: dependencies must already be active,
    /// then the module is instantiated inside its sandbox.
    ///
    /// # Errors
    /// Unknown id, wrong state, inactive dependency, or instantiation
    /// failure (the plugin is marked [`PluginState::Failed`]).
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
        let limits = StoreLimitsBuilder::new()
            .memory_size(self.limits.memory_bytes)
            .build();
        let mut store = Store::new(&self.engine, limits);
        store.limiter(|l| l);
        let _ = store.set_fuel(self.limits.fuel_per_call);
        let linker = Linker::new(&self.engine);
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
        let module = Module::new(&self.engine, wasm).map_err(|e| KernelError::Runtime {
            id: id.clone(),
            message: e.to_string(),
        })?;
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
    pub fn call_i64(&mut self, id: &str, export: &str, arg: i64) -> Result<i64, KernelError> {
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
        let store = plugin.store.as_mut().ok_or_else(bad_state)?;
        let func = instance
            .get_typed_func::<i64, i64>(&mut *store, export)
            .map_err(|e| KernelError::Runtime {
                id: id.into(),
                message: e.to_string(),
            })?;
        let _ = store.set_fuel(self.limits.fuel_per_call);
        func.call(&mut *store, arg)
            .map_err(|e| KernelError::Runtime {
                id: id.into(),
                message: e.to_string(),
            })
    }

    /// Subscribe the host to a topic on the event bus.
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
