//! Draws an app's UI tree with GPUI and sends the app its events.
//!
//! [`AppView`] holds the tree. Each commit from the app is applied to it and
//! the view is drawn again; hover, pressed and focus styles, text editing and
//! accessibility are handled here without calling the app.

use std::collections::HashMap;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{
    AnyElement, Context, Div, FocusHandle, FontWeight, Hsla, KeyDownEvent, Rgba, SharedString,
    Stateful, Styled, Window, div, prelude::*, px, relative,
};
use platform_host::{
    Align, AppHandle, AppUpdate, Color, Cursor, Direction, Event, Justify, Length, Node, NodeId,
    NodeKind, ROOT, Role, StyleProp, TextAlign, Tree,
};

/// Nodes nested deeper than this are not drawn. GPUI lays out and paints by
/// recursion, so an app must not be able to choose how deep that goes.
const MAX_DRAWN_DEPTH: usize = 48;

/// Sends an event to the app.
type SendEvent = Box<dyn Fn(NodeId, Event)>;

pub struct AppView {
    tree: Tree,
    send_event: SendEvent,
    /// Why the app stopped, once it has. Its tree is no longer shown.
    stopped: Option<String>,
    /// Focus for each text input that has been drawn.
    input_focus: HashMap<NodeId, FocusHandle>,
}

impl AppView {
    /// Starts the component in `bytes`, loaded from `url`, and shows it.
    pub fn load(bytes: Vec<u8>, url: String, cx: &mut Context<Self>) -> Self {
        let (sender, updates) = unbounded();
        let app = platform_host::start(bytes, url, move |update| {
            let _ = sender.unbounded_send(update);
        });
        // The app runs for as long as this closure, and so the view, lives.
        Self::new(
            updates,
            Box::new(move |node, event| app_send(&app, node, event)),
            cx,
        )
    }

