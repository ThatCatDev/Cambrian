//! What the developer tools' Tree pane does beyond listing nodes: finding
//! them, changing one's text and style, showing how its box is made up,
//! showing it as it is while hovered, pressed or focused, giving the page
//! another size, and stepping through what a surface draws.
//!
//! All of it is done to the browser's copy of the page. The app is told
//! nothing and goes on from what it last set itself: when it next sets
//! the text or the style of a node changed here, what it sets is what
//! shows, and the pane says that the change is gone.

use std::collections::{HashMap, HashSet};
use std::mem::discriminant;

use gpui::{
    Bounds, Context, Div, FocusHandle, KeyDownEvent, Pixels, Rgba, ScrollHandle, Window, div,
    point, prelude::*, px, rgb, size,
};
use platform_host::document::markup::{style_prop, style_text};
use platform_host::{Color, DrawCommand, Mutation, Node, NodeId, NodeKind, ROOT, StyleProp, Tree};

use crate::AppView;
use crate::devtools::{DevTools, kind_name, role_name, shorten};

const DIM: u32 = 0x8a8a8a;
const LINE: u32 = 0x3a3a3a;
const AMBER: u32 = 0xe5c07b;
/// The most nodes a search finds.
const MAX_FOUND: usize = 1000;
/// The most of a surface's commands listed at once.
const MAX_COMMANDS_LISTED: usize = 60;
/// The least and most a side of the page area can be set to.
const PAGE_SIDE: std::ops::RangeInclusive<f32> = 100.0..=10_000.0;

/// Sizes the page area can be given, by name.
pub(crate) const PRESETS: [(&str, f32, f32); 3] = [
    ("Phone", 390.0, 844.0),
    ("Tablet", 820.0, 1180.0),
    ("Laptop", 1280.0, 800.0),
];

/// A size for the page area as it is written: `390x844`, or one of the
/// presets' names.
pub(crate) fn page_size(text: &str) -> Option<(f32, f32)> {
    let text = text.trim().to_lowercase();
    if let Some((_, width, height)) = PRESETS
        .iter()
        .find(|(name, _, _)| name.to_lowercase() == text)
    {
        return Some((*width, *height));
    }
    let (width, height) = text.split_once(['x', '×'])?;
    let side = |text: &str| {
        let side: f32 = text.trim().parse().ok()?;
        PAGE_SIDE.contains(&side).then_some(side)
    };
    Some((side(width)?, side(height)?))
}

/// A state a node's style can be shown in without the pointer or the
/// keyboard being there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum State {
    Hovered,
    Pressed,
    Focused,
}

impl State {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "hovered" | "hover" => State::Hovered,
            "pressed" | "active" => State::Pressed,
            "focused" | "focus" => State::Focused,
            _ => return None,
        })
    }

    /// The style a node layers over its own while in this state.
    pub(crate) fn style(self, node: &Node) -> &[StyleProp] {
        match self {
            State::Hovered => &node.hover_style,
            State::Pressed => &node.active_style,
            State::Focused => &node.focus_style,
        }
    }
}

/// What is typed to change a node.
#[derive(Debug, PartialEq)]
pub(crate) enum Change {
    Text(String),
    Style(StyleProp),
}

/// Reads a change as it is typed: `text New words`, or a style property
/// and its value as a document writes them, `background #ffcc00`.
pub(crate) fn change(typed: &str) -> Result<Change, String> {
    let typed = typed.trim();
    let divides = |character: char| character.is_whitespace() || matches!(character, '=' | ':');
    let (name, value) = typed.split_once(divides).unwrap_or((typed, ""));
    let value = value.trim_start_matches(divides);
    if name == "text" {
        return Ok(Change::Text(value.to_owned()));
    }
    style_prop(name, value.trim())
        .map(Change::Style)
        .ok_or_else(|| {
            format!(
                "`{}` is not a style property with a value it can have. Try `background #ffcc00`, `padding 8,16` or `text New words`.",
                shorten(typed)
            )
        })
}

/// What was changed in one node.
#[derive(Default)]
struct Edited {
    /// The text the app gave it, if another was put here.
    text: Option<String>,
    /// The style the app gave it, if properties were set here, and which.
    style: Option<(Vec<StyleProp>, Vec<&'static str>)>,
}

/// What the tools changed in the browser's copy of the page.
#[derive(Default)]
pub(crate) struct Edits {
    nodes: HashMap<NodeId, Edited>,
    /// What became of a node's changes when the app set the same again.
    overruled: HashMap<NodeId, String>,
}

impl Edits {
    /// Puts other text in a text node.
    pub(crate) fn set_text(
        &mut self,
        tree: &mut Tree,
        id: NodeId,
        text: String,
    ) -> Result<(), String> {
        let node = tree.node(id).ok_or("The node is no longer there.")?;
        if node.kind != NodeKind::Text {
            return Err(
                "Only a text node has text to change. What a text input holds is sent to it under `send it`."
                    .to_owned(),
            );
        }
        let was = node.text.clone();
        tree.apply(vec![Mutation::SetText { id, text }])
            .map_err(|error| format!("That was not done: {error}."))?;
        self.nodes.entry(id).or_default().text.get_or_insert(was);
        self.overruled.remove(&id);
        Ok(())
    }

