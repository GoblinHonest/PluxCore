//! The `.ppkg` plugin package format.
//!
//! Layout: magic `PPKG`, format version, manifest JSON, Wasm bytes,
//! and a SHA-256 over everything before it. Tampered or truncated
//! packages are rejected before the kernel ever sees them.

use pluxcore_abstractions::Manifest;
use sha2::{Digest, Sha256};

use crate::KernelError;

const MAGIC: &[u8; 4] = b"PPKG";
const FORMAT_VERSION: u32 = 1;
const HASH_LEN: usize = 32;

/// A verified plugin package, ready to install.
#[derive(Debug, Clone)]
pub struct Package {
    /// Plugin manifest from the package.
    pub manifest: Manifest,
    /// Wasm module bytes (binary or WAT).
    pub wasm: Vec<u8>,
}

/// Pack a manifest and Wasm module into `.ppkg` bytes.
///
/// # Errors
/// Returns an error if the manifest cannot be serialized.
pub fn pack(manifest: &Manifest, wasm: &[u8]) -> Result<Vec<u8>, KernelError> {
    let manifest_json = serde_json::to_vec(manifest).map_err(|e| KernelError::Package {
        message: e.to_string(),
    })?;
    let mut out = Vec::with_capacity(16 + manifest_json.len() + wasm.len() + HASH_LEN);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(
        &u32::try_from(manifest_json.len())
            .map_err(|_| KernelError::Package {
                message: "manifest too large".into(),
            })?
            .to_le_bytes(),
    );
    out.extend_from_slice(&manifest_json);
    out.extend_from_slice(
        &u32::try_from(wasm.len())
            .map_err(|_| KernelError::Package {
                message: "wasm module too large".into(),
            })?
            .to_le_bytes(),
    );
    out.extend_from_slice(wasm);
    let hash = Sha256::digest(&out);
    out.extend_from_slice(&hash);
    Ok(out)
}

/// Unpack and verify `.ppkg` bytes.
///
/// # Errors
/// Bad magic, unsupported format version, truncation, hash mismatch,
/// or an unparsable manifest.
pub fn unpack(bytes: &[u8]) -> Result<Package, KernelError> {
    let fail = |message: &str| KernelError::Package {
        message: message.into(),
    };
    if bytes.len() < 16 + HASH_LEN {
        return Err(fail("package too short"));
    }
    let (body, hash) = bytes.split_at(bytes.len() - HASH_LEN);
    if Sha256::digest(body).as_slice() != hash {
        return Err(fail("hash mismatch: package tampered or corrupted"));
    }
    if &body[0..4] != MAGIC {
        return Err(fail("bad magic: not a .ppkg package"));
    }
    let version = u32::from_le_bytes(body[4..8].try_into().map_err(|_| fail("truncated"))?);
    if version != FORMAT_VERSION {
        return Err(KernelError::Package {
            message: format!("unsupported package format version {version}"),
        });
    }
    let manifest_len =
        u32::from_le_bytes(body[8..12].try_into().map_err(|_| fail("truncated"))?) as usize;
    // Checked arithmetic: a crafted length near u32::MAX must be a
    // clean error on 32-bit targets too, never an overflow panic.
    let manifest_end = 12usize
        .checked_add(manifest_len)
        .ok_or_else(|| fail("manifest length overflow"))?;
    if manifest_end
        .checked_add(4)
        .is_none_or(|end| body.len() < end)
    {
        return Err(fail("truncated manifest"));
    }
    let manifest: Manifest =
        serde_json::from_slice(&body[12..manifest_end]).map_err(|e| KernelError::Package {
            message: format!("invalid manifest json: {e}"),
        })?;
    let wasm_len = u32::from_le_bytes(
        body[manifest_end..manifest_end + 4]
            .try_into()
            .map_err(|_| fail("truncated"))?,
    ) as usize;
    let wasm_start = manifest_end + 4;
    if wasm_start
        .checked_add(wasm_len)
        .is_none_or(|end| body.len() != end)
    {
        return Err(fail("truncated or trailing wasm bytes"));
    }
    Ok(Package {
        manifest,
        wasm: body[wasm_start..].to_vec(),
    })
}
