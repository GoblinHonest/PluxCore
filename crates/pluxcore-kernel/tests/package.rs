use pluxcore_abstractions::{MANIFEST_SCHEMA, Manifest, PluginState};
use pluxcore_kernel::Kernel;
use pluxcore_kernel::package::{pack, unpack};

const WAT: &str = r#"(module (func (export "double") (param i64) (result i64)
  local.get 0 i64.const 2 i64.mul))"#;

fn manifest() -> Manifest {
    Manifest {
        schema: MANIFEST_SCHEMA,
        id: "acme.greeter".into(),
        name: "Greeter".into(),
        version: "1.0.0".into(),
        requires: vec![],
        provides: vec!["greeter".into()],
        capabilities: vec![],
    }
}

#[test]
fn pack_unpack_roundtrip() {
    let bytes = pack(&manifest(), WAT.as_bytes()).unwrap();
    let package = unpack(&bytes).unwrap();
    assert_eq!(package.manifest.id, "acme.greeter");
    assert_eq!(package.wasm, WAT.as_bytes());
}

#[test]
fn tampered_package_is_rejected() {
    let mut bytes = pack(&manifest(), WAT.as_bytes()).unwrap();
    let last = bytes.len() - 40;
    bytes[last] ^= 0xFF;
    assert!(unpack(&bytes).is_err());
}

#[test]
fn truncated_package_is_rejected() {
    let bytes = pack(&manifest(), WAT.as_bytes()).unwrap();
    assert!(unpack(&bytes[..bytes.len() / 2]).is_err());
}

#[test]
fn install_package_end_to_end() {
    let bytes = pack(&manifest(), WAT.as_bytes()).unwrap();
    let mut kernel = Kernel::new().unwrap();
    let id = kernel.install_package(&bytes).unwrap();
    kernel.enable(&id).unwrap();
    assert_eq!(kernel.state(&id), Some(PluginState::Active));
    assert_eq!(kernel.call_i64(&id, "double", 21).unwrap(), 42);
}
