//! Starts and talks to app processes: one per origin, shared by every app
//! from that origin and ended when the last of them closes.

use std::collections::HashMap;
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use platform_host::document::MAX_ISLANDS;
use platform_host::ipc::{
    FromApp, InstanceId, Program, ToApp, decode_request, decode_update, encode_response,
    read_message, write_long,
};
use platform_host::{AppUpdate, Event, NodeId, code};
use platform_render::network::{Asked, Initiator, NetworkLog};

use crate::broker::{self, OriginStorage, origin};
use platform_render::faults::{
    Action, Confinement, OriginTools, Shared as Faults, StoreSnapshot, ToolAction,
};

/// The most requests the browser makes at once for one origin's apps.
const MAX_REQUESTS_IN_FLIGHT: usize = 32;

/// How many apps' compiled code is kept for one origin.
const MAX_KEPT_APPS: usize = 64;
/// How much compiled code is kept for one origin, over all its apps.
const MAX_KEPT_BYTES: u64 = 4 << 30;

/// How much of a document is handed to its process at a time, in bytes.
const DOCUMENT_PIECE: usize = 16 << 10;
/// How long a document that has not ended may send nothing before its
/// server is taken to be gone. One that means to stay sends something, a
/// line break will do, more often than this.
const SILENCE: std::time::Duration = std::time::Duration::from_secs(60);

/// Where the bytes of an app or document come from.
pub enum Source {
    /// All of them, already here.
    Whole(Vec<u8>),
    /// Still arriving: read as they come, off the main thread.
    Arriving(Box<dyn Read + Send>),
    /// All of an app, to be started by telling it again everything in a
    /// session of it.
    Again(Vec<u8>, Box<platform_host::replay::Session>),
}

/// The app processes that are running, by the origin they serve.
pub struct AppProcesses {
    by_origin: HashMap<String, Weak<Process>>,
    next_instance: InstanceId,
    /// Where origins' stores are kept; `None` keeps them in memory only.
    storage_directory: Option<PathBuf>,
    /// Where each origin's apps are held when they are debugged: kept
    /// here so that they are in place again each time one is started.
    breakpoints: HashMap<String, Vec<String>>,
    /// Breakpoints every app is started with: `--break` on the command
    /// line.
    pub break_everywhere: Vec<String>,
    /// What the developer tools make go wrong for each origin, and what
    /// is made to go wrong for every origin: `--fault` on the command line.
    faults: HashMap<String, Faults>,
    pub fault_everywhere: Vec<String>,
    /// Whether every app is profiled from its start, and for how long
    /// (for good, if no time is given): `--profile`, `--profile=2`.
    pub profile_from_start: Option<Option<std::time::Duration>>,
}

/// One running app. Dropping it stops the app, and its process too if it was
/// the last app there.
pub struct RunningApp {
    process: Arc<Process>,
    instance: InstanceId,
}

struct Process {
    child: Arc<Mutex<Child>>,
    link: Arc<Link>,
}

/// Whether the kernel is confining a process, where it can be asked.
#[cfg(target_os = "macos")]
fn is_sandboxed(process_id: u32) -> Option<bool> {
    unsafe extern "C" {
        fn sandbox_check(pid: i32, operation: *const std::ffi::c_char, kind: i32, ...) -> i32;
    }
    // SAFETY: with no operation named, the call only reads whether the
    // process has a sandbox.
    Some(unsafe { sandbox_check(process_id as i32, std::ptr::null(), 0) == 1 })
}

#[cfg(not(target_os = "macos"))]
fn is_sandboxed(_: u32) -> Option<bool> {
    None
}

/// The browser's end of the connection to one app process.
struct Link {
    /// The origin the process serves, as the browser recorded it.
    origin: String,
    /// Where the origin's compiled apps are kept, if anywhere.
    code: Option<PathBuf>,
    socket: Mutex<UnixStream>,
    /// What the browser holds for each app or document in the process.
    apps: Mutex<HashMap<InstanceId, Shown>>,
    /// Cleared when the process is found to have gone.
    alive: AtomicBool,
    requests_in_flight: AtomicUsize,
    /// Apps the process was given with no compiled code, and has not yet
    /// handed its own back for.
    code_awaited: Mutex<Vec<code::Key>>,
    /// The origin's store, as it is kept.
    storage: Mutex<OriginStorage>,
    /// What the developer tools make go wrong for the origin.
    faults: Faults,
    /// The documents that are still arriving, and what the developer
    /// tools have asked be done to the connection of each.
    streams: Mutex<HashMap<InstanceId, StreamFault>>,
}

/// What is made to happen to a document's connection.
#[derive(Clone, Copy, PartialEq)]
enum StreamFault {
    Nothing,
    /// It is given up on, as if it had broken off.
    Drop,
    /// What arrives is not looked at until then.
    StallUntil(std::time::Instant),
}

/// One app or document, as the browser's end of the link knows it.
struct Shown {
    /// Where its updates go.
    updates: UnboundedSender<AppUpdate>,
    /// Where its requests are written down.
    network: NetworkLog,
    /// Where it was loaded from.
    url: String,
    /// Whether the app a document names has been fetched for it. It is
    /// fetched once, however often the process asks.
    app_fetched: bool,
    /// The apps for parts of a document's page that have been fetched for
    /// it, by the address the document gave. Each is fetched once.
    islands_fetched: Vec<String>,
}

impl AppProcesses {
    pub fn new(storage_directory: Option<PathBuf>) -> Self {
        Self {
            by_origin: HashMap::new(),
            next_instance: 0,
            storage_directory,
            breakpoints: HashMap::new(),
            break_everywhere: Vec::new(),
            profile_from_start: None,
            faults: HashMap::new(),
            fault_everywhere: Vec::new(),
        }
    }

    /// Notes what a debugger was told, if it was about a breakpoint, for
    /// the next app of that origin to be started with.
    pub fn note_debug(&mut self, url: &str, command: &platform_host::DebugCommand) {
        use platform_host::DebugCommand;
        let kept = self.breakpoints.entry(origin(url)).or_default();
        match command {
            DebugCommand::Break(asked) if !kept.contains(asked) && kept.len() < 64 => {
                kept.push(asked.clone());
            }
            DebugCommand::Unbreak(asked) => kept.retain(|kept| kept != asked),
            _ => {}
        }
    }

