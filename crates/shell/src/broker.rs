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
use platform_render::network::{Asked, Initiator, NetworkLog};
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

/// Where a link written in the app or document at `base` leads, if it is
/// somewhere a tab may be taken: an `http` or `https` URL, given whole or
/// relative to `base`. Everything else (`javascript:`, `file:`, `data:`, a
/// bare fragment, anything with spaces or control characters) leads nowhere.
pub fn resolve_link(base: &str, link: &str) -> Option<String> {
    let link = link.trim();
    let unusable =
        |character: char| character.is_control() || character.is_whitespace() || character == '\\';
    if link.is_empty() || link.len() > 8192 || link.contains(unusable) {
        return None;
    }
    let lower = link.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return link.parse::<Uri>().ok()?.host().map(|_| link.to_owned());
    }
    // Any other scheme: a colon before the first `/`, `?` or `#`.
    let first_part = link.split(['/', '?', '#']).next().unwrap_or("");
    if first_part.contains(':') || link.starts_with('#') {
        return None;
    }
    let base_uri: Uri = base.parse().ok()?;
    let scheme = base_uri.scheme_str()?.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if let Some(rest) = link.strip_prefix("//") {
        return resolve_link(base, &format!("{scheme}://{rest}"));
    }
    let authority = format!("{scheme}://{}", base_uri.authority()?);
    let base_path = base_uri.path();
    if link.starts_with('?') {
        return Some(format!("{authority}{base_path}{link}"));
    }
    // Split the link's path from its query and fragment, which pass through.
    let path_end = link.find(['?', '#']).unwrap_or(link.len());
    let (path, rest) = link.split_at(path_end);
    let directory = match path.starts_with('/') {
        true => "",
        // The base's path up to its last `/`.
        false => base_path
            .rsplit_once('/')
            .map_or("", |(directory, _)| directory),
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in directory.split('/').chain(path.split('/')) {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            segment => segments.push(segment),
        }
    }
    let trailing = if path.ends_with('/') || path.ends_with("/.") || path.ends_with("..") {
        "/"
    } else {
        ""
    };
    let joined = segments.join("/");
    let separator = if joined.is_empty() { "" } else { "/" };
    let trailing = if joined.is_empty() { "/" } else { trailing };
    Some(format!("{authority}{separator}{joined}{trailing}{rest}"))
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

/// A request's method as it is written.
pub fn method_name(method: Method) -> &'static str {
    match method {
        Method::Get => "GET",
        Method::Head => "HEAD",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
    }
}

/// Headers as the network log keeps them. Values that are not text are
/// shown as far as they can be.
pub fn headers_of(headers: &ureq::http::HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.to_string(), value)
        })
        .collect()
}

