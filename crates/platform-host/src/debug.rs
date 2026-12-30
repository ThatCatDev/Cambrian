//! Stopping an app where it is, to be looked into.
//!
//! An app started to be debugged ([`crate::start_debugging`]) is compiled
//! by an engine that keeps track of where each WebAssembly value is, so
//! that the calls it is in and their variables can be read. That code is
//! slower, so nothing else runs on it.
//!
//! When such an app goes wrong (it traps, or something it asked the
//! browser for is refused) it is not stopped at once. It is held where it
//! is, what can be seen of it is passed on ([`AppUpdate::Paused`]), and it
//! waits to be told to go on. Going on, after a fault, is stopping: there
//! is no carrying on past one.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use wasmtime::{
    AsContextMut, Config, DebugEvent, DebugHandler, Engine, FrameHandle, Module, ModulePC,
    StoreContextMut, Trap, Val, WasmBacktrace,
};

use crate::runtime::{State, TICK, frame_names};
use crate::symbols::{Line, Symbols};
use crate::{
    Answer, AppUpdate, Breakpoint, DebugCommand, Frame, MemoryPart, Pause, Question, StepKind,
};

/// The most calls of a paused app that are passed on.
const MAX_FRAMES: usize = 64;
/// The most variables, values and globals passed on for each.
const MAX_VALUES: usize = 64;
/// The most calls deep an app is followed while it is stepped.
const MAX_DEPTH: usize = 4096;
/// The most breakpoints kept, and the most places in code for one.
const MAX_BREAKPOINTS: usize = 64;
const MAX_PLACES: usize = 256;
/// Why an app that took too long is held.
const GAVE_UP: &str = "It stopped responding. This is where it was.";
/// How much memory is passed on at a time.
pub const MEMORY_SHOWN: usize = 256;
/// The most bytes one answer to a debugger outside the browser carries.
pub const MAX_ANSWER: usize = 1 << 16;

/// The engine that compiles apps to be debugged.
pub(crate) fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        config.strategy(wasmtime::Strategy::Cranelift);
        config.wasm_backtrace_details(wasmtime::WasmBacktraceDetails::Enable);
        config.guest_debug(true);
        let engine = Engine::new(&config).expect("the engine configuration is fixed and valid");
        // The clock its calls' deadlines are counted in.
        let clock = engine.clone();
        let tick = move || {
            loop {
                std::thread::sleep(TICK);
                clock.increment_epoch();
            }
        };
        drop(
            std::thread::Builder::new()
                .name("app-debug-clock".into())
                .spawn(tick),
        );
        engine
    })
}

/// Where the app is, as far as stepping cares.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    /// How many calls deep.
    depth: usize,
    /// Which module's line, where the app says.
    line: Option<(usize, Line)>,
}

/// What a debugged app that is going on is doing.
enum Going {
    /// Running until something stops it.
    Free,
    /// To be stopped at the next instruction, wherever that is.
    ToPause,
    /// The same, as a step of one instruction.
    One,
    /// Until it is on another line, in whatever function.
    Into(Place),
    /// Until it is on another line of the function it is in, or out of it.
    Over(Place),
    /// The same, while a function called from that line runs to its end.
    OverCall(Place),
    /// Until the function it is in, at this depth, has returned.
    Out(usize),
}

/// One module of the app, with what it says about its code.
struct Loaded {
    module: Module,
    symbols: Symbols,
}

struct Inner {
    /// What the app is told to do.
    commands: Receiver<DebugCommand>,
    /// The app's modules, once they have been needed.
    modules: Option<Vec<Loaded>>,
    /// What was asked to break on, and where that turned out to be.
    breakpoints: Vec<(Breakpoint, Vec<(usize, u32)>)>,
    /// Places a debugger outside the browser asked to break at.
    outside: Vec<(usize, u32)>,
    going: Going,
    /// Where the app runs to while a call is run through: just after it.
    landing: Option<(usize, u32)>,
    /// Whether the app has been held for taking too long, and is about
    /// to be stopped for it.
    gave_up: bool,
}

