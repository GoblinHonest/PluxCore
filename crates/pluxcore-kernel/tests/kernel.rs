use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use pluxcore_abstractions::{Capability, Event, MANIFEST_SCHEMA, Manifest, PluginState};
use pluxcore_kernel::{Kernel, KernelError, Limits};

const GREETER_WAT: &str = r#"
(module
  (func (export "double") (param i64) (result i64)
    local.get 0
    i64.const 2
    i64.mul))
"#;

const LOOP_WAT: &str = r#"
(module
  (func (export "spin") (param i64) (result i64)
    (loop $l (br $l))
    i64.const 0))
"#;

fn manifest(id: &str) -> Manifest {
    Manifest {
        schema: MANIFEST_SCHEMA,
        id: id.into(),
        name: id.into(),
        version: "1.0.0".into(),
        requires: vec![],
        provides: vec![],
        capabilities: vec![],
    }
}

#[test]
fn install_enable_call_disable_uninstall() {
    let mut kernel = Kernel::new().unwrap();
    let mut m = manifest("acme.greeter");
    m.provides = vec!["greeter".into()];
    kernel.install(m, GREETER_WAT.as_bytes()).unwrap();
    assert_eq!(kernel.state("acme.greeter"), Some(PluginState::Off));

    kernel.enable("acme.greeter").unwrap();
    assert_eq!(kernel.state("acme.greeter"), Some(PluginState::Active));
    assert_eq!(kernel.service_provider("greeter"), Some("acme.greeter"));
    assert_eq!(kernel.call_i64("acme.greeter", "double", 21).unwrap(), 42);

    kernel.disable("acme.greeter").unwrap();
    assert_eq!(kernel.state("acme.greeter"), Some(PluginState::Off));
    assert_eq!(kernel.service_provider("greeter"), None);

    kernel.uninstall("acme.greeter").unwrap();
    assert_eq!(kernel.state("acme.greeter"), None);
}

#[test]
fn ungranted_capability_is_denied() {
    let mut kernel = Kernel::new().unwrap();
    let mut m = manifest("acme.net");
    m.capabilities = vec![Capability::Network];
    let err = kernel.install(m, GREETER_WAT.as_bytes()).unwrap_err();
    assert!(matches!(err, KernelError::CapabilityDenied { .. }));
}

#[test]
fn granted_capability_is_allowed() {
    let granted = HashSet::from([Capability::Network]);
    let mut kernel = Kernel::with_grants(granted, Limits::default()).unwrap();
    let mut m = manifest("acme.net");
    m.capabilities = vec![Capability::Network];
    kernel.install(m, GREETER_WAT.as_bytes()).unwrap();
}

#[test]
fn missing_dependency_blocks_enable() {
    let mut kernel = Kernel::new().unwrap();
    let mut m = manifest("acme.dependent");
    m.requires = vec!["acme.absent".into()];
    kernel.install(m, GREETER_WAT.as_bytes()).unwrap();
    let err = kernel.enable("acme.dependent").unwrap_err();
    assert!(matches!(err, KernelError::MissingDependency { .. }));
}

#[test]
fn infinite_loop_is_fuel_limited_not_host_fatal() {
    let limits = Limits {
        fuel_per_call: 100_000,
        ..Limits::default()
    };
    let mut kernel = Kernel::with_grants(HashSet::new(), limits).unwrap();
    kernel
        .install(manifest("acme.loop"), LOOP_WAT.as_bytes())
        .unwrap();
    kernel.enable("acme.loop").unwrap();
    assert!(kernel.call_i64("acme.loop", "spin", 0).is_err());
    // Kernel still usable afterwards.
    kernel
        .install(manifest("acme.greeter"), GREETER_WAT.as_bytes())
        .unwrap();
    kernel.enable("acme.greeter").unwrap();
    assert_eq!(kernel.call_i64("acme.greeter", "double", 2).unwrap(), 4);
}

