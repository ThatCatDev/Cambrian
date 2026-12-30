//! Compiled code, kept between visits.
//!
//! An app arrives as WebAssembly and is compiled to machine code before it
//! runs, which takes far longer than anything else about starting it. The
//! compiled code can be kept and used again for the same app.
//!
//! There are two compilers. A large app with no kept code is compiled by
//! the quick one, so that it starts soon, and by the thorough one meanwhile,
//! on another thread; only the thorough one's code is kept. The quick one's
//! code runs two to four times slower, so a small app, which the thorough
//! one is done with soon enough, is not put through it.
//!
//! The app process cannot keep anything: it has no files. It gives what it
//! compiles to the browser ([`on_compiled`]), and the browser hands it back
//! before the same app is next started ([`offer`]).
//!
//! Compiled code is machine code and is run as it stands: nothing can check
//! it the way WebAssembly is checked. The browser keeps each origin's
//! compiled code apart and only ever hands it to that origin's process, so
//! what a process is given was made by a process of its own origin.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use sha2::{Digest, Sha256};
use wasmtime::Engine;
use wasmtime::component::Component;

/// Names an app by what it is, byte for byte.
pub type Key = [u8; 32];

/// How much compiled code for one app is worth keeping.
pub const MAX_SIZE: usize = 64 << 20;

/// How many apps' compiled code is held waiting for the apps to start.
const MAX_WAITING: usize = 16;

/// The size from which an app is started on quickly compiled code. Below
/// it the thorough compiler takes about a tenth of a second or less (it
/// gets through some 2.5 KiB of an app a millisecond), which is not worth
/// running slower for.
pub const QUICK_FROM: usize = 256 << 10;

static QUICK_FROM_NOW: AtomicUsize = AtomicUsize::new(QUICK_FROM);

/// Changes the size from which apps are started on quickly compiled code:
/// none to always use it, `usize::MAX` never to.
pub fn start_quickly_from(size: usize) {
    QUICK_FROM_NOW.store(size, Ordering::Relaxed);
}

pub fn key(app: &[u8]) -> Key {
    Sha256::digest(app).into()
}

type Sink = Box<dyn Fn(Key, Vec<u8>) + Send + Sync>;

static WAITING: Mutex<Vec<(Key, Vec<u8>)>> = Mutex::new(Vec::new());
static COMPILED: OnceLock<Sink> = OnceLock::new();

/// Holds compiled code for the app named `key`, to be used when that app is
/// next started in this process.
pub fn offer(key: Key, code: Vec<u8>) {
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    waiting.retain(|(waiting, _)| *waiting != key);
    if waiting.len() >= MAX_WAITING {
        waiting.remove(0);
    }
    waiting.push((key, code));
}

/// Says where newly compiled code goes. Only the first call counts.
pub fn on_compiled(keep: impl Fn(Key, Vec<u8>) + Send + Sync + 'static) {
    let _ = COMPILED.set(Box::new(keep));
}

/// The two compilers an app can be made ready with.
pub(crate) struct Compilers {
    /// Compiles in a fraction of the time, to code that runs slower. An
    /// app seen for the first time starts on this.
    pub fast: Engine,
    /// Takes its time over code that runs fast. Its code is what is kept.
    pub best: Engine,
}

/// How an app's code came to be ready to run.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Compiled {
    /// Kept from an earlier visit, and not compiled at all.
    Kept,
    /// By the thorough compiler, whose code runs fast.
    #[default]
    Thoroughly,
    /// By the quick compiler, whose code runs two to four times slower;
    /// the thorough one's is made meanwhile for the next visit.
    Quickly,
    /// To be debugged, which runs slower still and is never kept.
    ForDebugging,
}

/// The app's component, the engine it runs on, and how it was made.
///
/// With compiled code offered for it, that is used. Otherwise a small app
/// is compiled thoroughly, and a large one the quick way so that it can
/// start, with the better code made on another thread. Either way the
/// better code is passed on to be kept: a large app runs on the quick code
/// this once, and on the better code every time after.
pub(crate) fn component(
    compilers: &'static Compilers,
    app: &[u8],
) -> wasmtime::Result<(&'static Engine, Component, Compiled)> {
    let key = key(app);
    let offered = {
        let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        let place = waiting.iter().position(|(waiting, _)| *waiting == key);
        place.map(|place| waiting.remove(place).1)
    };
    if let Some(code) = offered {
        // SAFETY: Compiled code is trusted as far as its origin's own
        // process is: the browser hands a process only what a process of
        // the same origin compiled (see the module's notes). Code from
        // another build of the compiler is refused, not run.
        if let Ok(component) = unsafe { Component::deserialize(&compilers.best, &code) } {
            return Ok((&compilers.best, component, Compiled::Kept));
        }
    }
    let thoroughly = || {
        let component = Component::from_binary(&compilers.best, app)?;
        keep(key, &component);
        Ok((&compilers.best, component, Compiled::Thoroughly))
    };
    if app.len() < QUICK_FROM_NOW.load(Ordering::Relaxed) {
        return thoroughly();
    }
    let Ok(quick) = Component::from_binary(&compilers.fast, app) else {
        // What the quick compiler cannot take, the other may; and if the
        // app is not an app at all, its error is the one worth showing.
        return thoroughly();
    };
    if COMPILED.get().is_some() {
        let app = app.to_vec();
        let better = move || {
            match Component::from_binary(&compilers.best, &app) {
                Ok(component) => keep(key, &component),
                // Nothing to keep, said so that nobody waits for it.
                Err(_) => nothing_to_keep(key),
            }
        };
        // Without the thread nothing is kept, and the next visit compiles again.
        drop(
            std::thread::Builder::new()
                .name("app-compile".into())
                .spawn(better),
        );
    }
    Ok((&compilers.fast, quick, Compiled::Quickly))
}

/// Passes the better compiler's code for an app on to be kept.
fn keep(key: Key, component: &Component) {
    match component.serialize() {
        Ok(code) if code.len() <= MAX_SIZE => {
            if let Some(keep) = COMPILED.get() {
                keep(key, code);
            }
        }
        _ => nothing_to_keep(key),
    }
}

/// Says that no code is coming for an app: no code at all stands for that.
fn nothing_to_keep(key: Key) {
    if let Some(keep) = COMPILED.get() {
        keep(key, Vec::new());
    }
}
