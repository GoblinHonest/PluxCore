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
use std::time::Duration;

use std::collections::HashSet;

use pluxcore_abstractions::Capability;
use pluxcore_kernel::{Kernel, Limits};

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

fn main() -> std::io::Result<()> {
    let addr = std::env::var("PLUXCORE_ADDR").unwrap_or_else(|_| "127.0.0.1:7788".into());
    // Grant the safe capabilities by default; network stays off
    // until the host injects a fetch handler with its own policy.
    let granted = HashSet::from([
        Capability::Clock,
        Capability::Random,
        Capability::Storage,
        Capability::Notify,
    ]);
    let kernel = match std::env::var("PLUXCORE_CACHE_DIR") {
        Ok(dir) => Kernel::with_grants_and_aot_cache(granted, Limits::default(), &dir)
            .expect("kernel must start"),
        Err(_) => Kernel::with_grants(granted, Limits::default()).expect("kernel must start"),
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
                let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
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
                    let end = pos + 4;
                    if end <= MAX_HEADER_BYTES {
                        break end;
                    }
                }
                if buf.len() > MAX_HEADER_BYTES {
                    write_response(
                        stream,
                        "431 Request Header Fields Too Large",
                        &error_json("request header exceeds the configured limit"),
                    );
                    return;
                }
            }
        }
    };
    let (method, path, content_length) = match parse_request_head(&buf[..header_end]) {
        Ok(parsed) => parsed,
        Err(status) => {
            write_response(stream, status, &error_json(status));
            return;
        }
    };
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => {
                write_response(
                    stream,
                    "400 Bad Request",
                    &error_json("incomplete request body"),
                );
                return;
            }
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(content_length);

    let (status, payload) = route(kernel, method, path, &body);
    write_response(stream, status, &payload);
}

fn write_response(stream: &mut std::net::TcpStream, status: &str, payload: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn parse_request_head(head: &[u8]) -> Result<(&str, &str, usize), &'static str> {
    let head = std::str::from_utf8(head).map_err(|_| "400 Bad Request")?;
    let mut lines = head.split("\r\n");
    let mut request = lines.next().ok_or("400 Bad Request")?.split(' ');
    let method = request
        .next()
        .filter(|part| !part.is_empty())
        .ok_or("400 Bad Request")?;
    let path = request
        .next()
        .filter(|part| part.starts_with('/'))
        .ok_or("400 Bad Request")?;
    match (request.next(), request.next()) {
        (Some("HTTP/1.0" | "HTTP/1.1"), None) => {}
        _ => return Err("400 Bad Request"),
    }

    let mut content_length = None;
    for line in lines.take_while(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or("400 Bad Request")?;
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err("501 Not Implemented");
        }
        if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err("400 Bad Request");
            }
            let value = value.trim();
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err("400 Bad Request");
            }
            let length = value
                .parse::<usize>()
                .map_err(|_| "413 Payload Too Large")?;
            if length > MAX_BODY_BYTES {
                return Err("413 Payload Too Large");
            }
            content_length = Some(length);
        }
    }
    Ok((method, path, content_length.unwrap_or(0)))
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
    serde_json::json!({"error": message}).to_string()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::parse_request_head;

    #[test]
    fn parses_bounded_content_length() {
        assert_eq!(
            parse_request_head(b"POST /plugins/install HTTP/1.1\r\nContent-Length: 12\r\n\r\n"),
            Ok(("POST", "/plugins/install", 12))
        );
    }

    #[test]
    fn rejects_ambiguous_or_oversized_bodies() {
        assert_eq!(
            parse_request_head(
                b"POST / HTTP/1.1\r\nContent-Length: 1\r\ncontent-length: 2\r\n\r\n"
            ),
            Err("400 Bad Request")
        );
        assert_eq!(
            parse_request_head(b"POST / HTTP/1.1\r\nContent-Length: 8388609\r\n\r\n"),
            Err("413 Payload Too Large")
        );
        assert_eq!(
            parse_request_head(b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n"),
            Err("501 Not Implemented")
        );
    }
}
