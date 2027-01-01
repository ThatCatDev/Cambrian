//! Things made to go wrong on purpose, from the developer tools, to see
//! what an app or a live page does about them.
//!
//! They are kept for an origin, by the browser, and apply to whatever of
//! that origin runs until they are taken off or the browser closes. None
//! of them gives an app anything it could not meet anyway: a request that
//! fails, a store that is full, a server that goes quiet.

use std::sync::{Arc, Mutex};

pub use platform_core::tools::faults::{Action, Faults, MAX_DELAY, MAX_RULES, Rule};

/// One origin's faults, as the browser and the tools share them.
pub type Shared = Arc<Mutex<Faults>>;

/// What an origin's store holds, for the tools to show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoreSnapshot {
    /// Every key and its value, in the keys' order.
    pub values: Vec<(String, Vec<u8>)>,
    /// Bytes used, counting keys and values, and how many may be.
    pub used: usize,
    pub quota: usize,
    /// How many apps' compiled code is kept for the origin, and its size.
    pub code_files: usize,
    pub code_bytes: u64,
}

/// What the tools can have done to an origin.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolAction {
    /// Sets a value in the store.
    Set(String, Vec<u8>),
    Remove(String),
    /// Removes everything in the store.
    Clear,
    /// Removes the compiled code kept for the origin.
    ClearCode,
    /// The faults were changed, and are to be applied.
    FaultsChanged,
    /// A live page's connection is dropped, as if the network had.
    DropStream,
    /// A live page's server is not heard for this long.
    StallStream(std::time::Duration),
}

/// How the process a page's code runs in is held, and what it is doing.
#[derive(Debug, Clone, PartialEq)]
pub struct Confinement {
    pub process_id: u32,
    /// Whether the operating system confines the process, or `None`
    /// where it cannot be asked.
    pub sandboxed: Option<bool>,
    /// How many apps and documents of the origin the process holds.
    pub pages: usize,
    /// How many of their requests wait for an answer, and how many may.
    pub requests_waiting: usize,
    pub requests_allowed: usize,
}

/// What the browser gives the tools to work on a page's origin with.
pub struct OriginTools {
    /// The origin, as the browser recorded it.
    pub origin: String,
    /// Asks how the origin's process is held, now.
    pub confinement: Box<dyn Fn() -> Confinement>,
    pub faults: Shared,
    /// Reads the store as it is.
    pub store: Box<dyn Fn() -> StoreSnapshot>,
    /// Does something, or says why it could not.
    pub act: Box<dyn Fn(ToolAction) -> Result<(), String>>,
}