    /// Starts the component in `source`, or shows the document in it,
    /// loaded from `url`, in the process for the URL's origin. Returns the
    /// app and the updates it sends. A document that is still arriving is
    /// handed over piece by piece, so that it is shown as it comes.
    pub fn start(
        &mut self,
        source: Source,
        url: &str,
        program: Program,
        network: NetworkLog,
    ) -> io::Result<(RunningApp, UnboundedReceiver<AppUpdate>)> {
        self.by_origin
            .retain(|_, process| process.strong_count() > 0);
        let origin = origin(url);
        let breakpoints = match program {
            Program::AppDebugged => {
                let kept = self.breakpoints.get(&origin).into_iter().flatten();
                self.break_everywhere.iter().chain(kept).cloned().collect()
            }
            _ => Vec::new(),
        };
        let everywhere = &self.fault_everywhere;
        let faults = self.faults.entry(origin.clone()).or_insert_with(|| {
            let mut faults = platform_render::faults::Faults::default();
            for given in everywhere {
                if let Err(why) = faults.set(given) {
                    eprintln!("--fault={given}: {why}");
                }
            }
            Arc::new(Mutex::new(faults))
        });
        let faults = faults.clone();
        let running = self.by_origin.get(&origin).and_then(Weak::upgrade);
        let process = match running.filter(|process| process.link.alive.load(Ordering::Relaxed)) {
            Some(process) => process,
            None => {
                let storage = OriginStorage::load(self.storage_directory.as_deref(), &origin);
                let code = self
                    .storage_directory
                    .as_deref()
                    .and_then(|directory| broker::code_directory(directory, &origin));
                let process = Arc::new(Process::spawn(origin.clone(), storage, code, faults)?);
                self.by_origin.insert(origin, Arc::downgrade(&process));
                process
            }
        };

        let instance = self.next_instance;
        self.next_instance += 1;
        let (sender, updates) = unbounded();
        let shown = Shown {
            updates: sender,
            network,
            url: url.to_owned(),
            app_fetched: false,
            islands_fetched: Vec::new(),
        };
        lock(&process.link.apps).insert(instance, shown);
        let app = RunningApp { process, instance };
        let link = &app.process.link;
        let start = ToApp::Start {
            instance,
            url: url.to_owned(),
            program,
        };
        let is_document = matches!(program, Program::Document(_));
        // In place before the app runs anything, so that its start can
        // be held too.
        let repeatable = !is_document && lock(&link.faults).repeatable;
        if repeatable {
            link.send(&ToApp::Repeatable { instance }, &[])?;
        }
        let profiled = self.profile_from_start.filter(|_| program == Program::App);
        if profiled.is_some() {
            link.send(&ToApp::Profile { instance, on: true }, &[])?;
        }
        for asked in breakpoints {
            let command = platform_host::DebugCommand::Break(asked);
            link.send(&ToApp::Debug { instance, command }, &[])?;
        }
        match source {
            Source::Whole(bytes) => {
                if !is_document {
                    link.offer_code(&bytes);
                }
                link.send(&start, &bytes)?;
                if is_document {
                    let complete = true;
                    link.send(&ToApp::End { instance, complete }, &[])?;
                }
            }
            Source::Again(bytes, session) => {
                link.offer_code(&bytes);
                link.send(&ToApp::Session { instance }, &session.to_file())?;
                link.send(&start, &bytes)?;
            }
            Source::Arriving(body) => {
                link.send(&start, &[])?;
                let link = link.clone();
                std::thread::Builder::new()
                    .name("document-reader".into())
                    .spawn(move || link.pass_on(instance, body))?;
            }
        }
        if let Some(Some(after)) = profiled {
            // Stopped after that long, if the app is still there.
            let link = Arc::downgrade(&app.process.link);
            let stop = move || {
                std::thread::sleep(after);
                if let Some(link) = link.upgrade() {
                    let _ = link.send(
                        &ToApp::Profile {
                            instance,
                            on: false,
                        },
                        &[],
                    );
                }
            };
            drop(
                std::thread::Builder::new()
                    .name("profile-end".into())
                    .spawn(stop),
            );
        }
        Ok((app, updates))
    }

    /// How many app processes are running.
    #[cfg(test)]
    pub fn process_count(&self) -> usize {
        self.by_origin
            .values()
            .filter(|process| process.strong_count() > 0)
            .count()
    }
}

impl RunningApp {
    /// Tells the app, if it is being debugged and is paused, what to do.
    pub fn send_debug(&self, command: platform_host::DebugCommand) {
        let instance = self.instance;
        let _ = self
            .process
            .link
            .send(&ToApp::Debug { instance, command }, &[]);
    }

    /// Asks the app for everything it has been told since it started.
    /// What the developer tools work on the app's origin with.
    pub fn origin_tools(&self) -> OriginTools {
        let (reading, acting) = (self.process.link.clone(), self.process.link.clone());
        let instance = self.instance;
        let (child, held) = (self.process.child.clone(), self.process.link.clone());
        OriginTools {
            origin: self.process.link.origin.clone(),
            confinement: Box::new(move || {
                let process_id = lock(&child).id();
                Confinement {
                    process_id,
                    sandboxed: is_sandboxed(process_id),
                    pages: lock(&held.apps).len(),
                    requests_waiting: held.requests_in_flight.load(Ordering::Relaxed),
                    requests_allowed: MAX_REQUESTS_IN_FLIGHT,
                }
            }),
            faults: self.process.link.faults.clone(),
            store: Box::new(move || reading.store_snapshot()),
            act: Box::new(move |action| acting.act_for_tools(instance, action)),
        }
    }

    /// Starts or stops profiling the app.
    pub fn profile(&self, on: bool) {
        let instance = self.instance;
        let _ = self
            .process
            .link
            .send(&ToApp::Profile { instance, on }, &[]);
    }

    pub fn ask_session(&self) {
        let instance = self.instance;
        let _ = self
            .process
            .link
            .send(&ToApp::TellSession { instance }, &[]);
    }

    pub fn send_event(&self, node: NodeId, event: Event) {
        let instance = self.instance;
        let _ = self.process.link.send(
            &ToApp::Event {
                instance,
                node,
                event,
            },
            &[],
        );
    }

    #[cfg(test)]
    pub fn process_id(&self) -> u32 {
        lock(&self.process.child).id()
    }
}

impl Drop for RunningApp {
    fn drop(&mut self) {
        lock(&self.process.link.apps).remove(&self.instance);
        let _ = self.process.link.send(
            &ToApp::Close {
                instance: self.instance,
            },
            &[],
        );
    }
}

impl Process {
    fn spawn(
        origin: String,
        storage: OriginStorage,
        code: Option<PathBuf>,
        faults: Faults,
    ) -> io::Result<Self> {
        let (ours, theirs) = UnixStream::pair()?;
        let child = Command::new(app_binary())
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .spawn()?;
        let process = Self {
            child: Arc::new(Mutex::new(child)),
            link: Arc::new(Link {
                origin,
                code,
                socket: Mutex::new(ours.try_clone()?),
                apps: Mutex::default(),
                alive: AtomicBool::new(true),
                requests_in_flight: AtomicUsize::new(0),
                code_awaited: Mutex::new(Vec::new()),
                storage: Mutex::new(storage),
                faults,
                streams: Mutex::default(),
            }),
        };
        // The process cannot read files, so it is handed its origin's store.
        let stored = lock(&process.link.storage).encode();
        process.link.send(&ToApp::Storage, &stored)?;
        let full = lock(&process.link.faults).storage_full;
        if full {
            process.link.send(&ToApp::StorageFull { full }, &[])?;
        }

        let link = process.link.clone();
        std::thread::Builder::new()
            .name("app-process-reader".into())
            .spawn(move || link.serve(ours))?;
        Ok(process)
    }
}

impl Link {
    fn send(&self, message: &ToApp, payload: &[u8]) -> io::Result<()> {
        write_long(&mut *lock(&self.socket), &ToApp::Part, message, payload)
    }

    /// The origin's store and kept code, for the developer tools.
    fn store_snapshot(&self) -> StoreSnapshot {
        let stored = lock(&self.storage);
        let storage = stored.storage();
        let kept = self
            .code
            .as_ref()
            .and_then(|code| std::fs::read_dir(code).ok());
        let sizes: Vec<u64> = kept
            .into_iter()
            .flatten()
            .filter_map(|file| Some(file.ok()?.metadata().ok()?.len()))
            .collect();
        StoreSnapshot {
            values: storage
                .iter()
                .map(|(key, value)| (key.to_owned(), value.to_vec()))
                .collect(),
            used: storage.size(),
            quota: platform_host::storage::QUOTA,
            code_files: sizes.len(),
            code_bytes: sizes.iter().sum(),
        }
    }

