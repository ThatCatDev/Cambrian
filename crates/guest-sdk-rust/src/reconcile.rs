//! Turning descriptions into changes: keeps what is on screen, compares each
//! new description with it, and emits only what differs.

use crate::element::{ClickHandler, Element, TextHandler};
use crate::{Event, EventKind, InteractionState, NodeKind, Semantics, StyleProp};

/// A view: state that can describe its interface.
pub trait Render: Sized + 'static {
    /// Describes the interface for the view's current state.
    fn render(&mut self) -> Element<Self>;
}

/// Passed to event handlers.
#[derive(Default)]
pub struct Context {
    notified: bool,
}

impl Context {
    /// Says the view changed, so its interface is described again once the
    /// handler returns.
    pub fn notify(&mut self) {
        self.notified = true;
    }
}

/// Where changes go: the browser, or a recorder in tests.
pub(crate) trait Sink {
    fn create_node(&mut self, id: u32, kind: NodeKind);
    fn set_text(&mut self, id: u32, text: &str);
    fn set_style(&mut self, id: u32, style: &[StyleProp]);
    fn set_state_style(&mut self, id: u32, state: InteractionState, style: &[StyleProp]);
    fn set_semantics(&mut self, id: u32, semantics: &Semantics);
    fn append_child(&mut self, parent: u32, child: u32);
    fn insert_before(&mut self, parent: u32, child: u32, before: u32);
    fn remove(&mut self, id: u32);
    fn listen(&mut self, id: u32, kind: EventKind);
    fn unlisten(&mut self, id: u32, kind: EventKind);
    fn commit(&mut self);
}

const ROOT: u32 = 0;

/// A node the browser has, with the description it was last given.
struct Mounted<V> {
    id: u32,
    kind: NodeKind,
    text: String,
    style: Vec<StyleProp>,
    hover: Vec<StyleProp>,
    active: Vec<StyleProp>,
    focus: Vec<StyleProp>,
    semantics: Option<Semantics>,
    on_click: Option<ClickHandler<V>>,
    on_text_changed: Option<TextHandler<V>>,
    children: Vec<Mounted<V>>,
}

pub(crate) struct Runtime<V, S> {
    view: V,
    /// What is inside the root node: the view's element, once rendered.
    mounted: Vec<Mounted<V>>,
    ids: Ids<S>,
}

/// Hands out node numbers and carries the sink the changes are written to.
struct Ids<S> {
    sink: S,
    next: u32,
    free: Vec<u32>,
}

impl<S: Sink> Ids<S> {
    fn allocate(&mut self) -> u32 {
        self.free.pop().unwrap_or_else(|| {
            self.next += 1;
            self.next
        })
    }

    /// Removes a node from the browser's tree and takes back its numbers.
    fn remove<V>(&mut self, node: Mounted<V>) {
        self.sink.remove(node.id);
        let mut freed = vec![node];
        while let Some(node) = freed.pop() {
            self.free.push(node.id);
            freed.extend(node.children);
        }
    }

    fn create<V>(&mut self, element: Element<V>) -> Mounted<V> {
        let id = self.allocate();
        self.sink.create_node(id, element.kind);
        if !element.text.is_empty() {
            self.sink.set_text(id, &element.text);
        }
        if !element.style.is_empty() {
            self.sink.set_style(id, &element.style);
        }
        for (state, style) in [
            (InteractionState::Hover, &element.hover),
            (InteractionState::Active, &element.active),
            (InteractionState::Focus, &element.focus),
        ] {
            if !style.is_empty() {
                self.sink.set_state_style(id, state, style);
            }
        }
        if let Some(semantics) = &element.semantics {
            self.sink.set_semantics(id, semantics);
        }
        if element.on_click.is_some() {
            self.sink.listen(id, EventKind::Click);
        }
        if element.on_text_changed.is_some() {
            self.sink.listen(id, EventKind::TextChanged);
        }
        let children = element
            .children
            .into_iter()
            .map(|child| {
                let child = self.create(child);
                self.sink.append_child(id, child.id);
                child
            })
            .collect();
        Mounted {
            id,
            kind: element.kind,
            text: element.text,
            style: element.style,
            hover: element.hover,
            active: element.active,
            focus: element.focus,
            semantics: element.semantics,
            on_click: element.on_click,
            on_text_changed: element.on_text_changed,
            children,
        }
    }

