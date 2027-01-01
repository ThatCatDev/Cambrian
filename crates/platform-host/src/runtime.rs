//! Runs an app's WebAssembly component on its own thread.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use platform_core::app::Calls;
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{AsContextMut, Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

use crate::replay::{Heard, Inputs, MAX_ANSWERS, MAX_SESSION, Recording, Session, Step};
use crate::tree::{Mutation, NodeId};
use crate::{DrawCommand, Event, EventKind, InteractionState, NodeKind, Semantics, StyleProp};

pub(crate) use platform_core::bindings;

use bindings::browser::ui::http::{self, Request, Response};
use bindings::browser::ui::{console, storage, tree, types};

/// The most memory an app may use.
pub const MAX_MEMORY: usize = 256 << 20;
/// How much work one call into the app may do before it is stopped as
/// unresponsive, in Wasmtime fuel units. A unit is roughly one WebAssembly
/// instruction, so this is on the order of seconds.
pub const FUEL_PER_CALL: u64 = 2_000_000_000;
/// How long one call into the app may take.
pub const TIME_PER_CALL: Duration = Duration::from_secs(5);
/// How long one call into the app may take, counted in ticks. Fuel bounds the
/// app's own work; this also bounds time spent in the calls it makes out.
pub(crate) const TICK: Duration = Duration::from_millis(100);
pub(crate) const TICKS_PER_CALL: u64 =
    (platform_core::app::MAX_CALL.as_millis() / TICK.as_millis()) as u64;
/// The most frames of a crashed app's stack that are passed on.
const MAX_FRAMES: usize = 64;
/// An app larger than this is loaded all the same, with a warning in the
/// console: it is slow to download and to start, and is held in memory
/// whole.
pub const LARGE_COMPONENT: usize = 64 << 20;

/// What the console says of an app of `size` bytes, if it is a large one.
fn large_warning(size: usize) -> Option<String> {
    (size > LARGE_COMPONENT).then(|| {
        format!(
            "This app is {} MiB. One over {} MiB is slow to download and to start: \
             nothing of it runs until all of it has arrived and been compiled.",
            size >> 20,
            LARGE_COMPONENT >> 20
        )
    })
}

/// What a running app tells whoever started it.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AppUpdate {
    /// The app committed these changes; apply them to its tree together.
    Commit(Vec<Mutation>),
    /// The app has taken over a page that a document was showing: these
    /// changes build the page anew, in place of what was there.
    Takeover(Vec<Mutation>),
    /// Something worth writing down about the page that changes nothing on
    /// it, for the developer tools.
    Notice(String),
    /// The app has stopped and will do nothing more: it failed to load, broke
    /// a rule, ran out of time or memory, or crashed.
    Stopped(String),
    /// A document that goes on arriving has lost touch with its server.
    /// The page stays as it is; it is worth asking for again.
    Lost,
    /// The app said something for its developer to read: a line it printed,
    /// a message it logged, or where it was when it crashed. For the
    /// developer tools; it changes nothing on the page.
    Said(Voice, String),
    /// Everything inside `node` is now made by the app at `app`, which a
    /// document gave that part of its page to. For the developer tools.
    Owner { node: NodeId, app: String },
    /// An app that is being debugged has been stopped where it is, and
    /// waits to be told to go on ([`AppHandle::send_debug`]).
    Paused(Box<Pause>),
    /// Part of a paused app's memory, as asked for.
    Memory(MemoryPart),
    /// A paused app goes on.
    Resumed,
    /// What a debugger outside the browser asked ([`DebugCommand::Ask`]).
    Answered(Answer),
    /// Where an app being debugged is to be held, after that changed.
    Breakpoints(Vec<Breakpoint>),
    /// The app's code is ready and its start-up code has run: what that
    /// took.
    Started(Startup),
    /// A call into the app has ended: what it cost.
    Called(CallCost),
    /// An app started on the quick compiler's code was moved to the
    /// thorough one's, or why it stays where it is until its next start.
    Better(Result<Moved, String>),
    /// Whether the app is being profiled, after that changed.
    Profiling(bool),
    /// Where the app's time went while it was profiled, once that ends.
    Profile(Box<crate::profile::Profile>),
    /// The app is about to be called for this, said in a few words. What
    /// it commits until the next of these comes of it.
    Heard(String),
    /// Everything the app has been told since it started, as asked for
    /// ([`AppHandle::ask_session`]) or because the app is about to stop.
    /// `None` if that was more than is kept.
    Session(Option<Box<Session>>),
}

/// Where an app that is being debugged was stopped, and what could be seen
/// of it there.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pause {
    /// Why it was stopped.
    pub reason: String,
    /// The calls it was in the middle of, innermost first.
    pub frames: Vec<Frame>,
    /// The globals of the module the innermost call is in, in order.
    pub globals: Vec<String>,
    /// Whether this is where the app went wrong: it can then be looked
    /// at, and let go to stop, but not stepped or carried on.
    pub fault: bool,
    /// How many bytes that module's memory has.
    pub memory_size: u64,
    /// The memory at the top of the app's own stack, if that could be
    /// found.
    pub memory: Option<MemoryPart>,
}

/// One call an app was in the middle of.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Frame {
    pub function: String,
    /// The file and line, if the app says.
    pub place: Option<String>,
    /// The function's parameters and local variables, in order, as
    /// WebAssembly has them: numbers, not the language's values.
    pub locals: Vec<String>,
    /// The values it was working with, the newest last.
    pub stack: Vec<String>,
}

/// Some of an app's memory.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MemoryPart {
    pub address: u64,
    pub bytes: Vec<u8>,
}

/// What an app that is being debugged can be told.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum DebugCommand {
    /// Go on from where it is held.
    Continue,
    /// Go on from where it is held, and be held again a step further.
    Step(StepKind),
    /// Be held at the next thing it does.
    Pause,
    /// Be held whenever it comes to this: a function, by its name or the
    /// end of its name (`share`, `app::share`), or a line of a file
    /// (`lib.rs:46`). Answered with [`AppUpdate::Breakpoints`].
    Break(String),
    /// No longer.
    Unbreak(String),
    /// Show the memory from `address` on ([`AppUpdate::Memory`]).
    Memory { address: u64 },
    /// Be held, or no longer, whenever it comes to this place in the code
    /// of one of its modules: what a debugger outside the browser asks
    /// for, which finds places itself.
    BreakAt { module: u32, pc: u32, on: bool },
    /// Something a debugger outside the browser wants to know of it.
    /// Always answered ([`AppUpdate::Answered`]), with [`Answer::No`] if
    /// the app is not held.
    Ask(Question),
}

/// What a debugger outside the browser asks of an app that is held. It
/// works in what the app's own debug information is written in: places
/// in a module's code, and values as bytes.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Question {
    /// How many bytes each of its modules' code is.
    Modules,
    /// Where each call it is in the middle of is: innermost first, the
    /// module and where in it. For a call that is waiting on another,
    /// where it takes up again.
    Stack,
    /// A local variable of a call, counted from the innermost.
    Local { frame: u32, index: u32 },
    /// A value a call was working with, the oldest first.
    Operand { frame: u32, index: u32 },
    /// A global of the module a call is in.
    Global { frame: u32, index: u32 },
    /// Some of the memory of the module the innermost call is in.
    Memory { address: u32, length: u32 },
    /// Some of a module's code, as the app's author built it, with the
    /// debug information it carries.
    Code {
        module: u32,
        offset: u32,
        length: u32,
    },
}

/// The answer to a [`Question`].
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Answer {
    /// It is not held, or there is no such thing.
    No,
    Modules(Vec<u32>),
    Stack(Vec<(u32, u32)>),
    /// A value, or memory, or code: the low byte first.
    Bytes(Vec<u8>),
}

/// What getting an app ready to run took.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Startup {
    /// How large the app is, in bytes.
    pub size: u64,
    pub compiled: crate::code::Compiled,
    /// Microseconds spent making its code ready: compiling it, or reading
    /// code that was kept.
    pub compile: u64,
    /// Microseconds its own start-up code ran for, before it was told to
    /// start.
    pub start: u64,
}

/// How an app was moved to better code while it ran.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Moved {
    /// Microseconds from when the app arrived until it was moved.
    pub after: u64,
    /// Microseconds the app was held up for.
    pub micros: u64,
    /// How many bytes of memory were copied.
    pub bytes: u64,
}

