//! Finds out what a URL serves, so the tab can pick the engine for it: an
//! `application/wasm` response is an app for the app platform, a document
//! (`platform_host::document`) is shown by the platform without running
//! anything, and anything else is a page for the web engine.

use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use platform_host::document::Format;
use platform_host::{MAX_APP_SIZE, together_too_large, too_large};
use platform_render::network::{Arriving, Asked, ExchangeId, Initiator, NetworkLog, Recorded};
use ureq::http::Method;

use crate::unpack;

/// A document is passed on in pieces as it arrives, and an app is counted as
/// it is read ([`whole_app`]), so neither is held to a size before that.
const ANY_SIZE: u64 = u64::MAX;

pub enum Content {
    /// Not an app, or not reachable: the web engine loads it and shows what it finds,
    /// including any error.
    Page,
    /// The bytes of a WebAssembly component.
    App(Vec<u8>),
    /// An app that is not loaded, and why, as the page says it.
    Refused(String),
    /// A document, still arriving: it is read, and shown, as it comes.
    Document(Format, Box<dyn Read + Send>),
}

/// What the app platform shows, going by a response's media type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Platform {
    App,
    Document(Format),
}

/// Asks the server what `url` is and downloads it if it is an app. Blocks;
/// run it off the main thread. The requests made are written to `log`.
pub fn fetch(url: &str, log: &NetworkLog) -> Content {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Content::Page;
    }
    fetch_app(url, log, MAX_APP_SIZE).unwrap_or(Content::Page)
}

/// Makes a request with no body, writing it and the head of its answer to
/// `log`. An error status is an answer like any other.
fn ask(
    agent: &ureq::Agent,
    method: &str,
    url: &str,
    initiator: Initiator,
    log: &NetworkLog,
) -> Result<(ExchangeId, ureq::http::Response<ureq::Body>), ureq::Error> {
    let id = log.begin(Asked {
        initiator,
        method,
        url,
        headers: Vec::new(),
        body: &[],
    });
    log.leave();
    let request = match method {
        "HEAD" => agent.head(url),
        _ => agent.get(url),
    }
    .header("accept-encoding", unpack::ACCEPTED);
    match request.call() {
        Ok(response) => {
            log.answered(
                id,
                response.status().as_u16(),
                crate::broker::headers_of(response.headers()),
            );
            Ok((id, response))
        }
        Err(error) => {
            log.failed(id, error.to_string());
            Err(error)
        }
    }
}

/// How much may still be unpacked of the apps of one page, which share it.
#[derive(Clone)]
pub struct Room {
    left: Arc<AtomicUsize>,
    most: usize,
}

impl Room {
    fn of(most: usize) -> Self {
        Self {
            left: Arc::new(AtomicUsize::new(most)),
            most,
        }
    }

    /// Takes `size` bytes of it, if there are as many.
    fn take(&self, size: usize) -> bool {
        self.left
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(size)
            })
            .is_ok()
    }

    fn give_back(&self, size: usize) {
        self.left.fetch_add(size, Ordering::Relaxed);
    }
}

impl Default for Room {
    fn default() -> Self {
        Self::of(MAX_APP_SIZE)
    }
}

/// Reads the whole of an app from `body`, which request `id` is bringing,
/// as far as there is `room` for it. The inner error is why it is refused:
/// reading stops there. One that is not loaded takes up no room.
fn whole_app(
    body: impl Arriving,
    log: &NetworkLog,
    id: ExchangeId,
    room: &Room,
) -> std::io::Result<Result<Vec<u8>, String>> {
    let mut bytes = Vec::new();
    let mut body = Recorded::new(body, log.clone(), id);
    let mut piece = vec![0; 64 << 10];
    loop {
        let read = match body.read(&mut piece) {
            Ok(0) => return Ok(Ok(bytes)),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                room.give_back(bytes.len());
                return Err(error);
            }
        };
        if !room.take(read) {
            room.give_back(bytes.len());
            let reason = match bytes.len() + read > room.most {
                true => too_large(room.most),
                false => together_too_large(room.most),
            };
            body.give_up(reason.clone());
            return Ok(Err(reason));
        }
        bytes.extend_from_slice(&piece[..read]);
    }
}

