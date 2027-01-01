//! The app process: runs apps on behalf of the browser, confined by the
//! operating system's sandbox.
//!
//! The browser starts it with one end of a socket pair as standard input.
//! Apps are confined twice over: WebAssembly gives an app nothing but the
//! interfaces it is handed, and the sandbox means that even code that broke
//! out of WebAssembly would find no files, network or other processes.

use std::collections::HashMap;
use std::io;
use std::os::fd::FromRawFd as _;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use crate::document::{Reader, Start};
use crate::ipc::{
    FromApp, InstanceId, Program, ToApp, decode_response, encode_request, encode_update,
    read_message, write_long,
};
use crate::island::{Islands, keep_event};
use crate::storage::Storage;
use crate::tree::{Mutation, Tree, kind_of};
use crate::{AppHandle, AppHost, AppUpdate, Event, NodeId, Request, Voice};

/// The body of the app process's `main`.
pub fn run() -> ExitCode {
    // Whatever else the browser had open is none of this process's business.
    sandbox::close_inherited_descriptors();
    // SAFETY: the browser starts this process with a socket as descriptor 0,
    // and nothing else in the process uses standard input.
    let socket = unsafe { UnixStream::from_raw_fd(0) };
    if socket.peer_addr().is_err() {
        eprintln!("browser-app is started by the browser, with a socket as standard input");
        return ExitCode::FAILURE;
    }

    // Before anything from the browser, and so anything from a site, is read.
    match sandbox::enter(sandbox::Profile::App) {
        Ok(()) => {}
        Err(sandbox::Error::Unsupported) => {
            eprintln!(
                "browser-app: no sandbox on this platform; apps are confined by WebAssembly only"
            );
        }
        Err(error) => {
            eprintln!("browser-app: {error}");
            return ExitCode::FAILURE;
        }
    }

    match serve(socket) {
        // The browser closing the socket is how it ends the process.
        Err(error) if error.kind() != io::ErrorKind::UnexpectedEof => {
            eprintln!("browser-app: {error}");
            ExitCode::FAILURE
        }
        _ => ExitCode::SUCCESS,
    }
}

/// What one app in this process is given: its link to the browser and the
/// origin's store, which every app in the process shares.
#[derive(Clone)]
struct Host {
    instance: InstanceId,
    browser: Arc<Mutex<UnixStream>>,
    storage: Arc<Mutex<Storage>>,
    /// Set by the developer tools: the store takes nothing more.
    full: Arc<std::sync::atomic::AtomicBool>,
}

impl Host {
    fn tell_browser(&self, message: &FromApp, payload: &[u8]) {
        let mut browser = lock(&self.browser);
        if write_long(&mut *browser, &FromApp::Part, message, payload).is_err() {
            // The browser is gone; so is the reason to run.
            std::process::exit(0);
        }
    }
}

impl AppHost for Host {
    fn update(&self, update: AppUpdate) {
        let instance = self.instance;
        self.tell_browser(&FromApp::Update { instance }, &encode_update(&update));
    }

    fn fetch(&self, id: u32, request: Request) {
        // This process has no network. The browser makes the request, if it
        // is one the app may make.
        let instance = self.instance;
        self.tell_browser(&FromApp::Fetch { instance, id }, &encode_request(&request));
    }

    fn storage_get(&self, key: &str) -> Option<Vec<u8>> {
        lock(&self.storage).get(key).map(<[u8]>::to_vec)
    }

