//! Developer tools for an app or document: its tree, node by node, and a log
//! of what it and the browser have said to each other.
//!
//! Everything shown here is what the browser already holds. The app is not
//! asked anything and cannot tell that it is being looked at.

use std::collections::HashSet;

use gpui::{
    Context, Entity, FontWeight, SharedString, Subscription, Window, div, prelude::*, px, rgb,
};
use platform_host::{Event, Mutation, Node, NodeId, NodeKind, ROOT, StyleProp, Tree};

use crate::AppView;

/// The most log entries kept; older ones are dropped.
pub(crate) const MAX_ENTRIES: usize = 500;
/// The most rows of the tree shown at once.
const MAX_ROWS: usize = 1000;
/// The most characters of a node's text shown.
const MAX_TEXT: usize = 80;

/// One line of the log.
pub(crate) struct Entry {
    pub(crate) text: String,
    /// How many times in a row this happened.
    pub(crate) times: u32,
}

impl Entry {
    fn new(text: String) -> Self {
        Self { text, times: 1 }
    }

    pub(crate) fn commit(number: u64, batch: &[Mutation]) -> Self {
        // How many of each kind of change, in the order they first appear.
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for mutation in batch {
            let name = match mutation {
                Mutation::CreateNode { .. } => "create",
                Mutation::SetText { .. } => "text",
                Mutation::SetStyle { .. } => "style",
                Mutation::SetStateStyle { .. } => "state style",
                Mutation::SetSemantics { .. } => "semantics",
                Mutation::SetDrawing { .. } => "drawing",
                Mutation::SetLink { .. } => "link",
                Mutation::AppendChild { .. } => "append",
                Mutation::InsertBefore { .. } => "insert",
                Mutation::Remove { .. } => "remove",
                Mutation::Listen { .. } => "listen",
                Mutation::Unlisten { .. } => "unlisten",
            };
            match counts.iter_mut().find(|(known, _)| *known == name) {
                Some((_, count)) => *count += 1,
                None => counts.push((name, 1)),
            }
        }
        let kinds: Vec<String> = counts
            .iter()
            .map(|(name, count)| format!("{count} {name}"))
            .collect();
        let detail = match kinds.is_empty() {
            true => "nothing changed".to_owned(),
            false => kinds.join(", "),
        };
        // The number is left out of the text so that a run of identical
        // commits folds into one line.
        let _ = number;
        Self::new(format!("← commit: {detail}"))
    }

    pub(crate) fn event(node: NodeId, event: &Event) -> Self {
        let what = match event {
            Event::Click => "click".to_owned(),
            Event::TextChanged(text) => format!("text-changed {:?}", shorten(text)),
            Event::Resized(size) => format!("resized {} × {}", size.width, size.height),
            Event::PointerDown(at) => format!("pointer-down at {}, {}", at.x, at.y),
            Event::PointerUp(at) => format!("pointer-up at {}, {}", at.x, at.y),
            // Where it moved to is left out, so that a drag is one line.
            Event::PointerMoved(_) => "pointer-moved".to_owned(),
        };
        Self::new(format!("→ node {node}: {what}"))
    }

    pub(crate) fn stopped(reason: &str) -> Self {
        Self::new(format!("✕ stopped: {reason}"))
    }
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

fn kind_name(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Box => "box",
        NodeKind::Text => "text",
        NodeKind::Scroll => "scroll",
        NodeKind::TextInput => "text-input",
        NodeKind::Surface => "surface",
    }
}

/// A role's name as the interface spells it, or `None` for no role.
fn role_name(role: platform_host::Role) -> Option<String> {
    use platform_host::Role;
    Some(
        match role {
            Role::None => return None,
            Role::Button => "button",
            Role::Heading => "heading",
            Role::Label => "label",
            Role::Link => "link",
            Role::List => "list",
            Role::ListItem => "list-item",
            Role::Group => "group",
            Role::Image => "image",
        }
        .to_owned(),
    )
}

/// A style property as the interface names it: `padding(edges { .. })`.
fn style_line(prop: &StyleProp) -> String {
    format!("{prop:?}").replace("StyleProp::", "")
}

#[derive(Clone, Copy, PartialEq)]
enum Pane {
    Tree,
    Log,
}

/// One row of the tree pane.
struct Row {
    id: NodeId,
    depth: usize,
    label: String,
    has_children: bool,
    collapsed: bool,
    selected: bool,
}

/// The developer tools for one app view.
pub struct DevTools {
    app: Entity<AppView>,
    pane: Pane,
    /// Nodes whose children are folded away in the tree pane.
    collapsed: HashSet<NodeId>,
    _watch: Subscription,
}

impl DevTools {
    pub fn new(app: Entity<AppView>, cx: &mut Context<Self>) -> Self {
        // Shown again whenever the page changes.
        let watch = cx.observe(&app, |_, _, cx| cx.notify());
        Self {
            app,
            pane: Pane::Tree,
            collapsed: HashSet::new(),
            _watch: watch,
        }
    }

