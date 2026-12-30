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
    Config, DebugEvent, DebugHandler, Engine, FrameHandle, StoreContextMut, Trap, Val,
    WasmBacktrace,
};

use crate::runtime::{State, TICK, frame_names};
use crate::{AppUpdate, DebugCommand, Frame, MemoryPart, Pause};

/// The most calls of a paused app that are passed on.
const MAX_FRAMES: usize = 64;
/// The most variables, values and globals passed on for each.
const MAX_VALUES: usize = 64;
/// How much memory is passed on at a time.
pub const MEMORY_SHOWN: usize = 256;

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

/// Holds an app where it went wrong until it is told to go on.
#[derive(Clone)]
pub(crate) struct Debugger {
    /// What the app is told while it is paused.
    commands: Arc<Mutex<Receiver<DebugCommand>>>,
}

impl Debugger {
    pub fn new(commands: Receiver<DebugCommand>) -> Self {
        Self {
            commands: Arc::new(Mutex::new(commands)),
        }
    }

    /// Passes on where the app is and waits, answering what is asked
    /// about it, until it is told to go on or nobody is left to tell it.
    fn pause(&self, store: &mut StoreContextMut<'_, State>, reason: String) {
        let commands = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
        // What was said to it before it paused was not about this.
        while commands.try_recv().is_ok() {}
        let (pause, memory) = look(store, reason);
        store.data().host.update(AppUpdate::Paused(Box::new(pause)));
        while let Ok(command) = commands.recv() {
            match command {
                DebugCommand::Continue => break,
                DebugCommand::Memory { address } => {
                    let bytes = memory
                        .map(|memory| read(memory.data(&*store), address))
                        .unwrap_or_default();
                    let part = MemoryPart { address, bytes };
                    store.data().host.update(AppUpdate::Memory(part));
                }
            }
        }
        store.data().host.update(AppUpdate::Resumed);
    }
}

impl DebugHandler for Debugger {
    type Data = State;

    fn handle(
        &self,
        mut store: StoreContextMut<'_, State>,
        event: DebugEvent<'_>,
    ) -> impl Future<Output = ()> + Send {
        let reason = match event {
            DebugEvent::Trap(Trap::OutOfFuel | Trap::Interrupt) => {
                Some("It stopped responding. This is where it was.".to_owned())
            }
            DebugEvent::Trap(trap) => Some(format!("It crashed: {trap}.")),
            DebugEvent::HostcallError(error) => Some(format!("It was refused: {error:#}.")),
            _ => None,
        };
        // All of it happens here, on the app's own thread, which is what
        // holds the app still. Nothing is left for the future to do.
        if let Some(reason) = reason {
            self.pause(&mut store, reason);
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
    let mut handles: Vec<FrameHandle> = Vec::new();
    let mut next = store.debug_exit_frames().next();
    while let Some(handle) = next {
        next = handle.parent(&*store).ok().flatten();
        handles.push(handle);
        if handles.len() >= MAX_FRAMES {
            break;
        }
    }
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
