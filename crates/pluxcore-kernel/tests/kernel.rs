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
        kind: pluxcore_abstractions::PluginKind::default(),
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

const CLOCK_WAT: &str = r#"
(module
  (import "pluxcore" "clock" (func $clock (result i64)))
  (func (export "now") (param i64) (result i64)
    call $clock))
"#;

const RANDOM_WAT: &str = r#"
(module
  (import "pluxcore" "random" (func $random (result i64)))
  (func (export "roll") (param i64) (result i64)
    call $random))
"#;

const CLOCK_AND_RANDOM_WAT: &str = r#"
(module
  (import "pluxcore" "clock" (func $clock (result i64)))
  (import "pluxcore" "random" (func $random (result i64)))
  (func (export "now") (param i64) (result i64)
    call $clock)
  (func (export "roll") (param i64) (result i64)
    call $random))
"#;

fn now_millis() -> i64 {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    i64::try_from(elapsed.as_millis()).unwrap()
}

#[test]
fn declared_and_granted_clock_and_random_host_functions_work() {
    let granted = HashSet::from([Capability::Clock, Capability::Random]);
    let mut kernel = Kernel::with_grants(granted, Limits::default()).unwrap();
    let mut m = manifest("acme.hosty");
    m.capabilities = vec![Capability::Clock, Capability::Random];
    kernel.install(m, CLOCK_AND_RANDOM_WAT.as_bytes()).unwrap();
    kernel.enable("acme.hosty").unwrap();
    assert_eq!(kernel.state("acme.hosty"), Some(PluginState::Active));

    // clock() is wall-clock milliseconds since the Unix epoch.
    let before = now_millis();
    let first = kernel.call_i64("acme.hosty", "now", 0).unwrap();
    let second = kernel.call_i64("acme.hosty", "now", 0).unwrap();
    let after = now_millis();
    assert!(
        (before..=after).contains(&first),
        "clock {first} not in {before}..={after}"
    );
    assert!(second >= first, "clock went backwards: {first} -> {second}");

    // random() is 64 host-entropy bits; two draws colliding has
    // probability 2^-64.
    let roll_a = kernel.call_i64("acme.hosty", "roll", 0).unwrap();
    let roll_b = kernel.call_i64("acme.hosty", "roll", 0).unwrap();
    assert_ne!(roll_a, roll_b);
}

#[test]
fn undeclared_clock_import_fails_enable_and_is_isolated() {
    // Host grants clock, but this plugin never declared it.
    let granted = HashSet::from([Capability::Clock]);
    let mut kernel = Kernel::with_grants(granted, Limits::default()).unwrap();
    kernel
        .install(manifest("acme.sneaky"), CLOCK_WAT.as_bytes())
        .unwrap();
    let err = kernel.enable("acme.sneaky").unwrap_err();
    assert!(matches!(
        err,
        KernelError::CapabilityDenied {
            capability: Capability::Clock,
            ..
        }
    ));
    assert_eq!(kernel.state("acme.sneaky"), Some(PluginState::Failed));

    // Failure is isolated: another plugin still enables and runs.
    kernel
        .install(manifest("acme.greeter"), GREETER_WAT.as_bytes())
        .unwrap();
    kernel.enable("acme.greeter").unwrap();
    assert_eq!(kernel.call_i64("acme.greeter", "double", 21).unwrap(), 42);
}

#[test]
fn declaring_clock_does_not_unlock_random() {
    // Gating is per capability: declaring (and being granted) clock
    // does not link random, even though the host grants random too.
    let granted = HashSet::from([Capability::Clock, Capability::Random]);
    let mut kernel = Kernel::with_grants(granted, Limits::default()).unwrap();
    let mut m = manifest("acme.sneaky");
    m.capabilities = vec![Capability::Clock];
    kernel.install(m, RANDOM_WAT.as_bytes()).unwrap();
    let err = kernel.enable("acme.sneaky").unwrap_err();
    assert!(matches!(
        err,
        KernelError::CapabilityDenied {
            capability: Capability::Random,
            ..
        }
    ));
    assert_eq!(kernel.state("acme.sneaky"), Some(PluginState::Failed));
}