/// What one call into an app cost.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CallCost {
    /// What the app was told ("the start", "a click on node 4").
    pub what: String,
    /// How long it took, in microseconds, not counting time it was held
    /// in the debugger.
    pub micros: u64,
    /// How much of [`FUEL_PER_CALL`] it used.
    pub fuel: u64,
    /// How many bytes of memory the app has after it. An app's memory
    /// only grows, so this is also the most it has had.
    pub memory: u64,
    /// Whether the call is the one the app was stopped in. Why it was
    /// stopped is said next.
    pub stopped: bool,
}

/// How an app is started, beyond the usual.
#[derive(Default)]
pub struct Starting {
    /// Everything it was told the last time, to be told again.
    pub session: Option<Session>,
    /// To be debugged ([`start_debugging`]).
    pub debug: bool,
    /// Where it is held, in place before it runs anything.
    pub breakpoints: Vec<String>,
    /// Profiled from the first thing it does.
    pub profile: bool,
    /// Given random numbers and a clock that are the same every time it
    /// is started: the numbers from a fixed start, and a clock that reads
    /// a millisecond later each time it is looked at, however long that
    /// took. For finding what differs between two runs.
    pub repeatable: bool,
}

/// Starts an app in whichever way `starting` says.
pub fn start_as(bytes: Vec<u8>, url: String, host: impl AppHost, starting: Starting) -> AppHandle {
    let Starting {
        session,
        debug,
        breakpoints,
        profile,
        repeatable,
    } = starting;
    let app = start_with(
        bytes,
        url,
        host,
        None,
        session,
        (debug, profile, repeatable),
    );
    // The app's thread hears these before it first calls into the app.
    for asked in breakpoints {
        let _ = app.debug.send(DebugCommand::Break(asked));
    }
    app
}

/// What a store's limits are, and how much of them is used.
struct Limits {
    inner: StoreLimits,
    /// The bytes of memory the app has.
    memory: usize,
    /// The same, for the thread that makes its copy on better code.
    seen: Arc<AtomicUsize>,
}

impl wasmtime::ResourceLimiter for Limits {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let allowed = self.inner.memory_growing(current, desired, maximum)?;
        if allowed {
            self.memory += desired.saturating_sub(current);
            self.seen.store(self.memory, Ordering::Relaxed);
        }
        Ok(allowed)
    }

    fn memory_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        self.inner.memory_grow_failed(error)
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        self.inner.table_growing(current, desired, maximum)
    }

    fn table_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        self.inner.table_grow_failed(error)
    }

    fn instances(&self) -> usize {
        self.inner.instances()
    }

    fn tables(&self) -> usize {
        self.inner.tables()
    }

    fn memories(&self) -> usize {
        self.inner.memories()
    }
}

/// How far a held app goes on before it is held again.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum StepKind {
    /// To the next line, going into a function the line calls.
    Into,
    /// To the next line of the function it is in.
    Over,
    /// Until the function it is in returns.
    Out,
    /// One instruction, for a debugger that knows the lines itself.
    Instruction,
}

/// Somewhere an app being debugged is to be held.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Breakpoint {
    /// What was asked for.
    pub asked: String,
    /// In how many places in the app's code that was found.
    pub places: u32,
    /// What it turned out to be, where that is worth saying: the whole
    /// name of the function, the line that has code, or why it was not
    /// found.
    pub at: String,
}

pub use platform_core::Voice;

/// What an app is given beyond its interface, and where its output goes.
/// Called on the app's thread.
pub trait AppHost: Send + 'static {
    /// The app committed changes or stopped.
    fn update(&self, update: AppUpdate);

    /// The app asked for `request`. Answer through
    /// [`AppHandle::send_response`] with the same `id`. Without an answer the
    /// app simply never hears back.
    fn fetch(&self, _id: u32, _request: Request) {}

    fn storage_get(&self, _key: &str) -> Option<Vec<u8>> {
        None
    }

    fn storage_set(&self, _key: String, _value: Vec<u8>) -> Result<(), String> {
        Err("this app has no storage".into())
    }

    fn storage_remove(&self, _key: &str) {}

    /// The app's start-up has run and it is waiting for something to do.
    fn started(&self) {}

    /// Whether an event that was kept for the app from before it started is
    /// still one to give it.
    fn accepts_kept(&self, _node: NodeId, _event: &Event) -> bool {
        true
    }

    /// The events kept from before the app started have all been dealt with.
    fn kept_events_done(&self) {}
}

/// A host that only listens: no requests, no storage.
impl<F: Fn(AppUpdate) + Send + 'static> AppHost for F {
    fn update(&self, update: AppUpdate) {
        self(update);
    }
}

/// Something for the app to handle.
enum Input {
    Event(NodeId, Event),
    /// Events from before the app started, oldest first.
    Kept(Vec<(NodeId, Event)>),
    Response(u32, Result<Response, String>),
    /// The browser asks for the session so far.
    TellSession,
    /// Something was said to the debugger, which an idle app should hear.
    Nudge,
    /// Start or stop profiling.
    Profile(bool),
    /// A copy of the app on better code, waiting to be given its state.
    Better(Box<Standby>),
    /// The app is to stay on the code it has, and why.
    Stays(String),
    /// The handle is gone: nothing more will come. Said, because the
    /// thread compiling better code can also put things in the queue.
    End,
}

/// A running app. Dropping this ends it.
pub struct AppHandle {
    inputs: Sender<Input>,
    debug: Sender<DebugCommand>,
}

impl Drop for AppHandle {
    fn drop(&mut self) {
        let _ = self.inputs.send(Input::End);
    }
}

impl AppHandle {
    /// Tells an app that is paused what to do. Has no effect on one that
    /// is not being debugged or is not paused.
    pub fn send_debug(&self, command: DebugCommand) {
        let _ = self.debug.send(command);
        // A held app is waiting for it; one with nothing to do is woken.
        let _ = self.inputs.send(Input::Nudge);
    }

    /// Asks for everything the app has been told ([`AppUpdate::Session`]).
    /// An app that has stopped has already said.
    /// Starts profiling the app, or stops and has what was found passed
    /// on ([`AppUpdate::Profile`]). An app being debugged is not profiled.
    pub fn profile(&self, on: bool) {
        let _ = self.inputs.send(Input::Profile(on));
    }

    pub fn ask_session(&self) {
        let _ = self.inputs.send(Input::TellSession);
    }

    /// Queues an event for the app. Has no effect once the app has stopped.
    pub fn send_event(&self, node: NodeId, event: Event) {
        let _ = self.inputs.send(Input::Event(node, event));
    }

    /// Queues events that were kept for the app from before it started.
    /// Each is given to the app only if its host still accepts it then.
    pub fn send_kept(&self, events: Vec<(NodeId, Event)>) {
        let _ = self.inputs.send(Input::Kept(events));
    }

    /// Queues the answer to a request the app made.
    pub fn send_response(&self, id: u32, response: Result<Response, String>) {
        let _ = self.inputs.send(Input::Response(id, response));
    }
}

/// Starts the component in `bytes` as an app loaded from `url`.
pub fn start(bytes: Vec<u8>, url: String, host: impl AppHost) -> AppHandle {
    start_replaying(bytes, url, host, None)
}

/// Starts an app as [`start`] does and, with a recording, tells it while it
/// starts what it was told when the recording was made.
pub fn start_replaying(
    bytes: Vec<u8>,
    url: String,
    host: impl AppHost,
    recording: Option<Recording>,
) -> AppHandle {
    start_with(bytes, url, host, recording, None, (false, false, false))
}

/// Starts an app and tells it, in order, everything in `session`: what it
/// was told the last time, so that it comes to where it was. The requests
/// it makes on the way are answered from the session and not made again;
/// those the session has no answer for are made once it has caught up.
/// From there it carries on as any app.
pub fn start_from_session(
    bytes: Vec<u8>,
    url: String,
    host: impl AppHost,
    session: Session,
    debug: bool,
) -> AppHandle {
    start_with(bytes, url, host, None, Some(session), (debug, false, false))
}

/// Starts an app as [`start`] does, to be debugged: it is compiled so that
/// it can be stopped and looked into, which makes it slower, and when it
/// goes wrong it is paused where it is ([`AppUpdate::Paused`]) instead of
/// being stopped at once.
pub fn start_debugging(bytes: Vec<u8>, url: String, host: impl AppHost) -> AppHandle {
    start_with(bytes, url, host, None, None, (true, false, false))
}

