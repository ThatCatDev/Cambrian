//! The developer tools' History: every commit the app has made, with what
//! it had just been told, to go back through.
//!
//! Choosing a commit draws the page as it was after it, in place of the
//! page as it is now. The app is not told and does not go back: it runs
//! on, and what it commits meanwhile is there on returning to now. To take
//! the app itself back, it is started again and told what it was told
//! ([`crate::ReplayWanted`]).

use design::space;
use gpui::{Context, Div, FocusHandle, KeyDownEvent, Window, div, prelude::*, px};
use platform_host::{Event, Node, NodeId};

use crate::SessionFor;
use crate::devtools::DevTools;
use crate::tool_parts::{faint, field, subheading, toolbar};

/// The most commits listed.
const MAX_LISTED: usize = 400;
/// The most of a node's changes listed beside it.
const MAX_TRACED_SHOWN: usize = 12;

/// What the tools hold for sending a node text.
pub(crate) struct HistoryView {
    pub(crate) text: String,
    pub(crate) text_focus: FocusHandle,
}

impl HistoryView {
    pub(crate) fn new(cx: &mut gpui::App) -> Self {
        Self {
            text: String::new(),
            text_focus: cx.focus_handle(),
        }
    }
}

/// A time into the page's life: `12.034`.
fn clock(at: std::time::Duration) -> String {
    format!("{}.{:03}", at.as_secs(), at.subsec_millis())
}

impl DevTools {
    /// Shows the page as it was after commit `number`, or as it is now.
    fn go_to(&mut self, number: Option<u64>, cx: &mut Context<Self>) {
        if let Some(app) = &self.app {
            app.update(cx, |app, cx| app.show_commit(number, cx));
        }
    }

    fn want_session(&mut self, purpose: SessionFor, cx: &mut Context<Self>) {
        if let Some(app) = &self.app {
            app.update(cx, |app, cx| app.want_session(purpose, cx));
        }
    }

