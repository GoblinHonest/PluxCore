//! `pluxcore-pack`: manifest.json + plugin.wasm -> plugin.ppkg.
//!
//! Usage:
//!   pluxcore-pack <manifest.json> <plugin.wasm> [out.ppkg]
//!   pluxcore-pack --sign <keyfile> <manifest.json> <plugin.wasm> [out.ppkg]
//!   pluxcore-pack --keygen <keyfile>
//!
//! The key file holds a 32-byte Ed25519 seed as hex. Keep it secret;
//! hosts trust the matching public key printed by --keygen.

#![forbid(unsafe_code)]

use pluxcore_abstractions::Manifest;
use pluxcore_kernel::{package, signing};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(message) = run(&args) {
        eprintln!("pluxcore-pack: {message}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<(), String> {
    match args {
        [flag, keyfile] if flag == "--keygen" => keygen(keyfile),
        [flag, keyfile, manifest, wasm] if flag == "--sign" => {
            pack(manifest, wasm, None, Some(keyfile))
        }
        [flag, keyfile, manifest, wasm, out] if flag == "--sign" => {
            pack(manifest, wasm, Some(out), Some(keyfile))
        }
        [manifest, wasm] => pack(manifest, wasm, None, None),
        [manifest, wasm, out] => pack(manifest, wasm, Some(out), None),
        _ => Err("usage: pluxcore-pack [--sign keyfile] <manifest.json> <plugin.wasm> [out.ppkg]\n       pluxcore-pack --keygen <keyfile>".into()),
    }
}

fn pack(
    manifest_path: &str,
    wasm_path: &str,
    out: Option<&String>,
    keyfile: Option<&String>,
) -> Result<(), String> {
    let manifest_text =
        std::fs::read_to_string(manifest_path).map_err(|e| format!("{manifest_path}: {e}"))?;
    let manifest: Manifest =
        serde_json::from_str(&manifest_text).map_err(|e| format!("{manifest_path}: {e}"))?;
    manifest.validate().map_err(|e| format!("manifest: {e}"))?;
    let wasm = std::fs::read(wasm_path).map_err(|e| format!("{wasm_path}: {e}"))?;
    let mut bytes = package::pack(&manifest, &wasm).map_err(|e| e.to_string())?;
    if let Some(keyfile) = keyfile {
        let key = load_key(keyfile)?;
        bytes = signing::sign_package(&bytes, &key);
    }
    let default_out = format!("{}.ppkg", manifest.id);
    let out_path = out.map_or(default_out.as_str(), String::as_str);
    std::fs::write(out_path, &bytes).map_err(|e| format!("{out_path}: {e}"))?;
    println!(
        "packed {} v{} -> {out_path} ({} bytes{})",
        manifest.id,
        manifest.version,
        bytes.len(),
        if keyfile.is_some() { ", signed" } else { "" }
    );
    Ok(())
}

fn keygen(keyfile: &str) -> Result<(), String> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| e.to_string())?;
    let hex = to_hex(&seed);
    std::fs::write(keyfile, &hex).map_err(|e| format!("{keyfile}: {e}"))?;
    let key = ed25519_dalek::SigningKey::from_bytes(&seed);
    let public = to_hex(&key.verifying_key().to_bytes());
    println!("secret seed written to {keyfile} (keep it secret)");
    println!("public key (give this to hosts): {public}");
    Ok(())
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut acc, b| {
        let _ = write!(acc, "{b:02x}");
        acc
    })
}

fn load_key(keyfile: &str) -> Result<ed25519_dalek::SigningKey, String> {
    let hex = std::fs::read_to_string(keyfile).map_err(|e| format!("{keyfile}: {e}"))?;
    let hex = hex.trim();
    if hex.len() != 64 {
        return Err(format!("{keyfile}: expected 64 hex chars"));
    }
    let mut seed = [0u8; 32];
    for (i, pair) in hex.as_bytes().chunks(2).enumerate() {
        let text = std::str::from_utf8(pair).map_err(|e| e.to_string())?;
        seed[i] = u8::from_str_radix(text, 16).map_err(|e| e.to_string())?;
    }
    Ok(ed25519_dalek::SigningKey::from_bytes(&seed))
}