/// As [`start_debugging`], with breakpoints that are in place before the
/// app starts, so that its start can be held too.
pub fn start_debugging_with(
    bytes: Vec<u8>,
    url: String,
    host: impl AppHost,
    session: Option<Session>,
    breakpoints: Vec<String>,
) -> AppHandle {
    let starting = Starting {
        session,
        debug: true,
        breakpoints,
        ..Starting::default()
    };
    start_as(bytes, url, host, starting)
}

fn start_with(
    bytes: Vec<u8>,
    url: String,
    host: impl AppHost,
    recording: Option<Recording>,
    session: Option<Session>,
    (debug, profile, repeatable): (bool, bool, bool),
) -> AppHandle {
    let (inputs, queue) = channel();
    let better = inputs.clone();
    let (commands, told) = channel();
    let run = move || {
        let host: Host = Box::new(host);
        let answers = match (recording, repeatable) {
            (Some(recording), _) => Inputs::replaying(recording),
            (None, true) => Inputs::repeatable(),
            (None, false) => Inputs::live(),
        };
        let debugger = debug.then(|| crate::debug::Debugger::new(told));
        let mut app = match RunningApp::load(&bytes, host, answers, debugger, Some(better)) {
            Ok(app) => app,
            Err((host, error)) => return host.update(AppUpdate::Stopped(error)),
        };
        if profile {
            app.profile(true);
        }
        drop(bytes);
        app.store.data_mut().session = Some((Session::default(), 0));
        if let Some((session, _)) = &mut app.store.data_mut().session {
            session.url = url.clone();
        }
        let mut result = match session {
            Some(session) => app.replay(&url, session),
            None => app.call(Call::Init(&url)),
        };
        // Starting includes hearing the answers that were recorded. Each is
        // given once, so this ends.
        while result.is_ok()
            && let Some((id, response)) = app.store.data_mut().replayed.pop_front()
        {
            result = app.call(Call::Response(id, &response));
        }
        let replayed = app.store.data_mut().answers.go_live();
        if result.is_ok() {
            let host = &app.store.data().host;
            if replayed > 0 {
                host.update(AppUpdate::Notice(format!(
                    "The page's app started with {replayed} of its requests answered from the page."
                )));
            }
            host.started();
        }
        // Ends when the handle is dropped.
        while result.is_ok()
            && let Ok(input) = queue.recv()
        {
            result = match input {
                Input::Event(node, event) => app.call(Call::Event(node, &event)),
                Input::Kept(events) => {
                    let mut result = Ok(());
                    for (node, event) in events {
                        // Asked each time: an earlier one may have changed
                        // what the app is listening for.
                        if result.is_ok() && app.store.data().host.accepts_kept(node, &event) {
                            result = app.call(Call::Event(node, &event));
                        }
                    }
                    app.store.data().host.kept_events_done();
                    result
                }
                Input::Response(id, response) => {
                    let state = app.store.data_mut();
                    state.calls.answered();
                    app.call(Call::Response(id, &response))
                }
                Input::Nudge => {
                    if let Some(debugger) = app.debugger.clone() {
                        debugger.hear(&mut app.store.as_context_mut());
                    }
                    Ok(())
                }
                Input::Profile(on) => {
                    app.profile(on);
                    // An app that is profiled is not moved until after.
                    app.move_on();
                    Ok(())
                }
                Input::Better(standby) => {
                    app.standby = Some(standby);
                    app.move_on();
                    Ok(())
                }
                Input::Stays(reason) => {
                    let host = &app.store.data().host;
                    host.update(AppUpdate::Better(Err(reason)));
                    Ok(())
                }
                Input::End => break,
                Input::TellSession => {
                    let state = app.store.data();
                    let session = state.session.as_ref().map(|(session, _)| session.clone());
                    state.host.update(AppUpdate::Session(session.map(Box::new)));
                    Ok(())
                }
            };
        }
        if let Err(error) = result {
            // Nobody can ask it once it has stopped, and what led up to
            // its stopping is what is most wanted.
            app.profile(false);
            let state = app.store.data_mut();
            let session = state.session.take().map(|(session, _)| Box::new(session));
            state.host.update(AppUpdate::Session(session));
            state.host.update(AppUpdate::Stopped(error));
        }
    };
    let spawned = std::thread::Builder::new().name("app".into()).spawn(run);
    // Without a thread the handle's inputs go nowhere, which is how a stopped
    // app behaves anyway.
    drop(spawned);
    AppHandle {
        inputs,
        debug: commands,
    }
}

/// What an app built when it was started ahead of time, and what it was
/// told while it did.
pub struct Rendered {
    /// The app's commits, in order.
    pub batches: Vec<Vec<Mutation>>,
    pub recording: Recording,
}

/// Starts an app to see what it builds, and stops it. Blocks. The app's
/// requests are made with `fetch`, one at a time, until it asks for nothing
/// more; it has no store. Everything it was told is written down, to be
/// replayed when it is started on the page this makes.
pub fn render(
    bytes: &[u8],
    url: &str,
    mut fetch: impl FnMut(Request) -> Result<Response, String>,
) -> Result<Rendered, String> {
    #[derive(Default)]
    struct Seen {
        batches: Vec<Vec<Mutation>>,
        asked: VecDeque<(u32, Request)>,
    }
    struct Collect(Arc<Mutex<Seen>>);
    impl AppHost for Collect {
        fn update(&self, update: AppUpdate) {
            if let AppUpdate::Commit(batch) = update {
                seen(&self.0).batches.push(batch);
            }
        }
        fn fetch(&self, id: u32, request: Request) {
            seen(&self.0).asked.push_back((id, request));
        }
    }
    fn seen(seen: &Mutex<Seen>) -> std::sync::MutexGuard<'_, Seen> {
        seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    let collected = Arc::new(Mutex::new(Seen::default()));
    let host: Host = Box::new(Collect(collected.clone()));
    let recording = Inputs::Recording(Recording::default());
    let mut app =
        RunningApp::load(bytes, host, recording, None, None).map_err(|(_, error)| error)?;
    app.call(Call::Init(url))?;
    let mut answers = Vec::new();
    loop {
        let next = seen(&collected).asked.pop_front();
        let Some((id, request)) = next else { break };
        if answers.len() >= MAX_ANSWERS {
            return Err("The app made too many requests while starting.".into());
        }
        let response = fetch(request.clone());
        answers.push((request, response.clone()));
        let state = app.store.data_mut();
        state.calls.answered();
        app.call(Call::Response(id, &response))?;
    }
    let told = std::mem::replace(&mut app.store.data_mut().answers, Inputs::live());
    let mut recording = match told {
        Inputs::Recording(recording) => recording,
        _ => Recording::default(),
    };
    recording.answers = answers;
    let batches = std::mem::take(&mut seen(&collected).batches);
    Ok(Rendered { batches, recording })
}

pub(crate) type Host = Box<dyn AppHost>;

/// One call into an app.
enum Call<'a> {
    Init(&'a str),
    Event(NodeId, &'a Event),
    Response(u32, &'a Result<Response, String>),
}

/// Runs a future that never waits for anything to its end. The calls into
/// an app are such futures: what an app asks of the browser is answered
/// at once or later through another call.
fn finish<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        std::thread::yield_now();
    }
}

pub(crate) struct State {
    /// What the app has queued, asked for and said: the part of answering
    /// its calls that does not depend on what runs it.
    calls: Calls,
    pub(crate) host: Host,
    limits: Limits,
    /// When the call the app is in began.
    call_began: Instant,
    /// What samples the app, while it is profiled.
    profiler: Option<crate::profile::Profiler>,
    started: Instant,
    /// Where random numbers, the time and, during a replay, the answers to
    /// requests come from.
    answers: Inputs,
    /// Requests answered from a recording, waiting to be given to the app.
    replayed: VecDeque<(u32, Result<Response, String>)>,
    /// Everything the app has been told and how much that weighs, while
    /// it is being written down.
    session: Option<(Session, usize)>,
    /// What the app was given during the call it is in.
    given: Step,
    /// While a session is replayed: what the app finds when it reads its
    /// store, and the requests it has made that are yet to be answered.
    replaying: Option<Replaying>,
    /// How many ticks of the clock an app being debugged has run for in
    /// the call it is in.
    pub(crate) debug_ticks: u64,
    /// The output streams the app has opened, and what it takes to open
    /// them for it elsewhere.
    streams: Streams,
    /// How many handles to anything else it was given. They mean nothing
    /// elsewhere, so an app that was given one is not moved.
    handles: usize,
}