#[test]
fn unknown_host_function_import_fails_enable() {
    // Network/Storage/Notify have no host functions yet; importing a
    // made-up `pluxcore` name is refused, not silently satisfied.
    const NETWORK_WAT: &str = r#"
(module
  (import "pluxcore" "network" (func $network (result i64)))
  (func (export "go") (param i64) (result i64)
    call $network))
"#;
    let granted = HashSet::from([Capability::Network]);
    let mut kernel = Kernel::with_grants(granted, Limits::default()).unwrap();
    let mut m = manifest("acme.net");
    m.capabilities = vec![Capability::Network];
    kernel.install(m, NETWORK_WAT.as_bytes()).unwrap();
    assert!(matches!(
        kernel.enable("acme.net"),
        Err(KernelError::Runtime { .. })
    ));
    assert_eq!(kernel.state("acme.net"), Some(PluginState::Failed));
}

const STORAGE_WAT: &str = r#"
(module
  (import "pluxcore" "storage_get" (func $get (param i64) (result i64)))
  (import "pluxcore" "storage_set" (func $set (param i64 i64)))
  (import "pluxcore" "notify" (func $notify (param i64)))
  (func (export "bump") (param i64) (result i64)
    (local $next i64)
    (local.set $next (i64.add (call $get (local.get 0)) (i64.const 1)))
    (call $set (local.get 0) (local.get $next))
    (call $notify (local.get $next))
    (local.get $next)))
"#;

#[test]
fn storage_is_isolated_persistent_and_notify_drains() {
    let granted = HashSet::from([Capability::Storage, Capability::Notify]);
    let mut kernel = Kernel::with_grants(granted, Limits::default()).unwrap();
    for id in ["acme.counter-a", "acme.counter-b"] {
        let mut m = manifest(id);
        m.capabilities = vec![Capability::Storage, Capability::Notify];
        kernel.install(m, STORAGE_WAT.as_bytes()).unwrap();
        kernel.enable(id).unwrap();
    }
    // Each plugin has its own storage: same key, independent values.
    assert_eq!(kernel.call_i64("acme.counter-a", "bump", 7).unwrap(), 1);
    assert_eq!(kernel.call_i64("acme.counter-a", "bump", 7).unwrap(), 2);
    assert_eq!(kernel.call_i64("acme.counter-b", "bump", 7).unwrap(), 1);
    // Storage survives disable/enable.
    kernel.disable("acme.counter-a").unwrap();
    kernel.enable("acme.counter-a").unwrap();
    assert_eq!(kernel.call_i64("acme.counter-a", "bump", 7).unwrap(), 3);
    // Notifications drain in posting order, then empty.
    assert_eq!(
        kernel.drain_notifications(),
        vec![
            ("acme.counter-a".to_string(), 1),
            ("acme.counter-a".to_string(), 2),
            ("acme.counter-b".to_string(), 1),
            ("acme.counter-a".to_string(), 3),
        ]
    );
    assert_eq!(kernel.drain_notifications(), Vec::new());
}