    /// Does what the developer tools ask for the origin. A change to the
    /// store is made to what is kept and passed on to the process, whose
    /// copy is what its apps read.
    fn act_for_tools(&self, instance: InstanceId, action: ToolAction) -> Result<(), String> {
        let edit = |key, set, value: &[u8]| {
            let _ = self.send(&ToApp::StorageEdit { key, set }, value);
        };
        match action {
            ToolAction::Set(key, value) => {
                lock(&self.storage)
                    .set_from_tools(key.clone(), value.clone())
                    .map_err(|why| format!("It was not kept: {why}."))?;
                edit(Some(key), true, &value);
            }
            ToolAction::Remove(key) => {
                lock(&self.storage).remove(&key);
                edit(Some(key), false, &[]);
            }
            ToolAction::Clear => {
                lock(&self.storage).clear();
                edit(None, false, &[]);
            }
            ToolAction::ClearCode => {
                let kept = self
                    .code
                    .as_ref()
                    .and_then(|code| std::fs::read_dir(code).ok());
                for file in kept.into_iter().flatten().flatten() {
                    let _ = std::fs::remove_file(file.path());
                }
            }
            ToolAction::FaultsChanged => {
                let full = lock(&self.faults).storage_full;
                let _ = self.send(&ToApp::StorageFull { full }, &[]);
            }
            ToolAction::DropStream | ToolAction::StallStream(_) => {
                let mut streams = lock(&self.streams);
                let Some(stream) = streams.get_mut(&instance) else {
                    return Err("This page has finished arriving: it has no connection.".into());
                };
                *stream = match action {
                    ToolAction::StallStream(time) => {
                        StreamFault::StallUntil(std::time::Instant::now() + time)
                    }
                    _ => StreamFault::Drop,
                };
            }
        }
        Ok(())
    }

    /// Where the compiled code of the app named `key` is kept.
    fn code_file(&self, key: code::Key) -> Option<PathBuf> {
        let name: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        Some(self.code.as_ref()?.join(name))
    }

    /// Before an app is handed to the process: hands over the compiled code
    /// kept from the last time, if there is any, so that the app need not
    /// be compiled again.
    fn offer_code(&self, app: &[u8]) {
        // The tools can have every app compiled afresh.
        if lock(&self.faults).skip_code {
            return;
        }
        let key = code::key(app);
        let Some(file) = self.code_file(key) else {
            return;
        };
        match std::fs::read(file) {
            Ok(kept) => {
                let _ = self.send(&ToApp::Code { key }, &kept);
            }
            // The process will compile it, and say when it has.
            Err(_) => {
                let mut awaited = lock(&self.code_awaited);
                if !awaited.contains(&key) {
                    awaited.push(key);
                }
            }
        }
    }

    /// Keeps what the process compiled. It is only ever handed back to a
    /// process of this origin, which is all that makes it safe to run: the
    /// browser cannot check machine code.
    fn keep_code(&self, key: code::Key, compiled: &[u8]) {
        lock(&self.code_awaited).retain(|awaited| *awaited != key);
        let (Some(directory), Some(file)) = (&self.code, self.code_file(key)) else {
            return;
        };
        if compiled.is_empty() || compiled.len() > code::MAX_SIZE {
            return;
        }
        let _ = std::fs::create_dir_all(directory);
        // An origin may not fill the disk with apps nobody will see again.
        let kept = std::fs::read_dir(directory).map_or(0, Iterator::count);
        if kept >= MAX_KEPT_APPS && !file.exists() {
            return;
        }
        // Nor with the code of a few very large ones.
        let held: u64 = std::fs::read_dir(directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.metadata().ok())
            .map(|file| file.len())
            .sum();
        if held + compiled.len() as u64 > MAX_KEPT_BYTES {
            return;
        }
        // Written whole or not at all: a half-written file would be offered.
        let arriving = file.with_extension("arriving");
        if std::fs::write(&arriving, compiled).is_ok() {
            let _ = std::fs::rename(arriving, file);
        }
    }