    /// The app these tools are looking at.
    pub fn app(&self) -> &Entity<AppView> {
        &self.app
    }

    fn rows(&self, tree: &Tree, selected: Option<NodeId>) -> (Vec<Row>, bool) {
        let mut rows = Vec::new();
        let mut stack = vec![(ROOT, 0)];
        while let Some((id, depth)) = stack.pop() {
            if rows.len() >= MAX_ROWS {
                return (rows, true);
            }
            let Some(node) = tree.node(id) else {
                continue;
            };
            let collapsed = self.collapsed.contains(&id);
            rows.push(Row {
                id,
                depth,
                label: row_label(id, node),
                has_children: !node.children.is_empty(),
                collapsed,
                selected: selected == Some(id),
            });
            if !collapsed {
                stack.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        (rows, false)
    }
}

fn row_label(id: NodeId, node: &Node) -> String {
    let mut label = format!("{} #{id}", kind_name(node.kind));
    if id == ROOT {
        label.push_str(" (root)");
    }
    if !node.text.is_empty() {
        label.push_str(&format!(" {:?}", shorten(&node.text)));
    }
    if let Some(role) = node
        .semantics
        .as_ref()
        .and_then(|semantics| role_name(semantics.role))
    {
        label.push_str(&format!(" [{role}]"));
    }
    if node.link.is_some() {
        label.push_str(" → link");
    }
    label
}

/// What is known about a node, as names and values.
fn details(id: NodeId, node: &Node, tree: &Tree, app: &AppView) -> Vec<(String, String)> {
    let mut lines = vec![("node".to_owned(), format!("{} #{id}", kind_name(node.kind)))];
    let mut add = |name: &str, value: String| lines.push((name.to_owned(), value));
    if let Some(parent) = tree.parent(id) {
        add("inside", format!("#{parent}"));
    }
    if !node.children.is_empty() {
        add("children", node.children.len().to_string());
    }
    if let Some(bounds) = app.inspected_bounds {
        let zoom = app.zoom;
        let number = |pixels: gpui::Pixels| (f32::from(pixels) / zoom * 10.0).round() / 10.0;
        add(
            "size",
            format!(
                "{} × {}",
                number(bounds.size.width),
                number(bounds.size.height)
            ),
        );
    }
    if !node.text.is_empty() {
        add("text", format!("{:?}", shorten(&node.text)));
    }
    if let Some(link) = &node.link {
        add("link", link.clone());
    }
    if let Some(semantics) = &node.semantics {
        if let Some(role) = role_name(semantics.role) {
            add("role", role);
        }
        if let Some(label) = &semantics.label {
            add("label", format!("{:?}", shorten(label)));
        }
    }
    let listens: Vec<&str> = [
        (node.listens_click, "click"),
        (node.listens_text_changed, "text-changed"),
        (node.listens_resized, "resized"),
        (node.listens_pointer, "pointer"),
    ]
    .iter()
    .filter_map(|&(listens, name)| listens.then_some(name))
    .collect();
    if !listens.is_empty() {
        add("listens for", listens.join(", "));
    }
    if node.kind == NodeKind::Surface {
        add("drawing", format!("{} commands", node.drawing.len()));
    }
    for (name, style) in [
        ("style", &node.style),
        ("while hovered", &node.hover_style),
        ("while pressed", &node.active_style),
        ("while focused", &node.focus_style),
    ] {
        for (index, prop) in style.iter().enumerate() {
            add(if index == 0 { name } else { "" }, style_line(prop));
        }
    }
    lines
}

impl Render for DevTools {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Everything is read out of the app first, then drawn.
        let app = self.app.read(cx);
        let picking = app.picking;
        let selected = app.inspected;
        let (rows, cut_short) = self.rows(&app.tree, selected);
        let detail = selected
            .and_then(|id| Some((id, app.tree.node(id)?)))
            .map(|(id, node)| details(id, node, &app.tree, app));
        let log: Vec<SharedString> = app
            .journal
            .iter()
            .map(|entry| match entry.times {
                1 => entry.text.clone().into(),
                times => format!("{}  ×{times}", entry.text).into(),
            })
            .collect();
        let plural = |count: u64, one: &str| match count {
            1 => format!("1 {one}"),
            count => format!("{count} {one}s"),
        };
        let summary = format!(
            "{}, {}",
            plural(app.tree.len() as u64, "node"),
            plural(app.commits, "commit")
        );
        let stopped = app.stopped.clone();

        let tab = |this: &Self, label: &'static str, pane: Pane, cx: &mut Context<Self>| {
            div()
                .id(label)
                .px_3()
                .py_1()
                .cursor_pointer()
                .when(this.pane == pane, |tab| {
                    tab.bg(rgb(0x1a1a1a)).text_color(rgb(0xffffff))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pane = pane;
                    cx.notify();
                }))
                .child(label)
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .bg(rgb(0x2a2a2a))
            .border_b_1()
            .border_color(rgb(0x3a3a3a))
            .child(tab(self, "Tree", Pane::Tree, cx))
            .child(tab(self, "Log", Pane::Log, cx))
            .child(
                div()
                    .id("pick")
                    .mx_2()
                    .px_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(picking, |pick| {
                        pick.bg(rgb(0x4a90d9)).text_color(rgb(0xffffff))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pane = Pane::Tree;
                        this.app.update(cx, |app, cx| app.set_picking(!picking, cx));
                    }))
                    .child(if picking {
                        "Click a node in the page…"
                    } else {
                        "Pick a node"
                    }),
            )
            .child(div().flex_1())
            .child(div().px_3().text_color(rgb(0x8a8a8a)).child(summary));