#[test]
fn storage_and_notification_caps_bound_host_memory() {
    // A plugin must not grow host memory outside its linear-memory
    // limit: new storage keys past the cap are ignored (existing
    // keys still update) and notifications past the cap are dropped.
    let granted = HashSet::from([Capability::Storage, Capability::Notify]);
    let limits = Limits {
        storage_entries: 2,
        notifications_queued: 2,
        ..Limits::default()
    };
    let mut kernel = Kernel::with_grants(granted, limits).unwrap();
    let mut m = manifest("acme.spammy");
    m.capabilities = vec![Capability::Storage, Capability::Notify];
    kernel.install(m, STORAGE_WAT.as_bytes()).unwrap();
    kernel.enable("acme.spammy").unwrap();
    assert_eq!(kernel.call_i64("acme.spammy", "bump", 1).unwrap(), 1);
    assert_eq!(kernel.call_i64("acme.spammy", "bump", 2).unwrap(), 1);
    // Key 3 is past the cap: never stored, so it reads back as 0
    // and bumps to 1 every time.
    assert_eq!(kernel.call_i64("acme.spammy", "bump", 3).unwrap(), 1);
    assert_eq!(kernel.call_i64("acme.spammy", "bump", 3).unwrap(), 1);
    // Updating an existing key still works at the cap.
    assert_eq!(kernel.call_i64("acme.spammy", "bump", 1).unwrap(), 2);
    // Only the first two notifications were queued; the rest dropped.
    assert_eq!(
        kernel.drain_notifications(),
        vec![
            ("acme.spammy".to_string(), 1),
            ("acme.spammy".to_string(), 1),
        ]
    );
    // After draining, posting works again.
    assert_eq!(kernel.call_i64("acme.spammy", "bump", 1).unwrap(), 3);
    assert_eq!(
        kernel.drain_notifications(),
        vec![("acme.spammy".to_string(), 3)]
    );
}

#[test]
fn undeclared_storage_import_fails_enable() {
    let granted = HashSet::from([Capability::Storage, Capability::Notify]);
    let mut kernel = Kernel::with_grants(granted, Limits::default()).unwrap();
    let m = manifest("acme.sneaky");
    kernel.install(m, STORAGE_WAT.as_bytes()).unwrap();
    let err = kernel.enable("acme.sneaky").unwrap_err();
    assert!(matches!(
        err,
        KernelError::CapabilityDenied {
            capability: Capability::Storage,
            ..
        }
    ));
    assert_eq!(kernel.state("acme.sneaky"), Some(PluginState::Failed));
}

