use pluxcore_abstractions::{MANIFEST_SCHEMA, Manifest, PluginState};
use pluxcore_kernel::Kernel;
use pluxcore_kernel::package::{pack, unpack};
use sha2::{Digest, Sha256};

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
        kind: pluxcore_abstractions::PluginKind::default(),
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

/// Adversarial: packages come from untrusted publishers, so every
/// truncation and every single-byte corruption must be a clean
/// error — never a panic, never a partial accept.
#[test]
fn every_truncation_and_byte_flip_is_rejected() {
    let bytes = pack(&manifest(), WAT.as_bytes()).unwrap();
    for len in 0..bytes.len() {
        assert!(
            unpack(&bytes[..len]).is_err(),
            "truncation to {len} accepted"
        );
    }
    for i in 0..bytes.len() {
        let mut corrupted = bytes.clone();
        corrupted[i] ^= 0x01;
        assert!(unpack(&corrupted).is_err(), "byte flip at {i} accepted");
    }
}

/// A crafted package with a valid hash but absurd length fields
/// (near `u32::MAX`) must error cleanly, including on 32-bit targets
/// where the length arithmetic could overflow.
#[test]
fn crafted_huge_lengths_with_valid_hash_are_rejected() {
    let valid = pack(&manifest(), WAT.as_bytes()).unwrap();
    let manifest_len = u32::from_le_bytes(valid[8..12].try_into().unwrap()) as usize;
    for offset in [8, 12 + manifest_len] {
        let mut crafted = valid.clone();
        crafted[offset..offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let digest = Sha256::digest(&crafted[..crafted.len() - 32]);
        let hash_start = crafted.len() - 32;
        crafted[hash_start..].copy_from_slice(&digest);
        assert!(
            unpack(&crafted).is_err(),
            "huge length at {offset} accepted"
        );
    }
}
