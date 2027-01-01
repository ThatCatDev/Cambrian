//! Cambrian's document reader, built as WebAssembly for other browsers.
//!
//! This is not a second reader. The files that read a document in the
//! browser (`crates/platform-host/src/document` and `tree.rs`) are compiled
//! here as they are, so that a page means the same thing in both places.
//! What differs is what is done with the result: the browser lays the tree
//! out and draws it, and here each batch of changes is handed to the script
//! beside this (`cambrian.js`) as JSON, which makes HTML elements of it.
//!
//! The types come from `wit/ui.wit`, as the browser's do.
#![allow(dead_code, unused_imports, clippy::all)]

mod bindings {
    wit_bindgen::generate!({
        world: "app",
        path: "../wit",
        additional_derives: [PartialEq, serde::Serialize, serde::Deserialize],
    });
}

pub use bindings::browser::ui::http::{Method, Request, Response};
pub use bindings::browser::ui::types::{
    Align, Animation, Color, Cursor, Direction, DrawCommand, Edges, Event, EventKind, FilledPath,
    InteractionState, Justify, Keyframe, Length, NodeKind, PathSegment, Point, Rectangle, Role,
    Semantics, Size, StrokedPath, StyleProp, TextAlign, TextLine,
};
pub use tree::{Mutation, NodeId, ROOT, Tree};

#[path = "../../crates/platform-host/src/document/mod.rs"]
pub mod document;
/// What a document carries of its app's start. Only read past here: apps
/// are not started by this module. The shape is the browser's
/// (`crates/platform-host/src/replay.rs`), so that a stream that holds one
/// is still read.
pub mod replay {
    use serde::{Deserialize, Serialize};

    use crate::{Request, Response};

    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    pub struct Recording {
        pub random: Vec<u8>,
        pub clock: Vec<u64>,
        pub answers: Vec<(Request, Result<Response, String>)>,
    }

    impl Recording {
        pub fn check(&self) -> Result<(), String> {
            Ok(())
        }

        pub fn is_empty(&self) -> bool {
            self.random.is_empty() && self.clock.is_empty() && self.answers.is_empty()
        }
    }
}
#[path = "../../crates/platform-host/src/tree.rs"]
mod tree;

use std::cell::RefCell;

use document::{Format, Reader};

thread_local! {
    /// The document being read. One instance of this module reads one.
    static READER: RefCell<Option<Reader>> = const { RefCell::new(None) };
    /// What the last call answered, for the script to read.
    static ANSWER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Room for the script to write `length` bytes into.
#[unsafe(no_mangle)]
pub extern "C" fn cambrian_alloc(length: usize) -> *mut u8 {
    let mut room = Vec::<u8>::with_capacity(length.max(1));
    let pointer = room.as_mut_ptr();
    std::mem::forget(room);
    pointer
}

/// Where the last answer is, and how long it is. It is JSON.
#[unsafe(no_mangle)]
pub extern "C" fn cambrian_answer() -> *const u8 {
    ANSWER.with(|answer| answer.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn cambrian_answer_length() -> usize {
    ANSWER.with(|answer| answer.borrow().len())
}

/// Begins a document: 0 for markup, 1 for a stream of changes.
#[unsafe(no_mangle)]
pub extern "C" fn cambrian_begin(format: u32) {
    let format = match format {
        0 => Format::Text,
        _ => Format::Stream,
    };
    READER.with(|reader| *reader.borrow_mut() = Some(Reader::new(format)));
}

/// Reads the next piece of the document, which the script wrote at
/// `pointer`. The answer is what the page is now told.
///
/// # Safety
/// `pointer` must be what `cambrian_alloc(length)` gave, written in full.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cambrian_feed(pointer: *mut u8, length: usize) {
    let bytes = unsafe { Vec::from_raw_parts(pointer, length, length.max(1)) };
    answer_with(|reader| reader.feed(&bytes));
}

/// The document has ended.
#[unsafe(no_mangle)]
pub extern "C" fn cambrian_end() {
    answer_with(Reader::end);
}

/// What a node is called in what is posted to the document's server, if
/// the server is told of such events on it. `kind` is 0 for a click and 1
/// for typing. The answer is that name as JSON, or `null`.
#[unsafe(no_mangle)]
pub extern "C" fn cambrian_told(node: u32, kind: u32) {
    let kind = match kind {
        0 => EventKind::Click,
        _ => EventKind::TextChanged,
    };
    let told = READER.with(|reader| {
        let reader = reader.borrow();
        reader.as_ref().and_then(|reader| reader.told(node, kind))
    });
    // `told` is already written as it goes into what is posted.
    set_answer(told.unwrap_or_else(|| "null".into()).into_bytes());
}

fn set_answer(bytes: Vec<u8>) {
    ANSWER.with(|answer| *answer.borrow_mut() = bytes);
}

/// Runs one step of reading and answers with its changes, and with what
/// the document has said about itself so far.
fn answer_with(step: impl FnOnce(&mut Reader) -> Result<Vec<Vec<Mutation>>, String>) {
    let answer = READER.with(|reader| {
        let mut reader = reader.borrow_mut();
        let Some(reader) = reader.as_mut() else {
            return serde_json::json!({ "error": "no document was begun" });
        };
        match step(reader) {
            Ok(batches) => serde_json::json!({
                "batches": batches,
                "events": reader.events(),
                "live": reader.live(),
                "app": reader.app().map(|app| app.url.clone()),
                "islands": reader
                    .islands()
                    .iter()
                    .map(|island| (island.node, island.url.clone()))
                    .collect::<Vec<_>>(),
                "fields": reader.fields(),
            }),
            Err(error) => serde_json::json!({ "error": error }),
        }
    });
    set_answer(serde_json::to_vec(&answer).unwrap_or_default());
}