/// Holds an app where it is until it is told to go on: where it went
/// wrong, at a breakpoint, or a step further on.
#[derive(Clone)]
pub(crate) struct Debugger {
    inner: Arc<Mutex<Inner>>,
}

/// A `file:line`, if that is what `asked` is.
fn file_and_line(asked: &str) -> Option<(&str, u32)> {
    let (file, line) = asked.rsplit_once(':')?;
    // A function's name has `::` in it, never a number after one colon.
    (!file.is_empty() && !file.ends_with(':')).then_some(())?;
    Some((file, line.parse().ok()?))
}

impl Inner {
    /// The app's modules and what they say, read the first time.
    fn modules(&mut self, store: &mut StoreContextMut<'_, State>) -> &[Loaded] {
        self.modules.get_or_insert_with(|| {
            let modules = store.as_context_mut().debug_all_modules();
            modules
                .into_iter()
                .map(|module| Loaded {
                    symbols: module
                        .debug_bytecode()
                        .map(Symbols::read)
                        .unwrap_or_default(),
                    module,
                })
                .collect()
        })
    }

    /// Turns stopping at every instruction on or off.
    fn single_step(store: &mut StoreContextMut<'_, State>, on: bool) {
        let _ = store
            .as_context_mut()
            .edit_breakpoints(|state| state.single_step(on));
    }

    /// Puts a breakpoint in the code, or takes one out.
    fn patch(&mut self, store: &mut StoreContextMut<'_, State>, place: (usize, u32), on: bool) {
        let Some(loaded) = self.modules(store).get(place.0) else {
            return;
        };
        let module = loaded.module.clone();
        let pc = ModulePC::new(place.1);
        let _ = store.as_context_mut().edit_breakpoints(|state| match on {
            true => state.add_breakpoint(&module, pc),
            false => state.remove_breakpoint(&module, pc),
        });
    }

    /// Finds where `asked` is in the app and breaks there.
    fn add(&mut self, store: &mut StoreContextMut<'_, State>, asked: String) {
        if self.breakpoints.iter().any(|(set, _)| set.asked == asked) {
            return;
        }
        let mut places = Vec::new();
        let modules = self.modules(store);
        let at = match file_and_line(&asked) {
            Some((file, line)) => {
                let mut found = line;
                for (index, loaded) in modules.iter().enumerate() {
                    let (pcs, on) = loaded.symbols.places_of_line(file, line);
                    if !pcs.is_empty() {
                        found = on;
                    }
                    places.extend(pcs.into_iter().map(|pc| (index, pc)));
                }
                match (
                    places.is_empty(),
                    modules.iter().any(|loaded| loaded.symbols.has_lines()),
                ) {
                    (false, _) if found != line => {
                        format!("line {found}, the next with code")
                    }
                    (false, _) => String::new(),
                    (true, true) => "no code from that line was found".to_owned(),
                    (true, false) => {
                        "the app was built without debug information, so its lines are not known"
                            .to_owned()
                    }
                }
            }
            None => {
                let mut names: Vec<&str> = Vec::new();
                for (index, loaded) in modules.iter().enumerate() {
                    for function in loaded.symbols.functions_named(&asked) {
                        places.push((index, function.entry));
                        if !names.contains(&function.name.as_str()) {
                            names.push(&function.name);
                        }
                    }
                }
                match names[..] {
                    [] => "no function of that name was found".to_owned(),
                    [name] if name == asked => String::new(),
                    [name] => name.to_owned(),
                    _ => format!("{} functions of that name", names.len()),
                }
            }
        };
        places.truncate(MAX_PLACES);
        for place in &places {
            self.patch(store, *place, true);
        }
        let set = Breakpoint {
            asked,
            places: places.len() as u32,
            at,
        };
        self.breakpoints.push((set, places));
        self.breakpoints.truncate(MAX_BREAKPOINTS);
    }