    /// Shows the app whose commits arrive on `updates`.
    pub fn new(
        mut updates: UnboundedReceiver<AppUpdate>,
        send_event: SendEvent,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.spawn(async move |this, cx| {
            while let Some(update) = updates.next().await {
                if this
                    .update(cx, |this, cx| this.handle_update(update, cx))
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        Self {
            tree: Tree::new(),
            send_event,
            stopped: None,
            input_focus: HashMap::new(),
        }
    }

    /// Why the app stopped, if it has.
    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    fn handle_update(&mut self, update: AppUpdate, cx: &mut Context<Self>) {
        if self.stopped.is_some() {
            return;
        }
        match update {
            AppUpdate::Commit(batch) => {
                if let Err(error) = self.tree.apply(batch) {
                    self.stop(format!("The app was stopped: {error}."));
                }
                self.input_focus
                    .retain(|id, _| self.tree.node(*id).is_some());
            }
            AppUpdate::Stopped(reason) => self.stop(reason),
        }
        cx.notify();
    }

    fn stop(&mut self, reason: String) {
        self.stopped = Some(reason);
        // Nothing more goes to the app, and what it drew is discarded.
        self.send_event = Box::new(|_, _| {});
        self.tree = Tree::new();
        self.input_focus.clear();
    }

    fn on_input_key(&mut self, id: NodeId, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(node) = self.tree.node(id) else {
            return;
        };
        let keystroke = &event.keystroke;
        let command = keystroke.modifiers.platform;
        let mut text = node.text.clone();
        match keystroke.key.as_str() {
            "backspace" if command => text.clear(),
            "backspace" => {
                text.pop();
            }
            "v" if command => {
                let pasted = cx.read_from_clipboard().and_then(|item| item.text());
                // A single-line field: line breaks in pasted text become spaces.
                text.extend(
                    pasted
                        .iter()
                        .flat_map(|text| text.chars())
                        .map(|character| {
                            if character.is_control() {
                                ' '
                            } else {
                                character
                            }
                        }),
                );
            }
            _ => match &keystroke.key_char {
                Some(typed) if !command && !keystroke.modifiers.control => {
                    text.extend(typed.chars().filter(|character| !character.is_control()));
                }
                // Not an edit; let shortcuts and navigation keys through.
                _ => return,
            },
        }
        cx.stop_propagation();
        if text == node.text {
            return;
        }
        let listens = node.listens_text_changed;
        if self.tree.set_input_text(id, text.clone()) {
            if listens {
                (self.send_event)(id, Event::TextChanged(text));
            }
            cx.notify();
        }
    }

    fn render_node(
        &mut self,
        id: NodeId,
        depth: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if depth > MAX_DRAWN_DEPTH {
            return None;
        }
        let node = self.tree.node(id)?;
        let kind = node.kind;
        let children = node.children.clone();

        let mut element = div().id(("node", id as usize)).flex();
        if id == ROOT {
            // The root fills the page; a single child set to fill it does too.
            element = element.size_full().flex_col();
        }
        element = styled(element, &node.style)
            .hover(|style| styled(style, &node.hover_style))
            .active(|style| styled(style, &node.active_style));
        element = described(element, node);
        if node.listens_click {
            element = element.on_click(cx.listener(move |this, _, _, _| {
                (this.send_event)(id, Event::Click);
            }));
        }

        let element = match kind {
            NodeKind::Box => element,
            NodeKind::Scroll => element.overflow_y_scroll(),
            NodeKind::Text => element.child(SharedString::from(node.text.clone())),
            NodeKind::TextInput => {
                let text = SharedString::from(node.text.clone());
                let focus_style = node.focus_style.clone();
                let focus = self
                    .input_focus
                    .entry(id)
                    .or_insert_with(|| cx.focus_handle())
                    .clone();
                let focused = focus.is_focused(window);
                element
                    .track_focus(&focus)
                    .focus(|style| styled(style, &focus_style))
                    .role(gpui::Role::TextInput)
                    .aria_value(text.clone())
                    .cursor_text()
                    .items_center()
                    .overflow_hidden()
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        this.on_input_key(id, event, cx);
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(focus) = this.input_focus.get(&id) {
                            window.focus(focus, cx);
                        }
                    }))
                    // An empty field keeps the height of a line of text.
                    .child(div().min_h(window.line_height()).child(text))
                    // A caret at the end of the text, where typing goes.
                    .when(focused, |input| {
                        input.child(div().w(px(1.0)).h(window.line_height()).bg(gpui::black()))
                    })
            }
        };

        let children: Vec<AnyElement> = children
            .into_iter()
            .filter_map(|child| self.render_node(child, depth + 1, window, cx))
            .collect();
        Some(element.children(children).into_any_element())
    }
}

fn app_send(app: &AppHandle, node: NodeId, event: Event) {
    app.send_event(node, event);
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // An app's page starts as black text on white, whatever the browser's own theme.
        let page = div()
            .size_full()
            .bg(gpui::white())
            .text_color(gpui::black());
        match &self.stopped {
            Some(reason) => page
                .flex()
                .items_center()
                .justify_center()
                .p_8()
                .child(SharedString::from(reason.clone())),
            None => page.children(self.render_node(ROOT, 0, window, cx)),
        }
    }
}

/// Says what a node is to assistive technology.
fn described(element: Stateful<Div>, node: &Node) -> Stateful<Div> {
    let Some(semantics) = &node.semantics else {
        return element;
    };
    let role = match semantics.role {
        Role::None => None,
        Role::Button => Some(gpui::Role::Button),
        Role::Heading => Some(gpui::Role::Heading),
        Role::Label => Some(gpui::Role::Label),
        Role::Link => Some(gpui::Role::Link),
        Role::List => Some(gpui::Role::List),
        Role::ListItem => Some(gpui::Role::ListItem),
        Role::Group => Some(gpui::Role::Group),
    };
    element
        .when_some(role, |element, role| element.role(role))
        .when_some(semantics.label.clone(), |element, label| {
            element.aria_label(label)
        })
}