        let body = match self.pane {
            Pane::Tree => {
                let tree =
                    div()
                        .id("tree")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .py_1()
                        .children(rows.into_iter().map(|row| {
                            let id = row.id;
                            let arrow = match (row.has_children, row.collapsed) {
                                (false, _) => " ",
                                (true, true) => "▸",
                                (true, false) => "▾",
                            };
                            div()
                                .id(("row", id as usize))
                                .flex()
                                .gap_1()
                                .pl(px(8.0 + row.depth as f32 * 14.0))
                                .cursor_pointer()
                                .when(row.selected, |line| line.bg(rgb(0x264f78)))
                                .hover(|line| line.bg(rgb(0x333333)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.app.update(cx, |app, cx| app.inspect(Some(id), cx));
                                }))
                                .child(
                                    div()
                                        .id(("fold", id as usize))
                                        .w_3()
                                        .flex_none()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.collapsed.remove(&id) {
                                                this.collapsed.insert(id);
                                            }
                                            cx.stop_propagation();
                                            cx.notify();
                                        }))
                                        .child(arrow),
                                )
                                .child(div().whitespace_nowrap().child(row.label))
                        }))
                        .when(cut_short, |tree| {
                            tree.child(div().px_3().text_color(rgb(0x8a8a8a)).child(
                                "More nodes than are listed; fold some away to see the rest.",
                            ))
                        });
                let lines = detail.unwrap_or_else(|| {
                    vec![(String::new(), "Select a node to see what it is.".to_owned())]
                });
                let detail = div()
                    .id("detail")
                    .w(px(360.0))
                    .flex_none()
                    .h_full()
                    .overflow_y_scroll()
                    .border_l_1()
                    .border_color(rgb(0x3a3a3a))
                    .p_2()
                    .children(lines.into_iter().map(|(name, value)| {
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(96.0))
                                    .flex_none()
                                    .text_color(rgb(0x8a8a8a))
                                    .child(name),
                            )
                            .child(div().min_w_0().child(value))
                    }));
                div().flex().flex_1().min_h_0().child(tree).child(detail)
            }
            Pane::Log => div().flex().flex_1().min_h_0().child(
                div()
                    .id("log")
                    .size_full()
                    .overflow_y_scroll()
                    .p_2()
                    .when(log.is_empty(), |pane| {
                        pane.child(div().text_color(rgb(0x8a8a8a)).child("Nothing yet."))
                    })
                    // Newest first, so that what just happened is in view.
                    .children(log.into_iter().rev().map(|line| div().child(line))),
            ),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(0x1e1e1e))
            .text_color(rgb(0xd0d0d0))
            .text_xs()
            .font_family("Menlo")
            .child(header)
            .children(stopped.map(|reason| {
                div()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .bg(rgb(0x5a1d1d))
                    .font_weight(FontWeight::BOLD)
                    .child(reason)
            }))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use platform_host::{EventKind, Point};

    use super::*;

    #[test]
    fn a_commit_is_summed_up_by_kind_of_change() {
        let batch = vec![
            Mutation::CreateNode {
                id: 1,
                kind: NodeKind::Text,
            },
            Mutation::SetText {
                id: 1,
                text: "a".into(),
            },
            Mutation::CreateNode {
                id: 2,
                kind: NodeKind::Box,
            },
            Mutation::Listen {
                id: 2,
                kind: EventKind::Click,
            },
        ];
        assert_eq!(
            Entry::commit(1, &batch).text,
            "← commit: 2 create, 1 text, 1 listen"
        );
        assert_eq!(Entry::commit(2, &[]).text, "← commit: nothing changed");
    }

    #[test]
    fn events_are_described_and_long_text_is_cut() {
        assert_eq!(Entry::event(3, &Event::Click).text, "→ node 3: click");
        let moved = Event::PointerMoved(Point { x: 1.0, y: 2.0 });
        // Every move reads the same, so a drag folds into one line.
        assert_eq!(Entry::event(3, &moved).text, "→ node 3: pointer-moved");
        let typed = Entry::event(4, &Event::TextChanged("é".repeat(200))).text;
        assert!(typed.ends_with("…\""), "{typed}");
        assert!(typed.chars().count() < 120, "{typed}");
    }
}
