//! The developer tools' Console: what the app said (what it printed, what
//! it logged, where it crashed) among what it and the browser did to each
//! other, oldest first, which can be narrowed, copied and saved.

use std::time::Duration;

use gpui::{
    ClipboardItem, Context, Div, FocusHandle, KeyDownEvent, ScrollHandle, SharedString, Window,
    div, prelude::*, px, rgb,
};

use crate::devtools::{DevTools, Entry, Kind};

const DIM: u32 = 0x8a8a8a;
const LINE: u32 = 0x3a3a3a;
const BLUE: u32 = 0x4a90d9;
const RED: u32 = 0xf48771;
const YELLOW: u32 = 0xd7ba7d;

/// Which lines the Console lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Show {
    All,
    /// Only what the app said for itself.
    Said,
    /// Only what passed between a page that goes on arriving and its
    /// server: the changes that came and the events that went.
    Stream,
    /// Only what went wrong, or may have.
    Problems,
}

/// How the Console is being looked at.
pub(crate) struct ConsoleView {
    pub(crate) show: Show,
    /// Words a line must contain to be listed.
    pub(crate) filter: String,
    pub(crate) filter_focus: FocusHandle,
    scroll: ScrollHandle,
    /// How many lines the page had said when the Console was last drawn,
    /// to tell when there is something new to scroll down to.
    drawn: u64,
    /// What came of the last attempt to save.
    pub(crate) saved: Option<String>,
}

impl ConsoleView {
    pub(crate) fn new(cx: &mut gpui::App) -> Self {
        Self {
            show: Show::All,
            filter: String::new(),
            filter_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            drawn: 0,
            saved: None,
        }
    }
}

/// Whether `entry` is one of those `show` lists and has every word of
/// `filter` in it, whatever the case.
pub(crate) fn matches(entry: &Entry, show: Show, filter: &str) -> bool {
    let shown = match show {
        Show::All => true,
        Show::Said => entry.kind.is_said(),
        Show::Stream => entry.kind.is_stream(),
        Show::Problems => entry.kind.is_problem(),
    };
    let text = entry.text.to_lowercase();
    shown
        && filter
            .split_whitespace()
            .all(|word| text.contains(&word.to_lowercase()))
}

/// Whether a frame of a stack is in the app's own code: it names a file,
/// and not one of the language's library.
fn in_the_app(frame: &str) -> bool {
    frame.ends_with(')')
        && !frame.contains("(rust/")
        && !frame.contains("(libc/")
        && !frame.contains("(at 0x")
}

/// The time into the page's life, to the millisecond: `12.034`.
fn clock(at: Duration) -> String {
    format!("{}.{:03}", at.as_secs(), at.subsec_millis())
}

/// The lines as text, one each, for copying and saving.
pub(crate) fn as_text<'a>(entries: impl Iterator<Item = &'a Entry>) -> String {
    let mut text = String::new();
    for entry in entries {
        let times = match entry.times {
            1 => String::new(),
            times => format!("  ×{times}"),
        };
        let line = format!(
            "{:>10}  {:<6} {}{times}\n",
            clock(entry.at),
            entry.kind.name(),
            entry.text
        );
        text.push_str(&line);
    }
    text
}

/// Takes a key typed into a filter. Says whether it was the filter's.
pub(crate) fn type_into(
    filter: &mut String,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut gpui::App,
) -> bool {
    let keystroke = &event.keystroke;
    let command = keystroke.modifiers.platform;
    match keystroke.key.as_str() {
        "escape" => {
            filter.clear();
            window.blur(cx);
        }
        "backspace" if command => filter.clear(),
        "backspace" => {
            filter.pop();
        }
        "v" if command => {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                filter.extend(text.chars().filter(|character| !character.is_control()));
            }
        }
        _ => match &keystroke.key_char {
            Some(text) if !command && !keystroke.modifiers.control => {
                let typed = text.chars().filter(|character| !character.is_control());
                filter.extend(typed.take(256usize.saturating_sub(filter.chars().count())));
            }
            // A shortcut: not the filter's to handle.
            _ => return false,
        },
    }
    true
}

