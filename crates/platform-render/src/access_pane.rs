//! The developer tools' Accessibility pane: the page as someone who does
//! not see it or does not point at it is given it, and what is wrong with
//! that.
//!
//! What is listed is what the browser tells assistive technology of: the
//! nodes that have a role or a label, the text, the fields, the links and
//! whatever can be pressed, each with the name it goes by. The checks are
//! ones that need no judgement: something to press that has no name or
//! does not say what it is, text too close in colour to what is behind
//! it, and something that hears the pointer and nothing a keyboard does.

use std::collections::HashMap;

use design::{Glyph, Icon, space};
use gpui::{Context, Div, div, prelude::*, px};
use platform_host::{Color, Node, NodeId, NodeKind, ROOT, Role, StyleProp, Tree};

use crate::devtools::{DevTools, role_name, shorten};
use crate::tool_parts::{faint, toolbar};

/// The most rows listed.
const MAX_ITEMS: usize = 1000;
/// The most characters gathered into a name.
const MAX_NAME: usize = 120;
/// The size text is until a style says otherwise.
const TEXT_SIZE: f32 = 16.0;
/// How much lighter or darker text has to be than what is behind it: for
/// most text, and for large text.
const CONTRAST: f32 = 4.5;
const CONTRAST_LARGE: f32 = 3.0;

/// What is wrong with a node for someone using assistive technology or
/// the keyboard.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Problem {
    /// It can be pressed, or is a field or an image, and has nothing to
    /// be called by.
    NoName,
    /// It can be pressed and does not say that it is a button or a link.
    NoRole,
    /// Its text is close in colour to what is behind it: the two colours,
    /// how far apart they are, and how far they need to be.
    LowContrast {
        text: Color,
        behind: Color,
        ratio: f32,
        needs: f32,
    },
    /// It hears the pointer and nothing the keyboard can do.
    PointerOnly,
}

impl Problem {
    pub(crate) fn said(&self) -> String {
        let colour = |colour: &Color| format!("#{:02x}{:02x}{:02x}", colour.r, colour.g, colour.b);
        match self {
            Problem::NoName => {
                "It has nothing to be called by: no label, and no text inside it.".to_owned()
            }
            Problem::NoRole => {
                "It can be pressed but does not say what it is: it has no role, such as button."
                    .to_owned()
            }
            Problem::LowContrast {
                text,
                behind,
                ratio,
                needs,
            } => format!(
                "Its text is hard to read: {} on {} is {:.1} to 1, and text of this size needs {needs} to 1.",
                colour(text),
                colour(behind),
                // Never rounded up to what it falls short of.
                (ratio * 10.0).floor() / 10.0
            ),
            Problem::PointerOnly => {
                "It hears the pointer and nothing else, so nothing the keyboard can do reaches it."
                    .to_owned()
            }
        }
    }
}

/// One thing assistive technology is told of.
#[derive(Debug, PartialEq)]
pub(crate) struct Item {
    pub(crate) id: NodeId,
    /// How many listed things it is inside.
    pub(crate) depth: usize,
    /// What it is said to be.
    pub(crate) role: String,
    /// What it is called.
    pub(crate) name: String,
    /// Where it comes as the tab key goes round, counting from one.
    pub(crate) stop: Option<usize>,
    pub(crate) problems: Vec<Problem>,
}

/// Whether the keyboard can reach a node: what the tab key stops at.
fn is_stop(node: &Node) -> bool {
    node.kind == NodeKind::TextInput || node.listens_click || node.link.is_some()
}

/// The nodes the tab key stops at, in the order it reaches them, which is
/// the order the page has them in.
pub(crate) fn tab_stops(tree: &Tree) -> Vec<NodeId> {
    let mut stops = Vec::new();
    let mut stack = vec![ROOT];
    let mut seen = 0;
    while let Some(id) = stack.pop() {
        seen += 1;
        if seen > tree.len() {
            break;
        }
        let Some(node) = tree.node(id) else {
            continue;
        };
        if is_stop(node) {
            stops.push(id);
        }
        stack.extend(node.children.iter().rev());
    }
    stops
}

/// The text inside a node, its own and that of everything in it, as far
/// as a name goes.
fn text_inside(tree: &Tree, id: NodeId) -> String {
    let mut text = String::new();
    let mut stack = vec![id];
    let mut seen = 0;
    while let Some(id) = stack.pop() {
        seen += 1;
        if seen > tree.len() || text.len() >= MAX_NAME {
            break;
        }
        let Some(node) = tree.node(id) else {
            continue;
        };
        if node.kind == NodeKind::Text && !node.text.trim().is_empty() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(node.text.trim());
        }
        stack.extend(node.children.iter().rev());
    }
    shorten(&text)
}

