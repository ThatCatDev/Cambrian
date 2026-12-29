//! Runs an app's WebAssembly component on its own thread.

use std::collections::VecDeque;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

use crate::replay::{Inputs, MAX_ANSWERS, Recording};
use crate::tree::{Mutation, NodeId};
use crate::{DrawCommand, Event, EventKind, InteractionState, NodeKind, Semantics, StyleProp};

pub(crate) mod bindings {
    wasmtime::component::bindgen!({
        world: "app",
        path: "../../wit",
        additional_derives: [PartialEq, serde::Serialize, serde::Deserialize],
        imports: { default: trappable },
    });
}

use bindings::browser::ui::http::{self, Request, Response};
use bindings::browser::ui::{storage, tree, types};

/// The most memory an app may use.
const MAX_MEMORY: usize = 256 << 20;
/// How much work one call into the app may do before it is stopped as
/// unresponsive, in Wasmtime fuel units. A unit is roughly one WebAssembly
/// instruction, so this is on the order of seconds.
const FUEL_PER_CALL: u64 = 2_000_000_000;
/// How long one call into the app may take, counted in ticks. Fuel bounds the
/// app's own work; this also bounds time spent in the calls it makes out.
const TICK: Duration = Duration::from_millis(100);
const TICKS_PER_CALL: u64 = 50;
/// The most requests an app may have waiting for answers.
const MAX_REQUESTS_IN_FLIGHT: usize = 32;
/// The most changes an app may queue before committing them.
const MAX_PENDING_MUTATIONS: usize = 1_000_000;
/// The largest component accepted.
pub const MAX_COMPONENT_SIZE: usize = 64 << 20;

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
}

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
}

/// A running app. Dropping this ends it.
pub struct AppHandle {
    inputs: Sender<Input>,
}

impl AppHandle {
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
    let (inputs, queue) = channel();
    let run = move || {
        let host: Host = Box::new(host);
        let answers = recording.map_or_else(Inputs::live, Inputs::replaying);
        let mut app = match RunningApp::load(&bytes, host, answers) {
            Ok(app) => app,
            Err((host, error)) => return host.update(AppUpdate::Stopped(error)),
        };
        drop(bytes);
        let mut result = app.call(|app, store| app.call_init(store, &url));
        // Starting includes hearing the answers that were recorded. Each is
        // given once, so this ends.
        while result.is_ok()
            && let Some((id, response)) = app.store.data_mut().replayed.pop_front()
        {
            let response = response.as_ref().map_err(String::as_str);
            result = app.call(|app, store| app.call_on_response(store, id, response));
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
                Input::Event(node, event) => {
                    app.call(|app, store| app.call_on_event(store, node, &event))
                }
                Input::Kept(events) => {
                    let mut result = Ok(());
                    for (node, event) in events {
                        // Asked each time: an earlier one may have changed
                        // what the app is listening for.
                        if result.is_ok() && app.store.data().host.accepts_kept(node, &event) {
                            result = app.call(|app, store| app.call_on_event(store, node, &event));
                        }
                    }
                    app.store.data().host.kept_events_done();
                    result
                }
                Input::Response(id, response) => {
                    let state = app.store.data_mut();
                    state.requests_in_flight = state.requests_in_flight.saturating_sub(1);
                    let response = response.as_ref().map_err(String::as_str);
                    app.call(|app, store| app.call_on_response(store, id, response))
                }
            };
        }
        if let Err(error) = result {
            app.store.data().host.update(AppUpdate::Stopped(error));
        }
    };
    let spawned = std::thread::Builder::new().name("app".into()).spawn(run);
    // Without a thread the handle's inputs go nowhere, which is how a stopped
    // app behaves anyway.
    drop(spawned);
    AppHandle { inputs }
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
    let mut app = RunningApp::load(bytes, host, recording).map_err(|(_, error)| error)?;
    app.call(|app, store| app.call_init(store, url))?;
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
        state.requests_in_flight = state.requests_in_flight.saturating_sub(1);
        let response = response.as_ref().map_err(String::as_str);
        app.call(|app, store| app.call_on_response(store, id, response))?;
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

type Host = Box<dyn AppHost>;

struct State {
    /// Changes made since the last commit.
    pending: Vec<Mutation>,
    host: Host,
    /// Requests the app has made and not yet had answered.
    requests_in_flight: usize,
    limits: StoreLimits,
    started: Instant,
    /// Where random numbers, the time and, during a replay, the answers to
    /// requests come from.
    answers: Inputs,
    /// Requests answered from a recording, waiting to be given to the app.
    replayed: VecDeque<(u32, Result<Response, String>)>,
}

struct RunningApp {
    store: Store<State>,
    app: bindings::App,
}

