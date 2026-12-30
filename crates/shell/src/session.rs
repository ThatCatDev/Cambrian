//! The tabs as a set: moving them along the strip, bringing back one that
//! was closed, writing down which are open so that they open again next
//! time, and what is shown in place of a page that could not be.

use std::path::Path;

use design::{Button, Glyph, Icon, Theme, Weight, radius, size, space, text};
use gpui::FontWeight;

use super::*;

/// How many closed tabs can be brought back.
const MAX_CLOSED: usize = 25;

/// A tab on its way along the strip, and what is drawn under the pointer.
#[derive(Clone)]
pub struct DraggedTab {
    pub id: tab::TabId,
    pub label: String,
}

impl Render for DraggedTab {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // What is dragged is drawn on its own, away from the bar, and is
        // not told the bar's colours: it takes the system's light or dark.
        let look = Theme::of_system(matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        ));
        div()
            .max_w(design::Tab::WIDEST)
            .h(size::CONTROL)
            .px(space::BASE)
            .flex()
            .items_center()
            .rounded(radius::CONTROL)
            .border(design::EDGE)
            .border_color(look.edge)
            .bg(look.pill)
            .text_size(text::BODY)
            .text_color(look.text)
            .opacity(0.9)
            .child(div().truncate().child(self.label.clone()))
    }
}

/// The open tabs as written down: which one was showing, then where each was.
pub fn written(urls: &[&str], active: usize) -> String {
    let mut text = format!("{active}\n");
    for url in urls {
        // An address has no line breaks; one that does would be two.
        if !url.contains(['\n', '\r']) {
            text.push_str(url);
            text.push('\n');
        }
    }
    text
}

/// What a session file holds: where each tab was, and which was showing.
/// `None` when there is nothing in it to open.
pub fn read(text: &str) -> Option<(Vec<String>, usize)> {
    let mut lines = text.lines();
    let active: usize = lines.next()?.trim().parse().ok()?;
    let urls: Vec<String> = lines
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(MAX_TABS)
        .map(str::to_owned)
        .collect();
    (!urls.is_empty()).then(|| {
        let active = active.min(urls.len() - 1);
        (urls, active)
    })
}

pub fn load(file: &Path) -> Option<(Vec<String>, usize)> {
    read(&std::fs::read_to_string(file).ok()?)
}

/// Why a page could not be loaded, in words: a heading and what to do.
pub fn explain(reason: &str, site: &str) -> (&'static str, String) {
    let site = if site.is_empty() { "the site" } else { site };
    match reason {
        "ERR_NAME_NOT_RESOLVED" => (
            "This site can’t be found",
            format!("There is no site at {site}. Check the address for a slip."),
        ),
        "ERR_INTERNET_DISCONNECTED" | "ERR_NETWORK_CHANGED" | "ERR_ADDRESS_UNREACHABLE" => (
            "No connection",
            "This computer is not connected to the internet, or the connection changed \
             while the page was loading."
                .to_owned(),
        ),
        "ERR_CONNECTION_REFUSED" => (
            "This site refused to connect",
            format!("Nothing answered at {site}. It may be down, or the address may be wrong."),
        ),
        "ERR_CONNECTION_TIMED_OUT" | "ERR_TIMED_OUT" => (
            "This site took too long to answer",
            format!("{site} did not answer in time. It may be down or busy."),
        ),
        "ERR_CONNECTION_RESET" | "ERR_CONNECTION_CLOSED" | "ERR_EMPTY_RESPONSE" => (
            "The connection was cut",
            format!("{site} closed the connection before the page arrived."),
        ),
        "ERR_TOO_MANY_REDIRECTS" => (
            "This page sends you round in circles",
            format!("{site} kept sending the browser on to another address, without end."),
        ),
        "ERR_UNSAFE_PORT" => (
            "This address is not allowed",
            "It uses a port kept for something other than the web.".to_owned(),
        ),
        reason if reason.starts_with("ERR_CERT_") || reason.starts_with("ERR_SSL_") => (
            "This connection is not private",
            format!(
                "{site} could not prove it is who it says it is, so nothing was sent to it. \
                 Someone may be in the way, or the site may be set up wrongly."
            ),
        ),
        _ => (
            "This page can’t be shown",
            format!("{site} could not be loaded."),
        ),
    }
}