    /// Sets one property of a node's style, in place of the same property
    /// if the node has it.
    pub(crate) fn set_style(
        &mut self,
        tree: &mut Tree,
        id: NodeId,
        prop: StyleProp,
    ) -> Result<(), String> {
        let node = tree.node(id).ok_or("The node is no longer there.")?;
        let was = node.style.clone();
        let name = style_text(&prop).0;
        let mut style: Vec<StyleProp> = was
            .iter()
            .filter(|other| discriminant(*other) != discriminant(&prop))
            .cloned()
            .collect();
        style.push(prop);
        tree.apply(vec![Mutation::SetStyle { id, style }])
            .map_err(|error| format!("That was not done: {error}."))?;
        let edited = self.nodes.entry(id).or_default();
        let (_, names) = edited.style.get_or_insert((was, Vec::new()));
        if !names.contains(&name) {
            names.push(name);
        }
        self.overruled.remove(&id);
        Ok(())
    }

    /// Gives a node back the text and style the app gave it.
    pub(crate) fn put_back(&mut self, tree: &mut Tree, id: NodeId) {
        let Some(edited) = self.nodes.remove(&id) else {
            return;
        };
        let mut batch = Vec::new();
        if let Some(text) = edited.text {
            batch.push(Mutation::SetText { id, text });
        }
        if let Some((style, _)) = edited.style {
            batch.push(Mutation::SetStyle { id, style });
        }
        // What the app gave was let in once, and is again.
        let _ = tree.apply(batch);
    }

    /// Takes note of a commit that is about to be applied: what it sets
    /// in a node changed here is what will show, and the change is gone.
    /// Says so, once for each such node.
    pub(crate) fn committed(&mut self, number: u64, batch: &[Mutation]) -> Vec<String> {
        if self.nodes.is_empty() {
            return Vec::new();
        }
        let mut said = Vec::new();
        for mutation in batch {
            let (id, gone) = match mutation {
                Mutation::SetText { id, .. } => {
                    let edited = self.nodes.get_mut(id);
                    let had = edited.and_then(|edited| edited.text.take());
                    (*id, had.map(|_| "text".to_owned()))
                }
                Mutation::SetStyle { id, .. } => {
                    let edited = self.nodes.get_mut(id);
                    let had = edited.and_then(|edited| edited.style.take());
                    (*id, had.map(|(_, names)| names.join(", ")))
                }
                // A number given out again is another node.
                Mutation::CreateNode { id, .. } => {
                    self.nodes.remove(id);
                    self.overruled.remove(id);
                    continue;
                }
                _ => continue,
            };
            if let Some(gone) = gone {
                let what =
                    format!("Commit {number} set it again, so what was put here is gone: {gone}.");
                said.push(format!("node {id}: {what}"));
                self.overruled.insert(id, what);
            }
        }
        self.nodes
            .retain(|_, edited| edited.text.is_some() || edited.style.is_some());
        said
    }

    /// Lets go of what was held about nodes that are no longer there.
    pub(crate) fn forget_gone(&mut self, tree: &Tree) {
        self.nodes.retain(|id, _| tree.node(*id).is_some());
        self.overruled.retain(|id, _| tree.node(*id).is_some());
    }

    /// Forgets everything: the page was built anew. Says whether there
    /// was anything to forget.
    pub(crate) fn clear(&mut self) -> bool {
        self.overruled.clear();
        let any = !self.nodes.is_empty();
        self.nodes.clear();
        any
    }

    pub(crate) fn is_changed(&self, id: NodeId) -> bool {
        self.nodes.contains_key(&id)
    }

    /// What was changed in a node, by name: `text, background`.
    pub(crate) fn changed(&self, id: NodeId) -> Option<String> {
        let edited = self.nodes.get(&id)?;
        let mut names: Vec<&str> = Vec::new();
        if edited.text.is_some() {
            names.push("text");
        }
        if let Some((_, set)) = &edited.style {
            names.extend(set.iter().copied());
        }
        Some(names.join(", "))
    }

    pub(crate) fn overruled(&self, id: NodeId) -> Option<&str> {
        self.overruled.get(&id).map(String::as_str)
    }
}

/// How a node's box is made up, from outside in. Each set of sides is
/// top, right, bottom and left, as the node's style last says.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct BoxEdges {
    pub(crate) margin: [f32; 4],
    pub(crate) border: f32,
    pub(crate) padding: [f32; 4],
}

/// The box a style gives a node. Numbers no length can be count as none.
pub(crate) fn box_of(style: &[StyleProp]) -> BoxEdges {
    let clean = |value: f32| match value.is_finite() {
        true => value.clamp(0.0, 1_000_000.0),
        false => 0.0,
    };
    let sides = |edges: &platform_host::Edges| {
        [edges.top, edges.right, edges.bottom, edges.left].map(clean)
    };
    let mut made = BoxEdges::default();
    for prop in style {
        match prop {
            StyleProp::Margin(edges) => made.margin = sides(edges),
            StyleProp::Padding(edges) => made.padding = sides(edges),
            StyleProp::BorderWidth(width) => made.border = clean(*width),
            _ => {}
        }
    }
    made
}

impl BoxEdges {
    /// The room left for what is inside a node of this size.
    pub(crate) fn content(&self, width: f32, height: f32) -> (f32, f32) {
        let [top, right, bottom, left] = self.padding;
        (
            (width - left - right - 2.0 * self.border).max(0.0),
            (height - top - bottom - 2.0 * self.border).max(0.0),
        )
    }