    fn remove(&mut self, store: &mut StoreContextMut<'_, State>, asked: &str) {
        let Some(at) = self
            .breakpoints
            .iter()
            .position(|(set, _)| set.asked == asked)
        else {
            return;
        };
        let (_, places) = self.breakpoints.remove(at);
        for place in places {
            if !self.broken_at(place) {
                self.patch(store, place, false);
            }
        }
    }

    /// Whether anything still asks for a break at `place`.
    fn broken_at(&self, place: (usize, u32)) -> bool {
        let named = self.breakpoints.iter();
        self.outside.contains(&place) || named.flat_map(|(_, places)| places).any(|at| *at == place)
    }

    /// Breaks, or no longer, at a place a debugger outside found itself.
    fn break_at(&mut self, store: &mut StoreContextMut<'_, State>, place: (usize, u32), on: bool) {
        self.outside.retain(|at| *at != place);
        if on && self.outside.len() < MAX_PLACES && self.modules(store).len() > place.0 {
            self.outside.push(place);
            self.patch(store, place, true);
        } else if !self.broken_at(place) && self.landing != Some(place) {
            self.patch(store, place, false);
        }
    }

    /// Answers a debugger outside the browser about an app that is held.
    fn answer(&mut self, store: &mut StoreContextMut<'_, State>, question: Question) -> Answer {
        let frames = Self::frames(store, MAX_DEPTH);
        let bytes = |value: Val| match value {
            Val::I32(value) => value.to_le_bytes().to_vec(),
            Val::I64(value) => value.to_le_bytes().to_vec(),
            Val::F32(bits) => bits.to_le_bytes().to_vec(),
            Val::F64(bits) => bits.to_le_bytes().to_vec(),
            Val::V128(value) => value.as_u128().to_le_bytes().to_vec(),
            // A reference is nothing a debugger can follow.
            _ => 0u32.to_le_bytes().to_vec(),
        };
        let part = |all: &[u8], start: u32, length: u32| {
            let start = (start as usize).min(all.len());
            let end = start.saturating_add((length as usize).min(MAX_ANSWER));
            Answer::Bytes(all[start..end.min(all.len())].to_vec())
        };
        // Whoever asks is outside the browser, and may ask for anything:
        // each thing asked for is checked to be there first.
        let frame = |index: u32| frames.get(index as usize);
        let answer = match question {
            Question::Modules => {
                let sizes = self.modules(store).iter().map(|loaded| {
                    loaded
                        .module
                        .debug_bytecode()
                        .map_or(0, |code| code.len() as u32)
                });
                Some(Answer::Modules(sizes.collect()))
            }
            Question::Stack => {
                let mut stack = Vec::new();
                for (depth, frame) in frames.iter().enumerate() {
                    let Some((module, pc)) = self.at(store, frame) else {
                        break;
                    };
                    // A call waiting on another takes up again after it.
                    let pc = pc.saturating_add(u32::from(depth > 0));
                    stack.push((module as u32, pc));
                }
                Some(Answer::Stack(stack))
            }
            Question::Local { frame: at, index } => frame(at)
                .filter(|frame| frame.num_locals(&*store).is_ok_and(|count| index < count))
                .and_then(|frame| frame.local(&*store, index).ok())
                .map(|value| Answer::Bytes(bytes(value))),
            Question::Operand { frame: at, index } => frame(at)
                .filter(|frame| frame.num_stacks(&*store).is_ok_and(|count| index < count))
                .and_then(|frame| frame.stack(&*store, index).ok())
                .map(|value| Answer::Bytes(bytes(value))),
            Question::Global { frame: at, index } => frame(at)
                .and_then(|frame| frame.instance(&*store).ok())
                .and_then(|instance| instance.debug_global(&*store, index))
                .map(|global| Answer::Bytes(bytes(global.get(&mut *store)))),
            Question::Memory { address, length } => frames
                .first()
                .and_then(|frame| frame.instance(&*store).ok())
                .and_then(|instance| instance.debug_memory(&*store, 0))
                .map(|memory| part(memory.data(&*store), address, length)),
            Question::Code {
                module,
                offset,
                length,
            } => self
                .modules(store)
                .get(module as usize)
                .and_then(|loaded| loaded.module.debug_bytecode())
                .map(|code| part(code, offset, length)),
        };
        answer.unwrap_or(Answer::No)
    }