#[test]
fn event_bus_delivers_to_subscribers() {
    let mut kernel = Kernel::new().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    kernel.subscribe("order.created", move |event: &Event| {
        sink.lock().unwrap().push(event.payload.clone());
    });
    kernel.publish(&Event {
        topic: "order.created".into(),
        source: "host".into(),
        payload: "{\"id\":1}".into(),
    });
    kernel.publish(&Event {
        topic: "other".into(),
        source: "host".into(),
        payload: "ignored".into(),
    });
    assert_eq!(*seen.lock().unwrap(), vec!["{\"id\":1}".to_string()]);
}

#[test]
fn enable_all_respects_dependency_order_and_disable_is_protected() {
    let mut kernel = Kernel::new().unwrap();
    let mut dependent = manifest("acme.dependent");
    dependent.requires = vec!["acme.base".into()];
    // Install dependent first: order of installation must not matter.
    kernel.install(dependent, GREETER_WAT.as_bytes()).unwrap();
    kernel
        .install(manifest("acme.base"), GREETER_WAT.as_bytes())
        .unwrap();
    kernel.enable_all().unwrap();
    assert_eq!(kernel.state("acme.base"), Some(PluginState::Active));
    assert_eq!(kernel.state("acme.dependent"), Some(PluginState::Active));
    assert_eq!(
        kernel.list(),
        vec![
            ("acme.base", PluginState::Active),
            ("acme.dependent", PluginState::Active),
        ]
    );
    // Base cannot stop while dependent is active.
    assert!(matches!(
        kernel.disable("acme.base"),
        Err(KernelError::HasDependents { .. })
    ));
    kernel.disable("acme.dependent").unwrap();
    kernel.disable("acme.base").unwrap();
}

const TRIPLE_WAT: &str = r#"
(module
  (func (export "double") (param i64) (result i64)
    local.get 0
    i64.const 3
    i64.mul))
"#;

#[test]
fn enable_all_reports_dependency_cycle_instead_of_silent_ok() {
    let mut kernel = Kernel::new().unwrap();
    let mut a = manifest("acme.a");
    a.requires = vec!["acme.b".into()];
    let mut b = manifest("acme.b");
    b.requires = vec!["acme.a".into()];
    kernel.install(a, GREETER_WAT.as_bytes()).unwrap();
    kernel.install(b, GREETER_WAT.as_bytes()).unwrap();
    assert!(matches!(
        kernel.enable_all(),
        Err(KernelError::MissingDependency { .. })
    ));
    assert_eq!(kernel.state("acme.a"), Some(PluginState::Off));
    assert_eq!(kernel.state("acme.b"), Some(PluginState::Off));
}

#[test]
fn enable_all_reports_missing_dependency() {
    let mut kernel = Kernel::new().unwrap();
    let mut m = manifest("acme.dependent");
    m.requires = vec!["acme.absent".into()];
    kernel.install(m, GREETER_WAT.as_bytes()).unwrap();
    kernel
        .install(manifest("acme.base"), GREETER_WAT.as_bytes())
        .unwrap();
    assert!(matches!(
        kernel.enable_all(),
        Err(KernelError::MissingDependency { .. })
    ));
    // The plugin that could start still did.
    assert_eq!(kernel.state("acme.base"), Some(PluginState::Active));
}

#[test]
fn disable_all_stops_dependents_first() {
    let mut kernel = Kernel::new().unwrap();
    let mut dependent = manifest("acme.dependent");
    dependent.requires = vec!["acme.base".into()];
    dependent.provides = vec!["dependent".into()];
    kernel.install(dependent, GREETER_WAT.as_bytes()).unwrap();
    let mut base = manifest("acme.base");
    base.provides = vec!["base".into()];
    kernel.install(base, GREETER_WAT.as_bytes()).unwrap();
    kernel.enable_all().unwrap();
    kernel.disable_all().unwrap();
    assert_eq!(kernel.state("acme.base"), Some(PluginState::Off));
    assert_eq!(kernel.state("acme.dependent"), Some(PluginState::Off));
    assert_eq!(kernel.service_provider("base"), None);
    assert_eq!(kernel.service_provider("dependent"), None);
}

