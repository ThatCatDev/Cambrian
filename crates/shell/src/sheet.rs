//! The browser's own screens, shown in the page's place: where the user
//! has been, the pages they marked, and what they have chosen.

use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
use prefs::SEARCHERS;

/// The most rows a list shows; the field at its top narrows it.
const MAX_ROWS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sheet {
    History,
    Bookmarks,
    Settings,
}

/// How long ago, in the words a list of visits is divided by.
pub fn when(last: u64, now: u64) -> &'static str {
    match now.saturating_sub(last) {
        0..3_600 => "In the last hour",
        3_600..86_400 => "In the last day",
        86_400..604_800 => "In the last week",
        _ => "Earlier",
    }
}

/// Whether every word of `wanted` is somewhere in the address or the title.
pub fn matches(wanted: &str, url: &str, title: &str) -> bool {
    let (url, title) = (url.to_lowercase(), title.to_lowercase());
    wanted
        .to_lowercase()
        .split_whitespace()
        .all(|word| url.contains(word) || title.contains(word))
}

impl Browser {
    pub(crate) fn show_sheet(&mut self, sheet: Sheet, window: &mut Window, cx: &mut Context<Self>) {
        let field = match sheet {
            Sheet::Settings => self.prefs.borrow().home().to_owned(),
            Sheet::History | Sheet::Bookmarks => String::new(),
        };
        self.sheet = Some(sheet);
        self.sheet_edit = TextEdit::new(field);
        self.address_draft = None;
        self.page_menu = None;
        window.focus(&self.sheet_focus, cx);
        cx.notify();
    }