    /// Asks where to save the app's session, and has it written there.
    fn save_session(&mut self, cx: &mut Context<Self>) {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let directory = home.map_or_else(std::env::temp_dir, |home| home.join("Downloads"));
        let chosen = cx.prompt_for_new_path(&directory, Some("app.session"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.want_session(SessionFor::Saving(path), cx);
            });
        })
        .detach();
    }

    /// The History pane.
    pub(crate) fn render_history(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let Some(app) = self.app.clone() else {
            return div();
        };
        let app = app.read(cx);
        let shown = app.shown_commit();
        let newest = app.commits;
        let stopped = app.stopped.is_some();
        let is_app = app.debugging.is_some();
        let said = app.session_said.clone();
        let span = app.history.span();
        let total = app.history.moments().len();
        // Newest first: what just happened is what is looked for.
        let rows: Vec<(u64, String, String, String)> = app
            .history
            .moments()
            .rev()
            .take(MAX_LISTED)
            .map(|moment| {
                (
                    moment.number,
                    clock(moment.at),
                    moment.cause.clone(),
                    moment.summary.clone(),
                )
            })
            .collect();
        // The newest commit is the page as it is now, unless the app has
        // stopped and its page has been put away.
        let at = shown.unwrap_or(newest);
        let is_now = move |number: u64| number == newest && !stopped;
        let earlier = span.filter(|(oldest, _)| at > *oldest).map(|_| at - 1);
        let later = (shown.is_some() && at < newest).then_some(at + 1);

        let step =
            |id: &'static str, label: &'static str, to: Option<u64>, cx: &mut Context<Self>| {
                self.button(id, label, false, cx, move |this, cx| {
                    if let Some(to) = to {
                        this.go_to(Some(to).filter(|to| !is_now(*to)), cx);
                    }
                })
                // With nowhere to go it does nothing, and says so.
                .when(to.is_none(), |button| button.text_color(theme.off))
            };
        let state = match shown {
            Some(number) => {
                format!("Showing the page as it was after commit {number} of {newest}.")
            }
            None if stopped => {
                "The app has stopped. Its earlier pages can still be looked at.".into()
            }
            None if newest == 1 => "Showing the page as it is now, after its first commit.".into(),
            None => format!("Showing the page as it is now, after {newest} commits."),
        };
        let bar = toolbar(theme)
            .child(step("history-earlier", "Earlier", earlier, cx))
            .child(step("history-later", "Later", later, cx))
            .child(
                self.button("history-now", "Now", shown.is_none(), cx, |this, cx| {
                    this.go_to(None, cx);
                }),
            )
            .child(faint(state, theme).px(space::BASE))
            .child(div().flex_1())
            .children(said.map(|said| faint(said, theme).px(space::BASE)))
            .when(is_app, |bar| {
                bar.child(
                    self.button("history-again", "Start it again", false, cx, |this, cx| {
                        this.want_session(SessionFor::StartingAgain, cx);
                    }),
                )
                .child(self.button(
                    "history-save",
                    "Save session…",
                    false,
                    cx,
                    |this, cx| {
                        this.save_session(cx);
                    },
                ))
            });

        let list = div()
            .id("history")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py(design::space::TIGHT)
            .when(rows.is_empty(), |list| {
                list.child(faint("Nothing has been committed yet.", theme).px(space::PANEL))
            })
            .children(rows.into_iter().map(|(number, time, cause, summary)| {
                let chosen = shown == Some(number) || (shown.is_none() && is_now(number));
                div()
                    .id(("moment", number as usize))
                    .flex()
                    .gap(design::space::PANEL)
                    .px(design::space::PANEL)
                    .cursor_pointer()
                    .when(chosen, |line| line.bg(theme.selection))
                    .when(!chosen, |line| line.hover(|line| line.bg(theme.hover)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.go_to(Some(number).filter(|number| !is_now(*number)), cx);
                    }))
                    .child(div().w(px(48.0)).flex_none().child(format!("{number}")))
                    .child(
                        div()
                            .w(px(72.0))
                            .flex_none()
                            .text_color(theme.dim)
                            .child(time),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(format!("after {cause}")),
                    )
                    .child(
                        div()
                            .w(px(328.0))
                            .flex_none()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(theme.dim)
                            .child(summary),
                    )
                    .child(
                        div()
                            .w(px(32.0))
                            .flex_none()
                            .text_color(theme.dim)
                            .when(is_now(number), |tag| tag.child("now")),
                    )
            }))
            .when(total > MAX_LISTED, |list| {
                list.child(
                    faint(
                        format!(
                            "{} older commits are kept and not listed.",
                            total - MAX_LISTED
                        ),
                        theme,
                    )
                    .px(space::PANEL),
                )
            })
            .when(span.is_some_and(|(oldest, _)| oldest > 1), |list| {
                list.child(
                    faint("Commits older than these are no longer kept.", theme).px(space::PANEL),
                )
            });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(bar)
            .child(list)
    }

    fn on_send_text_key(
        &mut self,
        id: NodeId,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "enter" {
            let text = self.history.text.clone();
            if let Some(app) = &self.app {
                app.update(cx, |app, cx| {
                    app.send_from_tools(id, Event::TextChanged(text), cx);
                });
            }
            cx.stop_propagation();
            return cx.notify();
        }
        if crate::console_pane::type_into(&mut self.history.text, event, window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Under a node's details in the Tree pane: what can be sent to it as
    /// if the page had, and which commits changed it and why.
    pub(crate) fn node_tools(
        &self,
        id: NodeId,
        node: &Node,
        traced: Vec<crate::history::Traced>,
        in_the_past: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme;
        let heading = |text: &'static str| subheading(text, theme);
        let sendable = (node.listens_click || node.listens_text_changed) && !in_the_past;
        let send = div()
            .flex()
            .items_center()
            .gap(space::TIGHT)
            .pt(space::TIGHT)
            .when(node.listens_click, |send| {
                send.child(self.plain_button(
                    "send-click",
                    "Click it",
                    false,
                    cx,
                    move |this, cx| {
                        if let Some(app) = &this.app {
                            app.update(cx, |app, cx| app.send_from_tools(id, Event::Click, cx));
                        }
                    },
                ))
            })
            .when(node.listens_text_changed, |send| {
                send.child(
                    field(
                        "send-text",
                        &self.history.text,
                        "text, then enter",
                        &self.history.text_focus,
                        window,
                        theme,
                    )
                    .on_key_down(cx.listener(move |this, event, window, cx| {
                        this.on_send_text_key(id, event, window, cx);
                    }))
                    .on_click(cx.listener(|this, _, window, cx| {
                        window.focus(&this.history.text_focus, cx);
                    })),
                )
            });
        div()
            .when(sendable, |tools| {
                tools.child(heading("send it")).child(send)
            })
            .when(!traced.is_empty(), |tools| {
                tools.child(heading("changed by")).children(
                    traced.into_iter().take(MAX_TRACED_SHOWN).map(|change| {
                        let number = change.number;
                        div()
                            .id(("traced", number as usize))
                            .cursor_pointer()
                            .hover(|line| line.bg(theme.hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.go_to(Some(number), cx);
                            }))
                            .child(format!("commit {number}, after {}", change.cause))
                            .child(faint(change.what, theme).pl(space::WIDE))
                    }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_written_to_the_millisecond() {
        assert_eq!(clock(std::time::Duration::from_millis(12_034)), "12.034");
    }
}