/// The output streams an app has opened. It knows each by a number, which
/// are given out in order as long as none has been given back.
#[derive(Default)]
struct Streams {
    /// Which they were, in order. Not written down past the first one that
    /// is closed or past [`Streams::MOST`]: the numbers then cannot be told.
    order: Vec<u32>,
    opened: u64,
    closed: u64,
}

impl Streams {
    const MOST: usize = 64;

    fn opened(&mut self, stream: u32) {
        self.opened += 1;
        if self.closed == 0 && self.order.len() < Self::MOST {
            self.order.push(stream);
        }
    }

    /// What has to be opened in a copy of the app, which has opened
    /// `copy`, for the app's numbers to mean the same there.
    fn missing(&self, copy: &Self) -> Result<Vec<u32>, &'static str> {
        if self.closed == self.opened {
            return Ok(Vec::new());
        }
        if self.closed > 0 || self.opened != self.order.len() as u64 {
            return Err("it has closed some of its output streams, or opened very many");
        }
        match self.order.strip_prefix(&copy.order[..]) {
            Some(missing) if copy.closed == 0 => Ok(missing.to_vec()),
            _ => Err("its copy opened other output streams"),
        }
    }
}

#[derive(Default)]
struct Replaying {
    storage: VecDeque<Option<Vec<u8>>>,
    asked: Vec<(u32, Request)>,
}

impl State {
    fn new(host: Host, answers: Inputs) -> Self {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_MEMORY)
            .instances(64)
            .memories(64)
            .tables(64)
            .trap_on_grow_failure(true)
            .build();
        Self {
            calls: Calls::new(),
            host,
            limits: Limits {
                inner: limits,
                memory: 0,
                seen: Arc::default(),
            },
            call_began: Instant::now(),
            profiler: None,
            started: Instant::now(),
            answers,
            replayed: VecDeque::new(),
            session: None,
            given: Step::new(Heard::Start),
            replaying: None,
            debug_ticks: 0,
            streams: Streams::default(),
            handles: 0,
        }
    }

    /// Passes on something the app said, unless it is saying too much.
    fn say(&mut self, voice: Voice, text: &str) {
        let lines = self.calls.say(self.started.elapsed(), voice, text);
        self.pass_on(lines);
    }

    /// Takes what the app wrote to an output stream, and passes on each
    /// line it finishes.
    fn wrote(&mut self, stream: usize, bytes: &[u8]) {
        let lines = self.calls.wrote(self.started.elapsed(), stream, bytes);
        self.pass_on(lines);
    }

    /// Passes on what the app printed without ending the line.
    fn finish_lines(&mut self) {
        let lines = self.calls.finish_lines(self.started.elapsed());
        self.pass_on(lines);
    }

    fn pass_on(&mut self, lines: Vec<platform_core::app::Line>) {
        for (voice, text) in lines {
            self.host.update(AppUpdate::Said(voice, text));
        }
    }
}

struct RunningApp {
    store: Store<State>,
    app: bindings::App,
    instance: wasmtime::component::Instance,
    /// What holds the app where it is, if it is being debugged.
    debugger: Option<crate::debug::Debugger>,
    /// The app's code, which a profile is made against.
    component: Component,
    /// A copy of the app on better code, until the app can be moved to it.
    standby: Option<Box<Standby>>,
}

fn compilers() -> &'static crate::code::Compilers {
    static COMPILERS: OnceLock<crate::code::Compilers> = OnceLock::new();
    COMPILERS.get_or_init(|| {
        let engine = |strategy| {
            let mut config = Config::new();
            config.consume_fuel(true);
            config.epoch_interruption(true);
            config.strategy(strategy);
            // A crashed app's stack names files and lines where the app
            // was built with that information in it.
            config.wasm_backtrace_details(wasmtime::WasmBacktraceDetails::Enable);
            Engine::new(&config)
        };
        let best = engine(wasmtime::Strategy::Cranelift)
            .expect("the engine configuration is fixed and valid");
        // Where the quick compiler does not work, the other does both jobs.
        let fast = engine(wasmtime::Strategy::Winch).unwrap_or_else(|_| best.clone());
        // The clock that call deadlines are counted in, on both.
        let clocks = [fast.clone(), best.clone()];
        let tick = move || {
            loop {
                // Faster while an app is profiled: a tick is a sample.
                std::thread::sleep(crate::profile::tick());
                for clock in &clocks {
                    clock.increment_epoch();
                }
            }
        };
        // Without the clock, calls are still bounded by fuel.
        drop(
            std::thread::Builder::new()
                .name("app-clock".into())
                .spawn(tick),
        );
        crate::code::Compilers { fast, best }
    })
}

/// Has the app looked in on at every tick of the clock.
fn stop_when_overdue(store: &mut Store<State>) {
    store.epoch_deadline_callback(|mut state| {
        if state.data().call_began.elapsed() >= TIME_PER_CALL {
            return Err(wasmtime::Trap::Interrupt.into());
        }
        if let Some(mut profiler) = state.data_mut().profiler.take() {
            profiler.sample(&state);
            state.data_mut().profiler = Some(profiler);
        }
        Ok(wasmtime::UpdateDeadline::Continue(1))
    });
}

/// What an app is given to run with.
fn linker(store: &mut Store<State>, component: &Component) -> wasmtime::Result<Linker<State>> {
    let mut linker = Linker::<State>::new(component.engine());
    bindings::App::add_to_linker::<_, HasSelf<State>>(&mut linker, |state| state)?;
    add_random(&mut linker, component)?;
    add_elapsed_time(&mut linker, component)?;
    add_output(&mut linker, component)?;
    refuse_everything_else(&mut linker, store, component)?;
    Ok(linker)
}

/// A copy of an app on better code, made while the app runs on the quick
/// compiler's. It has been instantiated and told nothing: what it holds is
/// written over with the running app's state.
struct Standby {
    store: Store<State>,
    app: bindings::App,
    instance: wasmtime::component::Instance,
    component: Component,
    globals: u32,
}

impl Standby {
    /// Runs on the thread that compiled the code, so that the app is not
    /// held up by it. `size` is how many bytes of memory the app has by
    /// now: as many are got ready here, and only what the app grows by
    /// until it is moved is left for then.
    fn new(component: Component, globals: u32, size: usize) -> wasmtime::Result<Self> {
        // Nobody hears what it says, and what it is given while it is made
        // comes from nowhere the app's own answers do.
        let nobody: Host = Box::new(|_: AppUpdate| {});
        let mut store = Store::new(component.engine(), State::new(nobody, Inputs::live()));
        store.limiter(|state| &mut state.limits);
        stop_when_overdue(&mut store);
        store.set_fuel(FUEL_PER_CALL)?;
        store.set_epoch_deadline(1);
        let linker = linker(&mut store, &component)?;
        let (app, instance) = finish(async {
            let instance = linker.instantiate_async(&mut store, &component).await?;
            let prepare =
                instance.get_typed_func::<(u32,), ()>(&mut store, crate::movable::PREPARE)?;
            prepare.call_async(&mut store, (size as u32,)).await?;
            wasmtime::error::Ok((bindings::App::new(&mut store, &instance)?, instance))
        })?;
        Ok(Self {
            store,
            app,
            instance,
            component,
            globals,
        })
    }