    /// The box as lines of the node's details, given the size it was
    /// drawn at.
    pub(crate) fn lines(&self, drawn: Option<(f32, f32)>) -> Vec<(String, String)> {
        let mut lines = Vec::new();
        let mut add = |name: &str, value: String| lines.push((name.to_owned(), value));
        if self.margin != [0.0; 4] {
            add("margin", sides_text(self.margin));
        }
        if self.border != 0.0 {
            add("border", number(self.border));
        }
        if self.padding != [0.0; 4] {
            add("padding", sides_text(self.padding));
        }
        if let Some((width, height)) = drawn {
            add("size", format!("{} × {}", number(width), number(height)));
            let (inner_width, inner_height) = self.content(width, height);
            if (inner_width, inner_height) != (width, height) {
                add(
                    "room inside",
                    format!("{} × {}", number(inner_width), number(inner_height)),
                );
            }
        }
        lines
    }
}

/// A number to one decimal place, without the place if it is nought.
fn number(value: f32) -> String {
    ((value * 10.0).round() / 10.0).to_string()
}

/// Four sides as one number if they are the same, or as top, right,
/// bottom and left.
fn sides_text(sides: [f32; 4]) -> String {
    let [top, right, bottom, left] = sides.map(number);
    if top == bottom && left == right {
        match top == left {
            true => top,
            false => format!("{top} above and below, {left} at the sides"),
        }
    } else {
        format!("{top} {right} {bottom} {left}, clockwise from the top")
    }
}

/// Draws the selected node's box over it: an outline, and with `bands`
/// its margin outside it and its padding inside its border. What the node
/// holds is left as it is, to be seen.
pub(crate) fn paint_box(
    bounds: Bounds<Pixels>,
    edges: BoxEdges,
    bands: bool,
    zoom: f32,
    window: &mut Window,
) {
    let colour = |r, g, b, a| Rgba { r, g, b, a };
    let grown = |bounds: Bounds<Pixels>, by: [f32; 4], sign: f32| {
        let [top, right, bottom, left] = by.map(|side| px(side * zoom * sign));
        let from = bounds.origin - point(left, top);
        let to = bounds.bottom_right() + point(right, bottom);
        // A box with more padding than size has no room inside.
        Bounds::from_corners(from, point(to.x.max(from.x), to.y.max(from.y)))
    };
    let fill = |window: &mut Window, area: Bounds<Pixels>, colour: Rgba| {
        if area.size.width > px(0.0) && area.size.height > px(0.0) {
            window.paint_quad(gpui::fill(area, colour));
        }
    };
    // The four strips between an outer box and one inside it.
    let band = |window: &mut Window, outer: Bounds<Pixels>, inner: Bounds<Pixels>, colour: Rgba| {
        let across = outer.size.width;
        fill(
            window,
            Bounds::new(outer.origin, size(across, inner.top() - outer.top())),
            colour,
        );
        fill(
            window,
            Bounds::new(
                point(outer.left(), inner.bottom()),
                size(across, outer.bottom() - inner.bottom()),
            ),
            colour,
        );
        fill(
            window,
            Bounds::new(
                point(outer.left(), inner.top()),
                size(inner.left() - outer.left(), inner.size.height),
            ),
            colour,
        );
        fill(
            window,
            Bounds::new(
                point(inner.right(), inner.top()),
                size(outer.right() - inner.right(), inner.size.height),
            ),
            colour,
        );
    };
    if bands {
        band(
            window,
            grown(bounds, edges.margin, 1.0),
            bounds,
            colour(0.96, 0.62, 0.2, 0.4),
        );
        let inside_border = grown(bounds, [edges.border; 4], -1.0);
        let inside = grown(inside_border, edges.padding, -1.0);
        band(window, inside_border, inside, colour(0.45, 0.75, 0.3, 0.4));
    }
    window.paint_quad(gpui::quad(
        bounds,
        px(0.0),
        gpui::transparent_black(),
        px(1.0),
        colour(0.25, 0.55, 1.0, 1.0),
        gpui::BorderStyle::default(),
    ));
}

/// The nodes that `query` finds, in the order the page has them: those
/// whose text, label, link, kind or role has it in it, whatever the case.
/// `#12` finds node 12 and no other.
pub(crate) fn search(tree: &Tree, query: &str) -> Vec<NodeId> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    if let Some(number) = query.strip_prefix('#') {
        let id = number.parse().ok().filter(|id| tree.node(*id).is_some());
        return id.into_iter().collect();
    }
    let has = |text: &str| text.to_lowercase().contains(&query);
    let mut found = Vec::new();
    let mut stack = vec![ROOT];
    // A tree is at most so many nodes, however it is linked.
    let mut seen = 0;
    while let Some(id) = stack.pop() {
        seen += 1;
        if found.len() >= MAX_FOUND || seen > tree.len() {
            break;
        }
        let Some(node) = tree.node(id) else {
            continue;
        };
        let semantics = node.semantics.as_ref();
        let matches = has(&node.text)
            || has(kind_name(node.kind))
            || node.link.as_deref().is_some_and(has)
            || semantics.is_some_and(|semantics| {
                semantics.label.as_deref().is_some_and(has)
                    || role_name(semantics.role).is_some_and(|role| has(&role))
            });
        if matches {
            found.push(id);
        }
        stack.extend(node.children.iter().rev());
    }
    found
}

fn colour_text(colour: &Color) -> String {
    style_text(&StyleProp::Background(*colour)).1
}

