//! Cambrian's core, built as WebAssembly for other browsers.
//!
//! This is not a second implementation. `platform-core` is the crate the
//! browser itself reads documents and holds the tree with, compiled here as
//! it is, so that a page means the same thing in both places. What differs
//! is what is done with the result: the browser lays the tree out and draws
//! it, and here each batch of changes is handed to the script beside this
//! (`cambrian.js`) as JSON, which makes HTML elements of it.

use std::cell::RefCell;
use std::time::Duration;

use platform_core::document::markup::style_text;
use platform_core::document::{Format, Reader};
use platform_core::tools::as_batch;
use platform_core::tools::console::{Entry, MAX_ENTRIES, kind_name, role_name, shorten};
use platform_core::tools::history::History;
use platform_core::{EventKind, Mutation, NodeId, ROOT, Tree, Voice};
use serde_json::{Value, json};

/// One page: its document as far as it has been read, the tree that has
/// been built of it, and what the tools keep about it.
struct Page {
    reader: Reader,
    tree: Tree,
    history: History,
    console: Vec<Entry>,
    commits: u64,
    /// Whether the document itself has all arrived: what comes after is
    /// what its server sends to change it.
    arrived: bool,
}

thread_local! {
    /// The page being shown. One instance of this module shows one.
    static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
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

/// Begins a page: 0 for markup, 1 for a stream of changes.
#[unsafe(no_mangle)]
pub extern "C" fn cambrian_begin(format: u32) {
    let format = match format {
        0 => Format::Text,
        _ => Format::Stream,
    };
    let page = Page {
        reader: Reader::new(format),
        tree: Tree::new(),
        history: History::new(),
        console: Vec::new(),
        commits: 0,
        arrived: false,
    };
    PAGE.with(|slot| *slot.borrow_mut() = Some(page));
}

/// Reads the next piece of the document, which the script wrote at
/// `pointer`, `now` milliseconds into the page's life. The answer is what
/// the page is now told.
///
/// # Safety
/// `pointer` must be what `cambrian_alloc(length)` gave, written in full.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cambrian_feed(pointer: *mut u8, length: usize, now: f64) {
    let bytes = unsafe { Vec::from_raw_parts(pointer, length, length.max(1)) };
    answer_with(now, |reader| reader.feed(&bytes));
}

/// The document has ended.
#[unsafe(no_mangle)]
pub extern "C" fn cambrian_end(now: f64) {
    answer_with(now, Reader::end);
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
    let told = with_page(|page| {
        let listens = page.tree.listens(node, kind);
        page.reader.told(node, kind).filter(|_| listens)
    });
    // `told` is already written as it goes into what is posted.
    set_answer(told.flatten().unwrap_or_else(|| "null".into()).into_bytes());
}

/// The script posted an event to the page's server: the words of it, which
/// it wrote at `pointer`, go in the console.
///
/// # Safety
/// As for [`cambrian_feed`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cambrian_posted(pointer: *mut u8, length: usize, now: f64) {
    let bytes = unsafe { Vec::from_raw_parts(pointer, length, length.max(1)) };
    let words = String::from_utf8_lossy(&bytes).into_owned();
    with_page(|page| page.say(Entry::said(Voice::Posted, &shorten(&words)), now));
}

/// What the tools ask. The answer is JSON.
///
/// - 0: the tree, every node in the page's order
/// - 1: one node, `about`, with its style as a document writes it
/// - 2: the console's lines
/// - 3: the page's history, oldest first
/// - 4: the changes that build the page as it stood after commit `about`
#[unsafe(no_mangle)]
pub extern "C" fn cambrian_ask(what: u32, about: u32) {
    let answer = with_page(|page| match what {
        0 => page.tree_listed(),
        1 => page.node_told(about),
        2 => page.console_listed(),
        3 => page.history_listed(),
        _ => page
            .history
            .tree_at(u64::from(about))
            .map_or(Value::Null, |tree| json!(as_batch(&tree))),
    });
    set_answer(serde_json::to_vec(&answer.unwrap_or(Value::Null)).unwrap_or_default());
}

fn set_answer(bytes: Vec<u8>) {
    ANSWER.with(|answer| *answer.borrow_mut() = bytes);
}

fn with_page<T>(ask: impl FnOnce(&mut Page) -> T) -> Option<T> {
    PAGE.with(|page| page.borrow_mut().as_mut().map(ask))
}

fn since(now: f64) -> Duration {
    Duration::from_secs_f64((now / 1000.0).max(0.0))
}

/// Runs one step of reading and answers with its changes, and with what
/// the document has said about itself so far.
fn answer_with(now: f64, step: impl FnOnce(&mut Reader) -> Result<Vec<Vec<Mutation>>, String>) {
    let answer = with_page(|page| {
        let read = step(&mut page.reader).and_then(|batches| page.commit(batches, now));
        match read {
            Ok(batches) => json!({
                "batches": batches,
                "events": page.reader.events(),
                "live": page.reader.live(),
                "app": page.reader.app().map(|app| app.url.clone()),
                "islands": page
                    .reader
                    .islands()
                    .iter()
                    .map(|island| (island.node, island.url.clone()))
                    .collect::<Vec<_>>(),
                "fields": page.reader.fields(),
            }),
            Err(error) => {
                let said = format!("This document cannot be shown: {error}");
                page.say(Entry::stopped(&said), now);
                json!({ "error": error })
            }
        }
    });
    let answer = answer.unwrap_or_else(|| json!({ "error": "no document was begun" }));
    set_answer(serde_json::to_vec(&answer).unwrap_or_default());
}

