//! The developer tools' Storage and Faults panes.
//!
//! Storage shows what the page's origin has in its store, to be changed
//! or removed, and the compiled code kept for it. Faults makes things go
//! wrong for the origin on purpose ([`crate::faults`]).

use std::time::Duration;

use gpui::{
    Context, Div, FocusHandle, KeyDownEvent, SharedString, Window, div, prelude::*, px, relative,
    rgb,
};

use crate::devtools::DevTools;
use crate::faults::{Rule, StoreSnapshot, ToolAction};
use crate::performance_pane::size;

const DIM: u32 = 0x8a8a8a;
const LINE: u32 = 0x3a3a3a;
const BLUE: u32 = 0x4a90d9;
const YELLOW: u32 = 0xd7ba7d;
const RED: u32 = 0xb5412f;
/// The most keys listed, and the most of a value shown on its line.
const MAX_LISTED: usize = 500;
const MAX_SHOWN: usize = 160;
/// The longest value put in the field to be changed.
const MAX_EDITED: usize = 2000;
/// How long a live page's server is not heard when it is stalled.
pub(crate) const STALL: Duration = Duration::from_secs(10);

/// What a stored value is, to look at.
#[derive(Debug, PartialEq)]
pub(crate) enum Kind {
    Text,
    Json,
    Bytes,
}

/// What kind a value is, and the start of it on one line.
pub(crate) fn shown(value: &[u8]) -> (Kind, String) {
    let Ok(text) = std::str::from_utf8(value) else {
        let hex: Vec<String> = value
            .iter()
            .take(MAX_SHOWN / 3)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let more = if value.len() > MAX_SHOWN / 3 {
            " …"
        } else {
            ""
        };
        return (Kind::Bytes, format!("{}{more}", hex.join(" ")));
    };
    let trimmed = text.trim_start();
    let kind = match trimmed.starts_with(['{', '[', '"']) && looks_closed(trimmed) {
        true => Kind::Json,
        false => Kind::Text,
    };
    let mut line: String = text
        .chars()
        .take(MAX_SHOWN)
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    if text.chars().count() > MAX_SHOWN {
        line.push('…');
    }
    (kind, line)
}

/// Whether text that opens like JSON closes like it too. Enough to name
/// it, which is all this is for: nothing is parsed.
fn looks_closed(text: &str) -> bool {
    let text = text.trim_end();
    let pairs = [('{', '}'), ('[', ']'), ('"', '"')];
    pairs
        .iter()
        .any(|(open, close)| text.len() > 1 && text.starts_with(*open) && text.ends_with(*close))
}

/// Reads `key = value` as it is typed.
pub(crate) fn key_and_value(typed: &str) -> Option<(String, Vec<u8>)> {
    let (key, value) = typed.split_once('=')?;
    let key = key.trim();
    (!key.is_empty()).then(|| (key.to_owned(), value.trim().as_bytes().to_vec()))
}

/// How the store and the faults are being looked at.
pub(crate) struct StorageView {
    /// The store as it was last read, and how many commits the page had
    /// made by then: an app that has done something may have written.
    pub(crate) snapshot: Option<StoreSnapshot>,
    read_at: Option<u64>,
    /// What is being typed to set, and to make go wrong.
    pub(crate) entry: String,
    pub(crate) entry_focus: FocusHandle,
    pub(crate) rule: String,
    pub(crate) rule_focus: FocusHandle,
    /// What the last thing asked for came to, if it could not be done.
    pub(crate) said: Option<String>,
}

impl StorageView {
    pub(crate) fn new(cx: &mut gpui::App) -> Self {
        Self {
            snapshot: None,
            read_at: None,
            entry: String::new(),
            entry_focus: cx.focus_handle(),
            rule: String::new(),
            rule_focus: cx.focus_handle(),
            said: None,
        }
    }
}

fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .pt_2()
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(0xffffff))
        .child(text.into())
}

fn faint(text: impl Into<SharedString>) -> Div {
    div().text_color(rgb(DIM)).child(text.into())
}

/// A field that is typed into, with words in it while it is empty.
pub(crate) fn field(
    id: &'static str,
    typed: &str,
    hint: &'static str,
    focus: &FocusHandle,
    window: &Window,
) -> gpui::Stateful<Div> {
    let focused = focus.is_focused(window);
    div()
        .id(id)
        .track_focus(focus)
        .flex_1()
        .min_w_0()
        .px_2()
        .flex()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .rounded_sm()
        .bg(rgb(0x1a1a1a))
        .border_1()
        .border_color(rgb(if focused { BLUE } else { LINE }))
        .when(typed.is_empty() && !focused, |field| {
            field.text_color(rgb(DIM)).child(hint)
        })
        .when(!typed.is_empty() || focused, |field| {
            field.child(SharedString::from(typed.to_owned()))
        })
        .when(focused, |field| {
            field.child(div().w(px(1.0)).h_3().bg(rgb(0xe6e6e6)))
        })
}