/// Makes a request for an app loaded from `origin`. Blocks. The request is
/// written to `log` as the browser made it, or as the app asked for it if
/// the browser would not make it.
pub fn fetch(origin: &str, request: Request, log: &NetworkLog) -> Result<Response, String> {
    let method = method_name(request.method);
    let body = request.body.unwrap_or_default();
    let refuse = |headers, why: String| {
        let asked = Asked {
            initiator: Initiator::App,
            method,
            url: &request.url,
            headers,
            body: &body,
        };
        log.refused(asked, why.clone());
        why
    };
    let uri = resolve(origin, &request.url).map_err(|why| refuse(request.headers.clone(), why))?;
    let url = uri.to_string();
    let mut builder = ureq::http::Request::builder().method(method).uri(uri);
    // The headers the browser passes on: the app's, less the reserved ones.
    let mut sent = Vec::new();
    for (name, value) in request.headers.iter().take(MAX_HEADERS) {
        if !is_reserved(name) {
            builder = builder.header(name, value);
            sent.push((name.clone(), value.clone()));
        }
    }
    let request = builder
        .body(body.clone())
        .map_err(|error| refuse(sent.clone(), format!("the request is not valid: {error}")))?;
    let id = log.begin(Asked {
        initiator: Initiator::App,
        method,
        url: &url,
        headers: sent.clone(),
        body: &body,
    });
    let fail = |why: String| {
        log.failed(id, why.clone());
        why
    };

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        // A redirect could lead to another origin. The app is handed the
        // redirect itself and can ask again if it leads somewhere it may go.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent
        .run(request)
        .map_err(|error| fail(error.to_string()))?;
    // The log is the user's, and shows the answer whole; the app is not
    // shown everything in it.
    let status = response.status().as_u16();
    log.answered(id, status, headers_of(response.headers()));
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
        .map_err(|error| fail(error.to_string()))?;
    log.received(id, &body);
    log.finished(id);
    Ok(Response {
        status,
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

/// Where an origin's compiled apps are kept between runs, among the stores.
pub fn code_directory(storage_directory: &Path, origin: &str) -> Option<PathBuf> {
    let name = file_name(origin)?;
    Some(
        storage_directory
            .join("compiled")
            .join(name.trim_end_matches(".store")),
    )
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

    /// As [`OriginStorage::set`], for the developer tools, which are told
    /// why a value cannot be kept.
    pub fn set_from_tools(&mut self, key: String, value: Vec<u8>) -> Result<(), String> {
        self.storage.set(key, value)?;
        self.save();
        Ok(())
    }

    pub fn clear(&mut self) {
        self.storage.clear();
        self.save();
    }

    /// The store as it stands.
    pub fn storage(&self) -> &Storage {
        &self.storage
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
    fn links_resolve_against_the_page_and_only_to_the_web() {
        let base = "http://example.org:8000/docs/guide/intro.json?x=1#top";
        let to = |link| resolve_link(base, link);
        let at = |url: &str| Some(url.to_owned());

        assert_eq!(
            to("https://other.example/a?b#c"),
            at("https://other.example/a?b#c")
        );
        assert_eq!(to("HTTP://other.example"), at("HTTP://other.example"));
        assert_eq!(to("//other.example/a"), at("http://other.example/a"));
        assert_eq!(to("/top.json"), at("http://example.org:8000/top.json"));
        assert_eq!(
            to("next.json"),
            at("http://example.org:8000/docs/guide/next.json")
        );
        assert_eq!(
            to("./next.json#part"),
            at("http://example.org:8000/docs/guide/next.json#part")
        );
        assert_eq!(to("../other/"), at("http://example.org:8000/docs/other/"));
        assert_eq!(to("../../../../up"), at("http://example.org:8000/up"));
        assert_eq!(to(".."), at("http://example.org:8000/docs/"));
        assert_eq!(to("/"), at("http://example.org:8000/"));
        assert_eq!(
            to("?page=2"),
            at("http://example.org:8000/docs/guide/intro.json?page=2")
        );
        assert_eq!(
            to("a/b?c=d/e:f"),
            at("http://example.org:8000/docs/guide/a/b?c=d/e:f")
        );
        assert_eq!(
            resolve_link("https://example.org", "about.json"),
            at("https://example.org/about.json")
        );

        for nowhere in [
            "",
            "  ",
            "#top",
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,x",
            "about:blank",
            "mailto:someone@example.org",
            "http://",
            "/a b",
            "/a\\b",
            "/a\nb",
            "java\tscript:alert(1)",
        ] {
            assert_eq!(to(nowhere), None, "{nowhere:?}");
        }
        // A page that is not on the web has nothing to be relative to.
        assert_eq!(resolve_link("about:blank", "/x"), None);
        assert_eq!(resolve_link("file:///home/page", "x"), None);
    }

    #[test]
    fn an_apps_requests_are_written_down_as_made_or_as_refused() {
        use std::io::{Read as _, Write as _};

        use platform_render::network::Progress;

        // Answers one request, saying what it was sent.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.ends_with(b"ping") {
                match stream.read(&mut buffer) {
                    Ok(read) if read > 0 => request.extend_from_slice(&buffer[..read]),
                    _ => break,
                }
            }
            let body = br#"{"ok":true}"#;
            let head = format!(
                "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nSet-Cookie: a=b\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        });

        let log = NetworkLog::default();
        let request = |url: &str| Request {
            method: Method::Post,
            url: url.into(),
            headers: vec![
                ("X-Mine".into(), "1".into()),
                ("Host".into(), "elsewhere.example".into()),
            ],
            body: Some(b"ping".to_vec()),
        };
        let response = fetch(&origin, request("/things?x=1"), &log).unwrap();
        assert_eq!(
            (response.status, &response.body[..]),
            (201, &br#"{"ok":true}"#[..])
        );
        assert!(fetch(&origin, request("https://other.example/"), &log).is_err());

        let exchanges = log.exchanges();
        let made = &exchanges[0];
        assert_eq!(made.url, format!("{origin}/things?x=1"));
        assert_eq!(
            (made.method.as_str(), made.progress.clone()),
            ("POST", Progress::Finished)
        );
        // What was passed on, not what the app asked to send.
        assert_eq!(
            made.request_headers,
            [("X-Mine".to_owned(), "1".to_owned())]
        );
        assert_eq!(
            (&made.request_body[..], made.request_size),
            (&b"ping"[..], 4)
        );
        assert_eq!(made.media_type(), Some("application/json"));
        assert_eq!(made.body, br#"{"ok":true}"#);
        // The log is the user's: it shows what the app is not shown.
        let answer = made.answer.as_ref().unwrap();
        assert!(answer.headers.iter().any(|(name, _)| name == "set-cookie"));
        assert!(
            response
                .headers
                .iter()
                .all(|(name, _)| name != "set-cookie")
        );

        let refused = &exchanges[1];
        assert_eq!(refused.url, "https://other.example/");
        assert!(
            matches!(refused.progress, Progress::Refused(_)),
            "{refused:?}"
        );
    }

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