    /// Takes over the state of `from`, which is not in a call. If this
    /// fails, `from` is as it was but for 8 bytes of its memory, which
    /// are put back.
    fn take(&mut self, from: &mut RunningApp) -> wasmtime::Result<usize> {
        use crate::movable::{GET, OPEN, READ, SET, WRITE};
        let (theirs, ours) = (from.store.data(), self.store.data());
        if theirs.handles > 0 {
            wasmtime::bail!("it holds more than its output streams");
        }
        // Memory only grows, and an app can see how much it has.
        if ours.limits.memory > theirs.limits.memory {
            wasmtime::bail!("its copy started with more memory");
        }
        let missing = theirs
            .streams
            .missing(&ours.streams)
            .map_err(wasmtime::Error::msg)?;
        from.store.set_fuel(FUEL_PER_CALL)?;
        self.store.set_fuel(FUEL_PER_CALL)?;
        from.store.data_mut().call_began = Instant::now();
        self.store.data_mut().call_began = Instant::now();
        let (theirs, ours) = (&mut from.store, &mut self.store);
        let get = from
            .instance
            .get_typed_func::<(u32,), (u64,)>(&mut *theirs, GET)?;
        let put_back = from
            .instance
            .get_typed_func::<(u32, u64), ()>(&mut *theirs, SET)?;
        let set = self
            .instance
            .get_typed_func::<(u32, u64), ()>(&mut *ours, SET)?;
        let read = from
            .instance
            .get_typed_func::<(), (wasmtime::component::WasmList<u8>,)>(&mut *theirs, READ)?;
        let open = self
            .instance
            .get_typed_func::<(u32,), ()>(&mut *ours, OPEN)?;
        finish(async {
            for stream in missing {
                open.call_async(&mut *ours, (stream,)).await?;
            }
            let (memory,) = read.call_async(&mut *theirs, ()).await?;
            let moved = async {
                let bytes = memory.as_le_slice(&*theirs);
                let write = self
                    .instance
                    .get_typed_func::<(&[u8],), ()>(&mut *ours, WRITE)?;
                write.call_async(&mut *ours, (bytes,)).await?;
                wasmtime::error::Ok(bytes.len())
            }
            .await;
            // One past the last global are the 8 bytes set aside.
            let (aside,) = get.call_async(&mut *theirs, (self.globals,)).await?;
            put_back
                .call_async(&mut *theirs, (self.globals, aside))
                .await?;
            let moved = moved?;
            set.call_async(&mut *ours, (self.globals, aside)).await?;
            for global in 0..self.globals {
                let (bits,) = get.call_async(&mut *theirs, (global,)).await?;
                set.call_async(&mut *ours, (global, bits)).await?;
            }
            Ok(moved)
        })
    }
}

impl RunningApp {
    /// Carries on with the copy of the app on better code, if there is one
    /// waiting, which is given all this one holds. Where that cannot be
    /// done the app stays on the code it has. Only between two calls.
    fn move_on(&mut self) {
        // A profile is of one copy of the code.
        if self.store.data().profiler.is_some() {
            return;
        }
        let Some(mut standby) = self.standby.take() else {
            return;
        };
        let began = Instant::now();
        let bytes = match standby.take(self) {
            Ok(bytes) => bytes as u64,
            Err(error) => {
                let host = &self.store.data().host;
                return host.update(AppUpdate::Better(Err(error.to_string())));
            }
        };
        // What is not the app's own memory is the browser's record of it,
        // which goes on as it is.
        std::mem::swap(self.store.data_mut(), standby.store.data_mut());
        self.app = standby.app;
        self.instance = standby.instance;
        self.component = standby.component;
        // Giving back the old copy's memory can take longer than all of the
        // above, and nothing waits for it. Without a thread it is done here.
        let before = std::mem::replace(&mut self.store, standby.store);
        drop(
            std::thread::Builder::new()
                .name("app-before".into())
                .spawn(move || drop(before)),
        );
        let state = self.store.data();
        state.host.update(AppUpdate::Better(Ok(Moved {
            after: state.started.elapsed().as_micros() as u64,
            micros: began.elapsed().as_micros() as u64,
            bytes,
        })));
    }

    fn load(
        bytes: &[u8],
        host: Host,
        answers: Inputs,
        debugger: Option<crate::debug::Debugger>,
        better: Option<Sender<Input>>,
    ) -> Result<Self, (Host, String)> {
        if let Some(warning) = large_warning(bytes.len()) {
            host.update(AppUpdate::Said(Voice::Warn, warning));
        }
        let state = State::new(host, answers);
        // Which compiler made the app decides which engine it runs on. An
        // app to be debugged is compiled for that every time: its code is
        // slower, and is not what is kept for the next visit.
        let compiling = Instant::now();
        let compiled = match debugger {
            Some(_) => {
                let engine = crate::debug::engine();
                Component::from_binary(engine, bytes)
                    .map(|component| (engine, component, crate::code::Compiled::ForDebugging))
            }
            None => {
                // Gone once the app has ended.
                let memory = Arc::downgrade(&state.limits.seen);
                let better = better.map(|inputs| -> crate::code::Better {
                    Box::new(move |made| {
                        let Some(memory) = memory.upgrade() else {
                            return;
                        };
                        let size = memory.load(Ordering::Relaxed);
                        drop(memory);
                        let standby = made.and_then(|(component, globals)| {
                            Standby::new(component, globals, size)
                                .map_err(|error| format!("its copy did not start: {error}"))
                        });
                        let _ = inputs.send(match standby {
                            Ok(standby) => Input::Better(Box::new(standby)),
                            Err(reason) => Input::Stays(reason),
                        });
                    })
                });
                crate::code::component(compilers(), bytes, better)
            }
        };
        let mut startup = Startup {
            size: bytes.len() as u64,
            compiled: compiled.as_ref().map(|made| made.2).unwrap_or_default(),
            compile: compiling.elapsed().as_micros() as u64,
            start: 0,
        };
        let compiled = compiled.map(|(engine, component, _)| (engine, component));
        let engine = match &compiled {
            Ok((engine, _)) => engine,
            Err(_) => &compilers().best,
        };
        let mut store = Store::new(engine, state);
        store.limiter(|state| &mut state.limits);
        let debugging = debugger.is_some() && compiled.is_ok();
        if let (Some(debugger), Ok(_)) = (&debugger, &compiled) {
            store.set_debug_handler(debugger.clone());
            // An app being debugged is looked in on at every tick of the
            // clock, which is when it hears what it is told while it
            // runs. The debugger counts the ticks, and holds the app
            // before this stops it for taking too many.
            store.epoch_deadline_callback(|state| match state.data().debug_ticks {
                ticks if ticks >= TICKS_PER_CALL => Err(wasmtime::Trap::Interrupt.into()),
                _ => Ok(wasmtime::UpdateDeadline::Continue(1)),
            });
        } else {
            // Any other app is looked in on at every tick too: to stop it
            // if the call it is in has gone on too long, and to note where
            // it is if it is being profiled. The clock's ticks are not
            // counted, because they come faster while any app is profiled.
            stop_when_overdue(&mut store);
        }

        let prepared = (|| -> wasmtime::Result<_> {
            let (_, component) = compiled?;
            let linker = linker(&mut store, &component)?;
            Ok((component, linker))
        })();
        let (component, linker) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                let message = format!("This is not a valid app: {error:#}");
                return Err((store.into_data().host, message));
            }
        };

        // Instantiating runs the component's start-up code.
        let _ = store.set_fuel(FUEL_PER_CALL);
        store.data_mut().call_began = Instant::now();
        store.set_epoch_deadline(1);
        let app = finish(async {
            let instance = linker.instantiate_async(&mut store, &component).await?;
            Ok((bindings::App::new(&mut store, &instance)?, instance))
        });
        startup.start = store.data().call_began.elapsed().as_micros() as u64;
        store.data_mut().finish_lines();
        if app.is_ok() {
            store.data().host.update(AppUpdate::Started(startup));
        }
        match app {
            Ok((app, instance)) => Ok(Self {
                store,
                app,
                instance,
                debugger: debugger.filter(|_| debugging),
                component,
                standby: None,
            }),
            Err(error) => {
                let message = describe(&error, store.data_mut());
                Err((store.into_data().host, message))
            }
        }
    }

    /// Starts profiling the app, or stops and passes on what was found.
    fn profile(&mut self, on: bool) {
        // The code of an app being debugged cannot be sampled.
        if self.debugger.is_some() {
            return;
        }
        let state = self.store.data_mut();
        match (on, state.profiler.take()) {
            (true, Some(profiler)) => state.profiler = Some(profiler),
            (true, None) => {
                let profiler = crate::profile::Profiler::new(self.store.engine(), &self.component);
                let state = self.store.data_mut();
                state.profiler = Some(profiler);
                state.host.update(AppUpdate::Profiling(true));
            }
            (false, Some(profiler)) => {
                state.host.update(AppUpdate::Profiling(false));
                let profile = Box::new(profiler.finish());
                state.host.update(AppUpdate::Profile(profile));
            }
            (false, None) => {}
        }
    }

    /// Calls into the app with a fresh allowance of fuel.
    fn call(&mut self, call: Call<'_>) -> Result<(), String> {
        let state = self.store.data_mut();
        // Only what is needed to tell it again, and only while that is
        // still being kept.
        let heard = match &call {
            Call::Init(_) => Heard::Start,
            Call::Event(node, event) => Heard::Event(*node, (*event).clone()),
            Call::Response(id, Ok(response)) if state.session.is_none() => {
                // Its status is all that is said of it.
                let response = Response {
                    status: response.status,
                    headers: Vec::new(),
                    body: Vec::new(),
                };
                Heard::Response(*id, Ok(response))
            }
            Call::Response(id, response) => Heard::Response(*id, (*response).clone()),
        };
        let heard_as = heard.summary();
        state.host.update(AppUpdate::Heard(heard_as.clone()));
        state.given = Step::new(heard);
        let _ = self.store.set_fuel(FUEL_PER_CALL);
        match &self.debugger {
            Some(debugger) => {
                self.store.data_mut().debug_ticks = 0;
                self.store.set_epoch_deadline(1);
                debugger.hear(&mut self.store.as_context_mut());
            }
            None => self.store.set_epoch_deadline(1),
        }
        let state = self.store.data_mut();
        state.call_began = Instant::now();
        if let Some(profiler) = &mut state.profiler {
            profiler.call_begins();
        }
        let what = heard_as;
        let (app, store) = (&self.app, &mut self.store);
        let result = finish(async {
            match call {
                Call::Init(url) => app.call_init(store, url).await,
                Call::Event(node, event) => app.call_on_event(store, node, event).await,
                Call::Response(id, response) => {
                    let response = response.as_ref().map_err(String::as_str);
                    app.call_on_response(store, id, response).await
                }
            }
        });
        if let Some(debugger) = &self.debugger {
            debugger.call_ended(&mut self.store.as_context_mut());
        }
        let fuel = FUEL_PER_CALL.saturating_sub(self.store.get_fuel().unwrap_or(FUEL_PER_CALL));
        let state = self.store.data_mut();
        state.finish_lines();
        // Time held in the debugger is not the app's: there the ticks it
        // ran for are what is known of it.
        let micros = match &self.debugger {
            Some(_) => (TICK * state.debug_ticks as u32).as_micros(),
            None => state.call_began.elapsed().as_micros(),
        };
        state.host.update(AppUpdate::Called(CallCost {
            what,
            micros: micros as u64,
            fuel,
            memory: state.limits.memory as u64,
            stopped: result.is_err(),
        }));
        let step = std::mem::replace(&mut state.given, Step::new(Heard::Start));
        if let Some((session, weight)) = &mut state.session {
            *weight += step.weight();
            match *weight <= MAX_SESSION {
                true => session.steps.push(step),
                // Half a session cannot be replayed, so none is kept.
                false => state.session = None,
            }
        }
        result.map_err(|error| describe(&error, state))
    }

    /// Tells the app everything in `session`, as it was told before.
    fn replay(&mut self, url: &str, session: Session) -> Result<(), String> {
        self.store.data_mut().replaying = Some(Replaying::default());
        let mut steps = session.steps.into_iter().peekable();
        // However the session begins, the app has to be started.
        if !matches!(steps.peek().map(|step| &step.heard), Some(Heard::Start)) {
            self.call(Call::Init(url))?;
        }
        let (mut told, mut skipped) = (0, 0);
        for step in steps {
            let state = self.store.data_mut();
            let recording = Recording {
                random: step.random,
                clock: step.clock,
                answers: Vec::new(),
            };
            state.answers = Inputs::replaying_from(recording, state.answers.clock_ahead());
            let replaying = state.replaying.get_or_insert_default();
            replaying.storage = step.storage.into();
            match step.heard {
                Heard::Start => self.call(Call::Init(url))?,
                Heard::Event(node, event) => self.call(Call::Event(node, &event))?,
                Heard::Response(id, response) => {
                    // An app that has changed may not have asked.
                    let asked = &mut replaying.asked;
                    let Some(at) = asked.iter().position(|(asked, _)| *asked == id) else {
                        skipped += 1;
                        continue;
                    };
                    asked.remove(at);
                    state.calls.answered();
                    self.call(Call::Response(id, &response))?;
                }
            }
            told += 1;
        }
        // From here on it is told what is so now.
        let state = self.store.data_mut();
        state.answers.go_live();
        let asked = state.replaying.take().map(|replaying| replaying.asked);
        for (id, request) in asked.unwrap_or_default() {
            state.host.fetch(id, request);
        }
        let mut notice = match told {
            1 => "The app was started again and told the one thing it had been told.".to_owned(),
            told => {
                format!("The app was started again and told the {told} things it had been told.")
            }
        };
        if skipped > 0 {
            notice.push_str(&format!(
                " {skipped} answers were left out: it no longer made the requests they were for."
            ));
        }
        state.host.update(AppUpdate::Notice(notice));
        Ok(())
    }
}