    /// Brings a node in line with a new description of the same kind.
    fn patch<V>(&mut self, node: &mut Mounted<V>, element: Element<V>) {
        let id = node.id;
        if node.text != element.text {
            self.sink.set_text(id, &element.text);
            node.text = element.text;
        }
        if node.style != element.style {
            self.sink.set_style(id, &element.style);
            node.style = element.style;
        }
        for (state, old, new) in [
            (InteractionState::Hover, &mut node.hover, element.hover),
            (InteractionState::Active, &mut node.active, element.active),
            (InteractionState::Focus, &mut node.focus, element.focus),
        ] {
            if *old != new {
                self.sink.set_state_style(id, state, &new);
                *old = new;
            }
        }
        if node.semantics != element.semantics {
            // A description that drops its semantics goes back to the default.
            let none = Semantics {
                role: crate::Role::None,
                label: None,
            };
            self.sink
                .set_semantics(id, element.semantics.as_ref().unwrap_or(&none));
            node.semantics = element.semantics;
        }
        for (kind, was, is) in [
            (
                EventKind::Click,
                node.on_click.is_some(),
                element.on_click.is_some(),
            ),
            (
                EventKind::TextChanged,
                node.on_text_changed.is_some(),
                element.on_text_changed.is_some(),
            ),
        ] {
            match (was, is) {
                (false, true) => self.sink.listen(id, kind),
                (true, false) => self.sink.unlisten(id, kind),
                _ => {}
            }
        }
        node.on_click = element.on_click;
        node.on_text_changed = element.on_text_changed;
        self.reconcile(id, &mut node.children, element.children);
    }

    /// Brings a node's children in line with new descriptions, matching them
    /// by position.
    fn reconcile<V>(&mut self, parent: u32, old: &mut Vec<Mounted<V>>, new: Vec<Element<V>>) {
        let new_len = new.len();
        for (index, element) in new.into_iter().enumerate() {
            match old.get_mut(index) {
                Some(node) if node.kind == element.kind => self.patch(node, element),
                Some(node) => {
                    let replacement = self.create(element);
                    self.sink.insert_before(parent, replacement.id, node.id);
                    let replaced = std::mem::replace(node, replacement);
                    self.remove(replaced);
                }
                None => {
                    let node = self.create(element);
                    self.sink.append_child(parent, node.id);
                    old.push(node);
                }
            }
        }
        for node in old.drain(new_len..) {
            self.remove(node);
        }
    }
}

impl<V: Render, S: Sink> Runtime<V, S> {
    pub(crate) fn new(view: V, sink: S) -> Self {
        Self {
            view,
            mounted: Vec::new(),
            ids: Ids {
                sink,
                next: ROOT,
                free: Vec::new(),
            },
        }
    }

    /// Describes the view again and sends what changed.
    pub(crate) fn render(&mut self) {
        let element = self.view.render();
        self.ids.reconcile(ROOT, &mut self.mounted, vec![element]);
        self.ids.sink.commit();
    }

    /// Runs the handler for an event from the browser.
    pub(crate) fn dispatch(&mut self, id: u32, event: Event) {
        let Some(node) = find(&mut self.mounted, id) else {
            return;
        };
        let mut cx = Context::default();
        match event {
            Event::Click => {
                if let Some(handler) = node.on_click.clone() {
                    handler(&mut self.view, &mut cx);
                }
            }
            Event::TextChanged(text) => {
                // The browser already shows the new text. Recording it means
                // a view that keeps the old value puts the old text back.
                node.text.clone_from(&text);
                if let Some(handler) = node.on_text_changed.clone() {
                    handler(&mut self.view, &text, &mut cx);
                }
                // Described again even without a notify, for the same reason.
                cx.notified = true;
            }
        }
        if cx.notified {
            self.render();
        }
    }
}

