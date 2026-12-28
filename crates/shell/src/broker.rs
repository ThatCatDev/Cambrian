//! What the browser does on an app's behalf, because the app's own process
//! can reach nothing: requests to the app's origin, and the origin's store.
//!
//! Everything asked for here comes from a process that runs code from the
//! web, so each request is checked against the origin the browser itself
//! recorded for that process, never against anything the process says.

use std::path::{Path, PathBuf};
use std::time::Duration;

use platform_host::storage::Storage;
use platform_host::{Method, Request, Response};
use ureq::http::Uri;

/// The largest response body an app is handed.
const MAX_RESPONSE: u64 = 16 << 20;
/// The most headers passed on in either direction.
const MAX_HEADERS: usize = 100;

/// The origin of a URL: its scheme, host and port, written as the start of a
/// URL (`https://example.org`, `http://localhost:8000`). Apps from one origin
/// share a process and a store; apps from different origins share nothing.
/// A URL that cannot be read as one is an origin of its own.
pub fn origin(url: &str) -> String {
    url.parse()
        .ok()
        .and_then(|uri| origin_of(&uri))
        .unwrap_or_else(|| url.to_owned())
}

fn origin_of(uri: &Uri) -> Option<String> {
    let scheme = uri.scheme_str()?.to_ascii_lowercase();
    let host = uri.host()?.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    };
    Some(match uri.port_u16() {
        Some(port) if Some(port) != default_port => format!("{scheme}://{host}:{port}"),
        _ => format!("{scheme}://{host}"),
    })
}

/// Turns the URL an app asked for into one the browser will request, or says
/// why not. `origin` is where the app was loaded from.
pub fn resolve(origin: &str, requested: &str) -> Result<Uri, String> {
    if !(origin.starts_with("http://") || origin.starts_with("https://")) {
        return Err("apps loaded from here cannot make requests".into());
    }
    // Characters that parsers disagree about have no place in a request.
    if requested
        .chars()
        .any(|c| c == '\\' || c.is_whitespace() || c.is_control())
    {
        return Err(format!("`{}` is not a URL", requested.escape_default()));
    }
    let absolute = if requested.starts_with('/') && !requested.starts_with("//") {
        format!("{origin}{requested}")
    } else {
        requested.to_owned()
    };
    let uri: Uri = absolute
        .parse()
        .map_err(|_| format!("`{requested}` is not a URL"))?;
    // Checked on the parsed URL that is then requested, whichever way it was
    // written, so the check and the request cannot disagree.
    if origin_of(&uri).as_deref() != Some(origin) {
        return Err(format!(
            "apps can only make requests to where they were loaded from ({origin})"
        ));
    }
    Ok(uri)
}

/// Headers the browser sets itself, or that would change whose request this is.
fn is_reserved(name: &str) -> bool {
    const RESERVED: [&str; 9] = [
        "host",
        "content-length",
        "transfer-encoding",
        "connection",
        "upgrade",
        "te",
        "trailer",
        "proxy-authorization",
        "proxy-connection",
    ];
    RESERVED
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
}

/// Makes a request for an app loaded from `origin`. Blocks.
pub fn fetch(origin: &str, request: Request) -> Result<Response, String> {
    let uri = resolve(origin, &request.url)?;
    let method = match request.method {
        Method::Get => "GET",
        Method::Head => "HEAD",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
    };
    let mut builder = ureq::http::Request::builder().method(method).uri(uri);
    for (name, value) in request.headers.iter().take(MAX_HEADERS) {
        if !is_reserved(name) {
            builder = builder.header(name, value);
        }
    }
    let request = builder
        .body(request.body.unwrap_or_default())
        .map_err(|error| format!("the request is not valid: {error}"))?;

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        // A redirect could lead to another origin. The app is handed the
        // redirect itself and can ask again if it leads somewhere it may go.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent.run(request).map_err(|error| error.to_string())?;
    let headers = response
        .headers()
        .iter()
        // Cookies the server sets are not the app's to read.
        .filter(|(name, _)| *name != "set-cookie")
        .take(MAX_HEADERS)
        .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
        .collect();
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_vec()
        .map_err(|error| error.to_string())?;
    Ok(Response {
        status: response.status().as_u16(),
        headers,
        body,
    })
}

/// Where origins' stores are kept between runs.
pub fn default_storage_directory() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let data = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        std::env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from)
    };
    Some(data.join("browser/app-storage"))
}

/// One origin's store, as the browser holds it and keeps it on disk.
pub struct OriginStorage {
    storage: Storage,
    file: Option<PathBuf>,
}

