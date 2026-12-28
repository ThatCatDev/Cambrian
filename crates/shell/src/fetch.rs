//! Finds out what a URL serves, so the tab can pick the engine for it: an
//! `application/wasm` response is an app for the app platform, anything else
//! is a page for Servo.

use std::time::Duration;

/// The largest app that will be downloaded.
const MAX_APP_SIZE: u64 = 64 << 20;

pub enum Content {
    /// Not an app, or not reachable: Servo loads it and shows what it finds,
    /// including any error.
    Page,
    /// The bytes of a WebAssembly component.
    App(Vec<u8>),
}

/// Asks the server what `url` is and downloads it if it is an app. Blocks;
/// run it off the main thread.
pub fn fetch(url: &str) -> Content {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Content::Page;
    }
    fetch_app(url).unwrap_or(Content::Page)
}

fn fetch_app(url: &str) -> Result<Content, ureq::Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .max_redirects(5)
        .build()
        .into();
    // A HEAD request first, so that a page is not downloaded twice.
    if !is_wasm(agent.head(url).call()?.headers()) {
        return Ok(Content::Page);
    }
    let mut response = agent.get(url).call()?;
    if !is_wasm(response.headers()) {
        return Ok(Content::Page);
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_APP_SIZE)
        .read_to_vec()?;
    Ok(Content::App(bytes))
}

fn is_wasm(headers: &ureq::http::HeaderMap) -> bool {
    headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .is_some_and(is_wasm_media_type)
}

fn is_wasm_media_type(content_type: &str) -> bool {
    let media_type = content_type.split(';').next().unwrap_or("").trim();
    media_type.eq_ignore_ascii_case("application/wasm")
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn recognises_the_wasm_media_type() {
        assert!(is_wasm_media_type("application/wasm"));
        assert!(is_wasm_media_type("Application/WASM; charset=binary"));
        assert!(!is_wasm_media_type("text/html"));
        assert!(!is_wasm_media_type("application/wasm-ish"));
        assert!(!is_wasm_media_type(""));
    }

    /// Serves `/app` as wasm and everything else as HTML; returns its base URL.
    fn serve() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut buffer) {
                        Ok(read) if read > 0 => request.extend_from_slice(&buffer[..read]),
                        _ => break,
                    }
                }
                let request = String::from_utf8_lossy(&request);
                let mut words = request.split_whitespace();
                let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
                let (content_type, body): (&str, &[u8]) = match path {
                    "/app" => ("application/wasm", b"\0asm-ish"),
                    "/missing" => ("application/wasm", b""),
                    _ => ("text/html", b"<p>page"),
                };
                let status = if path == "/missing" {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                if method != "HEAD" {
                    let _ = stream.write_all(body);
                }
            }
        });
        base
    }

    #[test]
    fn downloads_apps_and_leaves_everything_else_to_servo() {
        let base = serve();
        assert!(
            matches!(fetch(&format!("{base}/app")), Content::App(bytes) if bytes == b"\0asm-ish")
        );
        assert!(matches!(fetch(&format!("{base}/page")), Content::Page));
        // An error response is Servo's to show, whatever type it claims.
        assert!(matches!(fetch(&format!("{base}/missing")), Content::Page));
        assert!(matches!(fetch("about:blank"), Content::Page));
        assert!(matches!(fetch("file:///etc/passwd"), Content::Page));
        assert!(matches!(
            fetch("http://127.0.0.1:1/unreachable"),
            Content::Page
        ));
    }
}
