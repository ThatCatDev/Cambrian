//! The host side of the app platform: runs an app's WebAssembly component and
//! holds the UI tree the app describes.
//!
//! An app runs on its own thread ([`start`]). It cannot touch anything but
//! the interface in `wit/ui.wit`, plus random numbers. Standard output and
//! the environment exist but are empty, because language runtimes touch them
//! as they start; every other import, the rest of WASI included, stops the
//! app when called. Its changes arrive as batches of
//! [`Mutation`]s, one batch per commit, to be applied to a [`Tree`].

mod runtime;
mod tree;

pub use runtime::{AppHandle, AppUpdate, start};
pub use tree::{Mutation, Node, NodeId, ROOT, Tree, TreeError};

/// The types of `wit/ui.wit`.
pub use runtime::bindings::browser::ui::types::{
    Align, Color, Cursor, Direction, Edges, Event, EventKind, InteractionState, Justify, Length,
    NodeKind, Role, Semantics, StyleProp, TextAlign,
};