/// One colour over another, by how solid the upper one is.
fn over(upper: Color, solid: f32, under: Color) -> Color {
    let part = (f32::from(upper.a) / 255.0 * solid).clamp(0.0, 1.0);
    let mix = |upper: u8, under: u8| {
        (f32::from(upper) * part + f32::from(under) * (1.0 - part)).round() as u8
    };
    Color {
        r: mix(upper.r, under.r),
        g: mix(upper.g, under.g),
        b: mix(upper.b, under.b),
        a: 255,
    }
}

/// How light a colour is to the eye, from 0 for black to 1 for white.
fn lightness(colour: Color) -> f32 {
    let part = |part: u8| {
        let part = f32::from(part) / 255.0;
        match part <= 0.04045 {
            true => part / 12.92,
            false => ((part + 0.055) / 1.055).powf(2.4),
        }
    };
    0.2126 * part(colour.r) + 0.7152 * part(colour.g) + 0.0722 * part(colour.b)
}

/// How far apart two colours are in lightness: 1 to 1 for the same, 21 to
/// 1 for black on white.
pub(crate) fn contrast(one: Color, other: Color) -> f32 {
    let (one, other) = (lightness(one), lightness(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

/// What a node's text is drawn with, which what is inside it inherits.
#[derive(Clone, Copy)]
struct Drawn {
    text: Color,
    size: f32,
    weight: u16,
    /// What is behind it, as one solid colour.
    behind: Color,
    /// How solid it and everything in it is.
    solid: f32,
    /// How many listed things it is inside.
    depth: usize,
}

/// The page as assistive technology is given it, in the page's order,
/// and whether there was more of it than is listed.
pub(crate) fn outline(tree: &Tree) -> (Vec<Item>, bool) {
    let stops: HashMap<NodeId, usize> = tab_stops(tree)
        .into_iter()
        .enumerate()
        .map(|(index, id)| (id, index + 1))
        .collect();
    let start = Drawn {
        text: Color {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        },
        size: TEXT_SIZE,
        weight: 400,
        behind: Color {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        },
        solid: 1.0,
        depth: 0,
    };
    let mut items = Vec::new();
    let mut stack = vec![(ROOT, start)];
    let mut seen = 0;
    while let Some((id, mut drawn)) = stack.pop() {
        seen += 1;
        if seen > tree.len() {
            break;
        }
        let Some(node) = tree.node(id) else {
            continue;
        };
        for prop in &node.style {
            match prop {
                StyleProp::Opacity(opacity) if opacity.is_finite() => {
                    drawn.solid *= opacity.clamp(0.0, 1.0);
                }
                StyleProp::TextColor(colour) => drawn.text = *colour,
                StyleProp::TextSize(size) if size.is_finite() => drawn.size = *size,
                StyleProp::TextWeight(weight) => drawn.weight = *weight,
                _ => {}
            }
        }
        // The background comes after the opacity it is drawn with,
        // wherever in the style each is written.
        for prop in &node.style {
            if let StyleProp::Background(colour) = prop {
                drawn.behind = over(*colour, drawn.solid, drawn.behind);
            }
        }
        if let Some(item) = item(tree, id, node, &drawn, stops.get(&id).copied()) {
            if items.len() >= MAX_ITEMS {
                return (items, true);
            }
            items.push(item);
            drawn.depth += 1;
        }
        stack.extend(node.children.iter().rev().map(|child| (*child, drawn)));
    }
    (items, false)
}

/// What is said of one node, if anything is.
fn item(tree: &Tree, id: NodeId, node: &Node, drawn: &Drawn, stop: Option<usize>) -> Option<Item> {
    let semantics = node.semantics.as_ref();
    let said_role = semantics.and_then(|semantics| role_name(semantics.role));
    let label = semantics
        .and_then(|semantics| semantics.label.as_deref())
        .map(str::trim)
        .filter(|label| !label.is_empty());
    let pressable = node.listens_click || node.link.is_some();
    let has_text = node.kind == NodeKind::Text && !node.text.trim().is_empty();
    let pointer_only = node.listens_pointer && !pressable;
    let told = said_role.is_some()
        || label.is_some()
        || pressable
        || has_text
        || pointer_only
        || node.kind == NodeKind::TextInput;
    if !told {
        return None;
    }
    let role = match (&said_role, node.kind) {
        (Some(role), _) => role.clone(),
        (None, NodeKind::TextInput) => "text input".to_owned(),
        (None, _) if node.link.is_some() => "link".to_owned(),
        (None, NodeKind::Text) => "text".to_owned(),
        (None, NodeKind::Surface) => "surface".to_owned(),
        (None, _) => "no role".to_owned(),
    };
    let inside = match node.kind {
        // What a field holds is its value, not what it is called.
        NodeKind::TextInput => String::new(),
        _ => text_inside(tree, id),
    };
    let name = match label {
        Some(label) => shorten(label),
        None => inside,
    };

    let mut problems = Vec::new();
    let is_image = semantics.is_some_and(|semantics| semantics.role == Role::Image);
    let needs_name = pressable || is_image || node.kind == NodeKind::TextInput;
    if needs_name && name.is_empty() {
        problems.push(Problem::NoName);
    }
    if node.listens_click && said_role.is_none() && node.link.is_none() {
        problems.push(Problem::NoRole);
    }
    if pointer_only {
        problems.push(Problem::PointerOnly);
    }
    if has_text {
        let text = over(drawn.text, drawn.solid, drawn.behind);
        let ratio = contrast(text, drawn.behind);
        let large = drawn.size >= 24.0 || (drawn.size >= 18.66 && drawn.weight >= 700);
        let needs = if large { CONTRAST_LARGE } else { CONTRAST };
        if ratio < needs {
            problems.push(Problem::LowContrast {
                text,
                behind: drawn.behind,
                ratio,
                needs,
            });
        }
    }
    Some(Item {
        id,
        depth: drawn.depth,
        role,
        name,
        stop,
        problems,
    })
}

/// How the pane is being looked at.
#[derive(Default)]
pub(crate) struct AccessView {
    /// Whether only what has something wrong with it is listed.
    pub(crate) only_problems: bool,
    /// Whether the page shows where the tab key stops, in order.
    pub(crate) tab_order: bool,
}

impl DevTools {
    /// Numbers what the tab key stops at, on the page, or stops doing so.
    pub fn show_tab_order(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.access.tab_order = shown;
        if let Some(app) = &self.app {
            app.update(cx, |app, cx| app.set_tab_order(shown, cx));
        }
        cx.notify();
    }

    /// The Accessibility pane.
    pub(crate) fn render_access(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let Some(app) = self.app.clone() else {
            return div();
        };
        let (items, cut_short, selected) = {
            let app = app.read(cx);
            let (items, cut_short) = outline(&app.tree);
            (items, cut_short, app.inspected)
        };
        let wrong: usize = items.iter().map(|item| item.problems.len()).sum();
        let stops = items.iter().filter(|item| item.stop.is_some()).count();
        let count = |count: usize, one: &str, many: &str| match count {
            1 => format!("1 {one}"),
            count => format!("{count} {many}"),
        };
        let summary = format!(
            "{} said to assistive technology, {} the tab key stops at, {}",
            count(items.len(), "thing", "things"),
            stops,
            match wrong {
                0 => "nothing found wrong".to_owned(),
                wrong => count(wrong, "thing found wrong", "things found wrong"),
            }
        );
        let (only_problems, tab_order) = (self.access.only_problems, self.access.tab_order);
        let bar = toolbar(theme)
            .flex_wrap()
            .child(self.button(
                "access-problems",
                "Only what is wrong",
                only_problems,
                cx,
                move |this, _| this.access.only_problems = !only_problems,
            ))
            .child(self.button(
                "access-tab-order",
                "Show the tab order on the page",
                tab_order,
                cx,
                move |this, cx| this.show_tab_order(!tab_order, cx),
            ))
            .child(
                div()
                    .px(space::BASE)
                    .text_color(if wrong == 0 { theme.dim } else { theme.danger })
                    .child(summary),
            );

        let listed: Vec<Item> = items
            .into_iter()
            .filter(|item| !only_problems || !item.problems.is_empty())
            .collect();
        let nothing = listed.is_empty();
        let list = div()
            .id("access")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py(design::space::TIGHT)
            .when(nothing, |list| {
                list.child(div().px(space::PANEL).text_color(theme.dim).child(if only_problems {
                    "Nothing was found wrong. Only what can be checked without judgement is: names, roles, the colours of text, and what the keyboard reaches."
                } else {
                    "The page says nothing to assistive technology yet."
                }))
            })
            .children(listed.into_iter().map(|item| {
                let id = item.id;
                // Only what is wrong is listed flat: what each is inside
                // may not be there to be inside.
                let depth = if only_problems { 0 } else { item.depth };
                let name = match item.name.is_empty() {
                    true => "(no name)".to_owned(),
                    false => format!("{:?}", item.name),
                };
                div()
                    .id(("said", id as usize))
                    .pl(px(12.0 + depth as f32 * 14.0))
                    .pr(design::space::PANEL)
                    .cursor_pointer()
                    .when(selected == Some(id), |row| row.bg(theme.selection))
                    .when(selected != Some(id), |row| {
                        row.hover(|row| row.bg(theme.hover))
                    })
                    // A row clicked is the node selected, in the page and
                    // in the Tree pane.
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(app) = &this.app {
                            app.update(cx, |app, cx| app.inspect(Some(id), cx));
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .gap(space::BASE)
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(match item.role.as_str() {
                                        "no role" => theme.danger,
                                        _ => theme.accent,
                                    })
                                    .child(item.role),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .when(item.name.is_empty(), |name| name.text_color(theme.dim))
                                    .child(name),
                            )
                            .children(item.stop.map(|stop| {
                                faint(format!("tab stop {stop}"), theme).flex_none()
                            }))
                            .child(
                                faint(format!("#{id}"), theme).flex_none(),
                            ),
                    )
                    .children(item.problems.iter().map(|problem| {
                        div()
                            .flex()
                            .gap(space::TIGHT)
                            .pl(space::WIDE)
                            .text_color(theme.danger)
                            .child(
                                div()
                                    .flex_none()
                                    .pt(space::TIGHT)
                                    .child(Glyph::new(Icon::Warning, theme.danger).small()),
                            )
                            .child(div().min_w_0().child(problem.said()))
                    }))
            }))
            .when(cut_short, |list| {
                list.child(faint("The page says more than is listed.", theme).px(space::PANEL))
            });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(bar)
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use platform_host::{EventKind, Mutation, Semantics};

    use super::*;

    const fn grey(level: u8) -> Color {
        Color {
            r: level,
            g: level,
            b: level,
            a: 255,
        }
    }

    /// A node in the root, or in `parent`.
    fn node(tree: &mut Tree, id: NodeId, kind: NodeKind, parent: NodeId) {
        tree.apply(vec![
            Mutation::CreateNode { id, kind },
            Mutation::AppendChild { parent, child: id },
        ])
        .unwrap();
    }

    fn text(tree: &mut Tree, id: NodeId, text: &str, parent: NodeId) {
        node(tree, id, NodeKind::Text, parent);
        let text = text.into();
        tree.apply(vec![Mutation::SetText { id, text }]).unwrap();
    }

    fn called(tree: &mut Tree, id: NodeId, role: Role, label: Option<&str>) {
        let semantics = Semantics {
            role,
            label: label.map(str::to_owned),
        };
        tree.apply(vec![Mutation::SetSemantics { id, semantics }])
            .unwrap();
    }

    fn listen(tree: &mut Tree, id: NodeId, kind: EventKind) {
        tree.apply(vec![Mutation::Listen { id, kind }]).unwrap();
    }

    fn style(tree: &mut Tree, id: NodeId, style: Vec<StyleProp>) {
        tree.apply(vec![Mutation::SetStyle { id, style }]).unwrap();
    }

    fn problems(tree: &Tree, id: NodeId) -> Vec<Problem> {
        let (items, _) = outline(tree);
        let item = items.into_iter().find(|item| item.id == id);
        item.map(|item| item.problems).unwrap_or_default()
    }

    #[test]
    fn the_page_is_listed_as_it_is_said_with_what_each_thing_is_called() {
        let mut tree = Tree::new();
        text(&mut tree, 1, "Count", ROOT);
        called(&mut tree, 1, Role::Heading, None);
        // A button named by the text in it, and a box that says nothing.
        node(&mut tree, 2, NodeKind::Box, ROOT);
        node(&mut tree, 3, NodeKind::Box, 2);
        called(&mut tree, 3, Role::Button, None);
        listen(&mut tree, 3, EventKind::Click);
        text(&mut tree, 4, "Add one", 3);
        node(&mut tree, 5, NodeKind::TextInput, ROOT);
        called(&mut tree, 5, Role::None, Some("Your name"));

        let (items, cut_short) = outline(&tree);
        assert!(!cut_short);
        let said: Vec<_> = items
            .iter()
            .map(|item| {
                (
                    item.id,
                    item.depth,
                    item.role.as_str(),
                    item.name.as_str(),
                    item.stop,
                )
            })
            .collect();
        assert_eq!(
            said,
            [
                (1, 0, "heading", "Count", None),
                (3, 0, "button", "Add one", Some(1)),
                (4, 1, "text", "Add one", None),
                (5, 0, "text input", "Your name", Some(2)),
            ]
        );
        assert!(items.iter().all(|item| item.problems.is_empty()));
        assert_eq!(tab_stops(&tree), [3, 5]);
    }

    #[test]
    fn what_can_be_pressed_needs_a_name_and_a_role() {
        let mut tree = Tree::new();
        // Pressable, with neither.
        node(&mut tree, 1, NodeKind::Box, ROOT);
        listen(&mut tree, 1, EventKind::Click);
        assert_eq!(problems(&tree, 1), [Problem::NoName, Problem::NoRole]);
        // A label names it; a role says what it is.
        called(&mut tree, 1, Role::Button, Some("Close"));
        assert_eq!(problems(&tree, 1), []);
        // A label of spaces is no name.
        called(&mut tree, 1, Role::Button, Some("  "));
        assert_eq!(problems(&tree, 1), [Problem::NoName]);

        // A link says what it is by being one, and is named by its text.
        node(&mut tree, 2, NodeKind::Box, ROOT);
        let url = Some("/about".to_owned());
        tree.apply(vec![Mutation::SetLink { id: 2, url }]).unwrap();
        assert_eq!(problems(&tree, 2), [Problem::NoName]);
        text(&mut tree, 3, "About", 2);
        assert_eq!(problems(&tree, 2), []);

        // A field and an image need a label: nothing inside names them.
        node(&mut tree, 4, NodeKind::TextInput, ROOT);
        assert_eq!(problems(&tree, 4), [Problem::NoName]);
        node(&mut tree, 5, NodeKind::Surface, ROOT);
        called(&mut tree, 5, Role::Image, None);
        assert_eq!(problems(&tree, 5), [Problem::NoName]);

        // A surface that hears only the pointer leaves the keyboard out.
        node(&mut tree, 6, NodeKind::Surface, ROOT);
        called(&mut tree, 6, Role::Image, Some("Drawing pad"));
        listen(&mut tree, 6, EventKind::Pointer);
        assert_eq!(problems(&tree, 6), [Problem::PointerOnly]);
    }

    #[test]
    fn text_is_checked_against_what_is_behind_it() {
        assert!((contrast(grey(0), grey(255)) - 21.0).abs() < 0.01);
        assert!((contrast(grey(255), grey(255)) - 1.0).abs() < 0.01);
        // The grey that just passes on white, and the one that just fails.
        assert!(contrast(grey(0x76), grey(255)) >= 4.5);
        assert!(contrast(grey(0x77), grey(255)) < 4.5);

        let mut tree = Tree::new();
        node(&mut tree, 1, NodeKind::Box, ROOT);
        text(&mut tree, 2, "Hard to read", 1);
        // Black on white, as a page starts.
        assert_eq!(problems(&tree, 2), []);
        // The colour is inherited from the box the text is in.
        style(&mut tree, 1, vec![StyleProp::TextColor(grey(0x99))]);
        let found = problems(&tree, 2);
        let [Problem::LowContrast { ratio, needs, .. }] = found[..] else {
            panic!("{found:?}");
        };
        assert!(ratio > 2.8 && ratio < 2.9 && needs == 4.5, "{ratio}");
        assert!(found[0].said().contains("#999999 on #ffffff is 2.8 to 1"));
        // Large text may be closer to what is behind it; not this close.
        style(
            &mut tree,
            2,
            vec![StyleProp::TextSize(32.0), StyleProp::TextColor(grey(0x90))],
        );
        assert_eq!(problems(&tree, 2), []);
        style(&mut tree, 2, vec![StyleProp::TextColor(grey(0x99))]);
        style(&mut tree, 1, vec![StyleProp::Background(grey(0x20))]);
        // On a dark box the same grey is far enough from it.
        assert_eq!(problems(&tree, 2), []);
        // Faded text is nearer to what is behind it than its colour says.
        style(
            &mut tree,
            2,
            vec![StyleProp::TextColor(grey(0)), StyleProp::Opacity(0.3)],
        );
        style(&mut tree, 1, vec![]);
        assert!(matches!(
            problems(&tree, 2)[..],
            [Problem::LowContrast { .. }]
        ));
        // Numbers that are no opacity or size change nothing.
        style(
            &mut tree,
            2,
            vec![StyleProp::Opacity(f32::NAN), StyleProp::TextSize(f32::NAN)],
        );
        assert_eq!(problems(&tree, 2), []);
    }
}