fn color(color: Color) -> Hsla {
    Rgba {
        r: f32::from(color.r) / 255.0,
        g: f32::from(color.g) / 255.0,
        b: f32::from(color.b) / 255.0,
        a: f32::from(color.a) / 255.0,
    }
    .into()
}

/// A length that is never negative or not a number, whatever the app sent.
fn pixels(value: f32) -> gpui::Pixels {
    px(if value.is_finite() {
        value.clamp(0.0, 1_000_000.0)
    } else {
        0.0
    })
}

fn unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn length(length: Length) -> gpui::Length {
    match length {
        Length::Px(value) => pixels(value).into(),
        Length::Fraction(fraction) => relative(unit(fraction)).into(),
        Length::Auto => gpui::Length::Auto,
    }
}

/// Applies an app's style properties to an element or to a state's style.
fn styled<S: Styled>(mut target: S, props: &[StyleProp]) -> S {
    for prop in props {
        target = match *prop {
            StyleProp::Direction(Direction::Row) => target.flex_row(),
            StyleProp::Direction(Direction::Column) => target.flex_col(),
            StyleProp::Wrap(true) => target.flex_wrap(),
            StyleProp::Wrap(false) => target.flex_nowrap(),
            StyleProp::Justify(Justify::Start) => target.justify_start(),
            StyleProp::Justify(Justify::Center) => target.justify_center(),
            StyleProp::Justify(Justify::End) => target.justify_end(),
            StyleProp::Justify(Justify::SpaceBetween) => target.justify_between(),
            StyleProp::Justify(Justify::SpaceAround) => target.justify_around(),
            StyleProp::AlignItems(Align::Start) => target.items_start(),
            StyleProp::AlignItems(Align::Center) => target.items_center(),
            StyleProp::AlignItems(Align::End) => target.items_end(),
            StyleProp::AlignItems(Align::Stretch) => {
                target.style().align_items = Some(gpui::AlignItems::Stretch);
                target
            }
            StyleProp::Gap(gap) => target.gap(pixels(gap)),
            StyleProp::Grow(factor) => {
                target.style().flex_grow = Some(factor.clamp(0.0, 1000.0));
                target
            }
            StyleProp::Shrink(factor) => {
                target.style().flex_shrink = Some(factor.clamp(0.0, 1000.0));
                target
            }
            StyleProp::Width(width) => target.w(length(width)),
            StyleProp::Height(height) => target.h(length(height)),
            StyleProp::MinWidth(width) => target.min_w(length(width)),
            StyleProp::MinHeight(height) => target.min_h(length(height)),
            StyleProp::MaxWidth(width) => target.max_w(length(width)),
            StyleProp::MaxHeight(height) => target.max_h(length(height)),
            StyleProp::Padding(edges) => target
                .pt(pixels(edges.top))
                .pr(pixels(edges.right))
                .pb(pixels(edges.bottom))
                .pl(pixels(edges.left)),
            StyleProp::Margin(edges) => target
                .mt(pixels(edges.top))
                .mr(pixels(edges.right))
                .mb(pixels(edges.bottom))
                .ml(pixels(edges.left)),
            StyleProp::Background(background) => target.bg(color(background)),
            StyleProp::BorderWidth(width) => {
                let width = pixels(width);
                target
                    .border_t(width)
                    .border_r(width)
                    .border_b(width)
                    .border_l(width)
            }
            StyleProp::BorderColor(border) => target.border_color(color(border)),
            StyleProp::CornerRadius(radius) => target.rounded(pixels(radius)),
            StyleProp::Opacity(opacity) => target.opacity(unit(opacity)),
            StyleProp::Cursor(Cursor::Default) => target.cursor_default(),
            StyleProp::Cursor(Cursor::Pointer) => target.cursor_pointer(),
            StyleProp::Cursor(Cursor::Text) => target.cursor_text(),
            StyleProp::TextColor(text) => target.text_color(color(text)),
            StyleProp::TextSize(size) => target.text_size(pixels(size).max(px(1.0))),
            StyleProp::TextWeight(weight) => {
                target.font_weight(FontWeight(f32::from(weight.clamp(100, 900))))
            }
            StyleProp::TextAlign(TextAlign::Start) => target.text_left(),
            StyleProp::TextAlign(TextAlign::Center) => target.text_center(),
            StyleProp::TextAlign(TextAlign::End) => target.text_right(),
        };
    }
    target
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use futures::channel::mpsc::UnboundedSender;
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point};
    use platform_host::{EventKind, Mutation};

    use super::*;

    /// A window showing an app whose commits and events the test controls.
    struct Harness<'a> {
        view: Entity<AppView>,
        cx: &'a mut VisualTestContext,
        updates: UnboundedSender<AppUpdate>,
        events: Rc<RefCell<Vec<(NodeId, Event)>>>,
    }

    impl<'a> Harness<'a> {
        fn new(cx: &'a mut TestAppContext) -> Self {
            let (updates, receiver) = unbounded();
            let events = Rc::new(RefCell::new(Vec::new()));
            let record = events.clone();
            let (view, cx) = cx.add_window_view(|_, cx| {
                let send: SendEvent = Box::new(move |node, event| {
                    record.borrow_mut().push((node, event));
                });
                AppView::new(receiver, send, cx)
            });
            Self {
                view,
                cx,
                updates,
                events,
            }
        }

        fn commit(&mut self, batch: Vec<Mutation>) {
            self.updates
                .unbounded_send(AppUpdate::Commit(batch))
                .unwrap();
            self.cx.run_until_parked();
        }

        /// Events sent to the app since the last call.
        fn events(&mut self) -> Vec<(NodeId, Event)> {
            self.cx.run_until_parked();
            std::mem::take(&mut self.events.borrow_mut())
        }

        fn click_middle(&mut self) {
            self.cx
                .simulate_click(point(px(200.0), px(200.0)), Modifiers::default());
        }

        fn stopped(&mut self) -> Option<String> {
            self.view
                .read_with(self.cx, |view, _| view.stopped().map(str::to_owned))
        }

        fn text_of(&mut self, id: NodeId) -> String {
            self.view
                .read_with(self.cx, |view, _| view.tree.node(id).unwrap().text.clone())
        }
    }

    /// One node of `kind` filling the page.
    fn filling(kind: NodeKind) -> Vec<Mutation> {
        let fill = vec![
            StyleProp::Width(Length::Fraction(1.0)),
            StyleProp::Height(Length::Fraction(1.0)),
        ];
        vec![
            Mutation::CreateNode { id: 1, kind },
            Mutation::SetStyle { id: 1, style: fill },
            Mutation::AppendChild {
                parent: ROOT,
                child: 1,
            },
        ]
    }

    #[gpui::test]
    fn clicks_reach_the_app_only_for_nodes_that_listen(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        harness.commit(filling(NodeKind::Box));
        harness.click_middle();
        assert_eq!(harness.events(), []);

        harness.commit(vec![Mutation::Listen {
            id: 1,
            kind: EventKind::Click,
        }]);
        harness.click_middle();
        assert_eq!(harness.events(), [(1, Event::Click)]);

        harness.commit(vec![Mutation::Unlisten {
            id: 1,
            kind: EventKind::Click,
        }]);
        harness.click_middle();
        assert_eq!(harness.events(), []);
    }

    #[gpui::test]
    fn a_click_reaches_a_listening_node_inside_one_that_does_not_listen(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        let mut batch = filling(NodeKind::Box);
        batch.extend([
            Mutation::CreateNode {
                id: 2,
                kind: NodeKind::Text,
            },
            Mutation::SetText {
                id: 2,
                text: "press".into(),
            },
            Mutation::SetStyle {
                id: 2,
                style: vec![
                    StyleProp::Width(Length::Fraction(1.0)),
                    StyleProp::Height(Length::Fraction(1.0)),
                ],
            },
            Mutation::AppendChild {
                parent: 1,
                child: 2,
            },
            Mutation::Listen {
                id: 2,
                kind: EventKind::Click,
            },
        ]);
        harness.commit(batch);
        harness.click_middle();
        assert_eq!(harness.events(), [(2, Event::Click)]);
    }

    #[gpui::test]
    fn the_browser_edits_text_inputs_and_tells_the_app(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        let mut batch = filling(NodeKind::TextInput);
        batch.push(Mutation::SetText {
            id: 1,
            text: "a".into(),
        });
        harness.commit(batch);

        // Typing does nothing until the field has focus.
        harness.cx.simulate_input("x");
        assert_eq!(harness.text_of(1), "a");

        harness.click_middle();
        harness.cx.simulate_input("b");
        // Edited here, but the app did not ask to hear about it.
        assert_eq!(harness.text_of(1), "ab");
        assert_eq!(harness.events(), []);

        harness.commit(vec![Mutation::Listen {
            id: 1,
            kind: EventKind::TextChanged,
        }]);
        harness.cx.simulate_input("c");
        harness.cx.simulate_keystrokes("backspace backspace");
        assert_eq!(
            harness.events(),
            [
                (1, Event::TextChanged("abc".into())),
                (1, Event::TextChanged("ab".into())),
                (1, Event::TextChanged("a".into())),
            ]
        );

        // The app has the last word on what the field shows.
        harness.commit(vec![Mutation::SetText {
            id: 1,
            text: "A".into(),
        }]);
        assert_eq!(harness.text_of(1), "A");
    }

    #[gpui::test]
    fn an_app_that_breaks_the_tree_rules_is_stopped(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        let mut batch = filling(NodeKind::Box);
        batch.push(Mutation::Listen {
            id: 1,
            kind: EventKind::Click,
        });
        harness.commit(batch);
        assert_eq!(harness.stopped(), None);

        harness.commit(vec![Mutation::Remove { id: 7 }]);
        assert_eq!(
            harness.stopped().as_deref(),
            Some("The app was stopped: node 7 does not exist.")
        );
        // What it drew is gone and it hears nothing more.
        harness.click_middle();
        assert_eq!(harness.events(), []);
        // Later commits are ignored.
        harness.commit(vec![Mutation::CreateNode {
            id: 9,
            kind: NodeKind::Box,
        }]);
        assert!(
            harness
                .view
                .read_with(harness.cx, |view, _| view.tree.node(9).is_none())
        );
    }

    #[gpui::test]
    fn a_stopped_app_shows_why(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        harness.commit(filling(NodeKind::Box));
        harness
            .updates
            .unbounded_send(AppUpdate::Stopped("The app stopped responding.".into()))
            .unwrap();
        harness.cx.run_until_parked();
        assert_eq!(
            harness.stopped().as_deref(),
            Some("The app stopped responding.")
        );
    }

    #[gpui::test]
    fn hostile_style_values_do_not_break_drawing(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        let mut batch = filling(NodeKind::Box);
        batch.push(Mutation::SetStyle {
            id: 1,
            style: vec![
                StyleProp::Width(Length::Px(f32::NAN)),
                StyleProp::Height(Length::Px(f32::INFINITY)),
                StyleProp::Gap(-5.0),
                StyleProp::Grow(f32::NAN),
                StyleProp::Opacity(f32::NEG_INFINITY),
                StyleProp::TextSize(0.0),
                StyleProp::TextWeight(0),
                StyleProp::CornerRadius(f32::MAX),
            ],
        });
        // Deeper than is drawn.
        batch.extend((2..400).flat_map(|id| {
            [
                Mutation::CreateNode {
                    id,
                    kind: NodeKind::Box,
                },
                Mutation::AppendChild {
                    parent: if id < 200 { id - 1 } else { 1 },
                    child: id,
                },
            ]
        }));
        harness.commit(batch);
        assert_eq!(harness.stopped(), None);
        harness.click_middle();
    }
}
