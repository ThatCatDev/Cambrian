//! Compiled code, kept between visits.
//!
//! An app arrives as WebAssembly and is compiled to machine code before it
//! runs, which takes far longer than anything else about starting it. The
//! compiled code can be kept and used again for the same app.
//!
//! The app process cannot keep anything: it has no files. It gives what it
//! compiles to the browser ([`on_compiled`]), and the browser hands it back
//! before the same app is next started ([`offer`]).
//!
//! Compiled code is machine code and is run as it stands: nothing can check
//! it the way WebAssembly is checked. The browser keeps each origin's
//! compiled code apart and only ever hands it to that origin's process, so
//! what a process is given was made by a process of its own origin.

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

/// The app's component: from compiled code offered for it, or compiled now
/// and passed on to be kept.
pub(crate) fn component(engine: &Engine, app: &[u8]) -> wasmtime::Result<Component> {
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
        if let Ok(component) = unsafe { Component::deserialize(engine, &code) } {
            return Ok(component);
        }
    }
    let component = Component::from_binary(engine, app)?;
    if let Some(keep) = COMPILED.get()
        && let Ok(code) = component.serialize()
        && code.len() <= MAX_SIZE
    {
        keep(key, code);
    }
    Ok(component)
}