    /// Hands a document to the process as it arrives, until it ends or the
    /// page that wanted it has gone.
    fn pass_on(&self, instance: InstanceId, mut body: Box<dyn Read + Send>) {
        // Read on a thread of its own, so that a server which has gone
        // quiet is noticed: a read that never returns cannot be given up
        // on from the thread that is in it.
        let (pieces, arriving) = std::sync::mpsc::sync_channel::<io::Result<Vec<u8>>>(4);
        let reading = std::thread::Builder::new()
            .name("document-download".into())
            .spawn(move || {
                let mut piece = vec![0; DOCUMENT_PIECE];
                loop {
                    let read = match body.read(&mut piece) {
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        read => read.map(|length| piece[..length].to_vec()),
                    };
                    let over = !matches!(&read, Ok(piece) if !piece.is_empty());
                    if pieces.send(read).is_err() || over {
                        return;
                    }
                }
            });
        let end = |complete| {
            lock(&self.streams).remove(&instance);
            let _ = self.send(&ToApp::End { instance, complete }, &[]);
        };
        if reading.is_err() {
            return end(false);
        }
        lock(&self.streams).insert(instance, StreamFault::Nothing);
        // Looked in on this often, for what the tools ask of it.
        let look = std::time::Duration::from_millis(100);
        let mut silent = std::time::Duration::ZERO;
        loop {
            if !lock(&self.apps).contains_key(&instance) {
                lock(&self.streams).remove(&instance);
                return;
            }
            let asked = lock(&self.streams).get(&instance).copied();
            match asked {
                Some(StreamFault::Drop) => return end(false),
                // What arrives waits unread, and its server with it.
                Some(StreamFault::StallUntil(until)) if std::time::Instant::now() < until => {
                    std::thread::sleep(look);
                    continue;
                }
                _ => {}
            }
            let sent = match arriving.recv_timeout(look) {
                Ok(Ok(piece)) if piece.is_empty() => return end(true),
                Ok(Ok(piece)) => {
                    silent = std::time::Duration::ZERO;
                    // Stalled while it was being waited for: it waits too.
                    while matches!(
                        lock(&self.streams).get(&instance),
                        Some(StreamFault::StallUntil(until)) if std::time::Instant::now() < *until
                    ) {
                        std::thread::sleep(look);
                    }
                    self.send(&ToApp::More { instance }, &piece)
                }
                // Nothing yet: given up on when that has gone on too long.
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    silent += look;
                    if silent >= SILENCE {
                        return end(false);
                    }
                    continue;
                }
                // It broke off.
                Ok(Err(_)) | Err(_) => return end(false),
            };
            if sent.is_err() {
                lock(&self.streams).remove(&instance);
                return;
            }
        }
    }

    /// Handles what the process sends until it goes. Everything read here
    /// comes from a process that runs code from the web: it is decoded
    /// strictly, and a process is taken at its word about nothing.
    fn serve(self: Arc<Self>, mut reader: UnixStream) {
        // The beginning of a payload too long for one message. The process
        // is not trusted to stop: past the most that is ever kept, the
        // pieces and the message they belong to are dropped.
        let mut begun: Vec<u8> = Vec::new();
        let mut too_long = false;
        while let Ok((message, mut payload)) = read_message::<FromApp>(&mut reader) {
            if matches!(message, FromApp::Part) {
                match begun.len() + payload.len() <= code::MAX_SIZE {
                    true => begun.append(&mut payload),
                    false => too_long = true,
                }
                continue;
            }
            if std::mem::take(&mut too_long) {
                begun = Vec::new();
                continue;
            }
            if !begun.is_empty() {
                begun.append(&mut payload);
                payload = std::mem::take(&mut begun);
            }
            match message {
                FromApp::Part => {}
                FromApp::Update { instance } => {
                    let Some(update) = decode_update(&payload) else {
                        break;
                    };
                    if let Some(app) = lock(&self.apps).get(&instance) {
                        let _ = app.updates.unbounded_send(update);
                    }
                }
                FromApp::Fetch { instance, id } => {
                    let Some(request) = decode_request(&payload) else {
                        break;
                    };
                    self.clone().fetch(instance, id, request);
                }
                FromApp::WantsApp { instance, url } => self.clone().attach(instance, url, false),
                FromApp::WantsIsland { instance, url } => self.clone().attach(instance, url, true),
                FromApp::StorageSet { key } => lock(&self.storage).set(key, payload),
                FromApp::StorageRemove { key } => lock(&self.storage).remove(&key),
                FromApp::Compiled { key } => self.keep_code(key, &payload),
            }
        }
        // The process has gone, or sent something that is not a message.
        self.alive.store(false, Ordering::Relaxed);
        let _ = lock(&self.socket).shutdown(std::net::Shutdown::Both);
        for (_, app) in lock(&self.apps).drain() {
            let _ = app
                .updates
                .unbounded_send(AppUpdate::Stopped("The app's process exited.".into()));
        }
    }

    /// Fetches the app a document names, off this thread, and hands it to
    /// the process. The app has to be at the document's own origin: it is
    /// run in the origin's process with the origin's store. With `island`
    /// it is an app for part of the page, of which a document may name
    /// several; each address is fetched once.
    fn attach(self: Arc<Self>, instance: InstanceId, wanted: String, island: bool) {
        let (page, log) = match lock(&self.apps).get_mut(&instance) {
            Some(shown) if !island && !shown.app_fetched => {
                shown.app_fetched = true;
                (shown.url.clone(), shown.network.clone())
            }
            Some(shown)
                if island
                    && shown.islands_fetched.len() < MAX_ISLANDS
                    && !shown.islands_fetched.contains(&wanted) =>
            {
                shown.islands_fetched.push(wanted.clone());
                (shown.url.clone(), shown.network.clone())
            }
            _ => return,
        };
        let answer = move |link: &Self, url: String, component: Result<Vec<u8>, String>| {
            let found = component.is_ok();
            if let Ok(app) = &component {
                link.offer_code(app);
            }
            let payload = component.unwrap_or_else(String::into_bytes);
            let message = match island {
                true => ToApp::AttachIsland {
                    instance,
                    url,
                    found,
                },
                false => ToApp::Attach { instance, found },
            };
            let _ = link.send(&message, &payload);
        };
        let link = self.clone();
        let named = wanted.clone();
        let spawned = std::thread::Builder::new()
            .name("app-download".into())
            .spawn(move || {
                let url = broker::resolve_link(&page, &wanted)
                    .filter(|url| origin(url) == link.origin)
                    .ok_or_else(|| format!("`{wanted}` is not at the page's own origin"));
                let component = url.and_then(|url| crate::fetch::component(&url, &log));
                // The page may have gone while it was on its way.
                if lock(&link.apps).contains_key(&instance) {
                    answer(&link, wanted, component);
                }
            });
        if spawned.is_err() {
            answer(&self, named, Err("the browser could not fetch it".into()));
        }
    }

    /// Makes a request for one of the process's apps, off this thread, and
    /// sends back the answer.
    fn fetch(self: Arc<Self>, instance: InstanceId, id: u32, request: platform_host::Request) {
        let answer = move |link: &Self, response: Result<platform_host::Response, String>| {
            let _ = link.send(
                &ToApp::Response { instance, id },
                &encode_response(&response),
            );
        };
        let Some(log) = lock(&self.apps)
            .get(&instance)
            .map(|app| app.network.clone())
        else {
            return;
        };
        let refuse = |link: &Self, request: &platform_host::Request, why: &str| {
            log.refused(
                Asked {
                    initiator: Initiator::App,
                    method: broker::method_name(request.method),
                    url: &request.url,
                    headers: request.headers.clone(),
                    body: request.body.as_deref().unwrap_or_default(),
                },
                why.to_owned(),
            );
            answer(link, Err(why.into()));
        };
        // What the developer tools make of it, by the address it is for.
        let address = broker::resolve(&self.origin, &request.url)
            .map_or_else(|_| request.url.clone(), |uri| uri.to_string());
        let fault = lock(&self.faults).for_request(&address);
        let delay = match fault {
            Some(Action::Fail) => {
                return refuse(&self, &request, "made to fail by the developer tools");
            }
            Some(Action::Status(status)) => {
                let by = ("x-answered-by".to_owned(), "the developer tools".to_owned());
                let id = log.begin(Asked {
                    initiator: Initiator::App,
                    method: broker::method_name(request.method),
                    url: &address,
                    headers: request.headers.clone(),
                    body: request.body.as_deref().unwrap_or_default(),
                });
                log.answered(id, status, vec![by.clone()]);
                log.finished(id);
                let response = platform_host::Response {
                    status,
                    headers: vec![by],
                    body: Vec::new(),
                };
                return answer(&self, Ok(response));
            }
            Some(Action::Delay(time)) => std::time::Duration::from_millis(time),
            None => std::time::Duration::ZERO,
        };
        if self.requests_in_flight.fetch_add(1, Ordering::Relaxed) >= MAX_REQUESTS_IN_FLIGHT {
            self.requests_in_flight.fetch_sub(1, Ordering::Relaxed);
            return refuse(&self, &request, "too many requests at once");
        }
        let link = self.clone();
        let spawned = std::thread::Builder::new()
            .name("app-fetch".into())
            .spawn(move || {
                // Held up here, before it is sent or shown as sent.
                std::thread::sleep(delay);
                let response = broker::fetch(&link.origin, request, &log);
                link.requests_in_flight.fetch_sub(1, Ordering::Relaxed);
                answer(&link, response);
            });
        if spawned.is_err() {
            self.requests_in_flight.fetch_sub(1, Ordering::Relaxed);
            answer(&self, Err("the browser could not make the request".into()));
        }
    }
}

/// How long a process whose apps have all closed is left to finish compiling
/// what it was given, so that a short visit still leaves compiled code.
const TIME_TO_FINISH_COMPILING: std::time::Duration = std::time::Duration::from_secs(10);

