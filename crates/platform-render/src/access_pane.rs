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

use design::{Glyph, Icon, space};
use gpui::{Context, Div, div, prelude::*, px};
pub(crate) use platform_core::tools::access::tab_stops;
use platform_core::tools::access::{Item, outline};

use crate::devtools::DevTools;
use crate::tool_parts::{faint, toolbar};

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