    fn tell_breakpoints(&self, store: &StoreContextMut<'_, State>) {
        let list = self
            .breakpoints
            .iter()
            .map(|(set, _)| set.clone())
            .collect();
        store.data().host.update(AppUpdate::Breakpoints(list));
    }

    /// Does what has been asked of an app that is going on: breakpoints
    /// come and go, and it can be told to pause.
    fn hear(&mut self, store: &mut StoreContextMut<'_, State>) {
        while let Ok(command) = self.commands.try_recv() {
            match command {
                DebugCommand::Break(asked) => {
                    self.add(store, asked);
                    self.tell_breakpoints(store);
                }
                DebugCommand::Unbreak(asked) => {
                    self.remove(store, &asked);
                    self.tell_breakpoints(store);
                }
                DebugCommand::Pause => {
                    self.leave_landing(store);
                    self.going = Going::ToPause;
                    Self::single_step(store, true);
                }
                DebugCommand::BreakAt { module, pc, on } => {
                    self.break_at(store, (module as usize, pc), on);
                }
                // It is not held, so there is nothing to say of it.
                DebugCommand::Ask(_) => {
                    store.data().host.update(AppUpdate::Answered(Answer::No));
                }
                // For an app that is held, which this one is not.
                DebugCommand::Continue | DebugCommand::Step(_) | DebugCommand::Memory { .. } => {}
            }
        }
    }

    fn leave_landing(&mut self, store: &mut StoreContextMut<'_, State>) {
        if let Some(landing) = self.landing.take() {
            self.patch(store, landing, false);
        }
    }

    /// The calls the app is in, innermost first, as far as is looked.
    fn frames(store: &mut StoreContextMut<'_, State>, at_most: usize) -> Vec<FrameHandle> {
        let mut handles: Vec<FrameHandle> = Vec::new();
        let mut next = store.debug_exit_frames().next();
        while let Some(handle) = next {
            next = handle.parent(&*store).ok().flatten();
            handles.push(handle);
            if handles.len() >= at_most {
                break;
            }
        }
        handles
    }

    /// Which module a call is in and where in it.
    fn at(
        &mut self,
        store: &mut StoreContextMut<'_, State>,
        frame: &FrameHandle,
    ) -> Option<(usize, u32)> {
        let (_, pc) = frame.wasm_function_index_and_pc(&*store).ok().flatten()?;
        let module = frame.module(&*store).ok().flatten()?.clone();
        let index = self
            .modules(store)
            .iter()
            .position(|loaded| Module::same(&loaded.module, &module))?;
        Some((index, pc.raw()))
    }

    fn place(&mut self, store: &mut StoreContextMut<'_, State>, frames: &[FrameHandle]) -> Place {
        let at = frames.first().and_then(|frame| self.at(store, frame));
        let line = at.and_then(|(module, pc)| {
            let line = self.modules(store).get(module)?.symbols.line_at(pc)?;
            Some((module, line))
        });
        Place {
            depth: frames.len(),
            line,
        }
    }

    /// Has the app run until the call that `frame` is making returns.
    fn run_to_return_of(
        &mut self,
        store: &mut StoreContextMut<'_, State>,
        frame: &FrameHandle,
    ) -> bool {
        // The frame is at its call; the next instruction is where the
        // call comes back to, and a breakpoint lands on the next one.
        let Some((module, pc)) = self.at(store, frame) else {
            return false;
        };
        let landing = (module, pc.saturating_add(1));
        self.patch(store, landing, true);
        self.landing = Some(landing);
        Self::single_step(store, false);
        true
    }