/// One thing a surface draws, in a line.
pub(crate) fn command_line(command: &DrawCommand) -> String {
    match command {
        DrawCommand::Rectangle(rectangle) => {
            let mut line = format!(
                "rectangle at {}, {}, {} × {}",
                number(rectangle.origin.x),
                number(rectangle.origin.y),
                number(rectangle.size.width),
                number(rectangle.size.height)
            );
            if let Some(fill) = &rectangle.fill {
                line.push_str(&format!(", filled {}", colour_text(fill)));
            }
            if let Some((width, colour)) = &rectangle.border {
                line.push_str(&format!(
                    ", edged {} wide {}",
                    number(*width),
                    colour_text(colour)
                ));
            }
            line
        }
        DrawCommand::FillPath(path) => format!(
            "shape of {} segments, filled {}",
            path.segments.len(),
            colour_text(&path.color)
        ),
        DrawCommand::StrokePath(path) => format!(
            "line of {} segments, {} wide, {}",
            path.segments.len(),
            number(path.width),
            colour_text(&path.color)
        ),
        DrawCommand::Text(line) => format!(
            "text {:?} at {}, {}, size {}, {}",
            shorten(&line.text),
            number(line.origin.x),
            number(line.origin.y),
            number(line.size),
            colour_text(&line.color)
        ),
    }
}

/// What the Tree pane holds between one drawing and the next.
pub(crate) struct TreeView {
    /// What is being looked for.
    pub(crate) search: String,
    pub(crate) search_focus: FocusHandle,
    /// What is being typed to change the selected node.
    pub(crate) change: String,
    pub(crate) change_focus: FocusHandle,
    /// Why the last change typed was not made.
    said: Option<String>,
    /// Where the list of nodes is scrolled to.
    pub(crate) list: ScrollHandle,
    /// The node the list was last scrolled to show.
    pub(crate) revealed: Option<NodeId>,
    /// Asked for before the page was there, and done once it is: the
    /// first node found is selected, shown in a state, drawn so far.
    want_first: bool,
    want_state: Option<State>,
    want_drawn: Option<usize>,
    want_change: Option<String>,
    /// The size the page area is given, if not what there is room for.
    pub(crate) page_size: Option<(f32, f32)>,
}

impl TreeView {
    pub(crate) fn new(cx: &mut gpui::App) -> Self {
        Self {
            search: String::new(),
            search_focus: cx.focus_handle(),
            change: String::new(),
            change_focus: cx.focus_handle(),
            said: None,
            list: ScrollHandle::new(),
            revealed: None,
            want_first: false,
            want_state: None,
            want_drawn: None,
            want_change: None,
            page_size: None,
        }
    }
}

/// What the pane shows of the selected node beyond its details, read out
/// of the page before anything is drawn.
pub(crate) struct Chosen {
    pub(crate) id: NodeId,
    pub(crate) node: Node,
    pub(crate) changed: Option<String>,
    pub(crate) overruled: Option<String>,
    pub(crate) forced: Option<State>,
    pub(crate) drawn: Option<usize>,
    pub(crate) in_the_past: bool,
}

impl AppView {
    /// What the tools show of node `id`.
    pub(crate) fn chosen(&self, id: NodeId) -> Option<Chosen> {
        Some(Chosen {
            id,
            node: self.tree.node(id)?.clone(),
            changed: self.edits.changed(id),
            overruled: self.edits.overruled(id).map(str::to_owned),
            forced: self
                .forced
                .and_then(|(node, state)| (node == id).then_some(state)),
            drawn: self
                .drawn_to
                .and_then(|(node, count)| (node == id).then_some(count)),
            in_the_past: self.past.is_some(),
        })
    }

    /// Changes a node's text or style in the browser's copy of the page.
    pub(crate) fn change_from_tools(
        &mut self,
        id: NodeId,
        change: Change,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.past.is_some() {
            return Err(
                "An earlier page is shown. Go back to the page as it is now to change it."
                    .to_owned(),
            );
        }
        match change {
            Change::Text(text) => self.edits.set_text(&mut self.tree, id, text)?,
            Change::Style(prop) => self.edits.set_style(&mut self.tree, id, prop)?,
        }
        self.page_edited(cx);
        Ok(())
    }

    /// Gives a node back what the app gave it.
    pub(crate) fn put_back(&mut self, id: NodeId, cx: &mut Context<Self>) {
        if self.past.is_none() {
            self.edits.put_back(&mut self.tree, id);
            self.page_edited(cx);
        }
    }

    fn page_edited(&mut self, cx: &mut Context<Self>) {
        // The text may have changed under the search of the page.
        if let Some(find) = &mut self.find {
            find.search_again(&self.tree);
        }
        self.selection.clear();
        let colour = crate::top_colour(&self.tree);
        if colour != self.page_colour {
            self.page_colour = colour;
            cx.emit(crate::PageColourChanged);
        }
        cx.notify();
    }

    /// Shows a node as it is in a state, or as it is.
    pub(crate) fn force(&mut self, forced: Option<(NodeId, State)>, cx: &mut Context<Self>) {
        self.forced = forced;
        cx.notify();
    }

    /// Draws only the first `count` of a surface's commands, or all.
    pub(crate) fn draw_to(&mut self, drawn: Option<(NodeId, usize)>, cx: &mut Context<Self>) {
        self.drawn_to = drawn;
        cx.notify();
    }

    /// Gives the page this much room, whatever the window has, or with
    /// `None` what the window has. The app sees a window of that size.
    pub(crate) fn set_page_size(&mut self, size: Option<(f32, f32)>, cx: &mut Context<Self>) {
        self.page_size = size;
        cx.notify();
    }
}

