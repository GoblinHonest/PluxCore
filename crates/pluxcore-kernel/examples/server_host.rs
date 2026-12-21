//! Minimal server host: embed the kernel, hot-install a plugin package,
//! call it, hot-uninstall it — no host restart, no redeploy.
//!
//! Run: `cargo run --example server_host`

use pluxcore_abstractions::{Event, MANIFEST_SCHEMA, Manifest};
use pluxcore_kernel::Kernel;
use pluxcore_kernel::package::pack;

const PRICING_WAT: &str = r#"
(module
  ;; price(cents) -> cents with 10% tax, integer math
  (func (export "price_with_tax") (param i64) (result i64)
    local.get 0
    local.get 0
    i64.const 10
    i64.div_s
    i64.add))
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut kernel = Kernel::new()?;
    kernel.subscribe("order.created", |event: &Event| {
        println!(
            "[host] event {} from {}: {}",
            event.topic, event.source, event.payload
        );
    });

    // A pricing plugin arrives as a .ppkg package and is hot-installed.
    let manifest = Manifest {
        schema: MANIFEST_SCHEMA,
        id: "acme.pricing".into(),
        name: "Pricing".into(),
        version: "1.0.0".into(),
        requires: vec![],
        provides: vec!["pricing".into()],
        capabilities: vec![],
        kind: pluxcore_abstractions::PluginKind::default(),
    };
    let package = pack(&manifest, PRICING_WAT.as_bytes())?;
    let id = kernel.install_package(&package)?;
    kernel.enable(&id)?;
    println!("[host] plugin {id} active, provides pricing");

    let total = kernel.call_i64(&id, "price_with_tax", 10_000)?;
    println!("[host] price_with_tax(10000) = {total}");

    kernel.publish(&Event {
        topic: "order.created".into(),
        source: id.clone(),
        payload: format!("{{\"total\":{total}}}"),
    });

    // Hot-uninstall: host keeps running.
    kernel.uninstall(&id)?;
    println!("[host] plugin {id} uninstalled, host still running");
    Ok(())
}