/// Provides WASI's random-number interface. Language runtimes ask for a
/// random seed as they start, and random numbers give an app access to nothing.
fn add_random(linker: &mut Linker<State>, component: &Component) -> wasmtime::Result<()> {
    const MAX_BYTES: u64 = platform_core::app::MAX_RANDOM_BYTES;
    // Defined under whichever 0.2 release of the interface the app was built
    // against; they all have these two functions.
    // The seed hash maps are keyed with, so that apps cannot be fed keys
    // chosen to collide.
    if let Some(name) = import_named(component, "wasi:random/insecure-seed@0.2.") {
        linker
            .instance(&name)?
            .func_wrap("insecure-seed", |mut store, ()| {
                let mut bytes = [0; 16];
                random_bytes(&mut store, &mut bytes)?;
                let (low, high) = bytes.split_at(8);
                let word = |half: &[u8]| u64::from_le_bytes(half.try_into().unwrap_or_default());
                Ok(((word(low), word(high)),))
            })?;
    }
    let Some(name) = import_named(component, "wasi:random/random@0.2.") else {
        return Ok(());
    };
    let mut random = linker.instance(&name)?;
    random.func_wrap("get-random-u64", |mut store, ()| {
        let mut bytes = [0; 8];
        random_bytes(&mut store, &mut bytes)?;
        Ok((u64::from_le_bytes(bytes),))
    })?;
    random.func_wrap("get-random-bytes", |mut store, (length,): (u64,)| {
        if length > MAX_BYTES {
            wasmtime::bail!("too many random bytes asked for at once");
        }
        let mut bytes = vec![0; length as usize];
        random_bytes(&mut store, &mut bytes)?;
        Ok((bytes,))
    })?;
    Ok(())
}

/// Random bytes for an app: the machine's, or a recording's.
fn random_bytes(
    store: &mut wasmtime::StoreContextMut<'_, State>,
    bytes: &mut [u8],
) -> wasmtime::Result<()> {
    let state = store.data_mut();
    state
        .answers
        .random(bytes)
        .map_err(|error| wasmtime::format_err!("{error}"))?;
    if state.session.is_some() {
        state.given.random.extend_from_slice(bytes);
    }
    Ok(())
}

/// Provides the time since the app started, to the millisecond. Language
/// runtimes read it as they start and apps need it to animate; it says nothing
/// about the date or the machine. The time of day stays refused.
fn add_elapsed_time(linker: &mut Linker<State>, component: &Component) -> wasmtime::Result<()> {
    const MILLISECOND: u64 = platform_core::app::CLOCK_STEP.as_nanos() as u64;
    let Some(name) = import_named(component, "wasi:clocks/monotonic-clock@0.2.") else {
        return Ok(());
    };
    let mut clock = linker.instance(&name)?;
    clock.func_wrap("now", |mut store, ()| {
        let state = store.data_mut();
        let elapsed = state.started.elapsed().as_nanos() as u64;
        let read = state.answers.clock(elapsed / MILLISECOND * MILLISECOND);
        if state.session.is_some() {
            state.given.clock.push(read);
        }
        Ok((read,))
    })?;
    clock.func_wrap("resolution", |_, ()| Ok((MILLISECOND,)))?;
    Ok(())
}