impl DevTools {
    /// Does what was asked for before the page was there to do it to,
    /// and keeps the page at the size the tools have for it.
    pub(crate) fn settle(&mut self, cx: &mut Context<Self>) {
        let Some(app) = self.app.clone() else {
            return;
        };
        let view = &mut self.tree_view;
        if view.want_first {
            let found = search(&app.read(cx).tree, &view.search).first().copied();
            if let Some(id) = found {
                view.want_first = false;
                let (state, drawn) = (view.want_state.take(), view.want_drawn.take());
                let typed = view.want_change.take();
                let made = app.update(cx, |app, cx| {
                    app.inspect(Some(id), cx);
                    let made = typed.map(|typed| {
                        change(&typed).and_then(|change| app.change_from_tools(id, change, cx))
                    });
                    if let Some(state) = state {
                        app.force(Some((id, state)), cx);
                    }
                    if let Some(count) = drawn {
                        app.draw_to(Some((id, count)), cx);
                    }
                    made
                });
                if let Some(Err(why)) = made {
                    view.said = Some(why);
                }
            }
        }
        let (size, tab_order) = (self.tree_view.page_size, self.access.tab_order);
        if app.read(cx).page_size != size {
            app.update(cx, |app, cx| app.set_page_size(size, cx));
        }
        if app.read(cx).tab_order != tab_order {
            app.update(cx, |app, cx| app.set_tab_order(tab_order, cx));
        }
    }

    /// Looks for `query` in the tree and selects the first node found,
    /// as soon as there is one.
    pub fn find_node(&mut self, query: &str, cx: &mut Context<Self>) {
        self.tree_view.search = query.chars().take(256).collect();
        self.tree_view.want_first = true;
        cx.notify();
    }

    /// Shows the node that [`find_node`](Self::find_node) selects as it
    /// is while `hovered`, `pressed` or `focused`.
    pub fn show_node_as(&mut self, state: &str) {
        self.tree_view.want_state = State::named(state);
    }

    /// Changes the node that [`find_node`](Self::find_node) selects, as
    /// if `typed` had been typed for it: `background #ffcc00`.
    pub fn change_node(&mut self, typed: &str) {
        self.tree_view.want_change = Some(typed.to_owned());
    }

    /// Draws only the first `count` commands of the surface that
    /// [`find_node`](Self::find_node) selects.
    pub fn draw_node_to(&mut self, count: usize) {
        self.tree_view.want_drawn = Some(count);
    }

    /// Gives the page area a size: `390x844`, or `phone`, `tablet` or
    /// `laptop`. Anything else gives it the room there is.
    pub fn set_page_size(&mut self, size: &str, cx: &mut Context<Self>) {
        self.size_page(page_size(size), cx);
    }

    /// Gives the page area this size, now and for whatever page the
    /// tools look at next.
    fn size_page(&mut self, size: Option<(f32, f32)>, cx: &mut Context<Self>) {
        self.tree_view.page_size = size;
        if let Some(app) = &self.app {
            app.update(cx, |app, cx| app.set_page_size(size, cx));
        }
        cx.notify();
    }

    /// Selects the next node found, or the one before, going round.
    fn step_found(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(app) = self.app.clone() else {
            return;
        };
        let (found, selected) = {
            let app = app.read(cx);
            (search(&app.tree, &self.tree_view.search), app.inspected)
        };
        if found.is_empty() {
            return;
        }
        let at = selected.and_then(|id| found.iter().position(|found| *found == id));
        let next = match (at, forward) {
            (None, true) => 0,
            (None, false) => found.len() - 1,
            (Some(at), true) => (at + 1) % found.len(),
            (Some(at), false) => (at + found.len() - 1) % found.len(),
        };
        app.update(cx, |app, cx| app.inspect(Some(found[next]), cx));
    }

