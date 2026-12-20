//! Plugin package signing (Ed25519).
//!
//! A signed package is the `.ppkg` bytes followed by a 64-byte
//! signature and the signer's 32-byte public key. Hosts keep a list of
//! trusted publisher keys; unsigned or untrusted packages are rejected
//! when the host requires signatures.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};

use crate::KernelError;

const SIGNATURE_LEN: usize = 64;
const PUBLIC_KEY_LEN: usize = 32;

/// Sign `.ppkg` package bytes with a publisher key.
#[must_use]
pub fn sign_package(package: &[u8], key: &SigningKey) -> Vec<u8> {
    let signature = key.sign(package);
    let mut out = Vec::with_capacity(package.len() + SIGNATURE_LEN + PUBLIC_KEY_LEN);
    out.extend_from_slice(package);
    out.extend_from_slice(&signature.to_bytes());
    out.extend_from_slice(key.verifying_key().as_bytes());
    out
}

/// Verify a signed package against trusted publisher keys.
/// Returns the inner `.ppkg` bytes on success.
///
/// # Errors
/// Too short, untrusted signer, or invalid signature.
pub fn verify_package<'a>(
    signed: &'a [u8],
    trusted: &[VerifyingKey],
) -> Result<&'a [u8], KernelError> {
    let fail = |message: &str| KernelError::Package {
        message: message.into(),
    };
    if signed.len() < SIGNATURE_LEN + PUBLIC_KEY_LEN {
        return Err(fail("signed package too short"));
    }
    let (package, rest) = signed.split_at(signed.len() - SIGNATURE_LEN - PUBLIC_KEY_LEN);
    let (signature_bytes, key_bytes) = rest.split_at(SIGNATURE_LEN);
    let key = VerifyingKey::from_bytes(
        key_bytes
            .try_into()
            .map_err(|_| fail("invalid public key"))?,
    )
    .map_err(|_| fail("invalid public key"))?;
    if !trusted.contains(&key) {
        return Err(fail("untrusted publisher key"));
    }
    let signature = Signature::from_bytes(
        signature_bytes
            .try_into()
            .map_err(|_| fail("invalid signature"))?,
    );
    key.verify(package, &signature)
        .map_err(|_| fail("signature verification failed"))?;
    Ok(package)
}
