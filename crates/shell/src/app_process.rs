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
    read_message, write_message,
};
use platform_host::{AppUpdate, Event, NodeId, code};
use platform_render::network::{Asked, Initiator, NetworkLog};

use crate::broker::{self, OriginStorage, origin};

/// The most requests the browser makes at once for one origin's apps.
const MAX_REQUESTS_IN_FLIGHT: usize = 32;

/// How many apps' compiled code is kept for one origin.
const MAX_KEPT_APPS: usize = 64;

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
        let running = self.by_origin.get(&origin).and_then(Weak::upgrade);
        let process = match running.filter(|process| process.link.alive.load(Ordering::Relaxed)) {
            Some(process) => process,
            None => {
                let storage = OriginStorage::load(self.storage_directory.as_deref(), &origin);
                let code = self
                    .storage_directory
                    .as_deref()
                    .and_then(|directory| broker::code_directory(directory, &origin));
                let process = Arc::new(Process::spawn(origin.clone(), storage, code)?);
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
    fn spawn(origin: String, storage: OriginStorage, code: Option<PathBuf>) -> io::Result<Self> {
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
            }),
        };
        // The process cannot read files, so it is handed its origin's store.
        process.link.send(&ToApp::Storage, &storage.encode())?;

        let link = process.link.clone();
        std::thread::Builder::new()
            .name("app-process-reader".into())
            .spawn(move || link.serve(ours, storage))?;
        Ok(process)
    }
}

impl Link {
    fn send(&self, message: &ToApp, payload: &[u8]) -> io::Result<()> {
        write_message(&mut *lock(&self.socket), message, payload)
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
            let _ = self.send(&ToApp::End { instance, complete }, &[]);
        };
        if reading.is_err() {
            return end(false);
        }
        loop {
            let read = arriving.recv_timeout(SILENCE);
            if !lock(&self.apps).contains_key(&instance) {
                return;
            }
            let sent = match read {
                Ok(Ok(piece)) if piece.is_empty() => return end(true),
                Ok(Ok(piece)) => self.send(&ToApp::More { instance }, &piece),
                // It broke off, or nothing has come for too long.
                Ok(Err(_)) | Err(_) => return end(false),
            };
            if sent.is_err() {
                return;
            }
        }
    }

    /// Handles what the process sends until it goes. Everything read here
    /// comes from a process that runs code from the web: it is decoded
    /// strictly, and a process is taken at its word about nothing.
    fn serve(self: Arc<Self>, mut reader: UnixStream, mut storage: OriginStorage) {
        while let Ok((message, payload)) = read_message::<FromApp>(&mut reader) {
            match message {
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
                FromApp::StorageSet { key } => storage.set(key, payload),
                FromApp::StorageRemove { key } => storage.remove(&key),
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
        if self.requests_in_flight.fetch_add(1, Ordering::Relaxed) >= MAX_REQUESTS_IN_FLIGHT {
            self.requests_in_flight.fetch_sub(1, Ordering::Relaxed);
            return refuse(&self, &request, "too many requests at once");
        }
        let link = self.clone();
        let spawned = std::thread::Builder::new()
            .name("app-fetch".into())
            .spawn(move || {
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
            ) {
                return update;
            }
        }
    }

    /// Whether the kernel is confining the process.
    #[cfg(target_os = "macos")]
    fn is_sandboxed(process_id: u32) -> bool {
        unsafe extern "C" {
            fn sandbox_check(pid: i32, operation: *const std::ffi::c_char, kind: i32, ...) -> i32;
        }
        // SAFETY: with no operation named, the call only reads whether the
        // process has a sandbox.
        unsafe { sandbox_check(process_id as i32, std::ptr::null(), 0) == 1 }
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