    fn on_tree_search_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "enter" {
            self.step_found(!event.keystroke.modifiers.shift, cx);
            cx.stop_propagation();
            return cx.notify();
        }
        if crate::console_pane::type_into(&mut self.tree_view.search, event, window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_change_key(
        &mut self,
        id: NodeId,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "enter" {
            let made = change(&self.tree_view.change).and_then(|change| match &self.app {
                Some(app) => app.update(cx, |app, cx| app.change_from_tools(id, change, cx)),
                None => Ok(()),
            });
            match made {
                Ok(()) => {
                    self.tree_view.change.clear();
                    self.tree_view.said = None;
                }
                Err(why) => self.tree_view.said = Some(why),
            }
            cx.stop_propagation();
            return cx.notify();
        }
        if crate::console_pane::type_into(&mut self.tree_view.change, event, window, cx) {
            self.tree_view.said = None;
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// The row above the tree: what to look for, and the page's size.
    pub(crate) fn tree_bar(
        &self,
        found: &[NodeId],
        selected: Option<NodeId>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let view = &self.tree_view;
        let count = match (view.search.trim().is_empty(), found.len()) {
            (true, _) => String::new(),
            (false, 0) => "nothing found".to_owned(),
            (false, total) => {
                let at = selected.and_then(|id| found.iter().position(|found| *found == id));
                let more = if total >= MAX_FOUND { " or more" } else { "" };
                match at {
                    Some(at) => format!("{} of {total}{more}", at + 1),
                    None => format!("{total}{more} found; enter goes to the next"),
                }
            }
        };
        let search = crate::storage_pane::field(
            "tree-search",
            &view.search,
            "find by text, label, role or kind",
            &view.search_focus,
            window,
        )
        .flex_none()
        .w(px(280.0))
        .on_key_down(cx.listener(Self::on_tree_search_key))
        .on_click(cx.listener(|this, _, window, cx| {
            window.focus(&this.tree_view.search_focus, cx);
        }));
        let page = view.page_size;
        let mut bar = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(search)
            .child(div().px_2().text_color(rgb(DIM)).child(count))
            .child(div().flex_1())
            .child(div().px_1().text_color(rgb(DIM)).child("Page area"))
            .child(self.button(
                "page-fits",
                "As the window",
                page.is_none(),
                cx,
                |this, cx| {
                    this.size_page(None, cx);
                },
            ));
        for (index, (name, width, height)) in PRESETS.into_iter().enumerate() {
            let id = ["page-phone", "page-tablet", "page-laptop"][index];
            let label = format!("{name} {width} × {height}");
            let lit = page == Some((width, height));
            bar = bar.child(self.button(id, label, lit, cx, move |this, cx| {
                this.size_page(Some((width, height)), cx);
            }));
        }
        bar
    }

    /// Under a node's details: its style, a field to change it with, how
    /// it looks in each state, and what it draws if it is a surface.
    pub(crate) fn node_editing(
        &self,
        chosen: &Chosen,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = chosen.id;
        let node = &chosen.node;
        let heading = |text: &'static str| div().pt_2().text_color(rgb(DIM)).child(text);
        let mut tools = div();

        if !node.style.is_empty() {
            tools = tools.child(heading("style"));
        }
        for (index, prop) in node.style.iter().enumerate() {
            let (name, value) = style_text(prop);
            let line = format!("{name} {value}");
            let typed = line.clone();
            let was_set_here = chosen
                .changed
                .as_ref()
                .is_some_and(|changed| changed.split(", ").any(|set| set == name));
            tools = tools.child(
                div()
                    .id(("style", index))
                    .pl_2()
                    .cursor_pointer()
                    .hover(|line| line.bg(rgb(0x333333)))
                    .when(was_set_here, |line| line.text_color(rgb(AMBER)))
                    // A line clicked is put where it can be changed.
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.tree_view.change = typed.clone();
                        this.tree_view.said = None;
                        window.focus(&this.tree_view.change_focus, cx);
                        cx.notify();
                    }))
                    .child(line),
            );
        }

        if !chosen.in_the_past {
            let field = crate::storage_pane::field(
                "tree-change",
                &self.tree_view.change,
                "background #ffcc00, or text New words",
                &self.tree_view.change_focus,
                window,
            )
            .on_key_down(cx.listener(move |this, event, window, cx| {
                this.on_change_key(id, event, window, cx);
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.tree_view.change_focus, cx);
            }));
            tools = tools
                .child(heading("change it here"))
                .child(div().flex().child(field));
        }
        if let Some(said) = &self.tree_view.said {
            tools = tools.child(div().text_color(rgb(0xe06c75)).child(said.clone()));
        }
        if let Some(changed) = &chosen.changed {
            tools = tools.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_1()
                    .child(div().text_color(rgb(AMBER)).child(format!(
                        "Changed here, in the browser's copy only: {changed}. The app is not told, and what it next sets is what shows."
                    )))
                    .child(
                        self.button("put-back", "Put back", false, cx, move |this, cx| {
                            if let Some(app) = &this.app {
                                app.update(cx, |app, cx| app.put_back(id, cx));
                            }
                        })
                        .flex_none()
                        .border_1()
                        .border_color(rgb(LINE)),
                    ),
            );
        }
        if let Some(overruled) = &chosen.overruled {
            tools = tools.child(div().text_color(rgb(AMBER)).child(overruled.clone()));
        }

        for (state, name, button, label) in [
            (
                State::Hovered,
                "while hovered",
                "as-hovered",
                "Show it hovered",
            ),
            (
                State::Pressed,
                "while pressed",
                "as-pressed",
                "Show it pressed",
            ),
            (
                State::Focused,
                "while focused",
                "as-focused",
                "Show it focused",
            ),
        ] {
            let style = state.style(node);
            if style.is_empty() {
                continue;
            }
            let lit = chosen.forced == Some(state);
            tools = tools
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pt_2()
                        .child(div().text_color(rgb(DIM)).child(name))
                        .child(
                            self.button(button, label, lit, cx, move |this, cx| {
                                if let Some(app) = &this.app {
                                    let forced = (!lit).then_some((id, state));
                                    app.update(cx, |app, cx| app.force(forced, cx));
                                }
                            })
                            .border_1()
                            .border_color(rgb(LINE)),
                        ),
                )
                .children(style.iter().map(|prop| {
                    let (name, value) = style_text(prop);
                    div().pl_2().child(format!("{name} {value}"))
                }));
        }

        if node.kind == NodeKind::Surface && !node.drawing.is_empty() {
            tools = tools.child(self.drawing_steps(chosen, cx));
        }
        tools
    }

    /// What a surface draws, command by command, and how far it is drawn.
    fn drawing_steps(&self, chosen: &Chosen, cx: &mut Context<Self>) -> Div {
        let id = chosen.id;
        let commands = &chosen.node.drawing;
        let total = commands.len();
        let drawn = chosen.drawn.map_or(total, |count| count.min(total));
        let go = move |this: &mut Self, to: Option<usize>, cx: &mut Context<Self>| {
            if let Some(app) = &this.app {
                app.update(cx, |app, cx| app.draw_to(to.map(|count| (id, count)), cx));
            }
        };
        let edged = |button: gpui::Stateful<Div>| button.border_1().border_color(rgb(LINE));
        let state = match chosen.drawn {
            Some(_) => format!("the first {drawn} of {total} drawn"),
            None => format!("all {total} drawn"),
        };
        let steps = div()
            .flex()
            .items_center()
            .gap_1()
            .child(edged(self.button(
                "draw-fewer",
                "◀ One fewer",
                false,
                cx,
                move |this, cx| go(this, Some(drawn.saturating_sub(1)), cx),
            )))
            .child(edged(self.button(
                "draw-more",
                "One more ▶",
                false,
                cx,
                move |this, cx| go(this, Some((drawn + 1).min(total)), cx),
            )))
            .child(edged(self.button(
                "draw-all",
                "All",
                chosen.drawn.is_none(),
                cx,
                move |this, cx| go(this, None, cx),
            )));
        // The commands around the last one drawn.
        let first = drawn
            .saturating_sub(MAX_COMMANDS_LISTED / 2)
            .min(total.saturating_sub(MAX_COMMANDS_LISTED));
        let listed = commands
            .iter()
            .enumerate()
            .skip(first)
            .take(MAX_COMMANDS_LISTED);
        div()
            .child(div().pt_2().text_color(rgb(DIM)).child("drawing"))
            .child(steps)
            .child(div().text_color(rgb(DIM)).child(state))
            .when(first > 0, |list| {
                list.child(
                    div()
                        .text_color(rgb(DIM))
                        .child(format!("… {first} before these")),
                )
            })
            .children(listed.map(|(index, command)| {
                let last_drawn = index + 1 == drawn;
                div()
                    .id(("command", index))
                    .flex()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|line| line.bg(rgb(0x333333)))
                    .when(last_drawn, |line| line.bg(rgb(0x264f78)))
                    .when(index >= drawn, |line| line.text_color(rgb(0x5a5a5a)))
                    // A command clicked is the last one drawn.
                    .on_click(cx.listener(move |this, _, _, cx| {
                        go(this, Some(index + 1), cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(40.0))
                            .flex_none()
                            .text_color(rgb(DIM))
                            .child((index + 1).to_string()),
                    )
                    .child(div().min_w_0().child(command_line(command)))
            }))
            .when(first + MAX_COMMANDS_LISTED < total, |list| {
                list.child(div().text_color(rgb(DIM)).child(format!(
                    "… {} after these",
                    total - first - MAX_COMMANDS_LISTED
                )))
            })
    }
}