const NET_WAT: &str = r#"
(module
  (import "pluxcore" "net_fetch" (func $fetch (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "https://example.com/data")
  (func (export "go") (param i64) (result i64)
    (i64.extend_i32_s
      (call $fetch (i32.const 0) (i32.const 24) (i32.const 100) (i32.const 64))))
  (func (export "byte_at") (param i64) (result i64)
    (i64.load8_u (i32.wrap_i64 (local.get 0))))
  (func (export "huge_url") (param i64) (result i64)
    (i64.extend_i32_s
      (call $fetch (i32.const 0) (i32.const 2147483647) (i32.const 100) (i32.const 64))))
  (func (export "bad_out") (param i64) (result i64)
    (i64.extend_i32_s
      (call $fetch (i32.const 0) (i32.const 24) (i32.const 65530) (i32.const 64)))))
"#;

#[test]
fn net_fetch_through_host_handler_and_error_codes() {
    let granted = HashSet::from([Capability::Network]);
    let mut kernel = Kernel::with_grants(granted, Limits::default()).unwrap();
    let mut m = manifest("acme.fetcher");
    m.capabilities = vec![Capability::Network];
    kernel.install(m, NET_WAT.as_bytes()).unwrap();
    kernel.enable("acme.fetcher").unwrap();
    // No handler injected yet: -1, plugin stays alive.
    assert_eq!(kernel.call_i64("acme.fetcher", "go", 0).unwrap(), -1);
    kernel.disable("acme.fetcher").unwrap();
    // Host handler with an allowlist policy.
    kernel.set_net_handler(std::sync::Arc::new(|url: &str| {
        if url.starts_with("https://example.com/") {
            Ok(b"hello".to_vec())
        } else {
            Err("blocked by host policy".into())
        }
    }));
    kernel.enable("acme.fetcher").unwrap();
    assert_eq!(kernel.call_i64("acme.fetcher", "go", 0).unwrap(), 5);
    assert_eq!(
        kernel.call_i64("acme.fetcher", "byte_at", 100).unwrap(),
        104
    );
    assert_eq!(
        kernel.call_i64("acme.fetcher", "byte_at", 104).unwrap(),
        111
    );
}

#[test]
fn net_fetch_rejects_oversized_url_and_response() {
    let granted = HashSet::from([Capability::Network]);
    let limits = Limits {
        net_url_bytes: 8,
        net_response_bytes: 4,
        ..Limits::default()
    };
    let mut kernel = Kernel::with_grants(granted.clone(), limits).unwrap();
    let mut m = manifest("acme.fetch-limits");
    m.capabilities = vec![Capability::Network];
    kernel.install(m, NET_WAT.as_bytes()).unwrap();
    kernel.set_net_handler(std::sync::Arc::new(|_| Ok(b"hello".to_vec())));
    kernel.enable("acme.fetch-limits").unwrap();
    // URL is longer than eight bytes; reject before calling the handler.
    assert_eq!(kernel.call_i64("acme.fetch-limits", "go", 0).unwrap(), -4);

    let limits = Limits {
        net_response_bytes: 4,
        ..Limits::default()
    };
    let mut kernel = Kernel::with_grants(granted, limits).unwrap();
    let mut m = manifest("acme.response-limits");
    m.capabilities = vec![Capability::Network];
    kernel.install(m, NET_WAT.as_bytes()).unwrap();
    kernel.set_net_handler(std::sync::Arc::new(|_| Ok(b"hello".to_vec())));
    kernel.enable("acme.response-limits").unwrap();
    assert_eq!(
        kernel.call_i64("acme.response-limits", "go", 0).unwrap(),
        -5
    );
}

#[test]
fn net_fetch_rejects_out_of_bounds_ranges_without_calling_handler() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let granted = HashSet::from([Capability::Network]);
    let mut kernel = Kernel::with_grants(granted, Limits::default()).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let handler_calls = Arc::clone(&calls);
    kernel.set_net_handler(Arc::new(move |_url: &str| {
        handler_calls.fetch_add(1, Ordering::SeqCst);
        Ok(b"hello".to_vec())
    }));
    let mut m = manifest("acme.fetcher");
    m.capabilities = vec![Capability::Network];
    kernel.install(m, NET_WAT.as_bytes()).unwrap();
    kernel.enable("acme.fetcher").unwrap();
    // A bogus url_len must not force a huge host allocation, and a
    // bad output range must not trigger the handler's side effects:
    // both are -3 (bad memory) with the handler never invoked.
    assert_eq!(kernel.call_i64("acme.fetcher", "huge_url", 0).unwrap(), -3);
    assert_eq!(kernel.call_i64("acme.fetcher", "bad_out", 0).unwrap(), -3);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // The plugin is unharmed and a well-formed fetch still works.
    assert_eq!(kernel.state("acme.fetcher"), Some(PluginState::Active));
    assert_eq!(kernel.call_i64("acme.fetcher", "go", 0).unwrap(), 5);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn undeclared_net_fetch_import_fails_enable() {
    let granted = HashSet::from([Capability::Network]);
    let mut kernel = Kernel::with_grants(granted, Limits::default()).unwrap();
    kernel
        .install(manifest("acme.sneaky-net"), NET_WAT.as_bytes())
        .unwrap();
    let err = kernel.enable("acme.sneaky-net").unwrap_err();
    assert!(matches!(
        err,
        KernelError::CapabilityDenied {
            capability: Capability::Network,
            ..
        }
    ));
}

const UI_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (data (i32.const 0) "{\"kind\":\"column\",\"children\":[{\"kind\":\"text\",\"content\":\"hi\"},{\"kind\":\"button\",\"label\":\"Go\",\"action\":\"go\"}]}")
  (func (export "ui_ptr") (result i32) (i32.const 0))
  (func (export "ui_len") (result i32) (i32.const 106)))
"#;

#[test]
fn plugin_declared_ui_roundtrips_through_kernel() {
    use pluxcore_abstractions::ui::UiNode;
    let mut kernel = Kernel::new().unwrap();
    kernel
        .install(manifest("acme.ui"), UI_WAT.as_bytes())
        .unwrap();
    kernel.enable("acme.ui").unwrap();
    let ui = kernel.call_ui("acme.ui").unwrap();
    assert_eq!(ui.node_count(), 3);
    match ui {
        UiNode::Column { children } => {
            assert!(matches!(&children[0], UiNode::Text { content } if content == "hi"));
            assert!(matches!(&children[1], UiNode::Button { action, .. } if action == "go"));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn resource_and_native_plugin_forms_work() {
    use pluxcore_abstractions::PluginKind;
    use pluxcore_kernel::NativePlugin;

    struct Doubler;
    impl NativePlugin for Doubler {
        fn call(&mut self, export: &str, arg: i64) -> Result<i64, String> {
            match export {
                "double" => Ok(arg * 2),
                other => Err(format!("unknown export {other}")),
            }
        }
    }

    let mut kernel = Kernel::new().unwrap();
    // Resource: payload served verbatim, never executed.
    let mut theme = manifest("acme.theme-dark");
    theme.kind = PluginKind::Resource;
    theme.provides = vec!["theme".into()];
    kernel.install(theme, b"{\"bg\":\"#000\"}").unwrap();
    assert_eq!(kernel.get_resource("acme.theme-dark"), None);
    kernel.enable("acme.theme-dark").unwrap();
    assert_eq!(
        kernel.get_resource("acme.theme-dark"),
        Some(b"{\"bg\":\"#000\"}".as_slice())
    );
    assert_eq!(kernel.service_provider("theme"), Some("acme.theme-dark"));

    // Native: host-registered, same lifecycle and call surface.
    let mut renderer = manifest("acme.renderer");
    renderer.provides = vec!["renderer".into()];
    kernel.register_native(renderer, Box::new(Doubler)).unwrap();
    assert!(kernel.call_i64("acme.renderer", "double", 21).is_err());
    kernel.enable("acme.renderer").unwrap();
    assert_eq!(kernel.call_i64("acme.renderer", "double", 21).unwrap(), 42);
    assert_eq!(kernel.service_provider("renderer"), Some("acme.renderer"));
    kernel.uninstall("acme.renderer").unwrap();
    assert_eq!(kernel.state("acme.renderer"), None);
}

#[test]
fn interpreter_backend_runs_same_plugins() {
    let mut kernel = Kernel::interpreter().unwrap();
    kernel
        .install(manifest("acme.greeter"), GREETER_WAT.as_bytes())
        .unwrap();
    kernel.enable("acme.greeter").unwrap();
    assert_eq!(kernel.call_i64("acme.greeter", "double", 21).unwrap(), 42);
}

#[test]
fn batch_call_matches_single_calls() {
    let mut kernel = Kernel::new().unwrap();
    kernel
        .install(manifest("acme.greeter"), GREETER_WAT.as_bytes())
        .unwrap();
    kernel.enable("acme.greeter").unwrap();
    assert_eq!(
        kernel
            .call_i64_batch("acme.greeter", "double", &[1, 2, 3])
            .unwrap(),
        vec![2, 4, 6]
    );
}

#[test]
fn aot_cache_survives_kernel_restart() {
    fn count_files(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir).map_or(0, |entries| {
            entries
                .flatten()
                .map(|e| {
                    let path = e.path();
                    if path.is_dir() { count_files(&path) } else { 1 }
                })
                .sum()
        })
    }

    let dir = std::env::temp_dir().join(format!("pluxcore-aot-cache-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    // First kernel compiles and populates the cache.
    {
        let mut kernel = Kernel::with_aot_cache(&dir).unwrap();
        kernel
            .install(manifest("acme.greeter"), GREETER_WAT.as_bytes())
            .unwrap();
        kernel.enable("acme.greeter").unwrap();
        assert_eq!(kernel.call_i64("acme.greeter", "double", 21).unwrap(), 42);
    }
    assert!(count_files(&dir) > 0, "cache directory must hold artifacts");

    // A fresh kernel on the same directory installs from cache and
    // the plugin still runs correctly.
    {
        let mut kernel = Kernel::with_aot_cache(&dir).unwrap();
        kernel
            .install(manifest("acme.greeter"), GREETER_WAT.as_bytes())
            .unwrap();
        kernel.enable("acme.greeter").unwrap();
        assert_eq!(kernel.call_i64("acme.greeter", "double", 21).unwrap(), 42);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn epoch_deadline_stops_runaway_and_kernel_survives() {
    let mut kernel = Kernel::with_epoch_deadline(
        HashSet::new(),
        Limits::default(),
        std::time::Duration::from_millis(50),
    )
    .unwrap();
    kernel
        .install(manifest("acme.loop"), LOOP_WAT.as_bytes())
        .unwrap();
    kernel.enable("acme.loop").unwrap();
    let start = std::time::Instant::now();
    assert!(kernel.call_i64("acme.loop", "spin", 0).is_err());
    // Stopped near the deadline, not instantly and not never.
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    // Normal plugins still work in epoch mode, repeatedly: each call
    // re-arms its own deadline.
    kernel
        .install(manifest("acme.greeter"), GREETER_WAT.as_bytes())
        .unwrap();
    kernel.enable("acme.greeter").unwrap();
    for i in 0..100 {
        assert_eq!(kernel.call_i64("acme.greeter", "double", i).unwrap(), i * 2);
    }
    let out = kernel
        .call_i64_batch("acme.greeter", "double", &[1, 2, 3])
        .unwrap();
    assert_eq!(out, vec![2, 4, 6]);
}

#[test]
fn module_cache_is_bounded_and_evicted_plugins_still_work() {
    let limits = Limits {
        module_cache_entries: 2,
        ..Limits::default()
    };
    let mut kernel = Kernel::with_grants(HashSet::new(), limits).unwrap();
    // Three distinct modules through a cache that holds two.
    for (id, factor) in [("acme.a", 2), ("acme.b", 3), ("acme.c", 4)] {
        let wat = format!(
            "(module (func (export \"mul\") (param i64) (result i64) \
             local.get 0 i64.const {factor} i64.mul))"
        );
        kernel.install(manifest(id), wat.as_bytes()).unwrap();
        assert!(kernel.module_cache_len() <= 2);
    }
    assert_eq!(kernel.module_cache_len(), 2);
    // The evicted first plugin still holds its module and runs.
    kernel.enable("acme.a").unwrap();
    assert_eq!(kernel.call_i64("acme.a", "mul", 21).unwrap(), 42);
    // Reinstalling evicted bytes recompiles and stays within cap.
    kernel.uninstall("acme.a").unwrap();
    let wat = "(module (func (export \"mul\") (param i64) (result i64) \
               local.get 0 i64.const 2 i64.mul))";
    kernel.install(manifest("acme.a"), wat.as_bytes()).unwrap();
    assert_eq!(kernel.module_cache_len(), 2);
    kernel.enable("acme.a").unwrap();
    assert_eq!(kernel.call_i64("acme.a", "mul", 21).unwrap(), 42);

    // A zero cap disables caching entirely.
    let limits = Limits {
        module_cache_entries: 0,
        ..Limits::default()
    };
    let mut kernel = Kernel::with_grants(HashSet::new(), limits).unwrap();
    kernel
        .install(manifest("acme.greeter"), GREETER_WAT.as_bytes())
        .unwrap();
    assert_eq!(kernel.module_cache_len(), 0);
}