    pub(crate) fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet.take().is_some() {
            window.focus(&self.page_focus, cx);
            cx.notify();
        }
    }

    /// Marks the page the active tab shows, or takes its mark away.
    pub(crate) fn toggle_bookmark(&mut self, cx: &mut Context<Self>) {
        let tab = self.active_tab();
        let url = tab.display_url();
        if url != NEW_TAB_URL {
            self.prefs.borrow_mut().toggle_bookmark(url, tab.label());
        }
        cx.notify();
    }

    fn go_from_sheet(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.close_sheet(window, cx);
        self.navigate(self.active, url, false, window, cx);
    }

    /// The home page becomes what the field says, read as the address bar
    /// would read it.
    fn keep_home(&mut self, cx: &mut Context<Self>) {
        let home = address_or_search(self.sheet_edit.text(), self.prefs.borrow().search_url());
        self.prefs.borrow_mut().set_home(&home);
        self.sheet_edit = TextEdit::new(self.prefs.borrow().home());
        cx.notify();
    }

    fn on_sheet_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" => self.close_sheet(window, cx),
            "enter" if self.sheet == Some(Sheet::Settings) => self.keep_home(cx),
            _ => {
                if self.sheet_edit.key(keystroke, cx) == text_edit::Outcome::Ignored {
                    return;
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The field at the top of a sheet: what narrows a list, or the home page.
    fn render_sheet_field(
        &self,
        hint: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let focused = self.sheet_focus.is_focused(window);
        let colours = text_edit::Colours {
            text: rgb(0xf0f0f0).into(),
            selection: rgb(0x2f5fb3).into(),
            caret: rgb(0xf0f0f0).into(),
        };
        div()
            .id("sheet-field")
            .debug_selector(|| "sheet-field".into())
            .relative()
            .flex_1()
            .min_w_0()
            .h_8()
            .px_2p5()
            .flex()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(rgb(if focused { 0x4a7fe6 } else { 0x3a3a3a }))
            .bg(rgb(0x262626))
            .text_sm()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let index = this.sheet_drawn.index_at(event.position.x);
                    match event.click_count {
                        1 => this.sheet_edit.move_to(index, event.modifiers.shift),
                        2 => this.sheet_edit.select_word_at(index),
                        _ => this.sheet_edit.select_all(),
                    }
                    window.focus(&this.sheet_focus, cx);
                    cx.notify();
                }),
            )
            .when(self.sheet_edit.text().is_empty(), |field| {
                field.child(
                    div()
                        .absolute()
                        .left(px(10.0))
                        .text_color(rgb(0x7a7a7a))
                        .child(hint),
                )
            })
            .child(text_edit::field(
                &self.sheet_edit,
                focused,
                colours,
                &self.sheet_drawn,
            ))
    }

    pub(crate) fn render_sheet(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let sheet = self.sheet?;
        let (text, dim, faint, line) = (0xf0f0f0, 0xb4b4b4, 0x7a7a7a, 0x333333);
        let button = |id: &'static str, label: String| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_none()
                .px_3()
                .h_8()
                .flex()
                .items_center()
                .rounded_md()
                .bg(rgb(0x333333))
                .hover(|style| style.bg(rgb(0x404040)))
                .text_sm()
                .text_color(rgb(text))
                .child(label)
        };
        let heading = |words: &'static str| {
            div()
                .mt_4()
                .mb_1()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(faint))
                .child(words)
        };
        // A place to go: its name over its address, and a way to drop it.
        let place = |at: usize, url: String, title: String, drop: &'static str| {
            let name = if title.trim().is_empty() {
                visited::bare(&url).to_owned()
            } else {
                title
            };
            let (go, gone) = (url.clone(), url.clone());
            div()
                .id(("sheet-row", at))
                .debug_selector(move || format!("sheet-row-{at}"))
                .group("sheet-row")
                .flex()
                .items_center()
                .gap_3()
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .hover(|style| style.bg(rgb(0x2a2a2a)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.go_from_sheet(go.clone(), window, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_sm().truncate().text_color(rgb(text)).child(name))
                        .child(
                            div()
                                .text_xs()
                                .truncate()
                                .text_color(rgb(faint))
                                .child(visited::bare(&url).to_owned()),
                        ),
                )
                .child(
                    div()
                        .id(("sheet-drop", at))
                        .debug_selector(move || format!("sheet-drop-{at}"))
                        .flex_none()
                        .px_2()
                        .h_6()
                        .flex()
                        .items_center()
                        .rounded_sm()
                        .text_xs()
                        .text_color(rgb(faint))
                        .hover(|style| style.bg(rgb(0x404040)).text_color(rgb(text)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            match this.sheet {
                                Some(Sheet::History) => this.visited.borrow_mut().forget(&gone),
                                Some(Sheet::Bookmarks) => {
                                    this.prefs.borrow_mut().toggle_bookmark(&gone, "");
                                }
                                _ => {}
                            }
                            cx.notify();
                        }))
                        .child(drop),
                )
        };

        let wanted = self.sheet_edit.text().to_owned();
        let (title, hint, top, body) = match sheet {
            Sheet::History => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |since| since.as_secs());
                let visits = self.visited.borrow().latest();
                let total = visits.len();
                let mut rows: Vec<gpui::AnyElement> = Vec::new();
                let mut last_heading = "";
                let found = visits
                    .into_iter()
                    .filter(|visit| matches(&wanted, &visit.url, &visit.title))
                    .take(MAX_ROWS);
                for (at, visit) in found.enumerate() {
                    let ago = when(visit.last, now);
                    if ago != last_heading {
                        last_heading = ago;
                        rows.push(heading(ago).into_any_element());
                    }
                    rows.push(place(at, visit.url, visit.title, "Forget").into_any_element());
                }
                if rows.is_empty() {
                    let none = match total {
                        0 => "Nowhere yet. Pages you visit are listed here.",
                        _ => "Nothing in your history matches.",
                    };
                    rows.push(
                        div()
                            .mt_6()
                            .text_sm()
                            .text_color(rgb(dim))
                            .child(none)
                            .into_any_element(),
                    );
                }
                let clear = button("history-clear", "Clear history".into()).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.visited.borrow_mut().forget_all();
                        cx.notify();
                    },
                ));
                ("History", "Search history", Some(clear), rows)
            }
            Sheet::Bookmarks => {
                let bookmarks = self.prefs.borrow().bookmarks().to_vec();
                let total = bookmarks.len();
                let mut rows: Vec<gpui::AnyElement> = bookmarks
                    .into_iter()
                    .rev()
                    .filter(|bookmark| matches(&wanted, &bookmark.url, &bookmark.title))
                    .take(MAX_ROWS)
                    .enumerate()
                    .map(|(at, bookmark)| {
                        place(at, bookmark.url, bookmark.title, "Remove").into_any_element()
                    })
                    .collect();
                if rows.is_empty() {
                    let none = match total {
                        0 => "No bookmarks yet. ⌘D, or the star in the address, marks a page.",
                        _ => "No bookmark matches.",
                    };
                    rows.push(
                        div()
                            .mt_6()
                            .text_sm()
                            .text_color(rgb(dim))
                            .child(none)
                            .into_any_element(),
                    );
                }
                ("Bookmarks", "Search bookmarks", None, rows)
            }
            Sheet::Settings => {
                let prefs = self.prefs.borrow();
                let mut rows: Vec<gpui::AnyElement> = Vec::new();
                rows.push(
                    div()
                        .text_xs()
                        .text_color(rgb(faint))
                        .child(
                            "The home page, above: where ⌂ goes, and what a new window opens on.",
                        )
                        .into_any_element(),
                );
                rows.push(heading("Search with").into_any_element());
                for (which, (name, address)) in SEARCHERS.iter().enumerate() {
                    let chosen = which == prefs.searcher();
                    rows.push(
                        div()
                            .id(("searcher", which))
                            .debug_selector(move || format!("searcher-{which}"))
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_2p5()
                            .h_9()
                            .rounded_md()
                            .hover(|style| style.bg(rgb(0x2a2a2a)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.prefs.borrow_mut().set_searcher(which);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_none()
                                    .size_3()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(rgb(if chosen { 0x4a7fe6 } else { 0x5a5a5a }))
                                    .when(chosen, |mark| mark.bg(rgb(0x4a7fe6))),
                            )
                            .child(div().text_sm().text_color(rgb(text)).child(*name))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(faint))
                                    .child(site_of(address).to_owned()),
                            )
                            .into_any_element(),
                    );
                }
                let zoomed = prefs.zoomed();
                if !zoomed.is_empty() {
                    rows.push(heading("Sites shown larger or smaller").into_any_element());
                }
                for (at, (site, size)) in zoomed.into_iter().enumerate() {
                    let reset = site.clone();
                    rows.push(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_2p5()
                            .h_9()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(rgb(text))
                                    .child(site),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(dim))
                                    .child(format!("{}%", (size * 100.0).round())),
                            )
                            .child(
                                div()
                                    .id(("zoom-reset", at))
                                    .debug_selector(move || format!("zoom-reset-{at}"))
                                    .px_2()
                                    .h_6()
                                    .flex()
                                    .items_center()
                                    .rounded_sm()
                                    .text_xs()
                                    .text_color(rgb(faint))
                                    .hover(|style| style.bg(rgb(0x404040)).text_color(rgb(text)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.prefs.borrow_mut().set_zoom(&reset, 1.0);
                                        cx.notify();
                                    }))
                                    .child("Reset"),
                            )
                            .into_any_element(),
                    );
                }
                let keep = button("home-keep", "Save".into())
                    .on_click(cx.listener(|this, _, _, cx| this.keep_home(cx)));
                ("Settings", "Home page", Some(keep), rows)
            }
        };

        Some(
            div()
                .id("sheet")
                .debug_selector(|| "sheet".into())
                .track_focus(&self.sheet_focus)
                .on_key_down(cx.listener(Self::on_sheet_key))
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .justify_center()
                .bg(rgb(0x1e1e1e))
                .child(
                    div()
                        .w(px(680.0))
                        .max_w_full()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .px_6()
                        .pt_8()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .mb_4()
                                .child(div().text_xl().text_color(rgb(text)).child(title))
                                .child(
                                    div()
                                        .id("sheet-close")
                                        .debug_selector(|| "sheet-close".into())
                                        .size_7()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_md()
                                        .text_color(rgb(dim))
                                        .hover(|style| {
                                            style.bg(rgb(0x333333)).text_color(rgb(text))
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_sheet(window, cx);
                                        }))
                                        .child("×"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .pb_3()
                                .border_b_1()
                                .border_color(rgb(line))
                                .child(self.render_sheet_field(hint, window, cx))
                                .children(top),
                        )
                        .child(
                            div()
                                .id("sheet-list")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .pt_2()
                                .pb_8()
                                .children(body),
                        ),
                ),
        )
    }
}
