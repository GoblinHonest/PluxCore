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
