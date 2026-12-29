//! Draws an app's UI tree with GPUI and sends the app its events.
//!
//! [`AppView`] holds the tree. Each commit from the app is applied to it and
//! the view is drawn again; hover, pressed and focus styles, text editing and
//! accessibility are handled here without calling the app.

mod devtools;
mod find;
pub mod network;
mod network_pane;
mod surface;
pub mod text_edit;

pub use devtools::DevTools;

use std::collections::{HashMap, VecDeque};

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{
    AnyElement, Bounds, Context, Div, FocusHandle, FontWeight, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Rgba, ScrollHandle, SharedString,
    Stateful, Styled, StyledText, Window, canvas, div, prelude::*, px, relative,
};
use platform_host::{
    Align, AppUpdate, Color, Cursor, Direction, Event, Justify, Length, Node, NodeId, NodeKind,
    Point, ROOT, Role, Size, StyleProp, TextAlign, Tree,
};

/// Nodes nested deeper than this are not drawn. GPUI lays out and paints by
/// recursion, so an app must not be able to choose how deep that goes.
const MAX_DRAWN_DEPTH: usize = 48;

/// Sends an event to the app.
pub type SendEvent = Box<dyn Fn(NodeId, Event)>;

/// Emitted when a link is clicked, with the URL as the app or document wrote
/// it: possibly relative, and not yet checked in any way.
pub struct LinkFollowed(pub String);

impl gpui::EventEmitter<LinkFollowed> for AppView {}

/// The colour at the top of the page is another than it was.
pub struct PageColourChanged;

impl gpui::EventEmitter<PageColourChanged> for AppView {}

/// The colour a page has until it says otherwise.
const PAGE_WHITE: (u8, u8, u8) = (255, 255, 255);

/// The colour at the top of a page: the background of the outermost node
/// that has one. The browser tints its own bar with it.
fn top_colour(tree: &Tree) -> (u8, u8, u8) {
    let mut id = ROOT;
    // Pages set it on the root or on what fills the root; no deeper.
    for _ in 0..4 {
        let Some(node) = tree.node(id) else { break };
        let background = node.style.iter().rev().find_map(|prop| match prop {
            StyleProp::Background(colour) if colour.a == 255 => Some(*colour),
            _ => None,
        });
        if let Some(colour) = background {
            return (colour.r, colour.g, colour.b);
        }
        let Some(first) = node.children.first() else {
            break;
        };
        id = *first;
    }
    PAGE_WHITE
}

pub struct AppView {
    tree: Tree,
    send_event: SendEvent,
    /// Why the app stopped, once it has. Its tree is no longer shown.
    stopped: Option<String>,
    /// Focus for each text input that has been drawn.
    input_focus: HashMap<NodeId, FocusHandle>,
    /// Where each surface was last laid out, in the window.
    surface_bounds: HashMap<NodeId, Bounds<Pixels>>,
    /// The size each listening surface was last told it has.
    surface_told: HashMap<NodeId, Size>,
    /// The surface a press began in and has not yet been released from.
    pressed_surface: Option<NodeId>,
    /// How much larger than written everything is drawn.
    zoom: f32,
    /// Where each scroll node is scrolled to.
    scroll: HashMap<NodeId, ScrollHandle>,
    /// The colour at the top of the page.
    page_colour: (u8, u8, u8),
    /// What is being searched for, and where it was found.
    find: Option<find::Find>,
    /// Whether the current match has yet to be scrolled into view.
    reveal_pending: bool,
    /// What the app and the browser have said to each other lately, for the
    /// developer tools.
    journal: VecDeque<devtools::Entry>,
    /// How many commits the app has made.
    commits: u64,
    /// The node the developer tools have selected, which is outlined.
    inspected: Option<NodeId>,
    /// Where the selected node was last drawn, in the window.
    inspected_bounds: Option<Bounds<Pixels>>,
    /// Whether the next click selects a node instead of reaching the app.
    picking: bool,
}

/// The least and most an app's page can be zoomed.
pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.25..=5.0;

/// How a search of the page stands: which match is the current one, counting
/// from 1, and how many there are. Both are 0 when nothing matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FindStatus {
    pub current: usize,
    pub total: usize,
}

/// What the pointer did in a surface.
#[derive(Clone, Copy)]
enum Pointer {
    Down,
    Moved,
    Up,
}