impl DevTools {
    /// Has the browser do something for the page's origin, and reads the
    /// store again.
    fn origin_act(&mut self, action: ToolAction, cx: &mut Context<Self>) {
        let Some(app) = &self.app else {
            return;
        };
        let Some(tools) = app.read(cx).origin_tools.clone() else {
            return;
        };
        self.storage.said = (tools.act)(action).err();
        self.storage.snapshot = Some((tools.store)());
        cx.notify();
    }

    fn on_entry_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "enter" {
            match key_and_value(&self.storage.entry) {
                Some((key, value)) => {
                    self.storage.entry.clear();
                    self.origin_act(ToolAction::Set(key, value), cx);
                }
                None => {
                    self.storage.said = Some("Type a key, an equals sign, and its value.".into());
                }
            }
            cx.stop_propagation();
            return cx.notify();
        }
        if crate::console_pane::type_into(&mut self.storage.entry, event, window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_rule_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "enter" {
            match Rule::parse(&self.storage.rule) {
                Ok(rule) => {
                    self.storage.rule.clear();
                    self.change_faults(cx, move |faults| faults.add(rule));
                }
                Err(why) => self.storage.said = Some(why),
            }
            cx.stop_propagation();
            return cx.notify();
        }
        if crate::console_pane::type_into(&mut self.storage.rule, event, window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Changes the origin's faults and has them applied.
    fn change_faults(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut crate::faults::Faults) -> Result<(), String>,
    ) {
        let Some(app) = &self.app else {
            return;
        };
        let Some(tools) = app.read(cx).origin_tools.clone() else {
            return;
        };
        let changed = {
            let mut faults = tools.faults.lock().unwrap_or_else(|held| held.into_inner());
            change(&mut faults)
        };
        match changed {
            Ok(()) => self.origin_act(ToolAction::FaultsChanged, cx),
            Err(why) => self.storage.said = Some(why),
        }
        cx.notify();
    }

    /// The Storage pane.
    pub(crate) fn render_storage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(app) = self.app.clone() else {
            return div();
        };
        let app = app.read(cx);
        let Some(tools) = app.origin_tools.clone() else {
            return div()
                .flex_1()
                .p_2()
                .child(faint("This page's origin has no store here to look at."));
        };
        // Read when the pane is first shown, and again when the page has
        // committed since: an app that did something may have written.
        let commits = app.commits;
        if self.storage.read_at != Some(commits) || self.storage.snapshot.is_none() {
            self.storage.read_at = Some(commits);
            self.storage.snapshot = Some((tools.store)());
        }
        let snapshot = self.storage.snapshot.clone().unwrap_or_default();
        let part = snapshot.used as f32 / snapshot.quota.max(1) as f32;
        let full = tools
            .faults
            .lock()
            .unwrap_or_else(|held| held.into_inner())
            .storage_full;

        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(format!(
                "{} {}, {} of the {} an origin may keep ({:.1} %)",
                snapshot.values.len(),
                if snapshot.values.len() == 1 {
                    "key"
                } else {
                    "keys"
                },
                size(snapshot.used as u64),
                size(snapshot.quota as u64),
                part * 100.0
            ))
            .child(
                div()
                    .w(px(120.0))
                    .h(px(6.0))
                    .rounded_sm()
                    .bg(rgb(0x2a2a2a))
                    .child(
                        div()
                            .h_full()
                            .rounded_sm()
                            .bg(rgb(if part >= 0.8 { YELLOW } else { BLUE }))
                            .w(relative(part.clamp(0.0, 1.0))),
                    ),
            )
            .child(
                self.button("store-read", "Read again", false, cx, |this, _| {
                    this.storage.snapshot = None;
                }),
            )
            .when(!snapshot.values.is_empty(), |bar| {
                bar.child(
                    self.button("store-clear", "Remove all", false, cx, |this, cx| {
                        this.origin_act(ToolAction::Clear, cx);
                    }),
                )
            })
            .child(div().flex_1())
            .child(faint(match snapshot.code_files {
                0 => "No compiled code is kept.".to_owned(),
                1 => format!(
                    "Compiled code is kept for 1 app, {}.",
                    size(snapshot.code_bytes)
                ),
                apps => format!(
                    "Compiled code is kept for {apps} apps, {}.",
                    size(snapshot.code_bytes)
                ),
            }))
            .when(snapshot.code_files > 0, |bar| {
                bar.child(
                    self.button("store-code", "Remove it", false, cx, |this, cx| {
                        this.origin_act(ToolAction::ClearCode, cx);
                    }),
                )
            });

        let entry = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(faint("Set"))
            .child(
                field(
                    "store-entry",
                    &self.storage.entry,
                    "key = value, then enter (click a key below to change it)",
                    &self.storage.entry_focus,
                    window,
                )
                .on_key_down(cx.listener(Self::on_entry_key))
                .on_click(cx.listener(|this, _, window, cx| {
                    window.focus(&this.storage.entry_focus, cx);
                })),
            );

        let said = self.storage.said.clone();
        let hidden = snapshot.values.len().saturating_sub(MAX_LISTED);
        let rows = snapshot
            .values
            .into_iter()
            .take(MAX_LISTED)
            .enumerate()
            .map(|(index, (key, value))| {
                let (kind, line) = shown(&value);
                let kind = match kind {
                    Kind::Text => "text",
                    Kind::Json => "JSON",
                    Kind::Bytes => "bytes",
                };
                let length = value.len();
                let (to_edit, to_remove) = (key.clone(), key.clone());
                div()
                    .id(("store-row", index))
                    .flex()
                    .gap_2()
                    .px_2()
                    .cursor_pointer()
                    .hover(|row| row.bg(rgb(0x2a2a2a)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // Only text short enough to type over is put in
                        // the field; the rest can be replaced or removed.
                        this.storage.entry = match std::str::from_utf8(&value) {
                            Ok(text) if text.len() <= MAX_EDITED && !text.contains('\n') => {
                                format!("{to_edit} = {text}")
                            }
                            _ => format!("{to_edit} = "),
                        };
                        window.focus(&this.storage.entry_focus, cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(260.0))
                            .flex_none()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(rgb(0xffffff))
                            .child(key),
                    )
                    .child(
                        div()
                            .w(px(130.0))
                            .flex_none()
                            .text_color(rgb(DIM))
                            .child(format!("{kind}, {}", size(length as u64))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(line),
                    )
                    .child(
                        div()
                            .id(("store-remove", index))
                            .px_1()
                            .flex_none()
                            .text_color(rgb(DIM))
                            .hover(|cross| cross.text_color(rgb(0xffffff)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.origin_act(ToolAction::Remove(to_remove.clone()), cx);
                            }))
                            .child("×"),
                    )
            })
            .collect::<Vec<_>>();
        let empty = rows.is_empty();

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(bar)
            .child(entry)
            .when(full, |pane| {
                pane.child(div().px_2().text_color(rgb(YELLOW)).child(
                    "Faults has the store refuse what apps write, as if it were full. What is set here is still kept.",
                ))
            })
            .when_some(said, |pane, said| {
                pane.child(div().px_2().text_color(rgb(YELLOW)).child(said))
            })
            .child(
                div()
                    .id("store-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py_1()
                    .children(rows)
                    .when(empty, |list| {
                        list.child(div().px_2().child(faint(
                            "Nothing is stored for this origin. What its apps keep is listed here, \
                             and is shared by every app of the origin.",
                        )))
                    })
                    .when(hidden > 0, |list| {
                        list.child(div().px_2().child(faint(format!("and {hidden} more keys"))))
                    }),
            )
    }

    /// The Faults pane.
    pub(crate) fn render_faults(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(app) = self.app.clone() else {
            return div();
        };
        let app = app.read(cx);
        let Some(tools) = app.origin_tools.clone() else {
            return div().flex_1().p_2().child(faint(
                "Nothing can be made to go wrong for this page from here.",
            ));
        };
        let is_document = app.debugging.is_none();
        let faults = tools
            .faults
            .lock()
            .unwrap_or_else(|held| held.into_inner())
            .clone();
        let said = self.storage.said.clone();

        let rule_field = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                field(
                    "fault-rule",
                    &self.storage.rule,
                    "part of an address (or *), then: fail, a status such as 503, or delay 2000, then enter",
                    &self.storage.rule_focus,
                    window,
                )
                .on_key_down(cx.listener(Self::on_rule_key))
                .on_click(cx.listener(|this, _, window, cx| {
                    window.focus(&this.storage.rule_focus, cx);
                })),
            );
        let rules = faults.rules.iter().enumerate().map(|(index, rule)| {
            let pattern = rule.pattern.clone();
            div()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .rounded_sm()
                .bg(rgb(0x2a2a2a))
                .child(rule.typed())
                .child(
                    div()
                        .id(("fault-remove", index))
                        .px_1()
                        .cursor_pointer()
                        .text_color(rgb(DIM))
                        .hover(|cross| cross.text_color(rgb(0xffffff)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let pattern = pattern.clone();
                            this.change_faults(cx, move |faults| {
                                faults.rules.retain(|rule| rule.pattern != pattern);
                                Ok(())
                            });
                        }))
                        .child("×"),
                )
        });

        // A switch: a word that is lit while it is on, and what it does.
        let switch = |this: &Self,
                      id: &'static str,
                      label: &'static str,
                      on: bool,
                      about: &'static str,
                      flip: fn(&mut crate::faults::Faults),
                      cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .pt_1()
                .child(
                    this.button(id, label, on, cx, move |this, cx| {
                        this.change_faults(cx, move |faults| {
                            flip(faults);
                            Ok(())
                        });
                    })
                    .border_1()
                    .border_color(rgb(LINE))
                    .flex_none(),
                )
                .child(faint(about).flex_1().min_w_0())
        };