impl OriginStorage {
    /// Loads the origin's store. Without a directory, or with an origin too
    /// long to name a file after, the store lasts only as long as the process.
    pub fn load(directory: Option<&Path>, origin: &str) -> Self {
        let file = directory.and_then(|directory| Some(directory.join(file_name(origin)?)));
        let storage = file
            .as_ref()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|bytes| Storage::decode(&bytes))
            .unwrap_or_default();
        Self { storage, file }
    }

    pub fn encode(&self) -> Vec<u8> {
        self.storage.encode()
    }

    /// Applies a change the origin's process reported. The limits are
    /// enforced again here: the process's word is not taken for them.
    pub fn set(&mut self, key: String, value: Vec<u8>) {
        if self.storage.set(key, value).is_ok() {
            self.save();
        }
    }

    pub fn remove(&mut self, key: &str) {
        if self.storage.remove(key) {
            self.save();
        }
    }

    fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        // Written beside the file and moved over it, so a crash part-way
        // leaves the old store, not half of the new one.
        let partial = file.with_extension("partial");
        let written = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&partial, self.storage.encode()))
            .and_then(|()| std::fs::rename(&partial, file));
        if let Err(error) = written {
            eprintln!("could not save app storage to {}: {error}", file.display());
        }
    }
}

/// A file name that stands for exactly one origin, or `None` if it would be
/// too long for a file name.
fn file_name(origin: &str) -> Option<String> {
    let mut name = String::new();
    for byte in origin.bytes() {
        match byte {
            b'a'..=b'z' | b'0'..=b'9' | b'-' => name.push(byte as char),
            // `.` too, so that no origin can spell `..` or a hidden file.
            _ => name.push_str(&format!("%{byte:02x}")),
        }
    }
    (name.len() <= 200).then(|| format!("{name}.store"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_is_scheme_host_and_port() {
        assert_eq!(origin("https://Example.org/a/b?c"), "https://example.org");
        assert_eq!(origin("https://example.org:443/x"), "https://example.org");
        assert_eq!(origin("http://example.org:80/"), "http://example.org");
        assert_eq!(
            origin("http://localhost:8000/app.wasm"),
            "http://localhost:8000"
        );
        assert_ne!(
            origin("http://example.org/"),
            origin("https://example.org/")
        );
        assert_ne!(
            origin("https://a.example.org/"),
            origin("https://example.org/")
        );
        assert_ne!(
            origin("https://example.org:8443/"),
            origin("https://example.org/")
        );
        // A user name does not make a different origin, nor hide the real host.
        assert_eq!(
            origin("https://example.org@evil.example/"),
            "https://evil.example"
        );
        assert_eq!(origin("not a url"), "not a url");
    }

    #[test]
    fn requests_resolve_only_within_the_origin() {
        let origin = "https://example.org";
        let allowed = |url: &str| resolve(origin, url).map(|uri| uri.to_string());
        assert_eq!(
            allowed("/api/items?page=2").unwrap(),
            "https://example.org/api/items?page=2"
        );
        assert_eq!(
            allowed("https://example.org/x").unwrap(),
            "https://example.org/x"
        );
        assert_eq!(
            allowed("https://EXAMPLE.org:443/x").unwrap(),
            "https://EXAMPLE.org:443/x"
        );

        for foreign in [
            "https://other.example/x",
            "http://example.org/x",
            "https://example.org:8443/x",
            "https://sub.example.org/x",
            "https://example.org.evil.example/x",
            "https://example.org@evil.example/x",
            "//evil.example/x",
            "/\\evil.example/x",
            "file:///etc/passwd",
            "/a b",
            "/a\nHost: evil.example",
            "relative/path",
            "",
        ] {
            assert!(allowed(foreign).is_err(), "{foreign} should be refused");
        }
        // An app that did not come from the web has nowhere to ask.
        assert!(resolve("file:///tmp/app.wasm", "/x").is_err());
    }

    #[test]
    fn storage_is_kept_per_origin_between_runs() {
        let directory =
            std::env::temp_dir().join(format!("browser-storage-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);

        let mut one = OriginStorage::load(Some(&directory), "https://one.example");
        one.set("name".into(), b"Ada".to_vec());
        one.set("gone".into(), b"x".to_vec());
        one.remove("gone");

        let again = OriginStorage::load(Some(&directory), "https://one.example");
        assert_eq!(again.storage.get("name"), Some(&b"Ada"[..]));
        assert_eq!(again.storage.get("gone"), None);
        let other = OriginStorage::load(Some(&directory), "https://two.example");
        assert_eq!(other.storage.get("name"), None);
        let other_port = OriginStorage::load(Some(&directory), "https://one.example:8443");
        assert_eq!(other_port.storage.get("name"), None);

        // A damaged file is an empty store, not a crash.
        let file = directory.join(file_name("https://one.example").unwrap());
        std::fs::write(&file, b"\xff\xff\xff\xff\xff").unwrap();
        let damaged = OriginStorage::load(Some(&directory), "https://one.example");
        assert_eq!(damaged.storage.get("name"), None);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn file_names_stay_inside_the_directory_and_never_collide() {
        assert_eq!(
            file_name("https://example.org").unwrap(),
            "https%3a%2f%2fexample%2eorg.store"
        );
        assert_ne!(file_name("http://a.b"), file_name("http://a%2eb"));
        for origin in ["../../etc/passwd", "..", "/absolute", "a/b"] {
            let name = file_name(origin).unwrap();
            assert!(!name.contains('/') && !name.starts_with('.'), "{name}");
        }
        assert_eq!(file_name(&"a".repeat(300)), None);
    }
}