impl Browser {
    /// Remembers where a tab that is closing was, to bring it back.
    pub(crate) fn note_closed(&mut self, url: &str) {
        if url != NEW_TAB_URL && !url.is_empty() {
            self.closed_tabs.push(url.to_owned());
            let over = self.closed_tabs.len().saturating_sub(MAX_CLOSED);
            self.closed_tabs.drain(..over);
        }
    }

    /// Opens the tab closed most lately again.
    pub(crate) fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = self.closed_tabs.pop() {
            self.open_tab(url, window, cx);
        }
    }

    /// Moves a tab to where another is in the strip. The tab on screen
    /// stays on screen.
    pub(crate) fn move_tab(
        &mut self,
        id: tab::TabId,
        to: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(from), true) = (self.tab_index(id), to < self.tabs.len()) else {
            return;
        };
        let showing = self.active_tab().id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.tab_index(showing).unwrap_or(0);
        self.save_session();
        cx.notify();
    }

    /// Writes down which tabs are open, if that has changed.
    pub(crate) fn save_session(&mut self) {
        let Some(file) = &self.session_file else {
            return;
        };
        let urls: Vec<&str> = self.tabs.iter().map(Tab::display_url).collect();
        let text = written(&urls, self.active);
        if text != self.session_saved {
            // Whole or not at all: a half-written list would lose tabs.
            let partial = file.with_extension("partial");
            let kept =
                std::fs::write(&partial, &text).and_then(|()| std::fs::rename(&partial, file));
            if kept.is_ok() {
                self.session_saved = text;
            }
        }
    }

    /// Opens the tabs a session held after the one the browser started
    /// with, which becomes the first of them.
    pub(crate) fn restore(
        &mut self,
        urls: &[String],
        active: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for url in urls.iter().skip(1) {
            self.open_tab(url.clone(), window, cx);
        }
        self.activate_tab(active, window, cx);
    }

    /// What is shown in place of a page that could not be: why, and a way
    /// to try again.
    pub(crate) fn render_trouble(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let tab = self.active_tab();
        let (heading, detail, code, again) = match (&tab.error, &tab.failure) {
            (Some(error), _) => ("This page can’t be shown", error.clone(), None, None),
            (None, Some((url, reason))) => {
                let (heading, detail) = explain(reason, site_of(url));
                (heading, detail, Some(reason.clone()), Some(url.clone()))
            }
            (None, None) => return None,
        };
        let look = self.palette(cx);
        Some(
            div()
                .id("trouble")
                .debug_selector(|| "trouble".into())
                .occlude()
                .absolute()
                .size_full()
                .flex()
                .justify_center()
                .bg(look.bar)
                .text_color(look.text)
                .child(
                    div()
                        .mt(px(120.0))
                        .w(px(460.0))
                        .max_w_full()
                        .px(space::APART)
                        .flex()
                        .flex_col()
                        .gap(space::PANEL)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(space::BASE)
                                .child(Glyph::new(Icon::Warning, look.warning))
                                .child(
                                    div()
                                        .text_size(text::TITLE)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(heading),
                                ),
                        )
                        .child(
                            div()
                                .text_size(text::BODY)
                                .line_height(gpui::relative(text::LINE))
                                .text_color(look.dim)
                                .child(detail),
                        )
                        // The engine's own name for what went wrong, to
                        // look up or pass on: read letter by letter.
                        .children(code.map(|code| {
                            div()
                                .text_size(text::SMALL)
                                .font_family(text::MONO_FACE)
                                .text_color(look.dim)
                                .child(code)
                        }))
                        .children(again.map(|url| {
                            div().flex().mt(space::BASE).child(page_ui::keys_stay(
                                Button::new("try-again", "Try again", look)
                                    .named("try-again")
                                    .weight(Weight::Main)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.navigate(this.active, url.clone(), false, window, cx);
                                    }))
                                    .element(),
                            ))
                        })),
                ),
        )
    }
}