/// The nodes found, for telling a row whether it is one of them.
pub(crate) fn as_set(found: &[NodeId]) -> HashSet<NodeId> {
    found.iter().copied().collect()
}

#[cfg(test)]
mod tests {
    use platform_host::{Edges, Role, Semantics};

    use super::*;

    fn page() -> Tree {
        let mut tree = Tree::new();
        let text = |id, text: &str| {
            vec![
                Mutation::CreateNode {
                    id,
                    kind: NodeKind::Text,
                },
                Mutation::SetText {
                    id,
                    text: text.into(),
                },
                Mutation::AppendChild {
                    parent: ROOT,
                    child: id,
                },
            ]
        };
        tree.apply(text(1, "Count")).unwrap();
        tree.apply(text(2, "0")).unwrap();
        tree.apply(vec![
            Mutation::CreateNode {
                id: 3,
                kind: NodeKind::Box,
            },
            Mutation::SetSemantics {
                id: 3,
                semantics: Semantics {
                    role: Role::Button,
                    label: Some("Add one".into()),
                },
            },
            Mutation::SetStyle {
                id: 3,
                style: vec![
                    StyleProp::Padding(Edges {
                        top: 8.0,
                        right: 16.0,
                        bottom: 8.0,
                        left: 16.0,
                    }),
                    StyleProp::Background(Color {
                        r: 0,
                        g: 0,
                        b: 255,
                        a: 255,
                    }),
                ],
            },
            Mutation::AppendChild {
                parent: ROOT,
                child: 3,
            },
        ])
        .unwrap();
        tree
    }

    #[test]
    fn nodes_are_found_by_text_label_role_kind_and_number() {
        let tree = page();
        assert_eq!(search(&tree, "count"), [1]);
        assert_eq!(search(&tree, "ADD"), [3]);
        assert_eq!(search(&tree, "button"), [3]);
        assert_eq!(search(&tree, "text"), [1, 2]);
        // The root is a box too, and comes first, as it does in the page.
        assert_eq!(search(&tree, "box"), [ROOT, 3]);
        assert_eq!(search(&tree, "#2"), [2]);
        assert_eq!(search(&tree, "#20"), [0; 0]);
        assert_eq!(search(&tree, "  "), [0; 0]);
        assert_eq!(search(&tree, "nowhere"), [0; 0]);
    }