impl AppView {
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
            surface_bounds: HashMap::new(),
            surface_told: HashMap::new(),
            pressed_surface: None,
            zoom: 1.0,
            scroll: HashMap::new(),
            page_colour: PAGE_WHITE,
            find: None,
            reveal_pending: false,
            journal: VecDeque::new(),
            commits: 0,
            inspected: None,
            inspected_bounds: None,
            picking: false,
        }
    }

    /// Sends the app an event, noting it for the developer tools.
    fn send(&mut self, id: NodeId, event: Event) {
        self.note(devtools::Entry::event(id, &event));
        (self.send_event)(id, event);
    }

    fn note(&mut self, entry: devtools::Entry) {
        match self.journal.back_mut() {
            // A run of the same thing (pointer moves, say) is one line.
            Some(last) if last.text == entry.text => last.times += 1,
            _ => {
                if self.journal.len() >= devtools::MAX_ENTRIES {
                    self.journal.pop_front();
                }
                self.journal.push_back(entry);
            }
        }
    }

    /// Selects a node for the developer tools, or none.
    pub(crate) fn inspect(&mut self, id: Option<NodeId>, cx: &mut Context<Self>) {
        self.inspected = id;
        self.inspected_bounds = None;
        self.picking = false;
        cx.notify();
    }

    /// Makes the next click on the page select the node under it.
    pub(crate) fn set_picking(&mut self, picking: bool, cx: &mut Context<Self>) {
        self.picking = picking;
        cx.notify();
    }

    /// Ends what the developer tools were doing to the page.
    pub fn end_inspection(&mut self, cx: &mut Context<Self>) {
        self.inspect(None, cx);
    }

    /// Draws everything `zoom` times the size the app wrote. The app is not
    /// told: its surfaces keep their own coordinates and report a size that
    /// shrinks as the zoom grows, as a narrower window would.
    pub fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        if zoom.is_finite() {
            self.zoom = zoom.clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end());
            cx.notify();
        }
    }

    /// Searches the page's text for `query`, ignoring case, and makes the
    /// first match the current one. An empty query ends the search.
    pub fn find(&mut self, query: &str, cx: &mut Context<Self>) -> FindStatus {
        self.find = find::Find::new(query, &self.tree);
        self.reveal_pending = true;
        cx.notify();
        self.find_status()
    }

    /// Moves to the next or previous match, going round at the ends.
    pub fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) -> FindStatus {
        if let Some(find) = &mut self.find {
            find.step(forward);
            self.reveal_pending = true;
            cx.notify();
        }
        self.find_status()
    }

    pub fn find_status(&self) -> FindStatus {
        self.find
            .as_ref()
            .map(find::Find::status)
            .unwrap_or_default()
    }

    /// Scrolls the current match into view, given where its node was drawn.
    fn reveal(&mut self, id: NodeId, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.reveal_pending) {
            return;
        }
        // The nearest scroll node the match is inside.
        let mut ancestor = self.tree.parent(id);
        let handle = loop {
            let Some(id) = ancestor else {
                return;
            };
            if let Some(handle) = self.scroll.get(&id) {
                break handle;
            }
            ancestor = self.tree.parent(id);
        };
        let view = handle.bounds();
        if bounds.top() >= view.top() && bounds.bottom() <= view.bottom() {
            return;
        }
        // A third of the way down, so some of what precedes it shows too.
        let mut offset = handle.offset();
        offset.y = (offset.y - (bounds.top() - view.top()) + view.size.height / 3.0).min(px(0.0));
        handle.set_offset(offset);
        cx.notify();
    }

    /// Whether there is anything to look at yet: the app has drawn its
    /// page at least once, or has stopped and says why.
    pub fn has_drawn(&self) -> bool {
        self.commits > 0 || self.stopped.is_some()
    }

    /// Why the app stopped, if it has.
    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    /// The colour at the top of the page, as red, green and blue.
    pub fn page_colour(&self) -> (u8, u8, u8) {
        self.page_colour
    }

    fn handle_update(&mut self, update: AppUpdate, cx: &mut Context<Self>) {
        if self.stopped.is_some() {
            return;
        }
        match update {
            AppUpdate::Commit(batch) => {
                self.commits += 1;
                self.note(devtools::Entry::commit(self.commits, &batch));
                if let Err(error) = self.tree.apply(batch) {
                    self.stop(format!("The app was stopped: {error}."));
                }
                self.tree_changed();
            }
            AppUpdate::Takeover(batch) => {
                self.commits += 1;
                self.note(devtools::Entry::takeover(&batch));
                // The page is built anew in one go. What the browser holds
                // about a node (where it is scrolled to, what was typed in
                // it) stays with the node of the same number.
                let before = std::mem::replace(&mut self.tree, Tree::new());
                if let Err(error) = self.tree.apply(batch) {
                    self.stop(format!("The app was stopped: {error}."));
                }
                for (id, node) in before.nodes() {
                    if node.kind == NodeKind::TextInput {
                        self.tree.set_input_text(id, node.text.clone());
                    }
                }
                self.tree_changed();
            }
            AppUpdate::Notice(text) => self.note(devtools::Entry::notice(&text)),
            AppUpdate::Stopped(reason) => self.stop(reason),
        }
        let colour = top_colour(&self.tree);
        if colour != self.page_colour {
            self.page_colour = colour;
            cx.emit(PageColourChanged);
        }
        cx.notify();
    }

    /// Lets go of what was held about nodes that are no longer there.
    fn tree_changed(&mut self) {
        if self
            .inspected
            .is_some_and(|id| self.tree.node(id).is_none())
        {
            self.inspected = None;
            self.inspected_bounds = None;
        }
        self.input_focus
            .retain(|id, _| self.tree.node(*id).is_some());
        self.scroll.retain(|id, _| self.tree.node(*id).is_some());
        // The text may have changed under the search.
        if let Some(find) = &mut self.find {
            find.search_again(&self.tree);
        }
        let is_surface = |tree: &Tree, id: NodeId| {
            tree.node(id)
                .is_some_and(|node| node.kind == NodeKind::Surface)
        };
        self.surface_bounds
            .retain(|id, _| is_surface(&self.tree, *id));
        // A surface that stops listening and starts again is told its
        // size again, as is a new node that reuses a number.
        self.surface_told.retain(|id, _| {
            is_surface(&self.tree, *id)
                && self.tree.node(*id).is_some_and(|node| node.listens_resized)
        });
    }

    fn stop(&mut self, reason: String) {
        self.note(devtools::Entry::stopped(&reason));
        self.inspected = None;
        self.inspected_bounds = None;
        self.picking = false;
        self.stopped = Some(reason);
        // Nothing more goes to the app, and what it drew is discarded.
        self.send_event = Box::new(|_, _| {});
        self.tree = Tree::new();
        self.input_focus.clear();
        self.surface_bounds.clear();
        self.surface_told.clear();
        self.pressed_surface = None;
        self.scroll.clear();
        self.find = None;
    }

    /// Records where a surface was laid out and tells the app its size if
    /// the app asked and does not know it.
    fn surface_laid_out(&mut self, id: NodeId, bounds: Bounds<Pixels>) {
        let Some(node) = self.tree.node(id) else {
            return;
        };
        self.surface_bounds.insert(id, bounds);
        if !node.listens_resized {
            return;
        }
        let size = Size {
            width: f32::from(bounds.size.width) / self.zoom,
            height: f32::from(bounds.size.height) / self.zoom,
        };
        if self.surface_told.get(&id) != Some(&size) {
            self.surface_told.insert(id, size);
            self.send(id, Event::Resized(size));
        }
    }

    /// Tells the app what the pointer did in a surface, in the surface's own
    /// coordinates.
    fn surface_pointer(&mut self, id: NodeId, what: Pointer, at: gpui::Point<Pixels>) {
        match what {
            Pointer::Down => self.pressed_surface = Some(id),
            Pointer::Up if self.pressed_surface == Some(id) => self.pressed_surface = None,
            // A release that did not begin here is someone else's.
            Pointer::Up => return,
            Pointer::Moved => {}
        }
        let (Some(node), Some(bounds)) = (self.tree.node(id), self.surface_bounds.get(&id)) else {
            return;
        };
        if !node.listens_pointer {
            return;
        }
        let at = at - bounds.origin;
        let at = Point {
            x: f32::from(at.x) / self.zoom,
            y: f32::from(at.y) / self.zoom,
        };
        self.send(
            id,
            match what {
                Pointer::Down => Event::PointerDown(at),
                Pointer::Moved => Event::PointerMoved(at),
                Pointer::Up => Event::PointerUp(at),
            },
        );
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
                self.send(id, Event::TextChanged(text));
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
        let zoom = self.zoom;
        let node = self.tree.node(id)?;
        // Whether this node is stacked in something that scrolls: the page
        // itself, or a scrolling node that lays its children out downwards.
        let in_scroller = self
            .tree
            .parent(id)
            .and_then(|parent| Some((parent, self.tree.node(parent)?)))
            .is_some_and(|(parent, above)| {
                (parent == ROOT || above.kind == NodeKind::Scroll)
                    && !above.style.contains(&StyleProp::Direction(Direction::Row))
            });
        let kind = node.kind;
        let children = node.children.clone();

        // Text is laid out as a block, so that it is given its parent's
        // width and wraps to it; everything else is a flex container.
        let mut element = div()
            .id(("node", id as usize))
            .when(kind != NodeKind::Text, |element| element.flex());
        let link = node.link.clone();
        if link.is_some() {
            // Before the node's own style, which may choose another cursor.
            element = element.cursor_pointer();
            if node.semantics.is_none() {
                element = element.role(gpui::Role::Link);
            }
        }
        if id == ROOT {
            // The root fills the page; a single child set to fill it does too.
            element = element.size_full().flex_col();
        } else if in_scroller {
            // What is in a scroller keeps its own height, which is what
            // there is to scroll. Squeezed to fit, as a box told to be at
            // least as tall as the window would be, it would spill out of
            // itself where no scrolling can reach.
            element = element.flex_shrink_0();
        }
        element = styled(element, &node.style, zoom)
            .hover(|style| styled(style, &node.hover_style, zoom))
            .active(|style| styled(style, &node.active_style, zoom));
        element = described(element, node);
        if node.listens_click || link.is_some() || self.picking {
            let listens = node.listens_click;
            element = element.on_click(cx.listener(move |this, _, _, cx| {
                // The developer tools are picking a node: the innermost one
                // under the pointer is selected and the page hears nothing.
                if this.picking {
                    this.inspect(Some(id), cx);
                    cx.stop_propagation();
                    return;
                }
                if listens {
                    this.send(id, Event::Click);
                }
                if let Some(url) = &link {
                    cx.emit(LinkFollowed(url.clone()));
                    // The innermost link is the one followed.
                    cx.stop_propagation();
                }
            }));
        }

        let element = match kind {
            // The page itself scrolls when what is on it is taller than the
            // window, whether or not whoever wrote it thought of that.
            NodeKind::Box if id == ROOT => {
                let handle = self.scroll.entry(id).or_default().clone();
                element.overflow_y_scroll().track_scroll(&handle)
            }
            NodeKind::Box => element,
            NodeKind::Scroll => {
                let handle = self.scroll.entry(id).or_default().clone();
                element.overflow_y_scroll().track_scroll(&handle)
            }
            NodeKind::Text => {
                let text = SharedString::from(node.text.clone());
                let found = self.find.as_ref().map(|find| find.highlights(id));
                match found {
                    Some((highlights, has_current)) if !highlights.is_empty() => {
                        let view = cx.weak_entity();
                        element
                            .child(StyledText::new(text).with_highlights(highlights))
                            // Reports where the current match's text is, so
                            // that it can be scrolled into view.
                            .when(has_current && self.reveal_pending, |element| {
                                element.child(
                                    canvas(
                                        move |bounds, _, cx| {
                                            let _ = view.update(cx, |this, cx| {
                                                this.reveal(id, bounds, cx);
                                            });
                                        },
                                        |_, (), _, _| {},
                                    )
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full(),
                                )
                            })
                    }
                    _ => element.child(text),
                }
            }
            NodeKind::Surface => {
                let drawing = node.drawing.clone();
                let view = cx.weak_entity();
                let pointer = |what| {
                    move |this: &mut Self, at: gpui::Point<Pixels>| {
                        this.surface_pointer(id, what, at);
                    }
                };
                let (down, moved, up, up_outside) = (
                    pointer(Pointer::Down),
                    pointer(Pointer::Moved),
                    pointer(Pointer::Up),
                    pointer(Pointer::Up),
                );
                element
                    .overflow_hidden()
                    .when(node.listens_pointer, |element| {
                        element
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                                    down(this, event.position);
                                }),
                            )
                            .on_mouse_move(cx.listener(
                                move |this, event: &MouseMoveEvent, _, _| {
                                    moved(this, event.position);
                                },
                            ))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseUpEvent, _, _| {
                                    up(this, event.position);
                                }),
                            )
                            // A drag that ends outside the surface still ends.
                            .on_mouse_up_out(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseUpEvent, _, _| {
                                    up_outside(this, event.position);
                                }),
                            )
                    })
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                let _ =
                                    view.update(cx, |this, _| this.surface_laid_out(id, bounds));
                            },
                            move |bounds, (), window, cx| {
                                surface::paint(&drawing, bounds, zoom, window, cx);
                            },
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
            }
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
                    .focus(|style| styled(style, &focus_style, zoom))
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
                    .child(div().min_h(window.line_height() * zoom).child(text))
                    // A caret at the end of the text, where typing goes.
                    .when(focused, |input| {
                        input.child(
                            div()
                                .w(px(1.0))
                                .h(window.line_height() * zoom)
                                .bg(gpui::black()),
                        )
                    })
            }
        };

        let children: Vec<AnyElement> = children
            .into_iter()
            .filter_map(|child| self.render_node(child, depth + 1, window, cx))
            .collect();
        let element = element.children(children);
        if self.inspected != Some(id) {
            return Some(element.into_any_element());
        }
        // The selected node: outlined over its content, and its place noted.
        let view = cx.weak_entity();
        let outline = canvas(
            move |bounds, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    if this.inspected_bounds != Some(bounds) {
                        this.inspected_bounds = Some(bounds);
                        cx.notify();
                    }
                });
            },
            |bounds, (), window, _| {
                let blue = |alpha| Rgba {
                    r: 0.25,
                    g: 0.55,
                    b: 1.0,
                    a: alpha,
                };
                window.paint_quad(gpui::quad(
                    bounds,
                    px(0.0),
                    blue(0.25),
                    px(1.0),
                    blue(1.0),
                    gpui::BorderStyle::default(),
                ));
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        Some(element.child(outline).into_any_element())
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // An app's page starts as black text on white, whatever the browser's own theme.
        let page = div()
            .size_full()
            .bg(gpui::white())
            .text_color(gpui::black())
            .text_size(window.rem_size() * self.zoom);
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
        Role::Image => Some(gpui::Role::Image),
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

fn length(length: Length, zoom: f32) -> gpui::Length {
    match length {
        Length::Px(value) => (pixels(value) * zoom).into(),
        Length::Fraction(fraction) => relative(unit(fraction)).into(),
        Length::Auto => gpui::Length::Auto,
    }
}

/// Applies an app's style properties to an element or to a state's style,
/// with every length in pixels multiplied by `zoom`.
fn styled<S: Styled>(mut target: S, props: &[StyleProp], zoom: f32) -> S {
    let scaled = |value: f32| pixels(value) * zoom;
    let length = |value: Length| length(value, zoom);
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
            StyleProp::Gap(gap) => target.gap(scaled(gap)),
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
                .pt(scaled(edges.top))
                .pr(scaled(edges.right))
                .pb(scaled(edges.bottom))
                .pl(scaled(edges.left)),
            StyleProp::Margin(edges) => target
                .mt(scaled(edges.top))
                .mr(scaled(edges.right))
                .mb(scaled(edges.bottom))
                .ml(scaled(edges.left)),
            StyleProp::Background(background) => target.bg(color(background)),
            StyleProp::BorderWidth(width) => {
                let width = scaled(width);
                target
                    .border_t(width)
                    .border_r(width)
                    .border_b(width)
                    .border_l(width)
            }
            StyleProp::BorderColor(border) => target.border_color(color(border)),
            StyleProp::CornerRadius(radius) => target.rounded(scaled(radius)),
            StyleProp::Opacity(opacity) => target.opacity(unit(opacity)),
            StyleProp::Cursor(Cursor::Default) => target.cursor_default(),
            StyleProp::Cursor(Cursor::Pointer) => target.cursor_pointer(),
            StyleProp::Cursor(Cursor::Text) => target.cursor_text(),
            StyleProp::TextColor(text) => target.text_color(color(text)),
            StyleProp::TextSize(size) => target.text_size(scaled(size).max(px(1.0))),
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

    use futures::channel::mpsc::{UnboundedSender, unbounded};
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

    fn listen(id: NodeId, kind: EventKind) -> Mutation {
        Mutation::Listen { id, kind }
    }

    #[gpui::test]
    fn a_surface_is_told_its_size_when_it_asks_and_when_it_changes(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        harness.commit(filling(NodeKind::Surface));
        assert_eq!(harness.events(), []);

        harness.commit(vec![listen(1, EventKind::Resized)]);
        let events = harness.events();
        let [(1, Event::Resized(full))] = events[..] else {
            panic!("{events:?}");
        };
        assert!(full.width > 300.0 && full.height > 300.0, "{full:?}");

        // Drawing again does not repeat it.
        harness.commit(vec![Mutation::SetDrawing {
            id: 1,
            commands: Vec::new(),
        }]);
        assert_eq!(harness.events(), []);

        harness.commit(vec![Mutation::SetStyle {
            id: 1,
            style: vec![
                StyleProp::Width(Length::Px(120.0)),
                StyleProp::Height(Length::Px(80.0)),
            ],
        }]);
        let small = Size {
            width: 120.0,
            height: 80.0,
        };
        assert_eq!(harness.events(), [(1, Event::Resized(small))]);

        // Asking again is answered again.
        harness.commit(vec![Mutation::Unlisten {
            id: 1,
            kind: EventKind::Resized,
        }]);
        harness.commit(vec![listen(1, EventKind::Resized)]);
        assert_eq!(harness.events(), [(1, Event::Resized(small))]);
    }

    #[gpui::test]
    fn a_surface_hears_the_pointer_in_its_own_coordinates(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        // A surface 100 pixels in from the page's top left corner.
        harness.commit(vec![
            Mutation::CreateNode {
                id: 1,
                kind: NodeKind::Surface,
            },
            Mutation::SetStyle {
                id: 1,
                style: vec![
                    StyleProp::Width(Length::Px(200.0)),
                    StyleProp::Height(Length::Px(200.0)),
                    StyleProp::Margin(platform_host::Edges {
                        top: 100.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: 100.0,
                    }),
                ],
            },
            Mutation::AppendChild {
                parent: ROOT,
                child: 1,
            },
        ]);
        let none = Modifiers::default();
        let at = |x: f32, y: f32| point(px(x), px(y));
        let left = MouseButton::Left;

        // Not listening: nothing is sent.
        harness.cx.simulate_mouse_down(at(150.0, 160.0), left, none);
        harness.cx.simulate_mouse_up(at(150.0, 160.0), left, none);
        assert_eq!(harness.events(), []);

        harness.commit(vec![listen(1, EventKind::Pointer)]);
        harness.cx.simulate_mouse_down(at(150.0, 160.0), left, none);
        harness.cx.simulate_mouse_move(at(170.0, 180.0), left, none);
        // Dragged off the surface and released there: the drag still ends.
        harness.cx.simulate_mouse_move(at(50.0, 50.0), left, none);
        harness.cx.simulate_mouse_up(at(50.0, 50.0), left, none);
        let to = |x, y| Point { x, y };
        assert_eq!(
            harness.events(),
            [
                (1, Event::PointerDown(to(50.0, 60.0))),
                (1, Event::PointerMoved(to(70.0, 80.0))),
                (1, Event::PointerUp(to(-50.0, -50.0))),
            ]
        );

        // A press that began elsewhere is not this surface's to end.
        harness.cx.simulate_mouse_down(at(20.0, 20.0), left, none);
        harness.cx.simulate_mouse_up(at(150.0, 160.0), left, none);
        harness.cx.simulate_mouse_up(at(20.0, 20.0), left, none);
        assert_eq!(harness.events(), []);
    }

    #[gpui::test]
    fn hostile_drawings_do_not_break_drawing(cx: &mut TestAppContext) {
        use platform_host::{
            DrawCommand, FilledPath, PathSegment, Rectangle, StrokedPath, TextLine,
        };
        let color = Color {
            r: 200,
            g: 0,
            b: 0,
            a: 255,
        };
        let wild = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::MAX,
            f32::MIN,
            -1.0,
            0.0,
            40.0,
        ];
        let mut commands = Vec::new();
        for a in wild {
            for b in wild {
                let p = Point { x: a, y: b };
                let q = Point { x: b, y: a };
                let segments = vec![
                    PathSegment::LineTo(p),
                    PathSegment::Close,
                    PathSegment::MoveTo(q),
                    PathSegment::QuadTo((p, q)),
                    PathSegment::CubicTo((q, p, q)),
                    PathSegment::LineTo(p),
                    PathSegment::Close,
                    PathSegment::Close,
                ];
                commands.extend([
                    DrawCommand::Rectangle(Rectangle {
                        origin: p,
                        size: Size {
                            width: a,
                            height: b,
                        },
                        corner_radius: b,
                        fill: Some(color),
                        border: Some((a, color)),
                    }),
                    DrawCommand::FillPath(FilledPath {
                        segments: segments.clone(),
                        color,
                    }),
                    DrawCommand::StrokePath(StrokedPath {
                        segments,
                        width: a,
                        color,
                    }),
                    DrawCommand::Text(TextLine {
                        origin: p,
                        text: "line one\nline two\u{0}\t".repeat(600),
                        size: b,
                        weight: 0,
                        color,
                    }),
                ]);
            }
        }
        // Paths of nothing, and of nothing drawable.
        commands.push(DrawCommand::FillPath(FilledPath {
            segments: Vec::new(),
            color,
        }));
        commands.push(DrawCommand::StrokePath(StrokedPath {
            segments: vec![PathSegment::Close; 100],
            width: 2.0,
            color,
        }));
        let mut harness = Harness::new(cx);
        let mut batch = filling(NodeKind::Surface);
        batch.push(Mutation::SetDrawing { id: 1, commands });
        harness.commit(batch);
        assert_eq!(harness.stopped(), None);
        harness.click_middle();
    }

    #[gpui::test]
    fn a_click_on_a_link_is_announced_without_the_app_asking(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        let followed = Rc::new(RefCell::new(Vec::new()));
        let record = followed.clone();
        let view = harness.view.clone();
        let subscription = harness.cx.update(|_, cx| {
            cx.subscribe(&view, move |_, link: &LinkFollowed, _| {
                record.borrow_mut().push(link.0.clone());
            })
        });

        // A link inside a link: the inner one is followed.
        let mut batch = filling(NodeKind::Box);
        batch.extend(
            filling(NodeKind::Box)
                .into_iter()
                .map(|mutation| match mutation {
                    Mutation::CreateNode { kind, .. } => Mutation::CreateNode { id: 2, kind },
                    Mutation::SetStyle { style, .. } => Mutation::SetStyle { id: 2, style },
                    _ => Mutation::AppendChild {
                        parent: 1,
                        child: 2,
                    },
                }),
        );
        batch.extend([
            Mutation::SetLink {
                id: 1,
                url: Some("/outer".into()),
            },
            Mutation::SetLink {
                id: 2,
                url: Some("inner?x=1".into()),
            },
        ]);
        harness.commit(batch);
        harness.click_middle();
        assert_eq!(harness.events(), []);
        assert_eq!(followed.take(), ["inner?x=1"]);

        // A link the app also listens to: both happen.
        harness.commit(vec![listen(2, EventKind::Click)]);
        harness.click_middle();
        assert_eq!(harness.events(), [(2, Event::Click)]);
        assert_eq!(followed.take(), ["inner?x=1"]);

        // No longer a link.
        harness.commit(vec![
            Mutation::SetLink { id: 2, url: None },
            Mutation::SetLink { id: 1, url: None },
        ]);
        harness.click_middle();
        assert_eq!(followed.take(), [] as [&str; 0]);
        drop(subscription);
    }

    #[gpui::test]
    fn zoom_is_the_browsers_business_and_surfaces_keep_their_own_units(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        let mut batch = filling(NodeKind::Surface);
        batch.extend([listen(1, EventKind::Resized), listen(1, EventKind::Pointer)]);
        harness.commit(batch);
        let events = harness.events();
        let [(1, Event::Resized(full))] = events[..] else {
            panic!("{events:?}");
        };

        harness
            .view
            .update(harness.cx, |view, cx| view.set_zoom(2.0, cx));
        let half = Size {
            width: full.width / 2.0,
            height: full.height / 2.0,
        };
        assert_eq!(harness.events(), [(1, Event::Resized(half))]);

        let (at, left) = (point(px(200.0), px(100.0)), MouseButton::Left);
        harness
            .cx
            .simulate_mouse_down(at, left, Modifiers::default());
        harness.cx.simulate_mouse_up(at, left, Modifiers::default());
        let there = Point { x: 100.0, y: 50.0 };
        assert_eq!(
            harness.events(),
            [(1, Event::PointerDown(there)), (1, Event::PointerUp(there))]
        );

        // Out of range or not a number: clamped or ignored.
        harness.view.update(harness.cx, |view, cx| {
            view.set_zoom(f32::NAN, cx);
            assert_eq!(view.zoom, 2.0);
            view.set_zoom(1000.0, cx);
            assert_eq!(view.zoom, 5.0);
            view.set_zoom(0.0, cx);
            assert_eq!(view.zoom, 0.25);
        });
        harness.cx.run_until_parked();
    }

    #[gpui::test]
    fn a_page_taller_than_the_window_scrolls_though_nothing_in_it_says_so(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        // An app that fills the page with a plain column, as most do, and
        // puts more in it than fits.
        let mut batch = filling(NodeKind::Box);
        batch.push(Mutation::SetStyle {
            id: 1,
            style: vec![
                StyleProp::Direction(Direction::Column),
                StyleProp::Width(Length::Fraction(1.0)),
                StyleProp::MinHeight(Length::Fraction(1.0)),
            ],
        });
        batch.extend((2..302).flat_map(|id| {
            [
                Mutation::CreateNode {
                    id,
                    kind: NodeKind::Text,
                },
                Mutation::SetText {
                    id,
                    text: format!("Line {id} of the page"),
                },
                Mutation::AppendChild {
                    parent: 1,
                    child: id,
                },
            ]
        }));
        harness.commit(batch);
        let status = harness
            .view
            .update(harness.cx, |view, cx| view.find("line 301", cx));
        harness.cx.run_until_parked();
        assert_eq!(status.total, 1);
        let scrolled = harness
            .view
            .read_with(harness.cx, |view, _| view.scroll[&ROOT].offset().y);
        assert!(scrolled < px(-1000.0), "{scrolled:?}");
    }

    #[gpui::test]
    fn the_wheel_scrolls_a_page_that_asks_to_be_at_least_as_tall_as_the_window(
        cx: &mut TestAppContext,
    ) {
        let mut harness = Harness::new(cx);
        // As a document arrives: a scroller that fills the page, in it a
        // column at least as tall as the page, and in that the text.
        let mut batch = filling(NodeKind::Scroll);
        batch.extend([
            Mutation::SetStyle {
                id: 1,
                style: vec![
                    StyleProp::Direction(Direction::Column),
                    StyleProp::Width(Length::Fraction(1.0)),
                    StyleProp::Height(Length::Fraction(1.0)),
                ],
            },
            Mutation::CreateNode {
                id: 2,
                kind: NodeKind::Box,
            },
            Mutation::SetStyle {
                id: 2,
                style: vec![
                    StyleProp::Direction(Direction::Column),
                    StyleProp::MinHeight(Length::Fraction(1.0)),
                ],
            },
            Mutation::AppendChild {
                parent: 1,
                child: 2,
            },
        ]);
        batch.extend((3..303).flat_map(|id| {
            [
                Mutation::CreateNode {
                    id,
                    kind: NodeKind::Text,
                },
                Mutation::SetText {
                    id,
                    text: format!("Line {id} of the page"),
                },
                Mutation::AppendChild {
                    parent: 2,
                    child: id,
                },
            ]
        }));
        harness.commit(batch);
        harness.cx.simulate_event(gpui::ScrollEvent {
            position: point(px(200.0), px(100.0)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-400.0))),
            ..Default::default()
        });
        harness.cx.run_until_parked();
        let scrolled = harness
            .view
            .read_with(harness.cx, |view, _| view.scroll[&1].offset().y);
        assert_eq!(scrolled, px(-400.0));
    }

    #[gpui::test]
    fn finding_text_counts_matches_and_scrolls_to_the_current_one(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        let mut batch = filling(NodeKind::Scroll);
        batch.push(Mutation::SetStyle {
            id: 1,
            style: vec![
                StyleProp::Direction(Direction::Column),
                StyleProp::Width(Length::Fraction(1.0)),
                StyleProp::Height(Length::Fraction(1.0)),
            ],
        });
        batch.extend((2..302).flat_map(|id| {
            [
                Mutation::CreateNode {
                    id,
                    kind: NodeKind::Text,
                },
                Mutation::SetText {
                    id,
                    text: format!("Line {id} of the page"),
                },
                Mutation::AppendChild {
                    parent: 1,
                    child: id,
                },
            ]
        }));
        harness.commit(batch);
        let scrolled = |harness: &mut Harness| {
            harness
                .view
                .read_with(harness.cx, |view, _| view.scroll[&1].offset().y)
        };
        assert_eq!(scrolled(&mut harness), px(0.0));

        let find = |harness: &mut Harness, query: &str| {
            let status = harness
                .view
                .update(harness.cx, |view, cx| view.find(query, cx));
            harness.cx.run_until_parked();
            status
        };
        // Near the top: found without moving the page.
        assert_eq!(
            find(&mut harness, "LINE 3 "),
            FindStatus {
                current: 1,
                total: 1
            }
        );
        assert_eq!(scrolled(&mut harness), px(0.0));

        // The first of these is in view too.
        assert_eq!(
            find(&mut harness, "line 29"),
            FindStatus {
                current: 1,
                total: 11
            }
        );
        assert_eq!(scrolled(&mut harness), px(0.0));
        // Stepping back from the first goes round to the last, which is far
        // down: the page scrolls to it.
        let status = harness
            .view
            .update(harness.cx, |view, cx| view.find_step(false, cx));
        harness.cx.run_until_parked();
        assert_eq!(
            status,
            FindStatus {
                current: 11,
                total: 11
            }
        );
        let last = scrolled(&mut harness);
        assert!(last < px(-1000.0), "{last:?}");

        // The page changes under the search: it is searched again.
        harness.commit(vec![Mutation::Remove { id: 299 }]);
        let status = harness
            .view
            .read_with(harness.cx, |view, _| view.find_status());
        assert_eq!(
            status,
            FindStatus {
                current: 10,
                total: 10
            }
        );

        assert_eq!(find(&mut harness, "no such text"), FindStatus::default());
        assert_eq!(find(&mut harness, ""), FindStatus::default());
    }

    #[gpui::test]
    fn the_developer_tools_pick_nodes_and_log_without_telling_the_app(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        let mut batch = filling(NodeKind::Box);
        batch.push(listen(1, EventKind::Click));
        harness.commit(batch);
        let app = harness.view.clone();
        // The tools draw alongside the page without disturbing it.
        let tools = harness.cx.update(|_, cx| {
            cx.new(|cx| DevTools::new(Some(app), crate::network::NetworkLog::default(), cx))
        });
        let journal = |harness: &mut Harness| -> Vec<(String, u32)> {
            harness.view.read_with(harness.cx, |view, _| {
                let entries = view.journal.iter();
                entries
                    .map(|entry| (entry.text.clone(), entry.times))
                    .collect()
            })
        };
        assert_eq!(
            journal(&mut harness),
            [(
                "← commit: 1 create, 1 style, 1 append, 1 listen".to_owned(),
                1
            )]
        );

        // Picking: the click selects the node and the app hears nothing.
        harness
            .view
            .update(harness.cx, |view, cx| view.set_picking(true, cx));
        harness.click_middle();
        assert_eq!(harness.events(), []);
        let (inspected, picking, bounds) = harness.view.read_with(harness.cx, |view, _| {
            (view.inspected, view.picking, view.inspected_bounds)
        });
        assert_eq!((inspected, picking), (Some(1), false));
        // Where it was drawn is known once it has been.
        assert!(bounds.is_some_and(|bounds| bounds.size.width > px(100.0)));

        // After that, clicks go to the app again, and are logged.
        harness.click_middle();
        harness.click_middle();
        assert_eq!(harness.events(), [(1, Event::Click), (1, Event::Click)]);
        assert_eq!(journal(&mut harness)[1], ("→ node 1: click".to_owned(), 2));

        // The selected node goes away: so does the selection.
        harness.commit(vec![Mutation::Remove { id: 1 }]);
        assert_eq!(
            harness.view.read_with(harness.cx, |view, _| view.inspected),
            None
        );

        // Why an app stopped is the last thing in the log.
        harness.commit(vec![Mutation::Remove { id: 9 }]);
        let last = journal(&mut harness).pop().unwrap().0;
        assert_eq!(
            last,
            "✕ stopped: The app was stopped: node 9 does not exist."
        );
        drop(tools);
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