/// Provides standard output and standard error as streams that take what
/// is written and pass it on, line by line, for the developer tools. A
/// runtime that prints (a panic message, say) is how most apps explain
/// themselves. Nothing written goes anywhere else.
fn add_output(linker: &mut Linker<State>, component: &Component) -> wasmtime::Result<()> {
    use wasmtime::component::{Resource, ResourceType, Val};
    /// An output stream. Which one is its handle's number: 0 is standard
    /// output and 1 is standard error.
    struct Stream;
    type Store<'a> = wasmtime::StoreContextMut<'a, State>;

    let Some(streams) = import_named(component, "wasi:io/streams@0.2.") else {
        return Ok(());
    };
    for (stream, interface, function) in [
        (0, "wasi:cli/stdout@0.2.", "get-stdout"),
        (1, "wasi:cli/stderr@0.2.", "get-stderr"),
    ] {
        if let Some(name) = import_named(component, interface) {
            linker
                .instance(&name)?
                .func_wrap(function, move |mut store: Store<'_>, ()| {
                    store.data_mut().streams.opened(stream);
                    Ok((Resource::<Stream>::new_own(stream),))
                })?;
        }
    }
    let mut linker = linker.instance(&streams)?;
    linker.resource(
        "output-stream",
        ResourceType::host::<Stream>(),
        |mut store, _| {
            store.data_mut().streams.closed += 1;
            Ok(())
        },
    )?;
    let done = |results: &mut [Val]| results[0] = Val::Result(Ok(None));
    let write = move |mut store: Store<'_>,
                      _: wasmtime::component::types::ComponentFunc,
                      arguments: &[Val],
                      results: &mut [Val]|
          -> wasmtime::Result<()> {
        let [Val::Resource(stream), Val::List(contents)] = arguments else {
            wasmtime::bail!("an output stream was written to wrongly");
        };
        let stream = Resource::<Stream>::try_from_resource_any(*stream, &mut store)?.rep();
        let bytes: Vec<u8> = contents
            .iter()
            .filter_map(|byte| match byte {
                Val::U8(byte) => Some(*byte),
                _ => None,
            })
            .collect();
        if let Some(stream) = [0, 1].get(stream as usize) {
            store.data_mut().wrote(*stream, &bytes);
        }
        done(results);
        Ok(())
    };
    linker.func_new("[method]output-stream.write", write)?;
    linker.func_new("[method]output-stream.blocking-write-and-flush", write)?;
    // A stream handed over for the length of a call is handed back by
    // letting go of it.
    let release = |mut store: Store<'_>, arguments: &[Val]| -> wasmtime::Result<()> {
        for argument in arguments {
            if let Val::Resource(stream) = argument {
                // Taking it as what it is lets go of it.
                Resource::<Stream>::try_from_resource_any(*stream, &mut store)?;
            }
        }
        Ok(())
    };
    for flush in ["flush", "blocking-flush"] {
        let name = format!("[method]output-stream.{flush}");
        linker.func_new(&name, move |store, _, arguments, results| {
            done(results);
            release(store, arguments)
        })?;
    }
    // There is always room, so that a runtime that asks before it prints
    // prints instead of waiting forever.
    linker.func_new(
        "[method]output-stream.check-write",
        move |store, _, arguments, results| {
            results[0] = Val::Result(Ok(Some(Box::new(Val::U64(
                platform_core::app::MAX_LINE as u64,
            )))));
            release(store, arguments)
        },
    )
}

/// The full name of the component's import that starts with `prefix`, if it has one.
fn import_named(component: &Component, prefix: &str) -> Option<String> {
    let component_type = component.component_type();
    let mut names = component_type
        .imports(component.engine())
        .map(|(name, _)| name);
    names
        .find(|name| name.starts_with(prefix))
        .map(str::to_owned)
}

/// Interfaces that language runtimes touch as they start, provided in a form
/// that does nothing: input is empty, and there are no environment variables
/// and no directories to open files from. Output is taken by [`add_output`];
/// what an app does not use of it is here.
const INERT: [&str; 8] = [
    "wasi:filesystem/preopens@",
    "wasi:cli/stdin@",
    "wasi:cli/stdout@",
    "wasi:cli/stderr@",
    "wasi:cli/environment@",
    "wasi:io/streams@",
    "wasi:io/error@",
    "wasi:io/poll@",
];

/// Defines the functions of an inert interface that hand out a handle, to
/// do as the others do and count it. Those [`add_output`] has defined are
/// counted there.
fn count_handles(
    linker: &mut Linker<State>,
    interface: &str,
    instance: &wasmtime::component::types::ComponentInstance,
    engine: &wasmtime::Engine,
) -> wasmtime::Result<()> {
    use wasmtime::component::Val;
    use wasmtime::component::types::{ComponentItem, Type};

    let mut linker = linker.instance(interface)?;
    for (name, item) in instance.exports(engine) {
        let ComponentItem::ComponentFunc(function) = item.ty else {
            continue;
        };
        let defined = matches!(name, "get-stdout" | "get-stderr");
        if defined || !function.results().any(|ty| matches!(ty, Type::Own(_))) {
            continue;
        }
        linker.func_new(name, |mut store, ty, arguments, results| {
            for argument in arguments {
                if let Val::Resource(lent) = argument {
                    lent.drop_borrow(&mut store)?;
                }
            }
            for (result, ty) in results.iter_mut().zip(ty.results()) {
                *result = ty.default_value(&mut store)?;
            }
            store.data_mut().handles += 1;
            Ok(())
        })?;
    }
    Ok(())
}

/// Settles every import the app declares beyond what the linker already has.
/// An app gets the UI interface, random numbers and nothing else: any other
/// function it imports (files, sockets, clocks, exiting) stops it when called,
/// apart from the [`INERT`] interfaces.
fn refuse_everything_else(
    linker: &mut Linker<State>,
    store: &mut Store<State>,
    component: &Component,
) -> wasmtime::Result<()> {
    use wasmtime::component::types::ComponentItem;

    let refuse = |name: String| {
        move |_: wasmtime::StoreContextMut<'_, State>,
              _: wasmtime::component::types::ComponentFunc,
              _: &[wasmtime::component::Val],
              _: &mut [wasmtime::component::Val]|
              -> wasmtime::Result<()> {
            wasmtime::bail!("it used `{name}`, which apps are not given")
        }
    };
    for (name, item) in component.component_type().imports(component.engine()) {
        let provided = name.starts_with("browser:ui/")
            || name.starts_with("wasi:random/random@")
            || name.starts_with("wasi:random/insecure-seed@");
        if provided {
            continue;
        }
        if INERT.iter().any(|inert| name.starts_with(inert)) {
            if let ComponentItem::ComponentInstance(instance) = item.ty {
                count_handles(linker, name, &instance, component.engine())?;
            }
            continue;
        }
        match item.ty {
            ComponentItem::ComponentFunc(_) => {
                linker.root().func_new(name, refuse(name.to_owned()))?;
            }
            ComponentItem::ComponentInstance(instance) => {
                let mut linker = linker.instance(name)?;
                for (function, item) in instance.exports(component.engine()) {
                    // The elapsed-time functions are already there.
                    let provided = name.starts_with("wasi:clocks/monotonic-clock@")
                        && matches!(function, "now" | "resolution");
                    if let ComponentItem::ComponentFunc(_) = item.ty
                        && !provided
                    {
                        linker.func_new(function, refuse(format!("{name}#{function}")))?;
                    }
                }
            }
            _ => {}
        }
    }
    // What is left is the inert interfaces, and the types of the refused ones.
    // These stand-ins return empty values and hold nothing real.
    linker.define_unknown_imports_as_default_values(store, component)
}

/// A message for the person looking at the page. Where the app was when
/// it stopped goes to its developer, frame by frame.
fn describe(error: &wasmtime::Error, state: &mut State) -> String {
    if let Some(trace) = error.downcast_ref::<wasmtime::WasmBacktrace>() {
        for (depth, frame) in trace.frames().iter().take(MAX_FRAMES).enumerate() {
            state
                .host
                .update(AppUpdate::Said(Voice::Frame, frame_line(depth, frame)));
        }
    }
    match error.downcast_ref::<wasmtime::Trap>() {
        Some(wasmtime::Trap::OutOfFuel | wasmtime::Trap::Interrupt) => {
            "The app stopped responding.".into()
        }
        // The trace is in the error's chain too, and is not for the page.
        _ => {
            let causes: Vec<String> = error
                .chain()
                .map(ToString::to_string)
                .filter(|cause| !cause.starts_with("error while executing at wasm backtrace"))
                .collect();
            format!("The app stopped: {}", causes.join(": "))
        }
    }
}