#[test]
fn service_provider_is_restored_when_top_provider_disables() {
    let mut kernel = Kernel::new().unwrap();
    for id in ["acme.first", "acme.second"] {
        let mut m = manifest(id);
        m.provides = vec!["greeter".into()];
        kernel.install(m, GREETER_WAT.as_bytes()).unwrap();
        kernel.enable(id).unwrap();
    }
    assert_eq!(kernel.service_provider("greeter"), Some("acme.second"));
    kernel.disable("acme.second").unwrap();
    // The still-active first provider takes over again.
    assert_eq!(kernel.service_provider("greeter"), Some("acme.first"));
}

#[test]
fn upgrade_hot_swaps_active_plugin() {
    let mut kernel = Kernel::new().unwrap();
    kernel
        .install(manifest("acme.greeter"), GREETER_WAT.as_bytes())
        .unwrap();
    kernel.enable("acme.greeter").unwrap();
    assert_eq!(kernel.call_i64("acme.greeter", "double", 21).unwrap(), 42);

    let mut v2 = manifest("acme.greeter");
    v2.version = "2.0.0".into();
    kernel.upgrade(v2, TRIPLE_WAT.as_bytes()).unwrap();
    assert_eq!(kernel.state("acme.greeter"), Some(PluginState::Active));
    assert_eq!(kernel.call_i64("acme.greeter", "double", 21).unwrap(), 63);
}

#[test]
fn upgrade_with_bad_module_keeps_old_version_running() {
    let mut kernel = Kernel::new().unwrap();
    kernel
        .install(manifest("acme.greeter"), GREETER_WAT.as_bytes())
        .unwrap();
    kernel.enable("acme.greeter").unwrap();
    assert!(
        kernel
            .upgrade(manifest("acme.greeter"), b"not wasm at all")
            .is_err()
    );
    assert_eq!(kernel.state("acme.greeter"), Some(PluginState::Active));
    assert_eq!(kernel.call_i64("acme.greeter", "double", 21).unwrap(), 42);
}

#[test]
fn upgrade_rolls_back_when_new_version_cannot_start() {
    let mut kernel = Kernel::new().unwrap();
    kernel
        .install(manifest("acme.greeter"), GREETER_WAT.as_bytes())
        .unwrap();
    kernel.enable("acme.greeter").unwrap();

    let mut v2 = manifest("acme.greeter");
    v2.version = "2.0.0".into();
    v2.requires = vec!["acme.absent".into()];
    assert!(matches!(
        kernel.upgrade(v2, TRIPLE_WAT.as_bytes()),
        Err(KernelError::MissingDependency { .. })
    ));
    // Rolled back: old version active again with old behavior.
    assert_eq!(kernel.state("acme.greeter"), Some(PluginState::Active));
    assert_eq!(kernel.call_i64("acme.greeter", "double", 21).unwrap(), 42);
}

#[test]
fn upgrade_is_refused_while_dependents_are_active() {
    let mut kernel = Kernel::new().unwrap();
    kernel
        .install(manifest("acme.base"), GREETER_WAT.as_bytes())
        .unwrap();
    let mut dependent = manifest("acme.dependent");
    dependent.requires = vec!["acme.base".into()];
    kernel.install(dependent, GREETER_WAT.as_bytes()).unwrap();
    kernel.enable_all().unwrap();
    assert!(matches!(
        kernel.upgrade(manifest("acme.base"), TRIPLE_WAT.as_bytes()),
        Err(KernelError::HasDependents { .. })
    ));
    assert_eq!(kernel.call_i64("acme.base", "double", 21).unwrap(), 42);
}

#[test]
fn upgrade_unknown_plugin_is_not_found() {
    let mut kernel = Kernel::new().unwrap();
    assert!(matches!(
        kernel.upgrade(manifest("acme.ghost"), GREETER_WAT.as_bytes()),
        Err(KernelError::NotFound(_))
    ));
}