impl Page {
    /// Applies what the document said to the tree, which checks it as the
    /// browser's does, and keeps it for the tools. Only what the tree took
    /// is passed on to be drawn.
    fn commit(
        &mut self,
        batches: Vec<Vec<Mutation>>,
        now: f64,
    ) -> Result<Vec<Vec<Mutation>>, String> {
        for line in self.reader.take_changes() {
            self.say(Entry::said(Voice::Change, &line), now);
        }
        for batch in &batches {
            self.tree
                .apply(batch.clone())
                .map_err(|error| error.to_string())?;
            self.commits += 1;
            let cause = match self.arrived {
                false => "the document arriving",
                true => "what its server sent",
            };
            self.history
                .push(self.commits, since(now), cause, batch, false);
            self.say(Entry::commit(self.commits, batch), now);
        }
        // A page that goes on arriving has sent its first page once it
        // says where its events go.
        if self.reader.events().is_some() && self.commits > 0 {
            self.arrived = true;
        }
        Ok(batches)
    }

    /// Adds a line to the console, folding it into the one before if it
    /// says the same.
    fn say(&mut self, mut entry: Entry, now: f64) {
        entry.at = since(now);
        match self.console.last_mut() {
            Some(last) if last.kind == entry.kind && last.text == entry.text => last.times += 1,
            _ => {
                if self.console.len() >= MAX_ENTRIES {
                    self.console.remove(0);
                }
                self.console.push(entry);
            }
        }
    }

    fn tree_listed(&self) -> Value {
        let mut rows = Vec::new();
        let mut waiting: Vec<(NodeId, usize)> = vec![(ROOT, 0)];
        while let Some((id, depth)) = waiting.pop() {
            let Some(node) = self.tree.node(id) else {
                continue;
            };
            if id != ROOT {
                let semantics = node.semantics.as_ref();
                rows.push(json!({
                    "id": id,
                    "depth": depth - 1,
                    "kind": kind_name(node.kind),
                    "text": shorten(&node.text),
                    "role": semantics.and_then(|semantics| role_name(semantics.role)),
                    "label": semantics.and_then(|semantics| semantics.label.clone()),
                    "link": node.link,
                }));
            }
            for child in node.children.iter().rev() {
                waiting.push((*child, depth + 1));
            }
        }
        json!(rows)
    }

    fn node_told(&self, id: NodeId) -> Value {
        let Some(node) = self.tree.node(id) else {
            return Value::Null;
        };
        let written = |style: &[platform_core::StyleProp]| -> Vec<String> {
            style
                .iter()
                .map(|prop| {
                    let (name, value) = style_text(prop);
                    format!("{name}={value}")
                })
                .collect()
        };
        let listens: Vec<&str> = [
            (node.listens_click, "click"),
            (node.listens_text_changed, "text-changed"),
            (node.listens_resized, "resized"),
            (node.listens_pointer, "pointer"),
        ]
        .into_iter()
        .filter_map(|(listens, name)| listens.then_some(name))
        .collect();
        let semantics = node.semantics.as_ref();
        let changes: Vec<Value> = self
            .history
            .changes_to(id)
            .into_iter()
            .map(|change| json!({ "number": change.number, "cause": change.cause, "what": change.what }))
            .collect();
        json!({
            "id": id,
            "kind": kind_name(node.kind),
            "text": node.text,
            "role": semantics.and_then(|semantics| role_name(semantics.role)),
            "label": semantics.and_then(|semantics| semantics.label.clone()),
            "link": node.link,
            "style": written(&node.style),
            "hover": written(&node.hover_style),
            "active": written(&node.active_style),
            "focus": written(&node.focus_style),
            "listens": listens,
            "drawing": node.drawing.len(),
            "children": node.children.len(),
            "changes": changes,
        })
    }

    fn console_listed(&self) -> Value {
        let lines: Vec<Value> = self
            .console
            .iter()
            .map(|entry| {
                json!({
                    "at": entry.at.as_secs_f64(),
                    "kind": entry.kind.name(),
                    "problem": entry.kind.is_problem(),
                    "text": entry.text,
                    "times": entry.times,
                })
            })
            .collect();
        json!(lines)
    }

    fn history_listed(&self) -> Value {
        let moments: Vec<Value> = self
            .history
            .moments()
            .map(|moment| {
                json!({
                    "number": moment.number,
                    "at": moment.at.as_secs_f64(),
                    "cause": moment.cause,
                    "summary": moment.summary,
                })
            })
            .collect();
        json!(moments)
    }
}