fn compilers() -> &'static crate::code::Compilers {
    static COMPILERS: OnceLock<crate::code::Compilers> = OnceLock::new();
    COMPILERS.get_or_init(|| {
        let engine = |strategy| {
            let mut config = Config::new();
            config.consume_fuel(true);
            config.epoch_interruption(true);
            config.strategy(strategy);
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
                std::thread::sleep(TICK);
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

impl RunningApp {
    fn load(bytes: &[u8], host: Host, answers: Inputs) -> Result<Self, (Host, String)> {
        if bytes.len() > MAX_COMPONENT_SIZE {
            return Err((host, "The app is too large.".into()));
        }
        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_MEMORY)
            .instances(64)
            .memories(64)
            .tables(64)
            .trap_on_grow_failure(true)
            .build();
        let state = State {
            pending: Vec::new(),
            host,
            requests_in_flight: 0,
            limits,
            started: Instant::now(),
            answers,
            replayed: VecDeque::new(),
        };
        // Which compiler made the app decides which engine it runs on.
        let compiled = crate::code::component(compilers(), bytes);
        let engine = match &compiled {
            Ok((engine, _)) => engine,
            Err(_) => &compilers().best,
        };
        let mut store = Store::new(engine, state);
        store.limiter(|state| &mut state.limits);

        let prepared = (|| -> wasmtime::Result<_> {
            let (_, component) = compiled?;
            let mut linker = Linker::<State>::new(engine);
            bindings::App::add_to_linker::<_, HasSelf<State>>(&mut linker, |state| state)?;
            add_random(&mut linker, &component)?;
            add_elapsed_time(&mut linker, &component)?;
            add_output_room(&mut linker, &component)?;
            refuse_everything_else(&mut linker, &mut store, &component)?;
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
        store.set_epoch_deadline(TICKS_PER_CALL);
        match bindings::App::instantiate(&mut store, &component, &linker) {
            Ok(app) => Ok(Self { store, app }),
            Err(error) => {
                let message = describe(&error);
                Err((store.into_data().host, message))
            }
        }
    }

    /// Calls into the app with a fresh allowance of fuel.
    fn call(
        &mut self,
        call: impl FnOnce(&bindings::App, &mut Store<State>) -> wasmtime::Result<()>,
    ) -> Result<(), String> {
        let _ = self.store.set_fuel(FUEL_PER_CALL);
        self.store.set_epoch_deadline(TICKS_PER_CALL);
        call(&self.app, &mut self.store).map_err(|error| describe(&error))
    }
}

/// Provides WASI's random-number interface. Language runtimes ask for a
/// random seed as they start, and random numbers give an app access to nothing.
fn add_random(linker: &mut Linker<State>, component: &Component) -> wasmtime::Result<()> {
    /// The most random bytes handed over in one call.
    const MAX_BYTES: u64 = 1 << 16;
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
    let answers = &mut store.data_mut().answers;
    answers
        .random(bytes)
        .map_err(|error| wasmtime::format_err!("{error}"))
}

/// Provides the time since the app started, to the millisecond. Language
/// runtimes read it as they start and apps need it to animate; it says nothing
/// about the date or the machine. The time of day stays refused.
fn add_elapsed_time(linker: &mut Linker<State>, component: &Component) -> wasmtime::Result<()> {
    const MILLISECOND: u64 = 1_000_000;
    let Some(name) = import_named(component, "wasi:clocks/monotonic-clock@0.2.") else {
        return Ok(());
    };
    let mut clock = linker.instance(&name)?;
    clock.func_wrap("now", |mut store, ()| {
        let state = store.data_mut();
        let elapsed = state.started.elapsed().as_nanos() as u64;
        Ok((state.answers.clock(elapsed / MILLISECOND * MILLISECOND),))
    })?;
    clock.func_wrap("resolution", |_, ()| Ok((MILLISECOND,)))?;
    Ok(())
}

/// Makes the discarded output streams say they have room, so a runtime that
/// prints (a panic message, say) finishes printing instead of waiting forever.
fn add_output_room(linker: &mut Linker<State>, component: &Component) -> wasmtime::Result<()> {
    use wasmtime::component::Val;
    let Some(name) = import_named(component, "wasi:io/streams@0.2.") else {
        return Ok(());
    };
    linker
        .instance(&name)?
        .func_new("[method]output-stream.check-write", |_, _, _, results| {
            results[0] = Val::Result(Ok(Some(Box::new(Val::U64(1 << 16)))));
            Ok(())
        })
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
/// that does nothing: output is discarded, input is empty, and there are no
/// environment variables and no directories to open files from.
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
        if provided || INERT.iter().any(|inert| name.starts_with(inert)) {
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

/// A message for the person looking at the page.
fn describe(error: &wasmtime::Error) -> String {
    match error.downcast_ref::<wasmtime::Trap>() {
        Some(wasmtime::Trap::OutOfFuel | wasmtime::Trap::Interrupt) => {
            "The app stopped responding.".into()
        }
        _ => format!("The app stopped: {error:#}"),
    }
}

impl State {
    fn push(&mut self, mutation: Mutation) -> wasmtime::Result<()> {
        if self.pending.len() >= MAX_PENDING_MUTATIONS {
            wasmtime::bail!("too many changes without a commit");
        }
        self.pending.push(mutation);
        Ok(())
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
        let batch = std::mem::take(&mut self.pending);
        self.host.update(AppUpdate::Commit(batch));
        Ok(())
    }
}

impl http::Host for State {
    fn fetch(&mut self, id: u32, request: Request) -> wasmtime::Result<()> {
        if self.requests_in_flight >= MAX_REQUESTS_IN_FLIGHT {
            wasmtime::bail!("it made too many requests at once");
        }
        // While a recording is replayed, a request it has the answer to
        // is not made again.
        if let Some(response) = self.answers.answer(&request) {
            self.replayed.push_back((id, response));
            return Ok(());
        }
        self.requests_in_flight += 1;
        self.host.fetch(id, request);
        Ok(())
    }
}

impl storage::Host for State {
    fn get(&mut self, key: String) -> wasmtime::Result<Option<Vec<u8>>> {
        Ok(self.host.storage_get(&key))
    }

    fn set(&mut self, key: String, value: Vec<u8>) -> wasmtime::Result<Result<(), String>> {
        Ok(self.host.storage_set(key, value))
    }

    fn remove(&mut self, key: String) -> wasmtime::Result<()> {
        self.host.storage_remove(&key);
        Ok(())
    }
}
