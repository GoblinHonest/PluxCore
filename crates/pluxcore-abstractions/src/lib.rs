//! `PluxCore` contracts — the only crate plugin authors depend on.
//!
//! Everything is a plugin, including the UI, everywhere. The kernel
//! (`pluxcore-kernel`) implements these contracts; hosts embed the kernel.
//! This crate contains no runtime, no I/O and no business logic.

#![forbid(unsafe_code)]

pub mod ui;

use serde::{Deserialize, Serialize};

/// Current manifest schema version understood by the kernel.
pub const MANIFEST_SCHEMA: u32 = 1;

/// Wasm import module name for kernel host functions.
///
/// A plugin imports host functions as `(import "pluxcore" "clock" ...)`.
/// The kernel links a host function only when the manifest declares the
/// matching [`Capability`] and the host granted it; importing one
/// without declaring it makes enable fail.
pub const HOST_MODULE: &str = "pluxcore";

/// Host function name for [`Capability::Clock`]:
/// `clock() -> i64`, milliseconds since the Unix epoch (UTC).
pub const HOST_CLOCK: &str = "clock";

/// Host function name for [`Capability::Random`]:
/// `random() -> i64`, 64 bits from the host operating system's
/// entropy source, reinterpreted as a signed integer (full `i64`
/// range, negative values included; mask or take a remainder for a
/// bounded range).
pub const HOST_RANDOM: &str = "random";

/// `pluxcore.storage_get(key: i64) -> i64`: read this plugin's own
/// isolated key-value storage; missing keys read as 0. Needs
/// [`Capability::Storage`].
pub const HOST_STORAGE_GET: &str = "storage_get";

/// `pluxcore.storage_set(key: i64, value: i64)`: write this plugin's
/// own isolated key-value storage. The kernel caps entries per
/// plugin (`Limits::storage_entries`, default 4096): a new key past
/// the cap is ignored, updating an existing key always works.
/// Needs [`Capability::Storage`].
pub const HOST_STORAGE_SET: &str = "storage_set";

/// `pluxcore.notify(code: i64)`: post a notification code to the host.
/// The kernel caps the queued codes (`Limits::notifications_queued`,
/// default 1024): posting past the cap drops the new code until the
/// host drains the queue. Needs [`Capability::Notify`].
pub const HOST_NOTIFY: &str = "notify";

/// `pluxcore.net_fetch(url_ptr, url_len, out_ptr, out_cap) -> i32`:
/// fetch a URL through the host-injected handler. The plugin exports
/// `memory`; the URL is read from it and the response body written
/// back, truncated to `out_cap`. Returns bytes written, or a
/// negative code: -1 no handler, -2 handler error, -3 bad memory
/// (either range outside the plugin's memory; rejected before the
/// handler runs), -4 URL exceeds the configured limit, -5 response
/// exceeds the configured limit.
/// The kernel itself never touches the network — the host handler
/// owns policy (allowlists, auth, rate limits). Needs
/// [`Capability::Network`].
pub const HOST_NET_FETCH: &str = "net_fetch";

/// A plugin manifest: identity, dependencies and capability requests.
///
/// Capabilities are *requested* here and *granted* by the host. A plugin
/// can never use a capability it did not declare.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// Schema version; must equal [`MANIFEST_SCHEMA`].
    pub schema: u32,
    /// Unique plugin id, e.g. `acme.greeter`. Lowercase, dot-separated.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Semantic version string.
    pub version: String,
    /// Plugin ids that must be active before this plugin enables.
    #[serde(default)]
    pub requires: Vec<String>,
    /// Service names this plugin provides to others.
    #[serde(default)]
    pub provides: Vec<String>,
    /// Capabilities this plugin requests.
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    /// Plugin form. Defaults to Wasm for older manifests.
    #[serde(default)]
    pub kind: PluginKind,
}

/// The three plugin forms.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PluginKind {
    /// Sandboxed Wasm module (the main form).
    #[default]
    Wasm,
    /// Compile-time linked native code registered by the host
    /// (renderers, hardware access). Trusted, not sandboxed.
    Native,
    /// Static resources only: themes, language packs, assets.
    /// The package payload is served verbatim, never executed.
    Resource,
}

/// A capability a plugin may request. The host decides what to grant.
///
/// Tiers: pure compute needs nothing; controlled capabilities need a
/// manifest declaration plus host approval; system capabilities are
/// never available to Wasm plugins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    /// Outbound network access through the host-injected fetch
    /// handler via the [`HOST_NET_FETCH`] host function. The kernel
    /// never touches the network itself.
    Network,
    /// Private sandboxed key-value storage via the
    /// [`HOST_STORAGE_GET`] / [`HOST_STORAGE_SET`] host functions.
    Storage,
    /// Post notification codes to the host via the [`HOST_NOTIFY`]
    /// host function.
    Notify,
    /// Read the wall clock via the [`HOST_CLOCK`] host function:
    /// `clock() -> i64`, milliseconds since the Unix epoch.
    Clock,
    /// Access host randomness via the [`HOST_RANDOM`] host function:
    /// `random() -> i64`, 64 bits from the host OS entropy source.
    Random,
}

/// Plugin lifecycle states. Transitions are owned by the kernel:
/// `Off -> Pending -> Active`, `Active -> Off` on disable,
/// any state -> `Failed` on error, `Off -> Disposed` on uninstall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PluginState {
    /// Installed but not running.
    Off,
    /// Enabling: dependencies resolving, instance starting.
    Pending,
    /// Running and callable.
    Active,
    /// Failed to enable or crashed; isolated from other plugins.
    Failed,
    /// Uninstalled; all registrations revoked.
    Disposed,
}

/// An event on the kernel event bus. Plugins never talk to each other
/// directly; they publish and subscribe through the kernel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    /// Topic, e.g. `order.created`.
    pub topic: String,
    /// Publisher plugin id, or `host`.
    pub source: String,
    /// Opaque payload (JSON by convention).
    pub payload: String,
}

impl Manifest {
    /// Validate structural rules the kernel relies on.
    ///
    /// # Errors
    /// Returns a human-readable reason when the manifest is invalid.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != MANIFEST_SCHEMA {
            return Err(format!(
                "unsupported manifest schema {} (kernel understands {MANIFEST_SCHEMA})",
                self.schema
            ));
        }
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
        {
            return Err(format!("invalid plugin id: {:?}", self.id));
        }
        if self.name.is_empty() || self.version.is_empty() {
            return Err("name and version must not be empty".into());
        }
        if self.requires.iter().any(|r| r == &self.id) {
            return Err("a plugin cannot require itself".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Manifest {
        Manifest {
            schema: MANIFEST_SCHEMA,
            id: "acme.greeter".into(),
            name: "Greeter".into(),
            version: "1.0.0".into(),
            requires: vec![],
            provides: vec!["greeter".into()],
            capabilities: vec![Capability::Clock],
            kind: PluginKind::default(),
        }
    }

    #[test]
    fn valid_manifest_passes() {
        assert!(manifest().validate().is_ok());
    }

    #[test]
    fn bad_id_rejected() {
        let mut m = manifest();
        m.id = "Acme Greeter!".into();
        assert!(m.validate().is_err());
    }

    #[test]
    fn wrong_schema_rejected() {
        let mut m = manifest();
        m.schema = 99;
        assert!(m.validate().is_err());
    }
}
