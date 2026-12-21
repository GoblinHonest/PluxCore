//! `PluxCore` server host.
//!
//! Embeds the kernel and exposes plugin management over HTTP:
//! hot-install `.ppkg` packages, enable/disable/uninstall, call
//! exports — no host restart, no redeploy. Docker-ready.
//!
//! Env: `PLUXCORE_ADDR` (default `127.0.0.1:7788`),
//! `PLUXCORE_PLUGIN_DIR` (optional; `.ppkg` files installed at boot),
//! `PLUXCORE_CACHE_DIR` (optional; on-disk AOT compilation cache so
//! restarts load compiled plugins instead of recompiling them).

#![forbid(unsafe_code)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use pluxcore_kernel::Kernel;

fn main() -> std::io::Result<()> {
    let addr = std::env::var("PLUXCORE_ADDR").unwrap_or_else(|_| "127.0.0.1:7788".into());
    let kernel = match std::env::var("PLUXCORE_CACHE_DIR") {
        Ok(dir) => Kernel::with_aot_cache(&dir).expect("kernel must start"),
        Err(_) => Kernel::new().expect("kernel must start"),
    };
    let kernel = Arc::new(Mutex::new(kernel));

    if let Ok(dir) = std::env::var("PLUXCORE_PLUGIN_DIR") {
        install_from_dir(&kernel, &dir);
    }

    let listener = TcpListener::bind(&addr)?;
    println!("[pluxcore-host] listening on {addr}");
    for stream in listener.incoming() {
        let kernel = Arc::clone(&kernel);
        std::thread::spawn(move || {
            if let Ok(mut stream) = stream {
                handle(&kernel, &mut stream);
            }
        });
    }
    Ok(())
}

fn install_from_dir(kernel: &Arc<Mutex<Kernel>>, dir: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        eprintln!("[pluxcore-host] plugin dir unreadable: {dir}");
        return;
    };
    let mut kernel = kernel.lock().expect("kernel lock");
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "ppkg") {
            match std::fs::read(&path).map(|bytes| kernel.install_package(&bytes)) {
                Ok(Ok(id)) => {
                    let _ = kernel.enable(&id);
                    println!(
                        "[pluxcore-host] installed+enabled {id} from {}",
                        path.display()
                    );
                }
                Ok(Err(e)) => eprintln!("[pluxcore-host] {}: {e}", path.display()),
                Err(e) => eprintln!("[pluxcore-host] {}: {e}", path.display()),
            }
        }
    }
}

fn handle(kernel: &Arc<Mutex<Kernel>>, stream: &mut std::net::TcpStream) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find(&buf, b"\r\n\r\n") {
                    break pos + 4;
                }
                if buf.len() > 1_048_576 {
                    return;
                }
            }
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut parts = head.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    let content_length: usize = head
        .lines()
        .find_map(|l| {
            l.to_lowercase()
                .strip_prefix("content-length:")
                .map(str::to_owned)
        })
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(content_length);

    let (status, payload) = route(kernel, method, path, &body);
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn route(
    kernel: &Arc<Mutex<Kernel>>,
    method: &str,
    path: &str,
    body: &[u8],
) -> (&'static str, String) {
    let mut kernel = kernel.lock().expect("kernel lock");
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method, segments.as_slice()) {
        ("GET", ["health"]) => ("200 OK", "{\"ok\":true}".into()),
        ("GET", ["plugins"]) => {
            let items: Vec<String> = kernel
                .list()
                .iter()
                .map(|(id, state)| format!("{{\"id\":\"{id}\",\"state\":\"{state:?}\"}}"))
                .collect();
            ("200 OK", format!("[{}]", items.join(",")))
        }
        ("POST", ["plugins", "install"]) => match kernel.install_package(body) {
            Ok(id) => match kernel.enable(&id) {
                Ok(()) => (
                    "200 OK",
                    format!("{{\"id\":\"{id}\",\"state\":\"Active\"}}"),
                ),
                Err(e) => ("500 Internal Server Error", error_json(&e.to_string())),
            },
            Err(e) => ("400 Bad Request", error_json(&e.to_string())),
        },
        ("GET", ["plugins", id, "ui"]) => match kernel.call_ui(id) {
            Ok(ui) => (
                "200 OK",
                serde_json::to_string(&ui).unwrap_or_else(|_| "{}".into()),
            ),
            Err(e) => ("400 Bad Request", error_json(&e.to_string())),
        },
        ("GET", ["plugins", id, "resource"]) => match kernel.get_resource(id) {
            Some(bytes) => ("200 OK", String::from_utf8_lossy(bytes).into_owned()),
            None => ("404 Not Found", error_json("no active resource plugin")),
        },
        ("POST", ["plugins", id, "enable"]) => respond(kernel.enable(id)),
        ("POST", ["plugins", id, "disable"]) => respond(kernel.disable(id)),
        ("DELETE", ["plugins", id]) => respond(kernel.uninstall(id)),
        ("POST", ["call", id, export]) => {
            let arg: i64 = std::str::from_utf8(body)
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            match kernel.call_i64(id, export, arg) {
                Ok(value) => ("200 OK", format!("{{\"result\":{value}}}")),
                Err(e) => ("500 Internal Server Error", error_json(&e.to_string())),
            }
        }
        _ => ("404 Not Found", error_json("no such route")),
    }
}

fn respond(result: Result<(), pluxcore_kernel::KernelError>) -> (&'static str, String) {
    match result {
        Ok(()) => ("200 OK", "{\"ok\":true}".into()),
        Err(e) => ("400 Bad Request", error_json(&e.to_string())),
    }
}

fn error_json(message: &str) -> String {
    format!("{{\"error\":\"{}\"}}", message.replace('"', "'"))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