    #[test]
    fn a_change_is_read_as_it_is_typed() {
        assert_eq!(
            change("text  New words"),
            Ok(Change::Text("New words".into()))
        );
        assert_eq!(change("text"), Ok(Change::Text(String::new())));
        assert_eq!(change("gap 8"), Ok(Change::Style(StyleProp::Gap(8.0))));
        assert_eq!(change("gap: 8"), Ok(Change::Style(StyleProp::Gap(8.0))));
        assert_eq!(change(" gap=8 "), Ok(Change::Style(StyleProp::Gap(8.0))));
        for wrong in ["", "gap", "gap wide", "colour #fff", "gap inf"] {
            assert!(change(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_change_holds_until_the_app_sets_the_same_thing_again() {
        let mut tree = page();
        let mut edits = Edits::default();
        edits.set_text(&mut tree, 2, "41".into()).unwrap();
        edits.set_style(&mut tree, 3, StyleProp::Gap(4.0)).unwrap();
        let red = Color {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        edits
            .set_style(&mut tree, 3, StyleProp::Background(red))
            .unwrap();
        assert_eq!(tree.node(2).unwrap().text, "41");
        // The property set takes the place of the one the node had.
        let style = &tree.node(3).unwrap().style;
        assert_eq!(style.len(), 3);
        assert_eq!(style[2], StyleProp::Background(red));
        assert_eq!(edits.changed(2).as_deref(), Some("text"));
        assert_eq!(edits.changed(3).as_deref(), Some("gap, background"));

        // A commit about other things leaves the changes be.
        let other = vec![Mutation::SetText {
            id: 1,
            text: "Total".into(),
        }];
        assert_eq!(edits.committed(5, &other), [""; 0]);
        tree.apply(other).unwrap();
        assert_eq!(tree.node(2).unwrap().text, "41");
        assert!(edits.is_changed(2));

        // One that sets the text again wins, and that is said.
        let again = vec![Mutation::SetText {
            id: 2,
            text: "1".into(),
        }];
        let said = edits.committed(6, &again);
        tree.apply(again).unwrap();
        assert_eq!(
            said,
            ["node 2: Commit 6 set it again, so what was put here is gone: text."]
        );
        assert_eq!(tree.node(2).unwrap().text, "1");
        assert!(!edits.is_changed(2));
        assert!(edits.overruled(2).unwrap().contains("Commit 6"));
        // The style changed in the other node is as it was put.
        assert!(edits.is_changed(3));
    }

    #[test]
    fn what_was_changed_can_be_put_back_and_is_forgotten_with_its_node() {
        let mut tree = page();
        let before = tree.node(3).unwrap().style.clone();
        let mut edits = Edits::default();
        edits.set_style(&mut tree, 3, StyleProp::Gap(4.0)).unwrap();
        edits.set_text(&mut tree, 1, "Sum".into()).unwrap();
        edits.put_back(&mut tree, 3);
        assert_eq!(tree.node(3).unwrap().style, before);
        assert!(!edits.is_changed(3));
        edits.put_back(&mut tree, 1);
        assert_eq!(tree.node(1).unwrap().text, "Count");

        // Only text nodes have text, and a node has to be there.
        assert!(edits.set_text(&mut tree, 3, "x".into()).is_err());
        assert!(edits.set_style(&mut tree, 9, StyleProp::Gap(1.0)).is_err());
        assert!(!edits.is_changed(3) && !edits.is_changed(9));

        // A node removed takes its changes with it, and a new node given
        // its number does not inherit them.
        edits.set_text(&mut tree, 2, "41".into()).unwrap();
        let replaced = vec![
            Mutation::Remove { id: 2 },
            Mutation::CreateNode {
                id: 2,
                kind: NodeKind::Text,
            },
        ];
        assert_eq!(edits.committed(7, &replaced), [""; 0]);
        assert!(!edits.is_changed(2));
        edits.set_text(&mut tree, 1, "Sum".into()).unwrap();
        tree.apply(vec![Mutation::Remove { id: 1 }]).unwrap();
        edits.forget_gone(&tree);
        assert!(!edits.is_changed(1));
    }

    #[test]
    fn a_box_is_made_up_of_what_the_style_last_says() {
        let tree = page();
        let made = box_of(&tree.node(3).unwrap().style);
        assert_eq!(made.padding, [8.0, 16.0, 8.0, 16.0]);
        assert_eq!(made.content(100.0, 40.0), (68.0, 24.0));
        assert_eq!(
            made.lines(Some((100.0, 40.0))),
            [
                (
                    "padding".to_owned(),
                    "8 above and below, 16 at the sides".to_owned()
                ),
                ("size".to_owned(), "100 × 40".to_owned()),
                ("room inside".to_owned(), "68 × 24".to_owned()),
            ]
        );
        // Numbers that are no length count as none, and a box cannot
        // hold less than nothing.
        let all = |side| Edges {
            top: side,
            right: side,
            bottom: side,
            left: side,
        };
        let hostile = box_of(&[
            StyleProp::Margin(all(f32::NAN)),
            StyleProp::Padding(all(f32::INFINITY)),
            StyleProp::BorderWidth(-4.0),
            StyleProp::Padding(all(30.0)),
        ]);
        assert_eq!(hostile.margin, [0.0; 4]);
        assert_eq!(hostile.border, 0.0);
        assert_eq!(hostile.content(40.0, 80.0), (0.0, 20.0));
        assert_eq!(box_of(&[]).lines(None), []);
    }

    #[test]
    fn a_page_size_is_read_by_name_or_by_its_sides() {
        assert_eq!(page_size("phone"), Some((390.0, 844.0)));
        assert_eq!(page_size("Laptop"), Some((1280.0, 800.0)));
        assert_eq!(page_size("640x480"), Some((640.0, 480.0)));
        assert_eq!(page_size(" 640 × 480 "), Some((640.0, 480.0)));
        for wrong in ["", "640", "0x480", "640xNaN", "1e9x10", "640x480x2"] {
            assert_eq!(page_size(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn what_a_surface_draws_is_said_in_a_line() {
        use platform_host::{Point, Rectangle, Size, TextLine};
        let black = Color {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let rectangle = DrawCommand::Rectangle(Rectangle {
            origin: Point { x: 10.0, y: 20.25 },
            size: Size {
                width: 100.0,
                height: 40.0,
            },
            corner_radius: 0.0,
            fill: Some(black),
            border: None,
        });
        assert_eq!(
            command_line(&rectangle),
            "rectangle at 10, 20.3, 100 × 40, filled #000000"
        );
        let text = DrawCommand::Text(TextLine {
            origin: Point { x: 0.0, y: 0.0 },
            text: "é".repeat(500),
            size: 14.0,
            weight: 400,
            color: black,
        });
        assert!(command_line(&text).chars().count() < 140);
    }
}