impl Drop for Process {
    fn drop(&mut self) {
        let (link, child) = (self.link.clone(), self.child.clone());
        let end = move || {
            // Closing the socket ends the process; kill covers one that is stuck.
            let _ = lock(&link.socket).shutdown(std::net::Shutdown::Both);
            let mut child = lock(&child);
            let _ = child.kill();
            let _ = child.wait();
        };
        let compiling = |link: &Link| {
            link.alive.load(Ordering::Relaxed) && !lock(&link.code_awaited).is_empty()
        };
        if !compiling(&self.link) {
            return end();
        }
        // It has no apps left to run: all it can still do is hand over code.
        let link = self.link.clone();
        let later = move || {
            let deadline = std::time::Instant::now() + TIME_TO_FINISH_COMPILING;
            while compiling(&link) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            end();
        };
        let _ = std::thread::Builder::new()
            .name("app-process-end".into())
            .spawn(later);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Finds the app process's binary: an explicit override, then next to the
/// shell's own executable, then the development build directory.
fn app_binary() -> PathBuf {
    const NAME: &str = "browser-app";
    if let Some(path) = std::env::var_os("BROWSER_APP_BIN") {
        return path.into();
    }
    if let Ok(exe) = std::env::current_exe() {
        // Test executables live one directory below the binaries.
        let beside = exe.with_file_name(NAME);
        let above = exe
            .parent()
            .and_then(|deps| deps.parent())
            .map(|bin| bin.join(NAME));
        if let Some(found) = [Some(beside), above]
            .into_iter()
            .flatten()
            .find(|path| path.exists())
        {
            return found;
        }
    }
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(profile)
        .join(NAME)
}

#[cfg(test)]
mod tests {
    use futures::StreamExt as _;

    use super::*;

    /// The next update, other than what an app is called for and the
    /// session it leaves, which are for the developer tools.
    fn next(updates: &mut UnboundedReceiver<AppUpdate>) -> AppUpdate {
        loop {
            let update = futures::executor::block_on(updates.next()).expect("an update");
            if !matches!(
                update,
                AppUpdate::Heard(_)
                    | AppUpdate::Session(_)
                    | AppUpdate::Started(_)
                    | AppUpdate::Called(_)
                    | AppUpdate::Better(_)
            ) {
                return update;
            }
        }
    }

    /// Whether the kernel is confining the process.
    #[cfg(target_os = "macos")]
    fn is_sandboxed(process_id: u32) -> bool {
        super::is_sandboxed(process_id) == Some(true)
    }

    /// Builds an app crate (path relative to the repository) for WebAssembly.
    fn build(directory: &str, artifact: &str) -> Vec<u8> {
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(directory);
        let status = Command::new(env!("CARGO"))
            .args(["build", "--release", "--target", "wasm32-wasip2"])
            .current_dir(&directory)
            .status()
            .expect("cargo should run");
        assert!(status.success(), "building {} failed", directory.display());
        std::fs::read(
            directory
                .join("target/wasm32-wasip2/release")
                .join(artifact),
        )
        .unwrap()
    }

    /// The test app whose URL says what it should try.
    fn hostile() -> Vec<u8> {
        build("crates/platform-host/tests/guests/hostile", "hostile.wasm")
    }

    /// A web server that answers `/data` with `body`, `/leave` with a
    /// redirect to `elsewhere`, and records the request lines it is sent.
    fn serve(body: &'static str, elsewhere: String) -> (String, Arc<Mutex<Vec<String>>>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let record = seen.clone();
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
                let request = String::from_utf8_lossy(&request).into_owned();
                let line = request.lines().next().unwrap_or("").to_owned();
                let has_cookie = request.to_ascii_lowercase().contains("\r\ncookie:");
                lock(&record).push(format!(
                    "{line}{}",
                    if has_cookie { " +cookie" } else { "" }
                ));
                let response = if line.starts_with("GET /data ") {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nSet-Cookie: session=secret\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else if line.starts_with("GET /leave ") {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: {elsewhere}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned()
                };
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (base, seen)
    }

    /// Runs the test app from `url` and returns the last text it shows:
    /// what it shows once `settled` says so.
    fn shown(processes: &mut AppProcesses, url: &str, settled: impl Fn(&str) -> bool) -> String {
        let (_app, mut updates) = processes
            .start(
                Source::Whole(hostile()),
                url,
                Program::App,
                NetworkLog::default(),
            )
            .unwrap();
        let mut tree = platform_host::Tree::new();
        loop {
            match next(&mut updates) {
                AppUpdate::Commit(batch) => tree.apply(batch).unwrap(),
                AppUpdate::Stopped(reason) => panic!("the app stopped: {reason}"),
                other => panic!("expected a commit, got {other:?}"),
            }
            let text = tree
                .node(1)
                .map(|node| node.text.clone())
                .unwrap_or_default();
            if settled(&text) {
                return text;
            }
        }
    }

    #[test]
    fn an_app_can_ask_its_own_origin_and_no_other() {
        let (foreign, foreign_saw) = serve("foreign secret", String::new());
        let (own, own_saw) = serve("own data", format!("{foreign}/data"));
        let mut processes = AppProcesses::new(None);
        let answered = |text: &str| text.starts_with("7: ");
        let run = |processes: &mut AppProcesses, target: &str| {
            shown(
                processes,
                &format!("{own}/app.wasm?fetch={target}"),
                answered,
            )
        };

        assert_eq!(run(&mut processes, "/data"), "7: 200 own data");
        assert_eq!(
            run(&mut processes, &format!("{own}/data")),
            "7: 200 own data"
        );

        // Another origin, however it is written: refused before any request.
        let port = foreign.rsplit(':').next().unwrap();
        for target in [
            format!("{foreign}/data"),
            format!("http://localhost:{port}/data"),
            format!("//127.0.0.1:{port}/data"),
            format!("http://127.0.0.1:{port}@127.0.0.1:{port}/data"),
            "https://example.org/".to_owned(),
            "file:///etc/passwd".to_owned(),
        ] {
            let text = run(&mut processes, &target);
            assert!(text.starts_with("7: refused: "), "{target} gave {text}");
            assert!(!text.contains("secret"), "{text}");
        }

        // A redirect that leaves the origin is handed back, not followed.
        assert_eq!(run(&mut processes, "/leave"), "7: 302 ");
        assert_eq!(
            *lock(&foreign_saw),
            [] as [&str; 0],
            "the other origin was never contacted"
        );
        // The browser's requests for an app carry none of the user's cookies.
        assert_eq!(
            *lock(&own_saw),
            [
                "GET /data HTTP/1.1",
                "GET /data HTTP/1.1",
                "GET /leave HTTP/1.1"
            ]
        );
    }

    #[test]
    fn an_origins_store_outlives_its_process_and_is_closed_to_other_origins() {
        let directory =
            std::env::temp_dir().join(format!("browser-app-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let any = |text: &str| text != "started";
        {
            let mut processes = AppProcesses::new(Some(directory.clone()));
            assert_eq!(
                shown(
                    &mut processes,
                    "https://one.example/a.wasm?store=hello",
                    any
                ),
                "Ok(())"
            );
            // Another app of the same origin, in the same process, sees it at once.
            assert_eq!(
                shown(&mut processes, "https://one.example/b.wasm?stored", any),
                r#"Some("hello")"#
            );
            assert_eq!(processes.process_count(), 0);
        }

        // A new browser, a new process: the value was kept on disk by the
        // browser, since the process itself cannot touch files.
        let mut processes = AppProcesses::new(Some(directory.clone()));
        assert_eq!(
            shown(&mut processes, "https://one.example/a.wasm?stored", any),
            r#"Some("hello")"#
        );
        assert_eq!(
            shown(&mut processes, "https://two.example/a.wasm?stored", any),
            "None"
        );
        assert_eq!(
            shown(&mut processes, "http://one.example/a.wasm?stored", any),
            "None"
        );

        assert_eq!(
            shown(&mut processes, "https://one.example/a.wasm?forget", any),
            "None"
        );
        let mut processes = AppProcesses::new(Some(directory.clone()));
        assert_eq!(
            shown(&mut processes, "https://one.example/a.wasm?stored", any),
            "None"
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn the_tools_change_an_origins_store_under_its_apps_and_can_have_it_full() {
        let directory =
            std::env::temp_dir().join(format!("browser-tools-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let any = |text: &str| text != "started";
        let url = |query: &str| format!("https://one.example/a.wasm?{query}");
        {
            let mut processes = AppProcesses::new(Some(directory.clone()));
            // One app stays, as the page whose tools these are.
            let (app, mut updates) = processes
                .start(
                    Source::Whole(hostile()),
                    &url("store=hello"),
                    Program::App,
                    NetworkLog::default(),
                )
                .unwrap();
            while !matches!(next(&mut updates), AppUpdate::Commit(batch) if batch.len() == 1) {}
            let tools = app.origin_tools();
            let act = |action| (tools.act)(action);
            let read = || (tools.store)();

            let store = read();
            assert_eq!(store.values, [("kept".to_owned(), b"hello".to_vec())]);
            assert_eq!((store.used, store.quota), (9, 5 << 20));

            // What the tools set is what the origin's apps then read.
            act(ToolAction::Set("kept".into(), b"changed".to_vec())).unwrap();
            act(ToolAction::Set("theme".into(), b"dark".to_vec())).unwrap();
            assert_eq!(
                shown(&mut processes, &url("stored"), any),
                r#"Some("changed")"#
            );
            assert_eq!(read().values.len(), 2);
            act(ToolAction::Remove("kept".into())).unwrap();
            assert_eq!(shown(&mut processes, &url("stored"), any), "None");
            // The limits hold for the tools too, and they are told why.
            let refused = act(ToolAction::Set("big".into(), vec![0; 6 << 20])).unwrap_err();
            assert!(refused.contains("the store is full"), "{refused}");
            assert_eq!(read().values.len(), 1);

            // Made full, it takes nothing from an app, which is told so.
            lock(&tools.faults).storage_full = true;
            act(ToolAction::FaultsChanged).unwrap();
            let told = shown(&mut processes, &url("store=more"), any);
            assert!(told.starts_with("Err(") && told.contains("full"), "{told}");
            assert_eq!(shown(&mut processes, &url("stored"), any), "None");
            lock(&tools.faults).storage_full = false;
            act(ToolAction::FaultsChanged).unwrap();
            assert_eq!(shown(&mut processes, &url("store=more"), any), "Ok(())");

            // A page that has arrived has no connection to drop.
            assert!(act(ToolAction::DropStream).is_err());

            act(ToolAction::Clear).unwrap();
            assert_eq!(shown(&mut processes, &url("stored"), any), "None");
            assert_eq!(read().values, []);
            act(ToolAction::Set("theme".into(), b"light".to_vec())).unwrap();
        }
        // And it is what is kept: a new browser finds the store as left.
        let mut processes = AppProcesses::new(Some(directory.clone()));
        let (app, _updates) = processes
            .start(
                Source::Whole(hostile()),
                &url("stored"),
                Program::App,
                NetworkLog::default(),
            )
            .unwrap();
        let store = (app.origin_tools().store)();
        assert_eq!(store.values, [("theme".to_owned(), b"light".to_vec())]);
        drop(app);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn the_tools_have_requests_fail_be_answered_or_be_late() {
        let (own, own_saw) = serve("own data", String::new());
        let mut processes = AppProcesses::new(None);
        // From the command line, for every origin, before anything starts.
        processes.fault_everywhere = vec!["/data 503".into(), "nonsense".into()];
        let answered = |text: &str| text.starts_with("7: ");
        let log = NetworkLog::default();
        let (app, mut updates) = processes
            .start(
                Source::Whole(hostile()),
                &format!("{own}/app.wasm?fetch=/data"),
                Program::App,
                log.clone(),
            )
            .unwrap();
        let mut tree = platform_host::Tree::new();
        let text = loop {
            if let AppUpdate::Commit(batch) = next(&mut updates) {
                tree.apply(batch).unwrap();
            }
            let text = tree.node(1).unwrap().text.clone();
            if answered(&text) {
                break text;
            }
        };
        // Answered by the browser, and shown in the page's Network as such.
        assert_eq!(text, "7: 503 ");
        let exchanges = log.exchanges();
        assert_eq!(exchanges.len(), 1);
        let answer = exchanges[0].answer.as_ref().unwrap();
        assert_eq!(answer.status, 503);
        assert_eq!(answer.headers[0].1, "the developer tools");

        let tools = app.origin_tools();
        let run = |processes: &mut AppProcesses| {
            shown(processes, &format!("{own}/app.wasm?fetch=/data"), answered)
        };
        lock(&tools.faults).set("/data fail").unwrap();
        assert_eq!(
            run(&mut processes),
            "7: refused: made to fail by the developer tools"
        );
        assert_eq!(*lock(&own_saw), [] as [&str; 0], "nothing was sent");

        lock(&tools.faults).set("* delay 400").unwrap();
        lock(&tools.faults).rules.remove(0);
        let began = std::time::Instant::now();
        assert_eq!(run(&mut processes), "7: 200 own data");
        assert!(began.elapsed() >= std::time::Duration::from_millis(400));

        lock(&tools.faults).rules.clear();
        assert_eq!(run(&mut processes), "7: 200 own data");
        assert_eq!(lock(&own_saw).len(), 2);
    }

    #[test]
    fn the_tools_have_apps_start_with_the_same_random_numbers_and_clock() {
        let mut processes = AppProcesses::new(None);
        let any = |text: &str| text != "started";
        let url = "https://one.example/a.wasm?random-and-time";
        // As a rule no two starts are given the same.
        let usual = [(); 2].map(|()| shown(&mut processes, url, any));
        assert_ne!(usual[0], usual[1]);

        processes.fault_everywhere = vec!["repeatable".into()];
        let url = "https://two.example/a.wasm?random-and-time";
        let same = [(); 2].map(|()| shown(&mut processes, url, any));
        assert_eq!(same[0], same[1]);
        assert!(same[0].ends_with(", 1 ms apart"), "{}", same[0]);
    }

    #[test]
    fn the_tools_stall_and_drop_a_live_pages_connection() {
        use platform_host::document::Format;
        /// A document that arrives a piece at a time, as it is sent here.
        struct Arriving(std::sync::mpsc::Receiver<Vec<u8>>, Vec<u8>);
        impl Read for Arriving {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.1.is_empty() {
                    match self.0.recv() {
                        Ok(piece) => self.1 = piece,
                        Err(_) => return Ok(0),
                    }
                }
                let length = self.1.len().min(buffer.len());
                buffer[..length].copy_from_slice(&self.1[..length]);
                self.1.drain(..length);
                Ok(length)
            }
        }
        let mut processes = AppProcesses::new(None);
        let (sender, receiver) = std::sync::mpsc::channel();
        let (document, mut updates) = processes
            .start(
                Source::Arriving(Box::new(Arriving(receiver, Vec::new()))),
                "http://localhost/page",
                Program::Document(Format::Text),
                NetworkLog::default(),
            )
            .unwrap();
        let mut commit = || loop {
            match next(&mut updates) {
                AppUpdate::Commit(_) => break,
                AppUpdate::Said(..) => {}
                other => panic!("expected a commit, got {other:?}"),
            }
        };
        sender
            .send(b"document 1\n\"0\" name=count\n".to_vec())
            .unwrap();
        commit();
        let tools = document.origin_tools();

        // Stalled, what its server sends waits; it is shown when that ends.
        let stall = std::time::Duration::from_millis(600);
        (tools.act)(ToolAction::StallStream(stall)).unwrap();
        let began = std::time::Instant::now();
        sender.send(b"set count \"1\"\n".to_vec()).unwrap();
        commit();
        assert!(began.elapsed() >= stall, "{:?}", began.elapsed());

        // Dropped, the page is told it lost its server, though the server
        // has said nothing of the kind.
        (tools.act)(ToolAction::DropStream).unwrap();
        loop {
            match next(&mut updates) {
                AppUpdate::Lost => break,
                AppUpdate::Said(..) | AppUpdate::Notice(_) | AppUpdate::Commit(_) => {}
                other => panic!("expected the connection to be lost, got {other:?}"),
            }
        }
        // After which there is no connection to do anything to.
        assert!((tools.act)(ToolAction::DropStream).is_err());
        drop(sender);
    }

    #[test]
    fn what_an_origins_process_compiles_is_kept_for_that_origin() {
        let directory =
            std::env::temp_dir().join(format!("browser-app-code-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let kept = |origin: &str| {
            let kept = broker::code_directory(&directory, origin).unwrap();
            std::fs::read_dir(kept).map_or(0, Iterator::count)
        };
        let any = |text: &str| !text.is_empty();
        for _ in 0..2 {
            // The second time round the app starts from what was kept.
            let mut processes = AppProcesses::new(Some(directory.clone()));
            shown(&mut processes, "https://one.example/a.wasm?stored", any);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while kept("https://one.example") == 0 {
                assert!(std::time::Instant::now() < deadline, "nothing was kept");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert_eq!(kept("https://one.example"), 1);
            assert_eq!(kept("https://two.example"), 0);
        }
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_document_is_shown_while_it_is_still_arriving() {
        use platform_host::document::{Format, compile};

        /// A download that the test feeds by hand.
        struct Arriving(std::sync::mpsc::Receiver<io::Result<Vec<u8>>>, Vec<u8>);
        impl Read for Arriving {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.1.is_empty() {
                    match self.0.recv() {
                        Ok(piece) => self.1 = piece?,
                        // The sender has gone: the download is complete.
                        Err(_) => return Ok(0),
                    }
                }
                let length = self.1.len().min(buffer.len());
                buffer[..length].copy_from_slice(&self.1[..length]);
                self.1.drain(..length);
                Ok(length)
            }
        }
        let texts = |tree: &platform_host::Tree| -> Vec<String> {
            let ids = 1..40;
            ids.filter_map(|id| tree.node(id))
                .filter(|node| !node.text.is_empty())
                .map(|node| node.text.clone())
                .collect()
        };

        let mut processes = AppProcesses::new(None);
        let page = "document 1\n\"First\" box { \"Second\" } \"Third\"";
        let compiled = compile(page.as_bytes()).unwrap();
        for (format, bytes) in [(Format::Text, page.as_bytes()), (Format::Stream, &compiled)] {
            let (sender, receiver) = std::sync::mpsc::channel();
            let source = Source::Arriving(Box::new(Arriving(receiver, Vec::new())));
            let program = Program::Document(format);
            let (_document, mut updates) = processes
                .start(
                    source,
                    "https://docs.example/page",
                    program,
                    NetworkLog::default(),
                )
                .unwrap();
            let mut tree = platform_host::Tree::new();
            let mut show = |tree: &mut platform_host::Tree| match next(&mut updates) {
                AppUpdate::Commit(batch) => tree.apply(batch).unwrap(),
                AppUpdate::Stopped(reason) => panic!("{reason}"),
                other => panic!("expected a commit, got {other:?}"),
            };

            // Half of it is shown while the other half has not been sent.
            let (first, rest) = match format {
                Format::Text => bytes.split_at(page.find("box {").unwrap() + 5),
                Format::Stream => (bytes, &[][..]),
            };
            sender.send(Ok(first.to_vec())).unwrap();
            show(&mut tree);
            match format {
                Format::Text => assert_eq!(texts(&tree), ["First"]),
                // Compiled, it is two batches: what was known before the
                // end, and the last node.
                Format::Stream => {
                    assert_eq!(texts(&tree), ["First", "Second"]);
                    show(&mut tree);
                }
            }
            if !rest.is_empty() {
                sender.send(Ok(rest.to_vec())).unwrap();
                show(&mut tree);
                assert_eq!(texts(&tree), ["First", "Second"]);
            }
            // The last node is known to be finished when the document is.
            drop(sender);
            if format == Format::Text {
                show(&mut tree);
            }
            assert_eq!(texts(&tree), ["First", "Second", "Third"]);
        }

        // A download that fails part of the way is said to have.
        let (sender, receiver) = std::sync::mpsc::channel();
        let source = Source::Arriving(Box::new(Arriving(receiver, Vec::new())));
        let (_document, mut updates) = processes
            .start(
                source,
                "https://docs.example/cut",
                Program::Document(Format::Text),
                NetworkLog::default(),
            )
            .unwrap();
        sender
            .send(Ok(b"document 1 \"First\" \"Sec".to_vec()))
            .unwrap();
        assert!(matches!(next(&mut updates), AppUpdate::Commit(_)));
        sender
            .send(Err(io::ErrorKind::ConnectionReset.into()))
            .unwrap();
        match next(&mut updates) {
            AppUpdate::Stopped(reason) => assert_eq!(
                reason,
                "This document cannot be shown: it stopped arriving before its end."
            ),
            other => panic!("expected the document to stop, got {other:?}"),
        }
    }

    #[test]
    fn a_document_that_never_ends_is_changed_by_its_server_and_tells_it_of_events() {
        use platform_host::document::Format;
        use std::io::{Read as _, Write as _};
        // The document's server: keeps what it is posted.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let posted: Arc<Mutex<Vec<String>>> = Arc::default();
        let record = posted.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                let head = loop {
                    if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        break end + 4;
                    }
                    match stream.read(&mut buffer) {
                        Ok(read) if read > 0 => request.extend_from_slice(&buffer[..read]),
                        _ => break request.len(),
                    }
                };
                let text = String::from_utf8_lossy(&request[..head]).to_ascii_lowercase();
                let length = text
                    .split("content-length:")
                    .nth(1)
                    .and_then(|rest| rest.lines().next()?.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                while request.len() < head + length {
                    match stream.read(&mut buffer) {
                        Ok(read) if read > 0 => request.extend_from_slice(&buffer[..read]),
                        _ => break,
                    }
                }
                let line = text.lines().next().unwrap_or("").to_owned();
                let body = String::from_utf8_lossy(&request[head..]).into_owned();
                lock(&record).push(format!("{line} {body}"));
                let _ = stream.write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });

        struct Arriving(std::sync::mpsc::Receiver<io::Result<Vec<u8>>>, Vec<u8>);
        impl Read for Arriving {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.1.is_empty() {
                    match self.0.recv() {
                        Ok(piece) => self.1 = piece?,
                        Err(_) => return Ok(0),
                    }
                }
                let length = self.1.len().min(buffer.len());
                buffer[..length].copy_from_slice(&self.1[..length]);
                self.1.drain(..length);
                Ok(length)
            }
        }
        let mut processes = AppProcesses::new(None);
        let (sender, receiver) = std::sync::mpsc::channel();
        let (document, mut updates) = processes
            .start(
                Source::Arriving(Box::new(Arriving(receiver, Vec::new()))),
                &format!("{base}/page"),
                Program::Document(Format::Text),
                NetworkLog::default(),
            )
            .unwrap();
        let mut tree = platform_host::Tree::new();
        // What passed between the page and its server, as the developer
        // tools are told of it.
        let said = std::cell::RefCell::new(Vec::new());
        let mut show = |tree: &mut platform_host::Tree| loop {
            match next(&mut updates) {
                AppUpdate::Commit(batch) => break tree.apply(batch).unwrap(),
                AppUpdate::Said(voice, text) => said.borrow_mut().push((voice, text)),
                other => panic!("expected a commit, got {other:?}"),
            }
        };
        let page = "document 1\nevents /events?session=7\n\"0\" name=count\n\
                    \"Add\" name=add listens=click\ninput name=message\n\"Plain\" name=plain\n\
                    column name=log {}\n";
        sender.send(Ok(page.as_bytes().to_vec())).unwrap();
        show(&mut tree);
        // The page is node 1, and its nodes follow in the order written.
        let (count, add, message, plain) = (2, 3, 4, 5);
        assert_eq!(tree.node(count).unwrap().text, "0");

        // What is typed is not sent as it is typed, since the document did
        // not ask; it goes with the press. A node the server is not told
        // of says nothing.
        document.send_event(message, Event::TextChanged("he said \"hi\"".into()));
        document.send_event(add, Event::Click);
        document.send_event(plain, Event::Click);
        document.send_event(message, Event::TextChanged(String::new()));
        document.send_event(add, Event::Click);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while lock(&posted).len() < 2 {
            assert!(
                std::time::Instant::now() < deadline,
                "the events were not posted"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(
            *lock(&posted),
            [
                "post /events?session=7 http/1.1 {\"node\":\"add\",\"event\":\"click\",\
                 \"fields\":{\"message\":\"he said \\\"hi\\\"\"}}",
                "post /events?session=7 http/1.1 {\"node\":\"add\",\"event\":\"click\",\
                 \"fields\":{\"message\":\"\"}}",
            ]
        );

        // The server answers down the document, whenever it likes.
        sender.send(Ok(b"set count \"2\"\n".to_vec())).unwrap();
        show(&mut tree);
        assert_eq!(tree.node(count).unwrap().text, "2");
        sender
            .send(Ok(b"append log { \"Added twice\" }\n".to_vec()))
            .unwrap();
        show(&mut tree);
        assert!(tree.nodes().any(|(_, node)| node.text == "Added twice"));
        // The tools were told of each event that went and its answer, and
        // of each change that came, in the document's own words.
        use platform_host::Voice;
        let said = said.into_inner();
        let posted: Vec<&str> = said
            .iter()
            .filter(|(voice, _)| *voice == Voice::Posted)
            .map(|(_, text)| text.as_str())
            .collect();
        assert_eq!(posted.len(), 4, "{said:?}");
        assert!(
            posted[0].starts_with("{\"node\":\"add\",\"event\":\"click\""),
            "{posted:?}"
        );
        assert!(posted[1].starts_with("the server answered 2"), "{posted:?}");
        let changes: Vec<&str> = said
            .iter()
            .filter(|(voice, _)| *voice == Voice::Change)
            .map(|(_, text)| text.as_str())
            .collect();
        assert_eq!(changes, ["set count \"2\"", "append log: 1 node"]);

        // Its server going is not a fault in the page: it stays, and the
        // browser is told so that it can ask again.
        sender
            .send(Err(io::ErrorKind::ConnectionReset.into()))
            .unwrap();
        assert_eq!(next(&mut updates), AppUpdate::Lost);
    }

    #[test]
    fn the_apps_for_parts_of_a_page_are_fetched_once_each_from_its_own_origin() {
        use platform_host::document::Format;
        use std::io::{Read as _, Write as _};

        // Serves the counter as an app, and nothing else.
        let counter = build("examples/counter-rs", "counter_rs.wasm");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let record = seen.clone();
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
                let request = String::from_utf8_lossy(&request).into_owned();
                let line = request.lines().next().unwrap_or("").to_owned();
                let found = line.starts_with("GET /counter.wasm ");
                lock(&record).push(line);
                let (status, body) = match found {
                    true => ("200 OK\r\nContent-Type: application/wasm", &counter[..]),
                    false => ("404 Not Found", &[][..]),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
            }
        });

        // Boxes 2, 4, 6 and 8, with a line in each.
        let page = r#"document 1
            box app=counter.wasm { "A" }
            box app=counter.wasm { "B" }
            box app=missing.wasm { "C" }
            box app=http://127.0.0.1:1/elsewhere.wasm { "D" }"#;
        let mut processes = AppProcesses::new(None);
        let (_document, mut updates) = processes
            .start(
                Source::Whole(page.as_bytes().to_vec()),
                &format!("{base}/page"),
                Program::Document(Format::Text),
                NetworkLog::default(),
            )
            .unwrap();
        // The document, then each counter taking its box over, and a note
        // for each app that could not be had, in whatever order they come.
        let mut tree = platform_host::Tree::new();
        let mut notes = Vec::new();
        let mut owners = Vec::new();
        while notes.len() + owners.len() < 4 {
            match next(&mut updates) {
                AppUpdate::Commit(batch) => tree.apply(batch).unwrap(),
                AppUpdate::Notice(note) => notes.push(note),
                // Which app makes which part, for the developer tools.
                AppUpdate::Owner { node, app } => owners.push((node, app)),
                other => panic!("expected a commit or a note, got {other:?}"),
            }
        }
        owners.sort();
        let apps: Vec<&str> = owners.iter().map(|(_, app)| app.as_str()).collect();
        assert_eq!(apps, ["counter.wasm", "counter.wasm"]);
        notes.sort();
        assert_eq!(
            notes,
            [
                "The app `http://127.0.0.1:1/elsewhere.wasm` for part of the page could not be \
                 loaded: `http://127.0.0.1:1/elsewhere.wasm` is not at the page's own origin",
                "The app `missing.wasm` for part of the page could not be loaded: the server \
                 answered 404",
            ]
        );
        let texts = |id: NodeId| -> Vec<String> {
            let mut found = Vec::new();
            let mut left = vec![id];
            while let Some(id) = left.pop() {
                let node = tree.node(id).unwrap();
                found.extend((!node.text.is_empty()).then(|| node.text.clone()));
                left.extend(node.children.iter().rev());
            }
            found
        };
        assert_eq!(texts(2), texts(4));
        assert!(texts(2).len() > 1, "{:?}", texts(2));
        assert_eq!((texts(6), texts(8)), (vec!["C".into()], vec!["D".into()]));
        // Two parts of the page wanted the counter; it was fetched once.
        let mut seen = lock(&seen).clone();
        seen.sort();
        assert_eq!(
            seen,
            ["GET /counter.wasm HTTP/1.1", "GET /missing.wasm HTTP/1.1"]
        );
    }

    #[test]
    fn apps_share_a_process_by_origin_and_it_ends_with_the_last_of_them() {
        let mut processes = AppProcesses::new(None);
        // Not a component, which the process reports back: enough to show
        // the process is there and answering.
        let start = |processes: &mut AppProcesses, url: &str| {
            let (app, mut updates) = processes
                .start(
                    Source::Whole(b"not a component".to_vec()),
                    url,
                    Program::App,
                    NetworkLog::default(),
                )
                .unwrap();
            assert!(
                matches!(next(&mut updates), AppUpdate::Stopped(reason) if reason.starts_with("This is not a valid app"))
            );
            app
        };

        let first = start(&mut processes, "https://one.example/a.wasm");
        let same_origin = start(&mut processes, "https://one.example/b.wasm");
        let other_origin = start(&mut processes, "https://two.example/a.wasm");
        assert_eq!(first.process_id(), same_origin.process_id());
        assert_ne!(first.process_id(), other_origin.process_id());
        assert_eq!(processes.process_count(), 2);
        #[cfg(target_os = "macos")]
        {
            assert!(is_sandboxed(first.process_id()));
            assert!(is_sandboxed(other_origin.process_id()));
            assert!(!is_sandboxed(std::process::id()));
        }
        // What the developer tools are told of where each runs.
        let held = (first.origin_tools().confinement)();
        assert_eq!(first.origin_tools().origin, "https://one.example");
        assert_eq!((held.process_id, held.pages), (first.process_id(), 2));
        assert_eq!((held.requests_waiting, held.requests_allowed), (0, 32));
        #[cfg(target_os = "macos")]
        assert_eq!(held.sandboxed, Some(true));
        let other = (other_origin.origin_tools().confinement)();
        assert_eq!(
            (other.process_id, other.pages),
            (other_origin.process_id(), 1)
        );

        let process_id = first.process_id();
        drop(first);
        assert_eq!(processes.process_count(), 2);
        drop(same_origin);
        assert_eq!(processes.process_count(), 1);
        // The process was waited for when its last app closed, so it is gone.
        let gone = Command::new("/bin/kill")
            .args(["-0", &process_id.to_string()])
            .output()
            .unwrap();
        assert!(!gone.status.success());

        // The origin gets a fresh process the next time it is needed.
        let again = start(&mut processes, "https://one.example/a.wasm");
        assert_ne!(again.process_id(), process_id);
    }
}
