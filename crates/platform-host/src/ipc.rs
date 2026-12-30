//! What the browser and an app process say to each other.
//!
//! Messages are framed as in `engine-ipc`: a header and a payload. The
//! browser treats everything an app process sends as untrusted.

use serde::{Deserialize, Serialize};

pub use engine_ipc::{read_message, write_message};

use crate::document::Format;
use crate::{AppUpdate, Event, NodeId, Request, Response};

/// Identifies one running app within its process. The browser chooses these.
pub type InstanceId = u64;

/// What the bytes given to [`ToApp::Start`] are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Program {
    /// A WebAssembly component, to run. All of it comes with the start.
    App,
    /// The same, to be debugged: compiled so that it can be held where it
    /// goes wrong and looked into ([`crate::start_debugging`]).
    AppDebugged,
    /// A document ([`crate::document`]), to read. Nothing in it runs. It
    /// comes in pieces, as it is downloaded: the first with the start, the
    /// rest as [`ToApp::More`], until [`ToApp::End`].
    Document(Format),
}

/// Browser to app process.
#[derive(Debug, Serialize, Deserialize)]
pub enum ToApp {
    /// The origin's store as it stands, sent once before any app starts.
    /// The payload is an encoded [`crate::storage::Storage`].
    Storage,
    /// Starts an app or shows a document loaded from `url`. The payload is
    /// the component, or the first piece of the document.
    Start {
        instance: InstanceId,
        url: String,
        program: Program,
    },
    /// The app about to be started as `instance` is given a clock and
    /// random numbers that are the same every time
    /// ([`crate::Starting::repeatable`]).
    Repeatable { instance: InstanceId },
    /// The next piece of a document. The payload is the piece.
    More { instance: InstanceId },
    /// A document has ended. `complete` is false if it stopped arriving
    /// before the server had sent all of it.
    End {
        instance: InstanceId,
        complete: bool,
    },
    /// The answer to [`FromApp::WantsApp`]. With `found`, the payload is the
    /// component; without, it is text saying why there is none.
    Attach { instance: InstanceId, found: bool },
    /// An event for an app, as it asked to hear.
    Event {
        instance: InstanceId,
        node: NodeId,
        event: Event,
    },
    /// The answer to a request an app made. The payload is an encoded
    /// `Result<Response, String>`.
    Response { instance: InstanceId, id: u32 },
    /// Everything an app was told the last time it ran, sent before the
    /// app, which is then started by being told it all again
    /// ([`crate::start_from_session`]). The payload is the session as a
    /// file ([`crate::replay::Session::to_file`]).
    Session { instance: InstanceId },
    /// Asks an app for everything it has been told
    /// ([`crate::AppUpdate::Session`]).
    TellSession { instance: InstanceId },
    /// Something for an app that is being debugged and is paused.
    Debug {
        instance: InstanceId,
        command: crate::DebugCommand,
    },
    /// The developer tools changed the origin's store: the process's copy
    /// is to follow. With a `key`, the payload is its new value, or it is
    /// taken out if `set` is false; with none, everything is taken out.
    StorageEdit { key: Option<String>, set: bool },
    /// The developer tools have the store refuse whatever is written to
    /// it as if it were full, or no longer.
    StorageFull { full: bool },
    /// Starts or stops profiling an app ([`crate::AppHandle::profile`]).
    /// Sent before an app is started, it is profiled from its start.
    Profile { instance: InstanceId, on: bool },
    /// The app's page is gone; stop the app.
    Close { instance: InstanceId },
    /// Compiled code for the app named `key`, kept from an earlier visit,
    /// sent before that app. The payload is the code.
    Code { key: crate::code::Key },
    /// The answer to [`FromApp::WantsIsland`] for the same `url`. With
    /// `found`, the payload is the component; without, it is text saying
    /// why there is none.
    AttachIsland {
        instance: InstanceId,
        url: String,
        found: bool,
    },
}

/// App process to browser.
#[derive(Debug, Serialize, Deserialize)]
pub enum FromApp {
    /// An app committed changes or stopped. The payload is an encoded
    /// [`AppUpdate`], which can be large.
    Update {
        instance: InstanceId,
    },
    /// A document names an app to take its page over, at `url` relative to
    /// the document. Answered with [`ToApp::Attach`].
    WantsApp {
        instance: InstanceId,
        url: String,
    },
    /// An app wants a request made. The payload is an encoded [`Request`].
    Fetch {
        instance: InstanceId,
        id: u32,
    },
    /// An app set a value in its origin's store. The payload is the value.
    StorageSet {
        key: String,
    },
    StorageRemove {
        key: String,
    },
    /// The process compiled the app named `key`. The payload is the
    /// compiled code, for the browser to keep and send back with
    /// [`ToApp::Code`] when the app is next wanted.
    Compiled {
        key: crate::code::Key,
    },
    /// A document gives part of its page to the app at `url`, relative to
    /// the document. Asked once for each address a document names, and
    /// answered with [`ToApp::AttachIsland`].
    WantsIsland {
        instance: InstanceId,
        url: String,
    },
}

pub fn encode_request(request: &Request) -> Vec<u8> {
    postcard::to_allocvec(request).unwrap_or_default()
}

pub fn decode_request(bytes: &[u8]) -> Option<Request> {
    postcard::from_bytes(bytes).ok()
}

pub fn encode_response(response: &Result<Response, String>) -> Vec<u8> {
    postcard::to_allocvec(response).unwrap_or_default()
}

pub fn decode_response(bytes: &[u8]) -> Option<Result<Response, String>> {
    postcard::from_bytes(bytes).ok()
}

pub fn encode_update(update: &AppUpdate) -> Vec<u8> {
    // Encoding these types to memory has no way to fail.
    postcard::to_allocvec(update).unwrap_or_default()
}

/// Decodes an update, or `None` if the bytes are not one.
pub fn decode_update(bytes: &[u8]) -> Option<AppUpdate> {
    postcard::from_bytes(bytes).ok()
}