    /// At an instruction: whether to hold the app here, and why.
    fn arrived(&mut self, store: &mut StoreContextMut<'_, State>) -> Option<String> {
        let frames = Self::frames(store, MAX_DEPTH);
        let here = frames.first().and_then(|frame| self.at(store, frame));
        let broken = here.and_then(|here| {
            let named = self
                .breakpoints
                .iter()
                .find(|(_, places)| places.contains(&here));
            match named {
                Some((set, _)) => Some(format!("At the breakpoint on {}.", set.asked)),
                None => self
                    .outside
                    .contains(&here)
                    .then(|| "At a breakpoint set from outside the browser.".to_owned()),
            }
        });
        let depth = frames.len();
        let reason = match self.going {
            Going::Free => broken,
            Going::ToPause => Some("Paused.".to_owned()),
            Going::One => Some("Stepped.".to_owned()),
            Going::Into(from) => {
                let now = self.place(store, &frames);
                // Code that says no line is passed through, unless none
                // of the app's code says any.
                let lines = self
                    .modules(store)
                    .iter()
                    .any(|loaded| loaded.symbols.has_lines());
                let moved = match (now.line, lines) {
                    (_, false) => true,
                    (None, true) => false,
                    (Some(_), true) => now != from,
                };
                moved.then(|| "Stepped.".to_owned()).or(broken)
            }
            Going::Over(from) if depth > from.depth => {
                // Into a call: let it run, and take up again after it.
                let caller = &frames[depth - from.depth];
                if self.run_to_return_of(store, caller) {
                    self.going = Going::OverCall(from);
                }
                broken
            }
            Going::Over(from) => {
                let now = self.place(store, &frames);
                let moved = depth < from.depth || (now.line.is_some() && now.line != from.line);
                moved.then(|| "Stepped.".to_owned()).or(broken)
            }
            Going::OverCall(from) if broken.is_none() && depth <= from.depth => {
                // Back from the call (deeper, and it is the same code
                // being run again by something the call called).
                self.leave_landing(store);
                self.going = Going::Over(from);
                Self::single_step(store, true);
                let now = self.place(store, &frames);
                let moved = depth < from.depth || (now.line.is_some() && now.line != from.line);
                moved.then(|| "Stepped.".to_owned())
            }
            Going::OverCall(_) => broken,
            Going::Out(from) if depth < from => Some("Stepped out.".to_owned()),
            Going::Out(_) => broken,
        };
        if reason.is_some() {
            self.leave_landing(store);
            self.going = Going::Free;
            Self::single_step(store, false);
        }
        reason
    }

    /// Passes on where the app is and waits, answering what is asked
    /// about it, until it is told to go on or nobody is left to tell it.
    /// After a fault there is nowhere to go on to but its end.
    fn pause(&mut self, store: &mut StoreContextMut<'_, State>, reason: String, fault: bool) {
        let (mut pause, memory) = look(store, reason);
        pause.fault = fault;
        store.data().host.update(AppUpdate::Paused(Box::new(pause)));
        let mut step = None;
        while let Ok(command) = self.commands.recv() {
            match command {
                DebugCommand::Continue => break,
                DebugCommand::Step(kind) if !fault => {
                    step = Some(kind);
                    break;
                }
                DebugCommand::Step(_) | DebugCommand::Pause => {}
                DebugCommand::Break(asked) => {
                    self.add(store, asked);
                    self.tell_breakpoints(store);
                }
                DebugCommand::Unbreak(asked) => {
                    self.remove(store, &asked);
                    self.tell_breakpoints(store);
                }
                DebugCommand::Memory { address } => {
                    let bytes = memory
                        .map(|memory| read(memory.data(&*store), address))
                        .unwrap_or_default();
                    let part = MemoryPart { address, bytes };
                    store.data().host.update(AppUpdate::Memory(part));
                }
                DebugCommand::BreakAt { module, pc, on } => {
                    self.break_at(store, (module as usize, pc), on);
                }
                DebugCommand::Ask(question) => {
                    let answer = self.answer(store, question);
                    store.data().host.update(AppUpdate::Answered(answer));
                }
            }
        }
        if let Some(kind) = step {
            let frames = Self::frames(store, MAX_DEPTH);
            let from = self.place(store, &frames);
            match kind {
                StepKind::Into => {
                    self.going = Going::Into(from);
                    Self::single_step(store, true);
                }
                StepKind::Over => {
                    self.going = Going::Over(from);
                    Self::single_step(store, true);
                }
                StepKind::Instruction => {
                    self.going = Going::One;
                    Self::single_step(store, true);
                }
                // Out of the outermost call is the end of what the app
                // was called for: it just goes on.
                StepKind::Out => {
                    if let Some(caller) = frames.get(1)
                        && self.run_to_return_of(store, caller)
                    {
                        self.going = Going::Out(from.depth);
                    }
                }
            }
        }
        store.data().host.update(AppUpdate::Resumed);
    }
}

