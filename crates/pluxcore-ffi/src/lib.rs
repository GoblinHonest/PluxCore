//! C ABI for embedding the `PluxCore` kernel.
//!
//! This is the only crate where `unsafe` is allowed, and only at the
//! FFI boundary. Every function validates pointers before use and
//! never lets a panic cross into the host.
//!
//! Return codes: `0` success, negative on error. Use
//! `pluxcore_last_error` for a human-readable message.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_longlong};
use std::ptr;
use std::sync::Mutex;

use pluxcore_kernel::Kernel;

/// Opaque kernel handle.
pub struct PluxCoreKernel {
    inner: Mutex<Kernel>,
}

static LAST_ERROR: Mutex<Option<CString>> = Mutex::new(None);

fn set_error(message: String) -> c_int {
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = CString::new(message).ok();
    }
    -1
}

/// Create a kernel. Returns null on failure.
///
/// # Safety
/// The returned handle must be freed with `pluxcore_kernel_free`.
#[unsafe(no_mangle)]
pub extern "C" fn pluxcore_kernel_new() -> *mut PluxCoreKernel {
    match Kernel::new() {
        Ok(kernel) => Box::into_raw(Box::new(PluxCoreKernel {
            inner: Mutex::new(kernel),
        })),
        Err(e) => {
            set_error(e.to_string());
            ptr::null_mut()
        }
    }
}

/// Free a kernel created by `pluxcore_kernel_new`.
///
/// # Safety
/// `kernel` must come from `pluxcore_kernel_new` and not be used after.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pluxcore_kernel_free(kernel: *mut PluxCoreKernel) {
    if !kernel.is_null() {
        // SAFETY: caller guarantees the handle came from pluxcore_kernel_new.
        drop(unsafe { Box::from_raw(kernel) });
    }
}

/// Install a `.ppkg` package (not yet enabled).
///
/// # Safety
/// `kernel` must be valid; `bytes` must point to `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pluxcore_install_package(
    kernel: *mut PluxCoreKernel,
    bytes: *const u8,
    len: usize,
) -> c_int {
    if kernel.is_null() || bytes.is_null() {
        return set_error("null argument".into());
    }
    // SAFETY: caller guarantees validity per the contract above.
    let kernel = unsafe { &*kernel };
    let bytes = unsafe { std::slice::from_raw_parts(bytes, len) };
    match kernel.inner.lock() {
        Ok(mut inner) => match inner.install_package(bytes) {
            Ok(_) => 0,
            Err(e) => set_error(e.to_string()),
        },
        Err(_) => set_error("kernel lock poisoned".into()),
    }
}

/// Enable an installed plugin by id.
///
/// # Safety
/// `kernel` must be valid; `id` must be a NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pluxcore_enable(kernel: *mut PluxCoreKernel, id: *const c_char) -> c_int {
    with_id(kernel, id, pluxcore_kernel::Kernel::enable)
}

/// Disable a plugin by id.
///
/// # Safety
/// `kernel` must be valid; `id` must be a NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pluxcore_disable(kernel: *mut PluxCoreKernel, id: *const c_char) -> c_int {
    with_id(kernel, id, pluxcore_kernel::Kernel::disable)
}

/// Uninstall a plugin by id.
///
/// # Safety
/// `kernel` must be valid; `id` must be a NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pluxcore_uninstall(
    kernel: *mut PluxCoreKernel,
    id: *const c_char,
) -> c_int {
    with_id(kernel, id, pluxcore_kernel::Kernel::uninstall)
}

/// Call an exported `fn(i64) -> i64` on an active plugin.
/// Returns 0 and writes the result to `out` on success.
///
/// # Safety
/// `kernel` and `out` must be valid; `id` and `export` must be
/// NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pluxcore_call_i64(
    kernel: *mut PluxCoreKernel,
    id: *const c_char,
    export: *const c_char,
    arg: c_longlong,
    out: *mut c_longlong,
) -> c_int {
    if kernel.is_null() || id.is_null() || export.is_null() || out.is_null() {
        return set_error("null argument".into());
    }
    // SAFETY: caller guarantees validity per the contract above.
    let kernel = unsafe { &*kernel };
    let (Ok(id), Ok(export)) = (
        unsafe { CStr::from_ptr(id) }.to_str(),
        unsafe { CStr::from_ptr(export) }.to_str(),
    ) else {
        return set_error("invalid UTF-8".into());
    };
    match kernel.inner.lock() {
        Ok(mut inner) => match inner.call_i64(id, export, arg) {
            Ok(value) => {
                // SAFETY: out checked non-null; caller guarantees writable.
                unsafe { *out = value };
                0
            }
            Err(e) => set_error(e.to_string()),
        },
        Err(_) => set_error("kernel lock poisoned".into()),
    }
}

/// Last error message, or null. Valid until the next FFI call.
#[unsafe(no_mangle)]
pub extern "C" fn pluxcore_last_error() -> *const c_char {
    match LAST_ERROR.lock() {
        Ok(slot) => slot.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
        Err(_) => ptr::null(),
    }
}

fn with_id(
    kernel: *mut PluxCoreKernel,
    id: *const c_char,
    op: impl FnOnce(&mut Kernel, &str) -> Result<(), pluxcore_kernel::KernelError>,
) -> c_int {
    if kernel.is_null() || id.is_null() {
        return set_error("null argument".into());
    }
    // SAFETY: caller guarantees validity per each function's contract.
    let kernel = unsafe { &*kernel };
    let Ok(id) = unsafe { CStr::from_ptr(id) }.to_str() else {
        return set_error("invalid UTF-8".into());
    };
    match kernel.inner.lock() {
        Ok(mut inner) => match op(&mut inner, id) {
            Ok(()) => 0,
            Err(e) => set_error(e.to_string()),
        },
        Err(_) => set_error("kernel lock poisoned".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pluxcore_abstractions::{MANIFEST_SCHEMA, Manifest};
    use pluxcore_kernel::package::pack;
    use std::ffi::CString;

    #[test]
    fn ffi_roundtrip() {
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
        let wat = br#"(module (func (export "double") (param i64) (result i64)
            local.get 0 i64.const 2 i64.mul))"#;
        let package = pack(&manifest, wat).unwrap();

        let kernel = pluxcore_kernel_new();
        assert!(!kernel.is_null());
        // SAFETY: kernel and buffers are valid for this test.
        unsafe {
            assert_eq!(
                pluxcore_install_package(kernel, package.as_ptr(), package.len()),
                0
            );
            let id = CString::new("acme.greeter").unwrap();
            assert_eq!(pluxcore_enable(kernel, id.as_ptr()), 0);
            let export = CString::new("double").unwrap();
            let mut out: c_longlong = 0;
            assert_eq!(
                pluxcore_call_i64(kernel, id.as_ptr(), export.as_ptr(), 21, &raw mut out),
                0
            );
            assert_eq!(out, 42);
            assert_eq!(pluxcore_uninstall(kernel, id.as_ptr()), 0);
            // Unknown plugin reports an error instead of crashing.
            assert_ne!(pluxcore_enable(kernel, id.as_ptr()), 0);
            assert!(!pluxcore_last_error().is_null());
            pluxcore_kernel_free(kernel);
        }
    }
}
