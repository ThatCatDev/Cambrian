//! A record of the requests made for one tab, for the developer tools.
//!
//! The browser makes every request an app or document needs, so it can
//! write each one down in full. Requests a web page makes happen inside
//! its engine, which tells the browser only that they were made.
//!
//! Whoever makes a request writes here, from whatever thread it is on; the
//! developer tools read a copy to show.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// The most requests kept; older ones are dropped.
pub const MAX_EXCHANGES: usize = 1000;
/// How much of a body is kept to look at.
pub const MAX_PREVIEW: usize = 64 << 10;

pub type ExchangeId = u64;
pub type Headers = Vec<(String, String)>;

/// Why a request was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Initiator {
    /// The browser asking what an address serves before choosing an engine.
    Probe,
    /// The browser downloading the app or document the tab shows.
    Navigation,
    /// An app, through the browser.
    App,
    /// A web page, inside its engine.
    Page,
}

impl Initiator {
    pub fn name(self) -> &'static str {
        match self {
            Initiator::Probe => "probe",
            Initiator::Navigation => "navigation",
            Initiator::App => "app",
            Initiator::Page => "page",
        }
    }
}

/// How far a request has got.
#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    /// Sent, with no answer yet.
    Waiting,
    /// The answer's head has come and its body is arriving.
    Receiving,
    Finished,
    /// It could not be made, or broke off. Says why.
    Failed(String),
    /// The browser refused to make it. Says why.
    Refused(String),
    /// Made inside an engine, which does not say what came back.
    Unobserved,
}

/// The head of an answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub headers: Headers,
    /// How long after the request was sent it came.
    pub after: Duration,
}

/// One request and what came of it.
#[derive(Debug, Clone)]
pub struct Exchange {
    pub id: ExchangeId,
    pub initiator: Initiator,
    pub method: String,
    pub url: String,
    /// What the engine says the request is for, for a page's requests.
    pub purpose: Option<String>,
    pub request_headers: Headers,
    /// The start of the body sent, and its whole length.
    pub request_body: Vec<u8>,
    pub request_size: u64,
    /// When it was sent, from when the log began.
    pub started: Duration,
    pub progress: Progress,
    pub answer: Option<Answer>,
    /// The start of the body received, and how much has come in all.
    pub body: Vec<u8>,
    pub received: u64,
    /// How long it took from being sent, once it is over.
    pub took: Option<Duration>,
}

impl Exchange {
    /// The answer's media type, without parameters.
    pub fn media_type(&self) -> Option<&str> {
        let headers = &self.answer.as_ref()?.headers;
        let (_, value) = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))?;
        Some(value.split(';').next().unwrap_or("").trim())
    }

    /// Whether it went wrong: not made, refused, or answered with an error.
    pub fn is_error(&self) -> bool {
        matches!(self.progress, Progress::Failed(_) | Progress::Refused(_))
            || self
                .answer
                .as_ref()
                .is_some_and(|answer| answer.status >= 400)
    }

    /// The last part of the address's path, with any query: what tells one
    /// request from another in a list.
    pub fn name(&self) -> &str {
        let rest = self
            .url
            .split_once("://")
            .map_or(self.url.as_str(), |(_, rest)| rest);
        let path = rest.split('#').next().unwrap_or(rest);
        let (before_query, _) = path.split_once('?').unwrap_or((path, ""));
        match before_query.trim_end_matches('/').rfind('/') {
            Some(slash) if slash + 1 < path.len() => &path[slash + 1..],
            // Nothing after the host: show the host.
            _ => path,
        }
    }

    /// The request as a `curl` command that makes it again.
    pub fn as_curl(&self) -> String {
        let quote = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
        let mut command = format!("curl -X {} {}", self.method, quote(&self.url));
        for (name, value) in &self.request_headers {
            command.push_str(&format!(" -H {}", quote(&format!("{name}: {value}"))));
        }
        if self.request_size > 0 {
            match std::str::from_utf8(&self.request_body) {
                Ok(body) if self.request_body.len() as u64 == self.request_size => {
                    command.push_str(&format!(" --data-raw {}", quote(body)));
                }
                // Not text, or not all kept: it cannot be written out.
                _ => command.push_str(" # the body is not shown"),
            }
        }
        command
    }
}

