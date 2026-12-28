//! Runs an app's WebAssembly component on its own thread.

use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

use crate::tree::{Mutation, NodeId};
use crate::{Event, EventKind, InteractionState, NodeKind, Semantics, StyleProp};

pub(crate) mod bindings {
    wasmtime::component::bindgen!({
        world: "app",
        path: "../../wit",
        additional_derives: [PartialEq],
        imports: { default: trappable },
    });
}

use bindings::browser::ui::{tree, types};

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
/// The most changes an app may queue before committing them.
const MAX_PENDING_MUTATIONS: usize = 1_000_000;
/// The largest component accepted.
pub const MAX_COMPONENT_SIZE: usize = 64 << 20;

/// What a running app tells whoever started it.
#[derive(Debug)]
pub enum AppUpdate {
    /// The app committed these changes; apply them to its tree together.
    Commit(Vec<Mutation>),
    /// The app has stopped and will do nothing more: it failed to load, broke
    /// a rule, ran out of time or memory, or crashed.
    Stopped(String),
}

/// A running app. Dropping this ends it.
pub struct AppHandle {
    events: Sender<(NodeId, Event)>,
}

impl AppHandle {
    /// Queues an event for the app. Has no effect once the app has stopped.
    pub fn send_event(&self, node: NodeId, event: Event) {
        let _ = self.events.send((node, event));
    }
}

/// Starts the component in `bytes` as an app loaded from `url`. `on_update`
/// is called on the app's thread.
pub fn start(
    bytes: Vec<u8>,
    url: String,
    on_update: impl Fn(AppUpdate) + Send + 'static,
) -> AppHandle {
    let (events, queue) = channel();
    let run = move || {
        let on_update: Update = Box::new(on_update);
        let mut app = match RunningApp::load(&bytes, on_update) {
            Ok(app) => app,
            Err((on_update, error)) => return on_update(AppUpdate::Stopped(error)),
        };
        drop(bytes);
        let mut result = app.call(|app, store| app.call_init(store, &url));
        // Ends when the handle is dropped.
        while result.is_ok()
            && let Ok((node, event)) = queue.recv()
        {
            result = app.call(|app, store| app.call_on_event(store, node, &event));
        }
        if let Err(error) = result {
            (app.store.data().on_update)(AppUpdate::Stopped(error));
        }
    };
    let spawned = std::thread::Builder::new().name("app".into()).spawn(run);
    // Without a thread the handle's events go nowhere, which is how a stopped
    // app behaves anyway.
    drop(spawned);
    AppHandle { events }
}

type Update = Box<dyn Fn(AppUpdate) + Send>;

struct State {
    /// Changes made since the last commit.
    pending: Vec<Mutation>,
    on_update: Update,
    limits: StoreLimits,
    started: Instant,
}

struct RunningApp {
    store: Store<State>,
    app: bindings::App,
}

fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config).expect("the engine configuration is fixed and valid");
        // The clock that call deadlines are counted in.
        let clock = engine.clone();
        let tick = move || {
            loop {
                std::thread::sleep(TICK);
                clock.increment_epoch();
            }
        };
        // Without the clock, calls are still bounded by fuel.
        drop(
            std::thread::Builder::new()
                .name("app-clock".into())
                .spawn(tick),
        );
        engine
    })
}

impl RunningApp {
    fn load(bytes: &[u8], on_update: Update) -> Result<Self, (Update, String)> {
        if bytes.len() > MAX_COMPONENT_SIZE {
            return Err((on_update, "The app is too large.".into()));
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
            on_update,
            limits,
            started: Instant::now(),
        };
        let mut store = Store::new(engine(), state);
        store.limiter(|state| &mut state.limits);

        let prepared = (|| -> wasmtime::Result<_> {
            let component = Component::from_binary(engine(), bytes)?;
            let mut linker = Linker::<State>::new(engine());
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
                return Err((store.into_data().on_update, message));
            }
        };

        // Instantiating runs the component's start-up code.
        let _ = store.set_fuel(FUEL_PER_CALL);
        store.set_epoch_deadline(TICKS_PER_CALL);
        match bindings::App::instantiate(&mut store, &component, &linker) {
            Ok(app) => Ok(Self { store, app }),
            Err(error) => {
                let message = describe(&error);
                Err((store.into_data().on_update, message))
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
    let Some(name) = import_named(component, "wasi:random/random@0.2.") else {
        return Ok(());
    };
    let mut random = linker.instance(&name)?;
    random.func_wrap("get-random-u64", |_, ()| {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(|error| wasmtime::format_err!("{error}"))?;
        Ok((u64::from_le_bytes(bytes),))
    })?;
    random.func_wrap("get-random-bytes", |_, (length,): (u64,)| {
        if length > MAX_BYTES {
            wasmtime::bail!("too many random bytes asked for at once");
        }
        let mut bytes = vec![0; length as usize];
        getrandom::fill(&mut bytes).map_err(|error| wasmtime::format_err!("{error}"))?;
        Ok((bytes,))
    })?;
    Ok(())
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
    clock.func_wrap("now", |store, ()| {
        let elapsed = store.data().started.elapsed().as_nanos() as u64;
        Ok((elapsed / MILLISECOND * MILLISECOND,))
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
    let mut names = component_type.imports(engine()).map(|(name, _)| name);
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
    for (name, item) in component.component_type().imports(engine()) {
        let provided = name.starts_with("browser:ui/") || name.starts_with("wasi:random/random@");
        if provided || INERT.iter().any(|inert| name.starts_with(inert)) {
            continue;
        }
        match item.ty {
            ComponentItem::ComponentFunc(_) => {
                linker.root().func_new(name, refuse(name.to_owned()))?;
            }
            ComponentItem::ComponentInstance(instance) => {
                let mut linker = linker.instance(name)?;
                for (function, item) in instance.exports(engine()) {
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
        (self.on_update)(AppUpdate::Commit(batch));
        Ok(())
    }
}