        let pane = div()
            .id("faults")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .when(faults.any(), |pane| {
                pane.child(div().text_color(rgb(YELLOW)).child(
                    "Things are being made to go wrong for this origin, in every tab, until they are taken off here or the browser is closed.",
                ))
            })
            .when_some(said, |pane, said| {
                pane.child(div().text_color(rgb(YELLOW)).child(said))
            })
            .child(heading("Requests"))
            .child(faint(
                "For the requests this origin's apps make and the events its live pages post. The first rule that matches applies; each is marked in Network.",
            ))
            .child(div().pt_1().child(rule_field))
            .child(div().flex().flex_wrap().gap_2().pt_1().children(rules))
            .child(heading("The store"))
            .child(switch(
                self,
                "fault-full",
                "Full",
                faults.storage_full,
                "Whatever an app writes is refused, as it is when the origin has kept all it may.",
                |faults| faults.storage_full = !faults.storage_full,
                cx,
            ))
            .child(heading("Starting"))
            .child(switch(
                self,
                "fault-code",
                "Compile afresh",
                faults.skip_code,
                "Compiled code kept from earlier visits is not used. From the next time an app is started.",
                |faults| faults.skip_code = !faults.skip_code,
                cx,
            ))
            .child(switch(
                self,
                "fault-repeatable",
                "The same every time",
                faults.repeatable,
                "Random numbers come from a fixed start, and the clock reads a millisecond later each time it is looked at. From the next time an app is started.",
                |faults| faults.repeatable = !faults.repeatable,
                cx,
            ))
            .when(is_document, |pane| {
                pane.child(heading("This live page"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .pt_1()
                            .child(
                                self.button("fault-drop", "Drop the connection", false, cx, |this, cx| {
                                    this.origin_act(ToolAction::DropStream, cx);
                                })
                                .border_1()
                                .border_color(rgb(RED))
                                .flex_none(),
                            )
                            .child(
                                self.button("fault-stall", "Stall it for 10 s", false, cx, |this, cx| {
                                    this.origin_act(ToolAction::StallStream(STALL), cx);
                                })
                                .border_1()
                                .border_color(rgb(LINE))
                                .flex_none(),
                            )
                            .child(faint(
                                "As if the network had gone, or the server had gone quiet. Only a page that is still arriving has a connection.",
                            ).flex_1().min_w_0()),
                    )
            });
        div().flex().flex_col().flex_1().min_h_0().child(pane)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_values_are_named_for_what_they_look_like() {
        assert_eq!(shown(b"dark"), (Kind::Text, "dark".into()));
        assert_eq!(shown(br#"{"count": 3}"#).0, Kind::Json);
        assert_eq!(shown(b"[1, 2]\n").0, Kind::Json);
        assert_eq!(shown(b"{not closed").0, Kind::Text);
        assert_eq!(shown(b"").0, Kind::Text);
        // Line breaks do not break the line it is shown on.
        assert_eq!(shown(b"one\ntwo").1, "one two");
        assert_eq!(shown(&[0xff, 0x00, 0x7f]), (Kind::Bytes, "ff 00 7f".into()));
        let long = shown(&[0xff; 400]);
        assert!(long.1.ends_with(" …") && long.1.len() < 200);
        let long = shown("é".repeat(500).as_bytes());
        assert_eq!(long.1.chars().count(), MAX_SHOWN + 1);
    }

    #[test]
    fn a_key_and_its_value_are_read_as_typed() {
        assert_eq!(
            key_and_value("theme = dark"),
            Some(("theme".into(), b"dark".to_vec()))
        );
        // Only the first equals sign divides them, and a value may be empty.
        assert_eq!(
            key_and_value("query=a=b"),
            Some(("query".into(), b"a=b".to_vec()))
        );
        assert_eq!(key_and_value("empty ="), Some(("empty".into(), Vec::new())));
        assert_eq!(key_and_value("no value"), None);
        assert_eq!(key_and_value(" = nothing"), None);
    }
}
