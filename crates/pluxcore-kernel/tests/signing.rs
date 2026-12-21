use ed25519_dalek::SigningKey;
use pluxcore_abstractions::{MANIFEST_SCHEMA, Manifest, PluginState};
use pluxcore_kernel::Kernel;
use pluxcore_kernel::package::pack;
use pluxcore_kernel::signing::{sign_package, verify_package};

const WAT: &str = r#"(module (func (export "double") (param i64) (result i64)
  local.get 0 i64.const 2 i64.mul))"#;

fn signed_package(key: &SigningKey) -> Vec<u8> {
    let manifest = Manifest {
        schema: MANIFEST_SCHEMA,
        id: "acme.greeter".into(),
        name: "Greeter".into(),
        version: "1.0.0".into(),
        requires: vec![],
        provides: vec![],
        capabilities: vec![],
        kind: pluxcore_abstractions::PluginKind::default(),
    };
    sign_package(&pack(&manifest, WAT.as_bytes()).unwrap(), key)
}

#[test]
fn trusted_signature_installs() {
    let key = SigningKey::from_bytes(&[7u8; 32]);
    let signed = signed_package(&key);
    let mut kernel = Kernel::new().unwrap();
    let id = kernel
        .install_signed_package(&signed, &[key.verifying_key()])
        .unwrap();
    kernel.enable(&id).unwrap();
    assert_eq!(kernel.state(&id), Some(PluginState::Active));
    assert_eq!(kernel.call_i64(&id, "double", 21).unwrap(), 42);
}

#[test]
fn untrusted_signer_is_rejected() {
    let key = SigningKey::from_bytes(&[7u8; 32]);
    let other = SigningKey::from_bytes(&[9u8; 32]);
    let signed = signed_package(&key);
    assert!(verify_package(&signed, &[other.verifying_key()]).is_err());
}

#[test]
fn tampered_signed_package_is_rejected() {
    let key = SigningKey::from_bytes(&[7u8; 32]);
    let mut signed = signed_package(&key);
    signed[20] ^= 0xFF;
    assert!(verify_package(&signed, &[key.verifying_key()]).is_err());
}