fn find<V>(nodes: &mut [Mounted<V>], id: u32) -> Option<&mut Mounted<V>> {
    for node in nodes {
        if node.id == id {
            return Some(node);
        }
        if let Some(found) = find(&mut node.children, id) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelude::*;

    /// Records changes as text, one per line, and clears on read.
    #[derive(Default)]
    struct Recorder(Vec<String>);

    impl Sink for Recorder {
        fn create_node(&mut self, id: u32, kind: NodeKind) {
            self.0.push(format!("create {id} {kind:?}"));
        }
        fn set_text(&mut self, id: u32, text: &str) {
            self.0.push(format!("text {id} {text:?}"));
        }
        fn set_style(&mut self, id: u32, style: &[StyleProp]) {
            self.0.push(format!("style {id} {style:?}"));
        }
        fn set_state_style(&mut self, id: u32, state: InteractionState, style: &[StyleProp]) {
            self.0.push(format!("state-style {id} {state:?} {style:?}"));
        }
        fn set_semantics(&mut self, id: u32, semantics: &Semantics) {
            self.0.push(format!(
                "semantics {id} {:?} {:?}",
                semantics.role, semantics.label
            ));
        }
        fn append_child(&mut self, parent: u32, child: u32) {
            self.0.push(format!("append {parent} {child}"));
        }
        fn insert_before(&mut self, parent: u32, child: u32, before: u32) {
            self.0
                .push(format!("insert {parent} {child} before {before}"));
        }
        fn remove(&mut self, id: u32) {
            self.0.push(format!("remove {id}"));
        }
        fn listen(&mut self, id: u32, kind: EventKind) {
            self.0.push(format!("listen {id} {kind:?}"));
        }
        fn unlisten(&mut self, id: u32, kind: EventKind) {
            self.0.push(format!("unlisten {id} {kind:?}"));
        }
        fn commit(&mut self) {
            self.0.push("commit".into());
        }
    }

    fn changes<V: Render>(runtime: &mut Runtime<V, Recorder>) -> Vec<String> {
        std::mem::take(&mut runtime.ids.sink.0)
    }

    struct Counter {
        count: i32,
    }

    impl Render for Counter {
        fn render(&mut self) -> Element<Self> {
            div()
                .flex_col()
                .child(text(format!("Count: {}", self.count)))
                .child(
                    div()
                        .role(Role::Button)
                        .label("Add one")
                        .hover(|style| style.bg(rgb(0x112233)))
                        .on_click(|this: &mut Self, cx| {
                            this.count += 1;
                            cx.notify();
                        })
                        .child(text("+")),
                )
                .child(div().on_click(|this: &mut Self, _| this.count = 100))
        }
    }

    #[test]
    fn first_render_creates_everything_and_commits_once() {
        let mut runtime = Runtime::new(Counter { count: 0 }, Recorder::default());
        runtime.render();
        assert_eq!(
            changes(&mut runtime),
            [
                "create 1 NodeKind::Box",
                "style 1 [StyleProp::Direction(Direction::Column)]",
                "create 2 NodeKind::Text",
                "text 2 \"Count: 0\"",
                "append 1 2",
                "create 3 NodeKind::Box",
                "state-style 3 InteractionState::Hover [StyleProp::Background(Color { r: 17, g: 34, b: 51, a: 255 })]",
                "semantics 3 Role::Button Some(\"Add one\")",
                "listen 3 EventKind::Click",
                "create 4 NodeKind::Text",
                "text 4 \"+\"",
                "append 3 4",
                "append 1 3",
                "create 5 NodeKind::Box",
                "listen 5 EventKind::Click",
                "append 1 5",
                "append 0 1",
                "commit",
            ]
        );
    }

    #[test]
    fn a_click_sends_only_what_changed() {
        let mut runtime = Runtime::new(Counter { count: 0 }, Recorder::default());
        runtime.render();
        changes(&mut runtime);

        runtime.dispatch(3, Event::Click);
        assert_eq!(runtime.view.count, 1);
        assert_eq!(changes(&mut runtime), ["text 2 \"Count: 1\"", "commit"]);
    }

    #[test]
    fn a_handler_that_does_not_notify_sends_nothing() {
        let mut runtime = Runtime::new(Counter { count: 0 }, Recorder::default());
        runtime.render();
        changes(&mut runtime);

        runtime.dispatch(5, Event::Click);
        assert_eq!(runtime.view.count, 100);
        assert_eq!(changes(&mut runtime), [] as [&str; 0]);
        // Events for nodes that are gone or never existed are ignored.
        runtime.dispatch(99, Event::Click);
        assert_eq!(changes(&mut runtime), [] as [&str; 0]);
    }

    /// Shows a list whose length and first item's kind depend on the state.
    struct List {
        items: usize,
        boxed_first: bool,
        clickable: bool,
    }

    impl Render for List {
        fn render(&mut self) -> Element<Self> {
            let first = if self.boxed_first {
                div().child(text("in a box"))
            } else {
                text("first")
            };
            let rest = (1..self.items).map(|index| text(format!("item {index}")));
            let list = div().child(first).children(rest);
            if self.clickable {
                list.on_click(|_, _| {})
            } else {
                list
            }
        }
    }

    #[test]
    fn children_are_added_removed_and_replaced_in_place() {
        let view = List {
            items: 2,
            boxed_first: false,
            clickable: true,
        };
        let mut runtime = Runtime::new(view, Recorder::default());
        runtime.render();
        changes(&mut runtime);

        // Growing appends; nothing existing is touched.
        runtime.view.items = 3;
        runtime.render();
        assert_eq!(
            changes(&mut runtime),
            [
                "create 4 NodeKind::Text",
                "text 4 \"item 2\"",
                "append 1 4",
                "commit"
            ]
        );

        // A child of a different kind replaces the old one where it stood,
        // and the old one's number is free to be used again.
        runtime.view.boxed_first = true;
        runtime.render();
        assert_eq!(
            changes(&mut runtime),
            [
                "create 5 NodeKind::Box",
                "create 6 NodeKind::Text",
                "text 6 \"in a box\"",
                "append 5 6",
                "insert 1 5 before 2",
                "remove 2",
                "commit"
            ]
        );

        // Shrinking removes from the end; a dropped handler stops listening.
        runtime.view.items = 1;
        runtime.view.clickable = false;
        runtime.render();
        assert_eq!(
            changes(&mut runtime),
            [
                "unlisten 1 EventKind::Click",
                "remove 3",
                "remove 4",
                "commit"
            ]
        );

        runtime.view.items = 2;
        runtime.render();
        let reused = changes(&mut runtime);
        assert!(
            [
                "create 2 NodeKind::Text",
                "create 3 NodeKind::Text",
                "create 4 NodeKind::Text"
            ]
            .contains(&&*reused[0]),
            "{reused:?}"
        );
    }

    struct Form {
        name: String,
        /// Refuses edits that would make the name longer than this.
        max: usize,
    }

    impl Render for Form {
        fn render(&mut self) -> Element<Self> {
            text_input(self.name.clone()).on_text_changed(|this: &mut Self, text, _| {
                if text.len() <= this.max {
                    this.name = text.to_owned();
                }
            })
        }
    }

    #[test]
    fn a_text_input_follows_the_view_and_refused_edits_are_put_back() {
        let mut runtime = Runtime::new(
            Form {
                name: "ab".into(),
                max: 3,
            },
            Recorder::default(),
        );
        runtime.render();
        changes(&mut runtime);

        // Accepted: the browser already shows it, so nothing is sent back.
        runtime.dispatch(1, Event::TextChanged("abc".into()));
        assert_eq!(runtime.view.name, "abc");
        assert_eq!(changes(&mut runtime), ["commit"]);

        // Refused: the browser is told to show the view's value again.
        runtime.dispatch(1, Event::TextChanged("abcd".into()));
        assert_eq!(runtime.view.name, "abc");
        assert_eq!(changes(&mut runtime), ["text 1 \"abc\"", "commit"]);
    }
}