    fn storage_set(&self, key: String, value: Vec<u8>) -> Result<(), String> {
        if self.full.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(format!(
                "the store is full ({} MiB)",
                crate::storage::QUOTA >> 20
            ));
        }
        // This process has no files. Its copy answers reads; the browser
        // keeps what is written.
        lock(&self.storage).set(key.clone(), value.clone())?;
        self.tell_browser(&FromApp::StorageSet { key }, &value);
        Ok(())
    }

    fn storage_remove(&self, key: &str) {
        if lock(&self.storage).remove(key) {
            self.tell_browser(
                &FromApp::StorageRemove {
                    key: key.to_owned(),
                },
                &[],
            );
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The most events kept for an app that has not started.
const MAX_KEPT_EVENTS: usize = 256;

/// A document being shown, and the app that is to take its page over, if it
/// names one.
struct Document {
    /// `None` once the document has all arrived.
    reader: Option<Reader>,
    host: Host,
    /// Where the document came from: what its app is told it was loaded from.
    url: String,
    /// The page as the document has built it so far.
    tree: Tree,
    app: Wanted,
    /// Events for the app from before it started, oldest first.
    kept: Vec<(NodeId, Event)>,
    /// What the app was told when the page was rendered, if the document
    /// says.
    recording: Option<crate::replay::Recording>,
    /// The parts of the page the document gives to apps, if any.
    islands: Islands,
    /// Events the document's server is to be told of, oldest first, as
    /// they are posted.
    posts: std::collections::VecDeque<Post>,
    /// Whether one is on its way. They go one at a time, so in order.
    posting: bool,
}

/// An event as it is posted to a document's server.
struct Post {
    /// The node, if this is its text changing: a later one takes its place.
    typed_in: Option<NodeId>,
    body: String,
}

/// The number of the request that posts a document's events. The apps of
/// islands count up from nothing, and a document has those or this.
const EVENT_POST: u32 = u32::MAX;
/// How much of a posted event is passed on for the developer tools.
const MAX_POST_SHOWN: usize = 512;

/// Where a document's app has got to.
enum Wanted {
    /// The document names none, or the one it named could not be had.
    Nothing,
    /// The browser has been asked for it.
    Asked(Start),
    Arrived(Vec<u8>, Start),
}

impl Document {
    /// Shows what a piece of the document added, or says why it cannot be
    /// shown. Returns whether the document is still good.
    fn show(&mut self, read: Result<Vec<Vec<Mutation>>, String>) -> bool {
        // What it changed is said before the change is made.
        let changes = self.reader.as_mut().map(Reader::take_changes);
        for change in changes.unwrap_or_default() {
            self.host.update(AppUpdate::Said(Voice::Change, change));
        }
        let shown = read.and_then(|batches| {
            for batch in batches {
                // Kept here too, to compare with what the app builds.
                self.tree
                    .apply(batch.clone())
                    .map_err(|error| error.to_string())?;
                self.host.update(AppUpdate::Commit(batch));
            }
            Ok(())
        });
        if let Err(error) = &shown {
            // What is wrong comes first. The line it is on, if the reader
            // quoted it, is for whoever wrote the document.
            let mut lines = error.lines();
            let what = lines.next().unwrap_or_default();
            for quoted in lines {
                let said = AppUpdate::Said(Voice::Error, quoted.to_owned());
                self.host.update(said);
            }
            let reason = format!("This document cannot be shown: {what}.");
            self.host.update(AppUpdate::Stopped(reason));
        }
        shown.is_ok()
    }

    /// Asks the browser for the document's app, the first time it is known.
    fn ask_for_app(&mut self) {
        if let Some(reader) = &self.reader {
            let wanted = self.islands.note(reader.islands());
            self.ask_for_islands(wanted);
        }
        let named = self.reader.as_ref().and_then(|reader| reader.app());
        if let (Wanted::Nothing, Some(app)) = (&self.app, named) {
            let (instance, url) = (self.host.instance, app.url.clone());
            self.app = Wanted::Asked(app.start);
            self.host
                .tell_browser(&FromApp::WantsApp { instance, url }, &[]);
        }
    }

    /// Asks the browser for the apps of the document's islands.
    fn ask_for_islands(&mut self, wanted: Vec<String>) {
        for url in wanted {
            let instance = self.host.instance;
            self.host
                .tell_browser(&FromApp::WantsIsland { instance, url }, &[]);
        }
    }

    /// Starts the islands that can be started: the document has all arrived
    /// and their apps have.
    fn start_islands(&mut self) {
        if self.reader.is_some() || self.islands.is_empty() {
            return;
        }
        if let Err(error) = self.islands.begin(&mut self.tree) {
            let reason = format!("This document cannot be shown: {error}.");
            self.host.update(AppUpdate::Stopped(reason));
            return self.islands.clear();
        }
        self.islands.start_ready(&self.host, &self.url);
    }

    /// Tells the document's server of an event, if the document says where
    /// and the node is one it is told of. Returns whether the document is
    /// one whose events go to a server at all.
    fn post(&mut self, node: NodeId, event: &Event) -> bool {
        let Some(reader) = self
            .reader
            .as_ref()
            .filter(|reader| reader.events().is_some())
        else {
            return false;
        };
        // What is typed is the browser's to hold; a copy is kept here to
        // send along with a press.
        if let Event::TextChanged(text) = event {
            self.tree.set_input_text(node, text.clone());
        }
        let kind = kind_of(event);
        let who = reader
            .told(node, kind)
            .filter(|_| self.tree.listens(node, kind));
        let (Some(who), true) = (who, self.posts.len() < MAX_KEPT_EVENTS) else {
            return true;
        };
        let quoted = crate::document::quoted;
        let (body, typed_in) = match event {
            Event::TextChanged(text) => (
                format!(
                    "{{\"node\":{who},\"event\":\"text-changed\",\"text\":{}}}",
                    quoted(text)
                ),
                Some(node),
            ),
            _ => {
                let fields: Vec<String> = reader
                    .fields()
                    .into_iter()
                    .filter_map(|(name, id)| {
                        let text = &self.tree.node(id)?.text;
                        Some(format!("{}:{}", quoted(&name), quoted(text)))
                    })
                    .collect();
                let fields = fields.join(",");
                (
                    format!("{{\"node\":{who},\"event\":\"click\",\"fields\":{{{fields}}}}}"),
                    None,
                )
            }
        };
        // Only the newest of what is typed in a field is worth sending.
        match self.posts.back_mut() {
            Some(last) if typed_in.is_some() && last.typed_in == typed_in => last.body = body,
            _ => self.posts.push_back(Post { typed_in, body }),
        }
        self.post_next();
        true
    }

    /// Posts the oldest event that waits, if none is on its way.
    fn post_next(&mut self) {
        let url = self.reader.as_ref().and_then(|reader| reader.events());
        let (Some(url), false) = (url, self.posting) else {
            return;
        };
        let Some(post) = self.posts.pop_front() else {
            return;
        };
        self.posting = true;
        let said: String = post.body.chars().take(MAX_POST_SHOWN).collect();
        self.host.update(AppUpdate::Said(Voice::Posted, said));
        let request = Request {
            method: crate::Method::Post,
            url: url.to_owned(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: Some(post.body.into_bytes()),
        };
        self.host.fetch(EVENT_POST, request);
    }

    /// Keeps an event for the app, if it is one the page listens for.
    fn keep(&mut self, node: NodeId, event: Event) {
        if self.post(node, &event) {
            return;
        }
        if !self.islands.is_empty() {
            return self.islands.event(&self.tree, node, event);
        }
        if matches!(self.app, Wanted::Nothing) || !self.tree.listens(node, kind_of(&event)) {
            return;
        }
        keep_event(&mut self.kept, node, event, MAX_KEPT_EVENTS);
    }

    /// Whether the app can be started now: it has arrived, the page it takes
    /// over is whole, and it is wanted yet.
    fn ready(&self) -> bool {
        self.reader.is_none()
            && match &self.app {
                Wanted::Arrived(_, Start::Load) => true,
                Wanted::Arrived(_, Start::FirstUse) => !self.kept.is_empty(),
                _ => false,
            }
    }

    /// Whether there is nothing more to wait for: the document has all
    /// arrived and no app is coming, for the page or for part of it.
    fn done(&self) -> bool {
        self.reader.is_none() && matches!(self.app, Wanted::Nothing) && self.islands.is_empty()
    }

    /// Starts the app on the page the document built.
    fn take_over(self) -> AppHandle {
        let Wanted::Arrived(component, _) = self.app else {
            unreachable!("only called when the app has arrived");
        };
        let host = TakingOver {
            host: self.host,
            page: self.tree,
            phase: Mutex::new(Phase::Starting {
                built: Tree::new(),
                changes: Vec::new(),
            }),
        };
        let app = crate::start_replaying(component, self.url, host, self.recording);
        app.send_kept(self.kept);
        app
    }
}

/// What an app that takes a page over is given: what any app is, with its
/// start-up held back until it can replace the page in one go.
struct TakingOver {
    host: Host,
    /// The page as the document left it.
    page: Tree,
    phase: Mutex<Phase>,
}

enum Phase {
    /// Start-up is running. What the app commits is gathered, not shown.
    Starting {
        built: Tree,
        changes: Vec<Mutation>,
    },
    /// The page is the app's. Events kept from before are being given to
    /// it, each checked against the page as the app has it now.
    Catching {
        built: Tree,
    },
    Running,
    /// The app failed before it took over. The document's page stays.
    Failed,
}

impl TakingOver {
    fn fail(&self, phase: &mut Phase, reason: &str) {
        *phase = Phase::Failed;
        self.host.update(AppUpdate::Notice(format!(
            "The page's app stopped before it took over: {reason}"
        )));
    }
}

impl AppHost for TakingOver {
    fn update(&self, update: AppUpdate) {
        let mut phase = lock(&self.phase);
        match (&mut *phase, update) {
            (Phase::Starting { built, changes }, AppUpdate::Commit(batch)) => {
                match built.apply(batch.clone()) {
                    Ok(()) => changes.extend(batch),
                    Err(error) => self.fail(&mut phase, &error.to_string()),
                }
            }
            (Phase::Starting { .. }, AppUpdate::Stopped(reason)) => self.fail(&mut phase, &reason),
            (Phase::Catching { built }, AppUpdate::Commit(batch)) => {
                // The browser finds any fault in it; here it only has to be
                // followed.
                let _ = built.apply(batch.clone());
                self.host.update(AppUpdate::Commit(batch));
            }
            (Phase::Failed, _) => {}
            (_, update) => self.host.update(update),
        }
    }

    fn started(&self) {
        let mut phase = lock(&self.phase);
        let Phase::Starting { built, changes } = std::mem::replace(&mut *phase, Phase::Running)
        else {
            *phase = Phase::Failed;
            return;
        };
        self.host.update(match built == self.page {
            true => AppUpdate::Notice(
                "The page's app took over. It built the page the document showed.".into(),
            ),
            false => AppUpdate::Takeover(changes),
        });
        *phase = Phase::Catching { built };
    }

    fn accepts_kept(&self, node: NodeId, event: &Event) -> bool {
        match &*lock(&self.phase) {
            Phase::Catching { built } => built.listens(node, kind_of(event)),
            _ => false,
        }
    }

    fn kept_events_done(&self) {
        let mut phase = lock(&self.phase);
        if matches!(*phase, Phase::Catching { .. }) {
            *phase = Phase::Running;
        }
    }

    fn fetch(&self, id: u32, request: Request) {
        self.host.fetch(id, request);
    }

    fn storage_get(&self, key: &str) -> Option<Vec<u8>> {
        self.host.storage_get(key)
    }

    fn storage_set(&self, key: String, value: Vec<u8>) -> Result<(), String> {
        self.host.storage_set(key, value)
    }

    fn storage_remove(&self, key: &str) {
        self.host.storage_remove(key);
    }
}

fn serve(socket: UnixStream) -> io::Result<()> {
    let mut reader = socket.try_clone()?;
    let browser = Arc::new(Mutex::new(socket));
    let storage = Arc::new(Mutex::new(Storage::default()));
    let full = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // Apps that are about to be started with a clock and random numbers
    // that are the same every time.
    let mut repeatable: std::collections::HashSet<InstanceId> = std::collections::HashSet::new();
    let mut apps: HashMap<InstanceId, AppHandle> = HashMap::new();
    // Documents that are still arriving, or waiting for their app.
    let mut documents: HashMap<InstanceId, Document> = HashMap::new();
    // Apps that are about to be started and are to be profiled from then.
    let mut profiled: std::collections::HashSet<InstanceId> = std::collections::HashSet::new();
    // Breakpoints for apps that are about to be started to be debugged.
    let mut breakpoints: HashMap<InstanceId, Vec<String>> = HashMap::new();
    // Sessions for apps that are about to be started.
    let mut sessions: HashMap<InstanceId, crate::replay::Session> = HashMap::new();
    // This process has no files: what it compiles, the browser keeps.
    let keeper = browser.clone();
    crate::code::on_compiled(move |key, code| {
        let compiled = FromApp::Compiled { key };
        let _ = write_long(&mut *lock(&keeper), &FromApp::Part, &compiled, &code);
    });
    // The beginning of a payload too long for one message.
    let mut begun: Vec<u8> = Vec::new();
    loop {
        let (message, mut payload) = read_message::<ToApp>(&mut reader)?;
        if matches!(message, ToApp::Part) {
            begun.append(&mut payload);
            continue;
        }
        if !begun.is_empty() {
            begun.append(&mut payload);
            payload = std::mem::take(&mut begun);
        }
        // The document this message is about, taken out while it is dealt
        // with and put back if there is more to come for it.
        let mut about = None;
        match message {
            ToApp::Part => {}
            ToApp::Code { key } => crate::code::offer(key, payload),
            ToApp::Storage => {
                if let Some(stored) = Storage::decode(&payload) {
                    *lock(&storage) = stored;
                }
            }
            ToApp::Start {
                instance,
                url,
                program,
            } => {
                let host = Host {
                    instance,
                    browser: browser.clone(),
                    storage: storage.clone(),
                    full: full.clone(),
                };
                let session = sessions.remove(&instance);
                let breakpoints = breakpoints.remove(&instance).unwrap_or_default();
                match (program, session) {
                    (Program::App | Program::AppDebugged, session) => {
                        let starting = crate::Starting {
                            session,
                            debug: program == Program::AppDebugged,
                            breakpoints,
                            profile: profiled.remove(&instance),
                            repeatable: repeatable.remove(&instance),
                        };
                        apps.insert(instance, crate::start_as(payload, url, host, starting));
                    }
                    // Read here, where a flaw in the reading could reach
                    // nothing, and shown piece by piece as it arrives.
                    (Program::Document(format), _) => {
                        let mut reader = Reader::new(format);
                        let read = reader.feed(&payload);
                        let mut document = Document {
                            reader: Some(reader),
                            host,
                            url,
                            tree: Tree::new(),
                            app: Wanted::Nothing,
                            kept: Vec::new(),
                            recording: None,
                            islands: Islands::default(),
                            posts: Default::default(),
                            posting: false,
                        };
                        if document.show(read) {
                            about = Some((instance, document));
                        }
                    }
                }
            }
            ToApp::More { instance } => {
                if let Some(mut document) = documents.remove(&instance) {
                    let read = document.reader.as_mut().map(|reader| reader.feed(&payload));
                    if read.is_none_or(|read| document.show(read)) {
                        about = Some((instance, document));
                    }
                }
            }
            ToApp::End { instance, complete } => {
                if let Some(mut document) = documents.remove(&instance) {
                    document.ask_for_app();
                    let rest = match (document.reader.take(), complete) {
                        (Some(mut reader), true) => {
                            document.recording = reader.take_recording();
                            let rest = reader.end();
                            // The last node is only known at the end.
                            let wanted = document.islands.note(reader.islands());
                            document.ask_for_islands(wanted);
                            rest
                        }
                        (Some(reader), false) if reader.live() => {
                            // Not a fault in the page, which stays.
                            document.host.update(AppUpdate::Lost);
                            continue;
                        }
                        (Some(_), false) => Err("it stopped arriving before its end".into()),
                        (None, _) => Ok(Vec::new()),
                    };
                    if document.show(rest) {
                        about = Some((instance, document));
                    }
                }
            }
            ToApp::Attach { instance, found } => {
                if let Some(mut document) = documents.remove(&instance) {
                    // One that was not asked for, or came twice, is ignored.
                    if let Wanted::Asked(start) = document.app {
                        document.app = match found {
                            true => Wanted::Arrived(payload, start),
                            false => {
                                let why = String::from_utf8_lossy(&payload);
                                document.host.update(AppUpdate::Notice(format!(
                                    "The page's app could not be loaded: {why}"
                                )));
                                document.kept.clear();
                                Wanted::Nothing
                            }
                        };
                    }
                    about = Some((instance, document));
                }
            }
            ToApp::Event {
                instance,
                node,
                event,
            } => {
                if let Some(app) = apps.get(&instance) {
                    app.send_event(node, event);
                } else if let Some(mut document) = documents.remove(&instance) {
                    document.keep(node, event);
                    about = Some((instance, document));
                }
            }
            ToApp::Response { instance, id } => {
                if let Some(app) = apps.get(&instance) {
                    let response = decode_response(&payload)
                        .unwrap_or_else(|| Err("the browser's answer could not be read".into()));
                    app.send_response(id, response);
                } else if let Some(document) = documents.get_mut(&instance) {
                    if id == EVENT_POST && document.posting {
                        let said = match decode_response(&payload) {
                            Some(Ok(response)) => {
                                let voice = match response.status {
                                    200..=299 => Voice::Posted,
                                    _ => Voice::Warn,
                                };
                                (voice, format!("the server answered {}", response.status))
                            }
                            Some(Err(why)) => {
                                (Voice::Warn, format!("the event was not taken: {why}"))
                            }
                            None => (Voice::Warn, "the event's answer could not be read".into()),
                        };
                        document.host.update(AppUpdate::Said(said.0, said.1));
                        // Whatever the server said, the next may go.
                        document.posting = false;
                        document.post_next();
                        continue;
                    }
                    let response = decode_response(&payload)
                        .unwrap_or_else(|| Err("the browser's answer could not be read".into()));
                    document.islands.response(id, response);
                }
            }
            ToApp::AttachIsland {
                instance,
                url,
                found,
            } => {
                if let Some(mut document) = documents.remove(&instance) {
                    if let Some(note) = document.islands.arrived(&url, found, payload) {
                        document.host.update(AppUpdate::Notice(note));
                    }
                    about = Some((instance, document));
                }
            }
            ToApp::Session { instance } => {
                // One that cannot be read is left out, and the app starts
                // as any app does.
                if let Ok(session) = crate::replay::Session::from_file(&payload) {
                    sessions.insert(instance, session);
                }
            }
            ToApp::StorageEdit { key, set } => {
                let mut storage = lock(&storage);
                match (key, set) {
                    // The browser has checked it against the limits, and
                    // this copy checks again.
                    (Some(key), true) => drop(storage.set(key, payload)),
                    (Some(key), false) => drop(storage.remove(&key)),
                    (None, _) => storage.clear(),
                }
            }
            ToApp::StorageFull { full: now } => {
                full.store(now, std::sync::atomic::Ordering::Relaxed);
            }
            ToApp::Repeatable { instance } => {
                if repeatable.len() < 64 {
                    repeatable.insert(instance);
                }
            }
            ToApp::Profile { instance, on } => match apps.get(&instance) {
                Some(app) => app.profile(on),
                None if on && profiled.len() < 64 => {
                    profiled.insert(instance);
                }
                None => {}
            },
            ToApp::TellSession { instance } => {
                if let Some(app) = apps.get(&instance) {
                    app.ask_session();
                }
            }
            ToApp::Debug { instance, command } => match (apps.get(&instance), command) {
                (Some(app), command) => app.send_debug(command),
                // For an app that is about to be started: in place before
                // it runs anything.
                (None, crate::DebugCommand::Break(asked)) => {
                    let waiting = breakpoints.entry(instance).or_default();
                    if waiting.len() < 64 {
                        waiting.push(asked);
                    }
                }
                (None, _) => {}
            },
            ToApp::Close { instance } => {
                apps.remove(&instance);
                documents.remove(&instance);
            }
        }
        if let Some((instance, mut document)) = about {
            document.ask_for_app();
            document.start_islands();
            if document.ready() {
                apps.insert(instance, document.take_over());
            } else if !document.done() {
                documents.insert(instance, document);
            }
        }
    }
}

/// `browser-app replay <app> <session>`: starts the app in the file `app`
/// and tells it everything in the saved session, with no browser, no
/// window and no network, and says what it did: for a report of what went
/// wrong on somebody else's machine, or as a test.
///
/// The app is as confined as in the browser: both files are read before
/// anything of theirs is looked at, and then the sandbox is entered. What
/// the app stores goes nowhere, and what it found in its store is what the
/// session says it found. Requests it makes that the session has no
/// answer for are named and left unanswered.
///
/// The exit status says whether the app got to the end of the session.
pub fn replay(app: &str, session: &str) -> ExitCode {
    let read = |path: &str| std::fs::read(path).map_err(|error| format!("{path}: {error}"));
    let files = read(app).and_then(|bytes| Ok((bytes, read(session)?)));
    let (bytes, saved) = match files {
        Ok(files) => files,
        Err(error) => {
            eprintln!("browser-app: {error}");
            return ExitCode::FAILURE;
        }
    };
    match sandbox::enter(sandbox::Profile::App) {
        Ok(()) | Err(sandbox::Error::Unsupported) => {}
        Err(error) => {
            eprintln!("browser-app: {error}");
            return ExitCode::FAILURE;
        }
    }
    let session = match crate::replay::Session::from_file(&saved) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("browser-app: {session}: {error}");
            return ExitCode::FAILURE;
        }
    };

    /// Passes on what the app does, and takes what it stores.
    struct Watch(Mutex<std::sync::mpsc::Sender<Told>>);
    enum Told {
        Update(AppUpdate),
        Asked(Request),
    }
    impl Watch {
        fn tell(&self, told: Told) {
            let _ = lock(&self.0).send(told);
        }
    }
    impl AppHost for Watch {
        fn update(&self, update: AppUpdate) {
            self.tell(Told::Update(update));
        }
        fn fetch(&self, _id: u32, request: Request) {
            self.tell(Told::Asked(request));
        }
        fn storage_set(&self, _key: String, _value: Vec<u8>) -> Result<(), String> {
            Ok(())
        }
    }

    let url = session.url.clone();
    let steps = session.steps.len();
    println!("{url}, told {steps} things:");
    let (sender, told) = std::sync::mpsc::channel();
    let host = Watch(Mutex::new(sender));
    let _app = crate::start_from_session(bytes, url, host, session, false);
    let mut tree = Tree::new();
    let (mut step, mut commits) = (0, 0);
    let stopped = loop {
        let Ok(next) = told.recv() else {
            break Some("The app went away.".to_owned());
        };
        match next {
            Told::Update(AppUpdate::Heard(cause)) => {
                step += 1;
                println!("{step:>4}  {cause}");
            }
            Told::Update(AppUpdate::Commit(batch)) => {
                commits += 1;
                println!("        commit {commits}: {} changes", batch.len());
                if let Err(error) = tree.apply(batch) {
                    break Some(format!("The app was stopped: {error}."));
                }
            }
            Told::Update(AppUpdate::Said(voice, text)) => {
                let voice = format!("{voice:?}").to_lowercase();
                println!("        {voice}: {text}");
            }
            Told::Asked(request) => {
                println!("        asks for {} and is not answered", request.url);
            }
            Told::Update(AppUpdate::Stopped(reason)) => break Some(reason),
            // The session is told: this is where it ends.
            Told::Update(AppUpdate::Notice(_)) => break None,
            Told::Update(_) => {}
        }
    };
    // Requests made at the very end are said just after.
    while let Ok(Told::Asked(request)) = told.recv_timeout(std::time::Duration::from_millis(50)) {
        println!("        asks for {} and is not answered", request.url);
    }
    if let Some(reason) = stopped {
        println!("{reason}");
        return ExitCode::FAILURE;
    }
    println!("It ends with this page, of {} nodes:", tree.len());
    let mut stack = vec![(crate::ROOT, 0)];
    while let Some((id, depth)) = stack.pop() {
        let Some(node) = tree.node(id) else { continue };
        let kind = format!("{:?}", node.kind).to_lowercase();
        let text = match node.text.is_empty() {
            true => String::new(),
            false => format!(" {:?}", node.text),
        };
        println!("{:indent$}{kind} #{id}{text}", "", indent = 2 + depth * 2);
        stack.extend(node.children.iter().rev().map(|child| (*child, depth + 1)));
    }
    ExitCode::SUCCESS
}