impl Debugger {
    pub fn new(commands: Receiver<DebugCommand>) -> Self {
        let inner = Inner {
            commands,
            modules: None,
            breakpoints: Vec::new(),
            outside: Vec::new(),
            going: Going::Free,
            landing: None,
            gave_up: false,
        };
        Self {
            inner: Arc::new(Mutex::new(inner)),
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does what has been asked of the app while it was not being held:
    /// before each call into it, and when it is nudged while idle.
    pub fn hear(&self, store: &mut StoreContextMut<'_, State>) {
        let mut inner = self.inner();
        inner.gave_up = false;
        inner.hear(store);
    }

    /// A call into the app has ended. A step that was waiting for a
    /// function to return has nothing left to wait for.
    pub fn call_ended(&self, store: &mut StoreContextMut<'_, State>) {
        let mut inner = self.inner();
        if matches!(inner.going, Going::OverCall(_) | Going::Out(_)) {
            inner.leave_landing(store);
            inner.going = Going::Free;
        }
    }
}

impl DebugHandler for Debugger {
    type Data = State;

    fn handle(
        &self,
        mut store: StoreContextMut<'_, State>,
        event: DebugEvent<'_>,
    ) -> impl Future<Output = ()> + Send {
        // All of it happens here, on the app's own thread, which is what
        // holds the app still. Nothing is left for the future to do.
        let mut inner = self.inner();
        let store = &mut store;
        match event {
            DebugEvent::Trap(Trap::Interrupt) if inner.gave_up => {}
            DebugEvent::Trap(Trap::OutOfFuel | Trap::Interrupt) => {
                inner.pause(store, GAVE_UP.to_owned(), true);
            }
            DebugEvent::Trap(trap) => inner.pause(store, format!("It crashed: {trap}."), true),
            DebugEvent::HostcallError(error) => {
                inner.pause(store, format!("It was refused: {error:#}."), true);
            }
            DebugEvent::Breakpoint => {
                if let Some(reason) = inner.arrived(store) {
                    inner.pause(store, reason, false);
                }
            }
            // The clock ticked while the app ran: a moment to hear what
            // it has been told, and to count how long it has been at it.
            DebugEvent::EpochYield => {
                inner.hear(store);
                let state = store.data_mut();
                state.debug_ticks += 1;
                if state.debug_ticks >= crate::runtime::TICKS_PER_CALL && !inner.gave_up {
                    inner.gave_up = true;
                    inner.pause(store, GAVE_UP.to_owned(), true);
                }
            }
            _ => {}
        }
        std::future::ready(())
    }
}

/// The `MEMORY_SHOWN` bytes of `memory` from `address`, or as many as
/// there are.
fn read(memory: &[u8], address: u64) -> Vec<u8> {
    let Ok(start) = usize::try_from(address) else {
        return Vec::new();
    };
    let end = start.saturating_add(MEMORY_SHOWN).min(memory.len());
    memory.get(start..end).unwrap_or_default().to_vec()
}

/// What can be seen of an app that has been stopped, and the memory of
/// the module its innermost call is in.
fn look(
    store: &mut StoreContextMut<'_, State>,
    reason: String,
) -> (Pause, Option<wasmtime::Memory>) {
    let mut pause = Pause {
        reason,
        ..Pause::default()
    };
    // The calls, innermost first.
    let handles = Inner::frames(store, MAX_FRAMES);
    // Their names come from the same walk done for a crash's stack. The
    // two agree frame for frame unless a function was compiled into its
    // caller, and then the names are left out, not guessed.
    let trace = WasmBacktrace::force_capture(&*store);
    let named = trace.frames().len() == handles.len() || handles.len() >= MAX_FRAMES;
    for (depth, handle) in handles.iter().enumerate() {
        let names = trace.frames().get(depth).filter(|_| named).map(frame_names);
        let (function, place) = names.unwrap_or_else(|| {
            let at = handle.wasm_function_index_and_pc(&*store).ok().flatten();
            let function = match at {
                Some((function, _)) => format!("function {}", function.as_u32()),
                None => "a function".to_owned(),
            };
            (function, None)
        });
        let values = |count: wasmtime::Result<u32>, get: &dyn Fn(u32) -> wasmtime::Result<Val>| {
            let count = count.unwrap_or(0).min(MAX_VALUES as u32);
            (0..count)
                .map(|index| get(index).map_or_else(|_| "?".to_owned(), |value| written(&value)))
                .collect::<Vec<String>>()
        };
        pause.frames.push(Frame {
            function,
            place,
            locals: values(handle.num_locals(&*store), &|index| {
                handle.local(&*store, index)
            }),
            stack: values(handle.num_stacks(&*store), &|index| {
                handle.stack(&*store, index)
            }),
        });
    }
    // The globals and memory of the module the innermost call is in.
    let Some(instance) = handles
        .first()
        .and_then(|handle| handle.instance(&*store).ok())
    else {
        return (pause, None);
    };
    let mut first = None;
    for index in 0..MAX_VALUES as u32 {
        let Some(global) = instance.debug_global(&*store, index) else {
            break;
        };
        let value = global.get(&mut *store);
        first = first.or(Some(value));
        pause.globals.push(written(&value));
    }
    let memory = instance.debug_memory(&*store, 0);
    if let Some(memory) = memory {
        let bytes = memory.data(&*store);
        pause.memory_size = bytes.len() as u64;
        // Languages compiled to WebAssembly keep a stack of their own in
        // memory and its top in the first global: that is where a
        // function's own variables are.
        if let Some(Val::I32(top)) = first {
            let address = u64::from(top as u32);
            let bytes = read(bytes, address);
            if !bytes.is_empty() {
                pause.memory = Some(MemoryPart { address, bytes });
            }
        }
    }
    (pause, memory)
}

/// A WebAssembly value with its type: `i32 42 (0x2a)`.
fn written(value: &Val) -> String {
    match value {
        Val::I32(value) => format!("i32 {value} ({:#x})", *value as u32),
        Val::I64(value) => format!("i64 {value} ({:#x})", *value as u64),
        Val::F32(bits) => format!("f32 {}", f32::from_bits(*bits)),
        Val::F64(bits) => format!("f64 {}", f64::from_bits(*bits)),
        Val::V128(value) => format!("v128 {:#x}", value.as_u128()),
        _ => "a reference".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_written_with_their_types() {
        assert_eq!(written(&Val::I32(42)), "i32 42 (0x2a)");
        assert_eq!(written(&Val::I32(-1)), "i32 -1 (0xffffffff)");
        assert_eq!(written(&Val::I64(7)), "i64 7 (0x7)");
        assert_eq!(written(&Val::F64(1.5f64.to_bits())), "f64 1.5");
    }

    #[test]
    fn memory_is_read_in_parts_and_never_past_its_end() {
        let memory: Vec<u8> = (0..=255).cycle().take(1000).collect();
        assert_eq!(read(&memory, 0).len(), MEMORY_SHOWN);
        assert_eq!(read(&memory, 990), memory[990..]);
        assert_eq!(read(&memory, 1000), [0u8; 0]);
        assert_eq!(read(&memory, u64::MAX), [0u8; 0]);
    }
}