struct State {
    exchanges: VecDeque<Exchange>,
    next: ExchangeId,
    /// Whether going to another page keeps what is here.
    preserve: bool,
    began: Instant,
    /// The same moment by the clock on the wall, for what is saved.
    began_at: std::time::SystemTime,
    /// Told whenever something changes, so that it is shown.
    watcher: Option<UnboundedSender<()>>,
}

/// One tab's record. Cloning gives another handle to the same record.
#[derive(Clone)]
pub struct NetworkLog(Arc<Mutex<State>>);

impl Default for NetworkLog {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            exchanges: VecDeque::new(),
            next: 0,
            preserve: false,
            began: Instant::now(),
            began_at: std::time::SystemTime::now(),
            watcher: None,
        })))
    }
}

impl PartialEq for NetworkLog {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// What is asked, for [`NetworkLog::begin`].
pub struct Asked<'a> {
    pub initiator: Initiator,
    pub method: &'a str,
    pub url: &'a str,
    pub headers: Headers,
    pub body: &'a [u8],
}

impl NetworkLog {
    fn state(&self) -> MutexGuard<'_, State> {
        // A writer that panicked left at worst one half-written entry.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state();
        change(&mut state);
        if let Some(watcher) = &state.watcher
            && watcher.unbounded_send(()).is_err()
        {
            state.watcher = None;
        }
    }

    fn update(&self, id: ExchangeId, change: impl FnOnce(&mut Exchange, Duration)) {
        self.change(|state| {
            let now = state.began.elapsed();
            if let Some(exchange) = state.exchanges.iter_mut().find(|entry| entry.id == id) {
                let since = now.saturating_sub(exchange.started);
                change(exchange, since);
            }
        });
    }

    fn add(&self, asked: Asked, progress: Progress, purpose: Option<String>) -> ExchangeId {
        let mut id = 0;
        self.change(|state| {
            id = state.next;
            state.next += 1;
            if state.exchanges.len() >= MAX_EXCHANGES {
                state.exchanges.pop_front();
            }
            let over = matches!(progress, Progress::Refused(_) | Progress::Failed(_));
            state.exchanges.push_back(Exchange {
                id,
                initiator: asked.initiator,
                method: asked.method.to_owned(),
                url: asked.url.to_owned(),
                purpose,
                request_headers: asked.headers,
                request_body: asked.body[..asked.body.len().min(MAX_PREVIEW)].to_vec(),
                request_size: asked.body.len() as u64,
                started: state.began.elapsed(),
                progress,
                answer: None,
                body: Vec::new(),
                received: 0,
                took: over.then_some(Duration::ZERO),
            });
        });
        id
    }

    /// A request is being sent.
    pub fn begin(&self, asked: Asked) -> ExchangeId {
        self.add(asked, Progress::Waiting, None)
    }

    /// A request the browser would not make.
    pub fn refused(&self, asked: Asked, why: String) {
        self.add(asked, Progress::Refused(why), None);
    }

    /// A request an engine made by itself, for `purpose`.
    pub fn observed(&self, asked: Asked, purpose: String) {
        self.add(asked, Progress::Unobserved, Some(purpose));
    }

    /// The head of the answer came.
    pub fn answered(&self, id: ExchangeId, status: u16, headers: Headers) {
        self.update(id, |exchange, after| {
            exchange.progress = Progress::Receiving;
            exchange.answer = Some(Answer {
                status,
                headers,
                after,
            });
        });
    }

    /// More of the answer's body came.
    pub fn received(&self, id: ExchangeId, bytes: &[u8]) {
        self.update(id, |exchange, _| {
            exchange.received += bytes.len() as u64;
            let room = MAX_PREVIEW.saturating_sub(exchange.body.len());
            exchange
                .body
                .extend_from_slice(&bytes[..bytes.len().min(room)]);
        });
    }

    /// The answer is complete.
    pub fn finished(&self, id: ExchangeId) {
        self.update(id, |exchange, took| {
            exchange.progress = Progress::Finished;
            exchange.took = Some(took);
        });
    }

    /// The request could not be made, or its answer broke off.
    pub fn failed(&self, id: ExchangeId, why: String) {
        self.update(id, |exchange, took| {
            // Something that ended well is not undone by a late complaint.
            if exchange.progress != Progress::Finished {
                exchange.progress = Progress::Failed(why);
                exchange.took = Some(took);
            }
        });
    }

    /// The tab is going to another page: starts afresh, unless told to keep
    /// what it has.
    pub fn navigated(&self) {
        self.change(|state| {
            if !state.preserve {
                state.exchanges.clear();
                state.began = Instant::now();
            }
        });
    }

    pub fn clear(&self) {
        self.change(|state| {
            state.exchanges.clear();
            state.began = Instant::now();
        });
    }

    pub fn preserves(&self) -> bool {
        self.state().preserve
    }

    pub fn set_preserve(&self, preserve: bool) {
        self.change(|state| state.preserve = preserve);
    }

    /// How long the log has been running: the time its entries count from.
    pub fn elapsed(&self) -> Duration {
        self.state().began.elapsed()
    }

    /// A copy of everything recorded, oldest first.
    /// Everything here as a HAR file, which other tools read.
    pub fn as_har(&self) -> String {
        let began = self.state().began_at;
        crate::har::har(&self.exchanges(), began)
    }

    pub fn exchanges(&self) -> Vec<Exchange> {
        self.state().exchanges.iter().cloned().collect()
    }

    /// Told of every change from now on, in place of whoever watched before.
    pub fn watch(&self) -> UnboundedReceiver<()> {
        let (watcher, changes) = unbounded();
        self.state().watcher = Some(watcher);
        changes
    }
}