impl DevTools {
    fn on_console_filter_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if type_into(&mut self.console.filter, event, window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// The lines the Console lists now, as text.
    fn console_text(&self, cx: &gpui::App) -> String {
        let Some(app) = &self.app else {
            return String::new();
        };
        let (show, filter) = (self.console.show, self.console.filter.as_str());
        let entries = app.read(cx).journal.iter();
        as_text(entries.filter(|entry| matches(entry, show, filter)))
    }

    /// Asks where to save what the Console lists, and writes it there.
    fn save_console(&mut self, cx: &mut Context<Self>) {
        let text = self.console_text(cx);
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let directory = home.map_or_else(std::env::temp_dir, |home| home.join("Downloads"));
        let chosen = cx.prompt_for_new_path(&directory, Some("console.txt"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let written = cx
                .background_spawn({
                    let path = path.clone();
                    async move { std::fs::write(path, text) }
                })
                .await;
            let said = match written {
                Ok(()) => format!("Saved to {}", path.display()),
                Err(error) => format!("Not saved: {error}"),
            };
            let _ = this.update(cx, |this, cx| {
                this.console.saved = Some(said);
                cx.notify();
            });
        })
        .detach();
    }

    fn console_toolbar(
        &self,
        counts: (usize, usize),
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let view = &self.console;
        let focused = view.filter_focus.is_focused(window);
        let show = |id, label: &'static str, show: Show, cx: &mut Context<Self>| {
            self.button(id, label, view.show == show, cx, move |this, _| {
                this.console.show = show;
            })
        };
        let filter = div()
            .id("console-filter")
            .track_focus(&view.filter_focus)
            .on_key_down(cx.listener(Self::on_console_filter_key))
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.console.filter_focus, cx);
            }))
            .w(px(220.0))
            .flex_none()
            .px_2()
            .flex()
            .items_center()
            .rounded_sm()
            .bg(rgb(0x1a1a1a))
            .border_1()
            .border_color(rgb(if focused { BLUE } else { LINE }))
            .overflow_hidden()
            .whitespace_nowrap()
            .when(view.filter.is_empty() && !focused, |field| {
                field
                    .text_color(rgb(DIM))
                    .child("Filter: words in the line")
            })
            .when(!view.filter.is_empty() || focused, |field| {
                field.child(SharedString::from(view.filter.clone()))
            })
            .when(focused, |field| {
                field.child(div().w(px(1.0)).h_3().bg(rgb(0xe6e6e6)))
            });
        let (listed, all) = counts;
        let summary = match (&view.saved, listed == all) {
            (Some(saved), _) => saved.clone(),
            (None, true) => format!("{all} lines"),
            (None, false) => format!("{listed} of {all} lines"),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                self.button("console-clear", "Clear", false, cx, |this, cx| {
                    this.console.saved = None;
                    if let Some(app) = &this.app {
                        app.update(cx, |app, cx| app.clear_journal(cx));
                    }
                }),
            )
            .child(self.button("console-copy", "Copy", false, cx, |this, cx| {
                let text = this.console_text(cx);
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                this.console.saved = Some("Copied".into());
            }))
            .child(self.button("console-save", "Save…", false, cx, |this, cx| {
                this.save_console(cx);
            }))
            .child(div().w(px(1.0)).h_3().mx_1().bg(rgb(LINE)))
            .child(show("console-all", "All", Show::All, cx))
            .child(show("console-said", "App", Show::Said, cx))
            .child(show("console-stream", "Stream", Show::Stream, cx))
            .child(show("console-problems", "Problems", Show::Problems, cx))
            .child(filter)
            .child(div().flex_1())
            .child(
                div()
                    .text_color(rgb(DIM))
                    .whitespace_nowrap()
                    .child(summary),
            )
    }

    /// The Console's toolbar and lines.
    pub(crate) fn render_console(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(app) = self.app.clone() else {
            return div();
        };
        let app = app.read(cx);
        let (show, filter) = (self.console.show, self.console.filter.clone());
        let all = app.journal.len();
        let lines: Vec<(SharedString, SharedString, Kind, bool)> = app
            .journal
            .iter()
            .filter(|entry| matches(entry, show, &filter))
            .map(|entry| {
                let text = match entry.times {
                    1 => entry.text.clone(),
                    times => format!("{}  ×{times}", entry.text),
                };
                // A frame inside the language's own library says less than
                // one in the app, and is drawn fainter.
                let faint = entry.kind == Kind::Frame && !in_the_app(&entry.text);
                (clock(entry.at).into(), text.into(), entry.kind, faint)
            })
            .collect();
        // Something new is scrolled down to, unless whoever is reading has
        // scrolled up to read something older.
        let said = app.said;
        let scroll = &self.console.scroll;
        let at_the_end = scroll.offset().y <= -scroll.max_offset().y + px(4.0);
        if said != self.console.drawn && (at_the_end || self.console.drawn == 0) {
            scroll.scroll_to_bottom();
        }
        self.console.drawn = said;

        let toolbar = self.console_toolbar((lines.len(), all), window, cx);
        let empty = lines.is_empty();
        let list = div()
            .id("console")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.console.scroll)
            .py_1()
            .when(empty, |list| {
                let nothing = match all {
                    0 => "Nothing yet. What the app prints and logs is listed here.",
                    _ => "Nothing that is listed matches.",
                };
                list.child(div().px_2().text_color(rgb(DIM)).child(nothing))
            })
            .children(lines.into_iter().map(|(at, text, kind, faint)| {
                let colour = match kind {
                    Kind::Frame if faint => 0x9a6a62,
                    Kind::Err | Kind::Error | Kind::Frame | Kind::Stopped => RED,
                    Kind::Warn => YELLOW,
                    Kind::Change => 0x7fc8c8,
                    Kind::Posted => 0xc8a0e0,
                    Kind::Out | Kind::Info => 0xe6e6e6,
                    Kind::Debug | Kind::Commit | Kind::Event | Kind::Notice => DIM,
                };
                div()
                    .flex()
                    .gap_2()
                    .px_2()
                    .when(kind.is_problem() && kind != Kind::Warn, |line| {
                        line.bg(rgb(0x2a1616))
                    })
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_none()
                            .text_color(rgb(0x6a6a6a))
                            .child(at),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_color(rgb(colour))
                            // A frame of a stack sits under what it explains.
                            .when(kind == Kind::Frame, |line| line.pl_4())
                            .child(text),
                    )
            }));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use platform_host::Voice;

    use super::*;

    #[test]
    fn lines_are_narrowed_by_who_said_them_and_by_words() {
        let printed = Entry::said(Voice::Out, "Loaded 3 Items");
        let warned = Entry::said(Voice::Warn, "slow answer");
        let frame = Entry::said(Voice::Frame, "0: app::load  (src/lib.rs:4)");
        let commit = Entry::commit(1, &[]);
        let stopped = Entry::stopped("it broke");

        let listed = |show, filter| {
            [&printed, &warned, &frame, &commit, &stopped].map(|entry| matches(entry, show, filter))
        };
        assert_eq!(listed(Show::All, ""), [true; 5]);
        assert_eq!(listed(Show::Said, ""), [true, true, true, false, false]);
        assert_eq!(listed(Show::Problems, ""), [false, true, true, false, true]);
        // Every word has to be there, in any case.
        assert_eq!(
            listed(Show::All, "items LOADED"),
            [true, false, false, false, false]
        );
        assert_eq!(
            listed(Show::Problems, "lib.rs"),
            [false, false, true, false, false]
        );
    }

    #[test]
    fn frames_in_the_app_are_told_from_the_language_s() {
        assert!(in_the_app("11: app::share  (/home/me/app/src/lib.rs:46)"));
        assert!(!in_the_app(
            "9: rust_begin_unwind  (rust/std/src/panicking.rs:676)"
        ));
        assert!(!in_the_app("3: function 12  (at 0x1f2a)"));
        assert!(!in_the_app("3: function 12"));
        assert!(!in_the_app(
            "0: abort  (libc/libc-bottom-half/sources/abort.c:5)"
        ));
    }

    #[test]
    fn saved_text_has_a_line_for_each_with_its_time_and_kind() {
        let mut printed = Entry::said(Voice::Err, "oh no");
        printed.at = Duration::from_millis(12_034);
        printed.times = 3;
        let text = as_text([&printed, &Entry::said(Voice::Info, "ready")].into_iter());
        assert_eq!(
            text,
            "    12.034  err    oh no  ×3\n     0.000  info   ready\n"
        );
    }
}