/// As [`fetch`], loading no app over `most` bytes.
fn fetch_app(url: &str, log: &NetworkLog, most: usize) -> Result<Content, ureq::Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .max_redirects(5)
        .http_status_as_error(false)
        .build()
        .into();
    // A HEAD request first, so that a page is not downloaded twice.
    let (probe, head) = ask(&agent, "HEAD", url, Initiator::Probe, log)?;
    log.finished(probe);
    if platform(&head).is_none() {
        return Ok(Content::Page);
    }
    // A document may go on arriving for as long as its server likes, and
    // an app may be large and the network slow, so only the beginning of
    // either is timed. Whoever passes a document on notices a server that
    // has gone quiet.
    let patient: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .max_redirects(5)
        .http_status_as_error(false)
        .build()
        .into();
    let (id, response) = ask(&patient, "GET", url, Initiator::Navigation, log)?;
    let Some(platform) = platform(&response) else {
        // Not what the probe said: the web engine asks again and shows what it gets.
        log.finished(id);
        return Ok(Content::Page);
    };
    let body = unpack::body(response, &Method::GET, ANY_SIZE);
    Ok(match platform {
        Platform::App => match whole_app(body, log, id, &Room::of(most))? {
            Ok(bytes) => Content::App(bytes),
            Err(reason) => Content::Refused(format!("The app was not loaded: {reason}.")),
        },
        // Whoever reads a document says when it is too much; a server may
        // send for as long as it likes.
        Platform::Document(format) => {
            Content::Document(format, Box::new(Recorded::new(body, log.clone(), id)))
        }
    })
}

/// Downloads the component at `url`, for a document that names it as its
/// app. Blocks. It has to be served as one, and there has to be `room` for
/// it beside the document's other apps.
pub fn component(url: &str, log: &NetworkLog, room: &Room) -> Result<Vec<u8>, String> {
    // Only the beginning is timed: an app may be large and the network slow.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .max_redirects(5)
        .http_status_as_error(false)
        .build()
        .into();
    let (id, response) =
        ask(&agent, "GET", url, Initiator::Navigation, log).map_err(|error| error.to_string())?;
    if platform(&response) != Some(Platform::App) {
        log.finished(id);
        return Err(match response.status().is_success() {
            true => "it is not served as application/wasm".into(),
            false => format!("the server answered {}", response.status().as_u16()),
        });
    }
    let body = unpack::body(response, &Method::GET, ANY_SIZE);
    whole_app(body, log, id, room).map_err(|error| error.to_string())?
}

/// What the app platform makes of an answer. An error is the web engine's to show,
/// whatever type it claims.
fn platform<T>(response: &ureq::http::Response<T>) -> Option<Platform> {
    if !response.status().is_success() {
        return None;
    }
    response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .and_then(platform_of_media_type)
}