/// Reads an answer's body while writing down what passes: how much, the
/// start of it, and how it ended.
pub struct Recorded<R> {
    body: R,
    log: NetworkLog,
    id: ExchangeId,
    over: bool,
}

impl<R> Recorded<R> {
    pub fn new(body: R, log: NetworkLog, id: ExchangeId) -> Self {
        Self {
            body,
            log,
            id,
            over: false,
        }
    }
}

impl<R: std::io::Read> std::io::Read for Recorded<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self.body.read(buffer) {
            Ok(0) if !buffer.is_empty() => {
                self.over = true;
                self.log.finished(self.id);
                Ok(0)
            }
            Ok(read) => {
                self.log.received(self.id, &buffer[..read]);
                Ok(read)
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => Err(error),
            Err(error) => {
                self.over = true;
                self.log.failed(self.id, error.to_string());
                Err(error)
            }
        }
    }
}

impl<R> Drop for Recorded<R> {
    fn drop(&mut self) {
        if !self.over {
            self.log
                .failed(self.id, "it was dropped before it had all arrived".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    fn get(url: &str) -> Asked<'_> {
        Asked {
            initiator: Initiator::App,
            method: "GET",
            url,
            headers: Vec::new(),
            body: &[],
        }
    }

    #[test]
    fn a_request_is_followed_from_being_sent_to_its_end() {
        let log = NetworkLog::default();
        let id = log.begin(get("https://a.example/data.json?page=2"));
        assert_eq!(log.exchanges()[0].progress, Progress::Waiting);

        let headers = vec![(
            "Content-Type".into(),
            "application/json; charset=utf-8".into(),
        )];
        log.answered(id, 200, headers);
        log.received(id, b"{\"a\":");
        log.received(id, b"1}");
        let exchange = &log.exchanges()[0];
        assert_eq!(exchange.progress, Progress::Receiving);
        assert_eq!(exchange.took, None);

        log.finished(id);
        let exchange = &log.exchanges()[0];
        assert_eq!(exchange.progress, Progress::Finished);
        assert_eq!(exchange.media_type(), Some("application/json"));
        assert_eq!(
            (exchange.received, &exchange.body[..]),
            (7, &b"{\"a\":1}"[..])
        );
        assert!(exchange.took.is_some() && !exchange.is_error());
        assert_eq!(exchange.name(), "data.json?page=2");
        // A failure reported after the end changes nothing.
        log.failed(id, "late".into());
        assert_eq!(log.exchanges()[0].progress, Progress::Finished);
    }

    #[test]
    fn errors_are_refusals_failures_and_error_statuses() {
        let log = NetworkLog::default();
        log.refused(get("https://other.example/"), "another origin".into());
        let failed = log.begin(get("https://a.example/x"));
        log.failed(failed, "connection refused".into());
        let missing = log.begin(get("https://a.example/y"));
        log.answered(missing, 404, Vec::new());
        log.finished(missing);
        let fine = log.begin(get("https://a.example/z"));
        log.answered(fine, 204, Vec::new());
        log.finished(fine);
        let errors: Vec<bool> = log.exchanges().iter().map(Exchange::is_error).collect();
        assert_eq!(errors, [true, true, true, false]);
        assert_eq!(log.exchanges()[0].name(), "other.example/");
    }

    #[test]
    fn only_the_start_of_a_body_and_the_newest_requests_are_kept() {
        let log = NetworkLog::default();
        let id = log.begin(get("https://a.example/big"));
        log.answered(id, 200, Vec::new());
        for _ in 0..3 {
            log.received(id, &vec![7; MAX_PREVIEW / 2 + 1]);
        }
        let exchange = &log.exchanges()[0];
        assert_eq!(exchange.body.len(), MAX_PREVIEW);
        assert_eq!(exchange.received, 3 * (MAX_PREVIEW as u64 / 2 + 1));

        for _ in 0..MAX_EXCHANGES + 5 {
            log.begin(get("https://a.example/"));
        }
        let kept = log.exchanges();
        assert_eq!(kept.len(), MAX_EXCHANGES);
        assert_eq!(kept[0].id, 6);
    }

    #[test]
    fn going_elsewhere_starts_afresh_unless_told_to_keep_the_log() {
        let log = NetworkLog::default();
        log.begin(get("https://a.example/"));
        log.navigated();
        assert!(log.exchanges().is_empty());

        log.set_preserve(true);
        log.begin(get("https://a.example/"));
        log.navigated();
        assert_eq!(log.exchanges().len(), 1);
        log.clear();
        assert!(log.exchanges().is_empty());
    }

    #[test]
    fn a_body_is_recorded_as_it_is_read() {
        let log = NetworkLog::default();
        let id = log.begin(get("https://a.example/doc"));
        log.answered(id, 200, Vec::new());
        let mut body = Recorded::new(&b"hello there"[..], log.clone(), id);
        let mut start = [0; 5];
        body.read_exact(&mut start).unwrap();
        assert_eq!(log.exchanges()[0].received, 5);
        let mut rest = Vec::new();
        body.read_to_end(&mut rest).unwrap();
        assert_eq!(log.exchanges()[0].progress, Progress::Finished);
        assert_eq!(log.exchanges()[0].body, b"hello there");

        // A body that is given up on is said to have failed.
        let id = log.begin(get("https://a.example/abandoned"));
        drop(Recorded::new(&b"unread"[..], log.clone(), id));
        assert!(matches!(log.exchanges()[1].progress, Progress::Failed(_)));
    }

    #[test]
    fn a_watcher_hears_of_changes_and_a_request_can_be_written_as_curl() {
        let log = NetworkLog::default();
        let mut changes = log.watch();
        let id = log.begin(Asked {
            initiator: Initiator::App,
            method: "POST",
            url: "https://a.example/it's",
            headers: vec![("Content-Type".into(), "text/plain".into())],
            body: b"hi",
        });
        assert!(changes.try_recv().is_ok());
        assert_eq!(
            log.exchanges()[0].as_curl(),
            r"curl -X POST 'https://a.example/it'\''s' -H 'Content-Type: text/plain' --data-raw 'hi'"
        );
        let _ = id;
    }
}
