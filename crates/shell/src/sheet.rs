//! The browser's own screens, shown in the page's place: where the user
//! has been, the pages they marked, and what they have chosen.

use std::time::{SystemTime, UNIX_EPOCH};

use design::{
    Button, EDGE, Field, Glyph, Icon, IconButton, Setting, Weight, radius, size, space, text,
};
use gpui::FontWeight;

use super::*;
use prefs::SEARCHERS;

/// The most rows a list shows; the field at its top narrows it.
const MAX_ROWS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sheet {
    History,
    Bookmarks,
    Settings,
    /// What is being tried out: `cambrian://flags`.
    Flags,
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
            Sheet::History | Sheet::Bookmarks | Sheet::Flags => String::new(),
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
        mark: Icon,
        look: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let focused = self.sheet_focus.is_focused(window);
        let colours = text_edit::Colours {
            text: look.text.into(),
            selection: look.selection.into(),
            caret: look.text.into(),
        };
        Field::new("sheet-field", look)
            .focused(focused)
            .child(Glyph::new(mark, look.dim).small())
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .when(self.sheet_edit.text().is_empty(), |field| {
                        field.child(div().absolute().left_0().text_color(look.dim).child(hint))
                    })
                    .child(text_edit::field(
                        &self.sheet_edit,
                        focused,
                        colours,
                        &self.sheet_drawn,
                    )),
            )
            .element()
            .debug_selector(|| "sheet-field".into())
            .flex_1()
            .min_w_0()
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
    }

    pub(crate) fn render_sheet(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let sheet = self.sheet?;
        let look = self.palette(cx);
        let heading = |words: &'static str| {
            div()
                .mt(space::WIDE)
                .mb(space::TIGHT)
                .px(space::PANEL)
                .text_size(text::SMALL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(look.dim)
                .child(words)
        };
        // What a list says when it has nothing to list: what is missing,
        // then what the list is for or how to fill it.
        let nothing = |what: &'static str, why: String| {
            div()
                .debug_selector(|| "sheet-nothing".into())
                .mt(space::APART)
                .px(space::PANEL)
                .flex()
                .flex_col()
                .gap(space::TIGHT)
                .text_size(text::BODY)
                .line_height(gpui::relative(text::LINE))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look.text)
                        .child(what),
                )
                .child(div().text_color(look.dim).child(why))
                .into_any_element()
        };
        // A place to go: its name over its address, and a way to drop it.
        let place = |at: usize, url: String, title: String, drop: &'static str| {
            let name = if title.trim().is_empty() {
                visited::bare(&url).to_owned()
            } else {
                title
            };
            let (go, gone) = (url.clone(), url.clone());
            let picture = self.site_picture(&url, look);
            div()
                .id(("sheet-row", at))
                .debug_selector(move || format!("sheet-row-{at}"))
                .flex()
                .flex_none()
                .items_center()
                .gap(space::PANEL)
                .px(space::PANEL)
                .py(space::BASE)
                .rounded(radius::CONTROL)
                .hover(|style| style.bg(look.hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.go_from_sheet(go.clone(), window, cx);
                }))
                .child(div().flex_none().child(picture))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(text::BODY)
                                .truncate()
                                .text_color(look.text)
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(text::SMALL)
                                .truncate()
                                .text_color(look.dim)
                                .child(visited::bare(&url).to_owned()),
                        ),
                )
                .child(
                    Button::new(("sheet-drop", at), drop, look)
                        .weight(Weight::Quiet)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            match this.sheet {
                                Some(Sheet::History) => this.visited.borrow_mut().forget(&gone),
                                Some(Sheet::Bookmarks) => {
                                    this.prefs.borrow_mut().toggle_bookmark(&gone, "");
                                }
                                _ => {}
                            }
                            // The button goes with its row, and would take
                            // the keyboard with it.
                            window.focus(&this.sheet_focus, cx);
                            cx.notify();
                        }))
                        .element()
                        .debug_selector(move || format!("sheet-drop-{at}")),
                )
        };

        let wanted = self.sheet_edit.text().to_owned();
        let (title, hint, mark, top, body) = match sheet {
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
                    rows.push(match total {
                        0 => nothing(
                            "No history yet",
                            "The pages you visit are listed here, the latest first, so that you \
                             can find your way back to them."
                                .to_owned(),
                        ),
                        _ => nothing(
                            "No matches",
                            format!(
                                "No page you have visited has “{}” in its name or address.",
                                wanted.trim()
                            ),
                        ),
                    });
                }
                let clear = Button::new("history-clear", "Clear history", look)
                    .named("history-clear")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.visited.borrow_mut().forget_all();
                        window.focus(&this.sheet_focus, cx);
                        cx.notify();
                    }));
                ("History", "Search history", Icon::Search, Some(clear), rows)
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
                    rows.push(match total {
                        0 => nothing(
                            "No bookmarks yet",
                            format!(
                                "The pages you mark are kept here. To mark the page you are on, \
                                 press the star in the address, or {}.",
                                design::keys("⌘D", "Ctrl+D")
                            ),
                        ),
                        _ => nothing(
                            "No matches",
                            format!(
                                "No bookmark has “{}” in its name or address.",
                                wanted.trim()
                            ),
                        ),
                    });
                }
                ("Bookmarks", "Search bookmarks", Icon::Search, None, rows)
            }
            Sheet::Settings => {
                let prefs = self.prefs.borrow();
                let mut rows: Vec<gpui::AnyElement> = Vec::new();
                rows.push(
                    div()
                        .px(space::PANEL)
                        .text_size(text::SMALL)
                        .line_height(gpui::relative(text::LINE))
                        .text_color(look.dim)
                        .child(
                            "The home page, above: where the Home button goes, and what a new \
                             window opens on. Return saves it.",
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
                            .flex_none()
                            .items_center()
                            .gap(space::BASE)
                            .px(space::PANEL)
                            .h(size::CONTROL)
                            .rounded(radius::CONTROL)
                            .hover(|style| style.bg(look.hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.prefs.borrow_mut().set_searcher(which);
                                cx.notify();
                            }))
                            // The one chosen is ticked; the others keep the
                            // tick's room, so the names line up.
                            .child(div().flex_none().size(size::ICON).when(chosen, |mark| {
                                mark.child(Glyph::new(Icon::Check, look.accent))
                            }))
                            .child(
                                div()
                                    .text_size(text::BODY)
                                    .when(chosen, |name| name.font_weight(FontWeight::MEDIUM))
                                    .text_color(look.text)
                                    .child(*name),
                            )
                            .child(
                                div()
                                    .text_size(text::SMALL)
                                    .text_color(look.dim)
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
                            .flex_none()
                            .items_center()
                            .gap(space::PANEL)
                            .px(space::PANEL)
                            .py(space::TIGHT)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text::BODY)
                                    .text_color(look.text)
                                    .child(site),
                            )
                            .child(
                                div()
                                    .text_size(text::BODY)
                                    .font_features(text::numerals())
                                    .text_color(look.dim)
                                    .child(format!("{}%", (size * 100.0).round())),
                            )
                            .child(
                                Button::new(("zoom-reset", at), "Reset", look)
                                    .weight(Weight::Quiet)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.prefs.borrow_mut().set_zoom(&reset, 1.0);
                                        // As with a row of a list: the
                                        // button goes with its row.
                                        window.focus(&this.sheet_focus, cx);
                                        cx.notify();
                                    }))
                                    .element()
                                    .debug_selector(move || format!("zoom-reset-{at}")),
                            )
                            .into_any_element(),
                    );
                }
                let keep = Button::new("home-keep", "Save", look)
                    .named("home-keep")
                    .weight(Weight::Main)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.keep_home(cx);
                        window.focus(&this.sheet_focus, cx);
                    }));
                ("Settings", "Home page", Icon::Home, Some(keep), rows)
            }
            Sheet::Flags => {
                let prefs = self.prefs.borrow();
                let mut rows: Vec<gpui::AnyElement> = vec![
                    div()
                        .px(space::PANEL)
                        .pb(space::BASE)
                        .text_size(text::SMALL)
                        .line_height(gpui::relative(text::LINE))
                        .text_color(look.dim)
                        .child(
                            "Things being tried out. Any of them may change, or go, and one \
                             that works out becomes how the browser is for everyone.",
                        )
                        .into_any_element(),
                ];
                let found = flags::FLAGS.iter().enumerate().filter(|(_, flag)| {
                    matches(
                        &wanted,
                        flag.name,
                        &format!("{} {}", flag.title, flag.about),
                    )
                });
                for (at, flag) in found {
                    let (name, on) = (flag.name, prefs.flag(flag.name));
                    let switch =
                        Button::new(("flag-switch", at), if on { "On" } else { "Off" }, look)
                            .selected(on)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let on = !this.prefs.borrow().flag(name);
                                this.prefs.borrow_mut().set_flag(name, on);
                                cx.notify();
                            }))
                            .element()
                            .debug_selector(move || format!("flag-switch-{name}"));
                    rows.push(
                        Setting::new(flag.title, look)
                            .about(flag.about)
                            .name(name)
                            .control(switch)
                            .into_any_element(),
                    );
                }
                if rows.len() == 1 {
                    rows.push(nothing(
                        "No matches",
                        format!("Nothing being tried out is called “{}”.", wanted.trim()),
                    ));
                }
                let changed = flags::FLAGS
                    .iter()
                    .any(|flag| prefs.flag_is_changed(flag.name));
                let reset = Button::new("flags-reset", "Reset all", look)
                    .named("flags-reset")
                    .enabled(changed)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.prefs.borrow_mut().reset_flags();
                        window.focus(&this.sheet_focus, cx);
                        cx.notify();
                    }));
                ("Flags", "Search flags", Icon::Search, Some(reset), rows)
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
                .bg(look.bar)
                .text_color(look.text)
                .child(
                    div()
                        .w(px(680.0))
                        .max_w_full()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .px(space::APART)
                        .pt(space::APART)
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_between()
                                .mb(space::WIDE)
                                .child(
                                    div()
                                        .px(space::PANEL)
                                        .text_size(text::TITLE)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .child(
                                    IconButton::new("sheet-close", Icon::Close, look)
                                        .named("sheet-close")
                                        .label("Close")
                                        .keys("Esc")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_sheet(window, cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(space::BASE)
                                .pb(space::PANEL)
                                .border_b(EDGE)
                                .border_color(look.line)
                                .child(self.render_sheet_field(hint, mark, look, window, cx))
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
                                .pt(space::BASE)
                                .pb(space::APART)
                                .children(body),
                        ),
                ),
        )
    }
}
