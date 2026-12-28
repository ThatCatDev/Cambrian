//! Write apps for the browser's app platform in Rust.
//!
//! An app is a view: a type that holds state and describes its interface in
//! [`Render::render`]. The description is rebuilt after a handler calls
//! [`Context::notify`], compared with the previous one, and only the
//! differences are sent to the browser.
//!
//! ```ignore
//! use browser_ui::prelude::*;
//!
//! struct Counter {
//!     count: i32,
//! }
//!
//! impl Render for Counter {
//!     fn render(&mut self) -> Element<Self> {
//!         div()
//!             .flex_col()
//!             .gap(12.0)
//!             .child(text(format!("Count: {}", self.count)))
//!             .child(
//!                 div()
//!                     .role(Role::Button)
//!                     .bg(rgb(0x2f6fb5))
//!                     .hover(|style| style.bg(rgb(0x3b82d0)))
//!                     .on_click(|this: &mut Self, cx| {
//!                         this.count += 1;
//!                         cx.notify();
//!                     })
//!                     .child(text("Add one")),
//!             )
//!     }
//! }
//!
//! browser_ui::app!(Counter, |_url| Counter { count: 0 });
//! ```
//!
//! Children are matched to the previous description by position, so a list
//! that changes in the middle re-sends what follows the change.

mod element;
mod reconcile;

#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        world: "app",
        path: "../../wit",
        additional_derives: [PartialEq],
        pub_export_macro: true,
        export_macro_name: "export_app",
    });
}

pub use bindings::browser::ui::types::{
    Align, Color, Cursor, Direction, Edges, Event, EventKind, InteractionState, Justify, Length,
    NodeKind, Role, Semantics, StyleProp, TextAlign,
};
pub use element::{
    Element, Style, Styled, auto, div, fraction, rgb, rgba, scroll, text, text_input,
};
pub use reconcile::{Context, Render};

pub mod prelude {
    pub use crate::{
        Context, Element, Render, Role, Styled, auto, div, fraction, rgb, rgba, scroll, text,
        text_input,
    };
}

use std::any::Any;
use std::cell::RefCell;

use bindings::browser::ui::tree;
use reconcile::{Runtime, Sink};

/// Declares the app: the view type and how to make one from the URL the app
/// was loaded from. Use once, in the crate that builds the component.
#[macro_export]
macro_rules! app {
    ($view:ty, $new:expr) => {
        struct __BrowserUiApp;

        impl $crate::bindings::Guest for __BrowserUiApp {
            fn init(url: String) {
                let new: fn(String) -> $view = $new;
                $crate::__start(new(url));
            }

            fn on_event(id: u32, event: $crate::Event) {
                $crate::__on_event::<$view>(id, event);
            }
        }

        $crate::bindings::export_app!(__BrowserUiApp with_types_in $crate::bindings);
    };
}

thread_local! {
    /// The running app: a `Runtime<V, Browser>` for the app's view type `V`.
    static RUNTIME: RefCell<Option<Box<dyn Any>>> = const { RefCell::new(None) };
}

#[doc(hidden)]
pub fn __start<V: Render>(view: V) {
    let mut runtime = Runtime::new(view, Browser);
    runtime.render();
    RUNTIME.with(|slot| *slot.borrow_mut() = Some(Box::new(runtime)));
}

#[doc(hidden)]
pub fn __on_event<V: Render>(id: u32, event: Event) {
    RUNTIME.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(runtime) = slot
            .as_mut()
            .and_then(|any| any.downcast_mut::<Runtime<V, Browser>>())
        {
            runtime.dispatch(id, event);
        }
    });
}

/// Sends changes to the browser.
struct Browser;

impl Sink for Browser {
    fn create_node(&mut self, id: u32, kind: NodeKind) {
        tree::create_node(id, kind);
    }

    fn set_text(&mut self, id: u32, text: &str) {
        tree::set_text(id, text);
    }

    fn set_style(&mut self, id: u32, style: &[StyleProp]) {
        tree::set_style(id, style);
    }

    fn set_state_style(&mut self, id: u32, state: InteractionState, style: &[StyleProp]) {
        tree::set_state_style(id, state, style);
    }

    fn set_semantics(&mut self, id: u32, semantics: &Semantics) {
        tree::set_semantics(id, semantics);
    }

    fn append_child(&mut self, parent: u32, child: u32) {
        tree::append_child(parent, child);
    }

    fn insert_before(&mut self, parent: u32, child: u32, before: u32) {
        tree::insert_before(parent, child, before);
    }

    fn remove(&mut self, id: u32) {
        tree::remove(id);
    }

    fn listen(&mut self, id: u32, kind: EventKind) {
        tree::listen(id, kind);
    }

    fn unlisten(&mut self, id: u32, kind: EventKind) {
        tree::unlisten(id, kind);
    }

    fn commit(&mut self) {
        tree::commit();
    }
}