/// One frame of a stack: its function, and the file and line if the app
/// says which.
fn frame_line(depth: usize, frame: &wasmtime::FrameInfo) -> String {
    let (function, place) = frame_names(frame);
    match (place, frame.module_offset()) {
        (Some(place), _) => format!("{depth}: {function}  ({place})"),
        (None, Some(offset)) => format!("{depth}: {function}  (at {offset:#x})"),
        (None, None) => format!("{depth}: {function}"),
    }
}

/// A frame's function as its language wrote it, and its file and line if
/// the app says which.
pub(crate) fn frame_names(frame: &wasmtime::FrameInfo) -> (String, Option<String>) {
    let function = match frame.func_name() {
        // Without the hash Rust adds.
        Some(name) => format!("{:#}", rustc_demangle::demangle(name)),
        None => format!("function {}", frame.func_index()),
    };
    let place = frame.symbols().iter().find_map(|symbol| {
        let file = language_path(symbol.file()?);
        Some(match symbol.line() {
            Some(line) => format!("{file}:{line}"),
            None => file,
        })
    });
    (function, place)
}

/// A source file's path, with the long prefix of a file from Rust's own
/// library (`/rustc/<the compiler's commit>/library/`) cut to `rust/`, and
/// that of one from the C library under it to `libc/`. The slashes of an app
/// built on Windows are turned.
fn language_path(file: &str) -> String {
    let file = file.replace('\\', "/");
    let rust = file
        .strip_prefix("/rustc/")
        .and_then(|rest| rest.split_once("/library/"));
    if let Some((_, inside)) = rust {
        return format!("rust/{inside}");
    }
    let libc = file
        .starts_with("wasisdk://")
        .then(|| file.rsplit_once("/src/wasi-libc/"))
        .flatten();
    match libc {
        Some((_, inside)) => format!("libc/{inside}"),
        None => file,
    }
}

impl State {
    fn push(&mut self, mutation: Mutation) -> wasmtime::Result<()> {
        self.calls.push(mutation).map_err(wasmtime::Error::msg)
    }
}

impl types::Host for State {}

impl tree::Host for State {
    fn create_node(&mut self, id: NodeId, kind: NodeKind) -> wasmtime::Result<()> {
        self.push(Mutation::CreateNode { id, kind })
    }

    fn set_text(&mut self, id: NodeId, text: String) -> wasmtime::Result<()> {
        self.push(Mutation::SetText { id, text })
    }

    fn set_style(&mut self, id: NodeId, style: Vec<StyleProp>) -> wasmtime::Result<()> {
        self.push(Mutation::SetStyle { id, style })
    }

    fn set_state_style(
        &mut self,
        id: NodeId,
        state: InteractionState,
        style: Vec<StyleProp>,
    ) -> wasmtime::Result<()> {
        self.push(Mutation::SetStateStyle { id, state, style })
    }

    fn set_semantics(&mut self, id: NodeId, semantics: Semantics) -> wasmtime::Result<()> {
        self.push(Mutation::SetSemantics { id, semantics })
    }

    fn set_link(&mut self, id: NodeId, url: Option<String>) -> wasmtime::Result<()> {
        self.push(Mutation::SetLink { id, url })
    }

    fn set_drawing(&mut self, id: NodeId, commands: Vec<DrawCommand>) -> wasmtime::Result<()> {
        self.push(Mutation::SetDrawing { id, commands })
    }

    fn append_child(&mut self, parent: NodeId, child: NodeId) -> wasmtime::Result<()> {
        self.push(Mutation::AppendChild { parent, child })
    }

    fn insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        before: NodeId,
    ) -> wasmtime::Result<()> {
        self.push(Mutation::InsertBefore {
            parent,
            child,
            before,
        })
    }

    fn remove(&mut self, id: NodeId) -> wasmtime::Result<()> {
        self.push(Mutation::Remove { id })
    }

    fn listen(&mut self, id: NodeId, kind: EventKind) -> wasmtime::Result<()> {
        self.push(Mutation::Listen { id, kind })
    }

    fn unlisten(&mut self, id: NodeId, kind: EventKind) -> wasmtime::Result<()> {
        self.push(Mutation::Unlisten { id, kind })
    }

    fn commit(&mut self) -> wasmtime::Result<()> {
        let batch = self.calls.commit();
        self.host.update(AppUpdate::Commit(batch));
        Ok(())
    }
}

impl http::Host for State {
    fn fetch(&mut self, id: u32, request: Request) -> wasmtime::Result<()> {
        self.calls.asked().map_err(wasmtime::Error::msg)?;
        // While a recording is replayed, a request it has the answer to
        // is not made again.
        if let Some(response) = self.answers.answer(&request) {
            self.replayed.push_back((id, response));
            self.calls.answered();
            return Ok(());
        }
        // While a session is replayed nothing is asked of the network: the
        // answer is in the session, or the request is made afterwards.
        match &mut self.replaying {
            Some(replaying) => replaying.asked.push((id, request)),
            None => self.host.fetch(id, request),
        }
        Ok(())
    }
}

impl console::Host for State {
    fn log(&mut self, level: console::Level, message: String) -> wasmtime::Result<()> {
        let voice = match level {
            console::Level::Debug => Voice::Debug,
            console::Level::Info => Voice::Info,
            console::Level::Warn => Voice::Warn,
            console::Level::Error => Voice::Error,
        };
        // A message of several lines is several lines.
        for line in message.lines() {
            self.say(voice, line);
        }
        Ok(())
    }
}

impl storage::Host for State {
    fn get(&mut self, key: String) -> wasmtime::Result<Option<Vec<u8>>> {
        // In a replay it finds what it found then, for as long as it asks
        // as often as it did.
        let recorded = self
            .replaying
            .as_mut()
            .and_then(|replaying| replaying.storage.pop_front());
        let found = recorded.unwrap_or_else(|| self.host.storage_get(&key));
        if self.session.is_some() {
            self.given.storage.push(found.clone());
        }
        Ok(found)
    }

    fn set(&mut self, key: String, value: Vec<u8>) -> wasmtime::Result<Result<(), String>> {
        Ok(self.host.storage_set(key, value))
    }

    fn remove(&mut self, key: String) -> wasmtime::Result<()> {
        self.host.storage_remove(&key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_are_opened_again_only_where_their_numbers_come_out_the_same() {
        let opened = |order: &[u32], closed| {
            let mut streams = Streams::default();
            order.iter().for_each(|stream| streams.opened(*stream));
            streams.closed = closed;
            streams
        };
        let none = Streams::default();
        assert_eq!(opened(&[0, 1], 0).missing(&none), Ok(vec![0, 1]));
        assert_eq!(opened(&[0, 1], 0).missing(&opened(&[0], 0)), Ok(vec![1]));
        // All closed: no number is in use.
        assert_eq!(opened(&[0, 1], 2).missing(&none), Ok(vec![]));
        assert!(opened(&[0, 1], 1).missing(&none).is_err());
        assert!(opened(&[0], 0).missing(&opened(&[1], 0)).is_err());
        assert!(opened(&[0], 0).missing(&opened(&[0], 1)).is_err());

        // One that opens and closes them for ever is not kept a list of.
        let mut busy = Streams::default();
        for _ in 0..10_000 {
            busy.opened(0);
            busy.closed += 1;
        }
        assert_eq!(busy.order.len(), 1);
        busy.opened(0);
        assert!(busy.missing(&none).is_err());
        let many = opened(&[0; 10_000], 0);
        assert_eq!(many.order.len(), Streams::MOST);
        assert!(many.missing(&none).is_err());
    }

    #[test]
    fn a_large_app_is_warned_of_and_not_refused() {
        assert_eq!(large_warning(LARGE_COMPONENT), None);
        let warning = large_warning(300 << 20).unwrap();
        assert!(warning.starts_with("This app is 300 MiB."), "{warning}");
    }

    #[test]
    fn a_path_into_the_language_s_own_library_is_cut_short() {
        assert_eq!(
            language_path("/rustc/0ef1bc386059596d/library/std/src/panicking.rs"),
            "rust/std/src/panicking.rs"
        );
        assert_eq!(language_path(r"D:\app\src/lib.rs"), "D:/app/src/lib.rs");
        assert_eq!(
            language_path("/home/me/app/src/lib.rs"),
            "/home/me/app/src/lib.rs"
        );
        assert_eq!(
            language_path(
                "wasisdk://v34.0/build/sysroot/x-build/wasisdk://v34.0/src/wasi-libc/libc-bottom-half/sources/abort.c"
            ),
            "libc/libc-bottom-half/sources/abort.c"
        );
    }
}