fn platform_of_media_type(content_type: &str) -> Option<Platform> {
    let media_type = content_type.split(';').next().unwrap_or("").trim();
    if media_type.eq_ignore_ascii_case("application/wasm") {
        Some(Platform::App)
    } else {
        Format::of_media_type(media_type).map(Platform::Document)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::net::TcpListener;

    use platform_render::network::Progress;

    use super::*;
    use crate::unpack::tests::BROTLI;

    #[test]
    fn recognises_the_platform_media_types() {
        let of = platform_of_media_type;
        assert_eq!(of("application/wasm"), Some(Platform::App));
        assert_eq!(of("Application/WASM; charset=binary"), Some(Platform::App));
        assert_eq!(
            of("text/vnd.browser.document; charset=utf-8"),
            Some(Platform::Document(Format::Text))
        );
        assert_eq!(
            of("application/vnd.browser.document-stream"),
            Some(Platform::Document(Format::Stream))
        );
        assert_eq!(of("application/vnd.browser.document+json"), None);
        assert_eq!(of("text/html"), None);
        assert_eq!(of("application/json"), None);
        assert_eq!(of("application/wasm-ish"), None);
        assert_eq!(of(""), None);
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
                let asked_for = request.to_lowercase();
                let coding = if asked_for.contains("accept-encoding: br, gzip\r\n")
                    && path.ends_with("-small")
                {
                    "Content-Encoding: br\r\n"
                } else {
                    ""
                };
                let (content_type, body): (&str, &[u8]) = match path {
                    "/app-small" => ("application/wasm", BROTLI),
                    "/document-small" => ("text/vnd.browser.document", BROTLI),
                    "/app" => ("application/wasm", b"\0asm-ish"),
                    "/document" => ("text/vnd.browser.document", b"document 1"),
                    "/missing" => ("application/wasm", b""),
                    _ => ("text/html", b"<p>page"),
                };
                let status = if path == "/missing" {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\n{coding}Content-Length: {}\r\nConnection: close\r\n\r\n",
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
    fn an_app_that_unpacks_to_more_than_is_allowed_is_refused() {
        let base = serve();
        let log = NetworkLog::default();
        let small = format!("{base}/app-small");
        // It unpacks to 3000 bytes, which may be all that is allowed.
        assert!(matches!(
            fetch_app(&small, &log, 3000),
            Ok(Content::App(bytes)) if bytes.len() == 3000
        ));
        assert_eq!(
            component(&small, &log, &Room::of(3000)).unwrap().len(),
            3000
        );

        let Ok(Content::Refused(said)) = fetch_app(&small, &log, 2999) else {
            panic!("expected it to be refused");
        };
        assert!(said.starts_with("The app was not loaded: it is over"));
        assert!(component(&small, &log, &Room::of(2999)).is_err());
        // One sent as it is, is held to the same.
        let plain = format!("{base}/app");
        assert!(matches!(
            fetch_app(&plain, &log, 7),
            Ok(Content::Refused(_))
        ));
        // The Network pane says why, too.
        let last = log.exchanges().pop().unwrap();
        assert!(
            matches!(&last.progress, Progress::Failed(why) if why.contains("the most an app may be")),
            "{:?}",
            last.progress
        );

        // A document is not held to an app's size.
        assert!(matches!(
            fetch_app(&format!("{base}/document-small"), &log, 10),
            Ok(Content::Document(..))
        ));
    }

    #[test]
    fn the_apps_of_one_page_share_the_room_there_is() {
        let base = serve();
        let log = NetworkLog::default();
        let small = format!("{base}/app-small");
        let room = Room::of(7000);
        // Two of 3000 bytes fit. A third would have, alone.
        assert!(component(&small, &log, &room).is_ok());
        assert!(component(&small, &log, &room).is_ok());
        let why = component(&small, &log, &room).unwrap_err();
        assert!(why.starts_with("with the page's other apps"), "{why}");
        // What is not loaded takes up no room: a smaller one still fits.
        assert_eq!(room.left.load(Ordering::Relaxed), 1000);
        assert!(component(&format!("{base}/app"), &log, &room).is_ok());
        // Another page has room of its own.
        assert!(component(&small, &log, &Room::of(7000)).is_ok());
    }

    #[test]
    fn what_is_sent_compressed_is_unpacked_and_its_size_on_the_network_recorded() {
        let base = serve();
        let log = NetworkLog::default();
        let whole = vec![b'a'; 3000];
        assert!(
            matches!(fetch(&format!("{base}/app-small"), &log), Content::App(bytes) if bytes == whole)
        );
        assert!(component(&format!("{base}/app-small"), &log, &Room::default()).unwrap() == whole);
        match fetch(&format!("{base}/document-small"), &log) {
            Content::Document(Format::Text, mut body) => {
                let mut bytes = Vec::new();
                body.read_to_end(&mut bytes).unwrap();
                assert!(bytes == whole);
            }
            _ => panic!("expected a document"),
        }
        let downloads: Vec<_> = log
            .exchanges()
            .into_iter()
            .filter(|exchange| exchange.method == "GET")
            .collect();
        assert_eq!(downloads.len(), 3);
        for download in downloads {
            assert_eq!(download.progress, Progress::Finished);
            assert_eq!(download.received, 3000);
            assert_eq!(download.transferred(), BROTLI.len() as u64);
            // The log shows how it was sent.
            let headers = download.answer.unwrap().headers;
            assert!(headers.contains(&("content-encoding".into(), "br".into())));
        }
    }

    #[test]
    fn downloads_apps_and_leaves_everything_else_to_the_web_engine() {
        let base = serve();
        let log = NetworkLog::default();
        let fetch = |url: &str| fetch(url, &log);
        assert!(
            matches!(fetch(&format!("{base}/app")), Content::App(bytes) if bytes == b"\0asm-ish")
        );
        // The probe and the download are both written down, in full.
        let seen: Vec<_> = log
            .exchanges()
            .into_iter()
            .map(|exchange| {
                (
                    exchange.initiator,
                    exchange.method.clone(),
                    exchange.answer.as_ref().map(|answer| answer.status),
                    exchange.media_type().map(str::to_owned),
                    exchange.body.clone(),
                    exchange.progress.clone(),
                )
            })
            .collect();
        let wasm = Some("application/wasm".to_owned());
        assert_eq!(
            seen,
            [
                (
                    Initiator::Probe,
                    "HEAD".to_owned(),
                    Some(200),
                    wasm.clone(),
                    Vec::new(),
                    Progress::Finished
                ),
                (
                    Initiator::Navigation,
                    "GET".to_owned(),
                    Some(200),
                    wasm,
                    b"\0asm-ish".to_vec(),
                    Progress::Finished
                ),
            ]
        );
        match fetch(&format!("{base}/document")) {
            Content::Document(Format::Text, mut body) => {
                let mut bytes = Vec::new();
                body.read_to_end(&mut bytes).unwrap();
                assert_eq!(bytes, b"document 1");
            }
            _ => panic!("expected a document"),
        }
        assert!(matches!(fetch(&format!("{base}/page")), Content::Page));
        // An error response is the web engine's to show, whatever type it claims.
        assert!(matches!(fetch(&format!("{base}/missing")), Content::Page));
        assert!(matches!(fetch("about:blank"), Content::Page));
        assert!(matches!(fetch("file:///etc/passwd"), Content::Page));
        assert!(matches!(
            fetch("http://127.0.0.1:1/unreachable"),
            Content::Page
        ));
        let last = log.exchanges().pop().unwrap();
        assert!(matches!(last.progress, Progress::Failed(_)), "{last:?}");
        // The error answer before it was written down as what it was.
        let statuses: Vec<_> = log
            .exchanges()
            .iter()
            .filter_map(|exchange| Some(exchange.answer.as_ref()?.status))
            .collect();
        assert!(statuses.contains(&404), "{statuses:?}");
    }
}
