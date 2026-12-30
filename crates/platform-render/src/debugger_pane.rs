//! The developer tools' Debugger: an app held where it went wrong, with
//! the calls it was in, their variables, its globals and its memory.
//!
//! An app can only be held if it was started to be debugged, which
//! compiles it differently and makes it slower, so the pane first offers
//! to start it again that way.

use gpui::{
    Context, Div, FocusHandle, FontWeight, KeyDownEvent, SharedString, Window, div, prelude::*, px,
    rgb,
};
use platform_host::{Breakpoint, DebugCommand, Frame, MemoryPart, StepKind};

use crate::DebugWanted;
use crate::devtools::DevTools;

const DIM: u32 = 0x8a8a8a;
const LINE: u32 = 0x3a3a3a;
const BLUE: u32 = 0x4a90d9;
const YELLOW: u32 = 0xd7ba7d;
/// How many bytes of memory are on a line.
const ACROSS: usize = 16;

/// How a paused app is being looked at.
pub(crate) struct DebuggerView {
    /// Which of its calls is chosen, counted from the innermost. Until one
    /// is, the innermost in the app's own code is shown.
    pub(crate) frame: Option<usize>,
    /// The list of calls, and the pause it was last brought to the app's
    /// own code for.
    calls: gpui::ScrollHandle,
    brought_for: u64,
    /// What is being typed to break on.
    pub(crate) breakpoint: String,
    pub(crate) breakpoint_focus: FocusHandle,
    /// The address typed, to show the memory at.
    pub(crate) address: String,
    pub(crate) address_focus: FocusHandle,
}

impl DebuggerView {
    pub(crate) fn new(cx: &mut gpui::App) -> Self {
        Self {
            frame: None,
            calls: gpui::ScrollHandle::new(),
            brought_for: 0,
            breakpoint: String::new(),
            breakpoint_focus: cx.focus_handle(),
            address: String::new(),
            address_focus: cx.focus_handle(),
        }
    }
}

/// An address as it may be typed: `0x1f40`, `1f40h` or `8000`.
pub(crate) fn address_of(typed: &str) -> Option<u64> {
    let typed = typed.trim().replace('_', "");
    let hex = typed
        .strip_prefix("0x")
        .or_else(|| typed.strip_prefix("0X"))
        .or_else(|| typed.strip_suffix('h'));
    match hex {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => typed.parse().ok(),
    }
}

/// Memory as lines of sixteen bytes: the address, the bytes in hex, and
/// the same as text where they are printable.
pub(crate) fn hex_lines(part: &MemoryPart) -> Vec<String> {
    part.bytes
        .chunks(ACROSS)
        .enumerate()
        .map(|(row, bytes)| {
            let address = part.address + (row * ACROSS) as u64;
            let hex: Vec<String> = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            let text: String = bytes
                .iter()
                .map(|&byte| match byte {
                    0x20..=0x7e => byte as char,
                    _ => '·',
                })
                .collect();
            format!("{address:08x}  {:<47}  {text}", hex.join(" "))
        })
        .collect()
}

/// Whether a call is in the app's own code, as far as its place says.
fn in_the_app(frame: &Frame) -> bool {
    frame
        .place
        .as_deref()
        .is_some_and(|place| !place.starts_with("rust/") && !place.starts_with("libc/"))
}

fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .pt_1()
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(0xffffff))
        .child(text.into())
}

fn faint(text: impl Into<SharedString>) -> Div {
    div().text_color(rgb(DIM)).child(text.into())
}

impl DevTools {
    fn on_address_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "enter" {
            if let Some(address) = address_of(&self.debugger.address) {
                self.show_memory(address, cx);
            }
            cx.stop_propagation();
            return cx.notify();
        }
        if crate::console_pane::type_into(&mut self.debugger.address, event, window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn tell(&self, command: DebugCommand, cx: &mut Context<Self>) {
        if let Some(app) = &self.app {
            (app.read(cx).send_debug)(command);
        }
    }

    fn on_breakpoint_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "enter" {
            let asked = std::mem::take(&mut self.debugger.breakpoint);
            let asked = asked.trim();
            if !asked.is_empty() {
                self.tell(DebugCommand::Break(asked.to_owned()), cx);
            }
            cx.stop_propagation();
            return cx.notify();
        }
        if crate::console_pane::type_into(&mut self.debugger.breakpoint, event, window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// The breakpoints, each with a way to take it off, and a field to
    /// add one.
    fn breakpoint_strip(
        &self,
        breakpoints: Vec<Breakpoint>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let focused = self.debugger.breakpoint_focus.is_focused(window);
        let typed = self.debugger.breakpoint.clone();
        let field = div()
            .id("debug-breakpoint")
            .track_focus(&self.debugger.breakpoint_focus)
            .on_key_down(cx.listener(Self::on_breakpoint_key))
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.debugger.breakpoint_focus, cx);
            }))
            .w(px(330.0))
            .flex_none()
            .px_2()
            .flex()
            .items_center()
            .rounded_sm()
            .bg(rgb(0x1a1a1a))
            .border_1()
            .border_color(rgb(if focused { BLUE } else { LINE }))
            .when(typed.is_empty() && !focused, |field| {
                field
                    .text_color(rgb(DIM))
                    .child("a function, or file.rs:line, then enter")
            })
            .when(!typed.is_empty() || focused, |field| {
                field.child(SharedString::from(typed))
            })
            .when(focused, |field| {
                field.child(div().w(px(1.0)).h_3().bg(rgb(0xe6e6e6)))
            });
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(faint("Hold it at"))
            .children(breakpoints.into_iter().enumerate().map(|(index, set)| {
                let asked = set.asked.clone();
                let found = set.places > 0;
                let label = match set.at.is_empty() {
                    true => set.asked.clone(),
                    false => format!("{} ({})", set.asked, set.at),
                };
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .rounded_sm()
                    .bg(rgb(0x2a2a2a))
                    // One that was not found holds nothing.
                    .when(!found, |chip| chip.text_color(rgb(DIM)))
                    .child(label)
                    .child(
                        div()
                            .id(("unbreak", index))
                            .px_1()
                            .cursor_pointer()
                            .text_color(rgb(DIM))
                            .hover(|cross| cross.text_color(rgb(0xffffff)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tell(DebugCommand::Unbreak(asked.clone()), cx);
                            }))
                            .child("×"),
                    )
            }))
            .child(field)
    }

    /// Asks the paused app for its memory from `address` on.
    fn show_memory(&mut self, address: u64, cx: &mut Context<Self>) {
        self.debugger.address = format!("{address:#x}");
        if let Some(app) = &self.app {
            (app.read(cx).send_debug)(DebugCommand::Memory { address });
        }
    }

    /// Asks for the app to be started again, to be debugged or as usual.
    fn want_debugging(&mut self, wanted: bool, cx: &mut Context<Self>) {
        if let Some(app) = &self.app {
            app.update(cx, |_, cx| cx.emit(DebugWanted(wanted)));
        }
    }

    /// A few lines in the middle of the pane, and something to press.
    fn debugger_offer(
        &self,
        lines: &[&'static str],
        button: Option<(&'static str, bool)>,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_2()
            .children(lines.iter().map(|line| faint(*line)))
            .children(button.map(|(label, wanted)| {
                div()
                    .id("debug-toggle")
                    .mt_2()
                    .px_3()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(BLUE))
                    .text_color(rgb(0xffffff))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.want_debugging(wanted, cx)))
                    .child(label)
            }))
    }

    /// The Debugger pane.
    pub(crate) fn render_debugger(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(app) = self.app.clone() else {
            return div();
        };
        let app = app.read(cx);
        let breakpoints = app.breakpoints.clone();
        let Some(pause) = app.pause.clone() else {
            if app.debugging == Some(true) && app.stopped.is_none() {
                // Running, and able to be held: by hand, or at a breakpoint.
                let bar = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(
                        self.button("debug-pause", "Pause", false, cx, |this, cx| {
                            this.tell(DebugCommand::Pause, cx);
                        })
                        .bg(rgb(BLUE))
                        .text_color(rgb(0xffffff)),
                    )
                    .child(faint("Running. Pause holds it at the next thing it does."))
                    .child(div().flex_1())
                    .child(self.button(
                        "debug-toggle",
                        "Start it again as usual",
                        false,
                        cx,
                        |this, cx| {
                            this.want_debugging(false, cx);
                        },
                    ));
                let strip = self.breakpoint_strip(breakpoints, window, cx);
                let words = self.debugger_offer(
                    &[
                        "This app is being debugged, and runs slower for it.",
                        "It is held here at a breakpoint, when it is paused, and when it crashes,",
                        "is refused something or stops responding.",
                    ],
                    None,
                    cx,
                );
                return div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(bar)
                    .child(strip)
                    .child(words);
            }
            return match app.debugging {
                None => self.debugger_offer(
                    &["This page is a document. Nothing in it runs, so there is nothing to debug."],
                    None,
                    cx,
                ),
                Some(false) => self.debugger_offer(
                    &[
                        "This app is running as usual, and cannot be stopped to be looked into.",
                        "Started again to be debugged, it is held where it is when it crashes, is",
                        "refused something or stops responding. It runs slower that way.",
                    ],
                    Some(("Start it again to debug it", true)),
                    cx,
                ),
                Some(true) => self.debugger_offer(
                    &[
                        "This app is being debugged, and runs slower for it.",
                        "It will be held here when it crashes, is refused something or stops responding.",
                    ],
                    Some(("Start it again as usual", false)),
                    cx,
                ),
            };
        };
        let memory = app.memory.clone();
        let pauses = app.pauses;
        // It opens on the innermost call in the app's own code, which is
        // usually far below the library's calls that ended it.
        // Held at a breakpoint or a step, it opens on where it is.
        let own = match pause.fault {
            true => pause.frames.iter().position(in_the_app).unwrap_or(0),
            false => 0,
        };
        if self.debugger.brought_for != pauses {
            self.debugger.brought_for = pauses;
            self.debugger.frame = None;
            // The heading is the list's first child.
            self.debugger.calls.scroll_to_item(own + 1);
        }
        let chosen = self
            .debugger
            .frame
            .unwrap_or(own)
            .min(pause.frames.len().saturating_sub(1));

        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .id("debug-continue")
                    .px_2()
                    .rounded_sm()
                    .bg(rgb(BLUE))
                    .text_color(rgb(0xffffff))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.debugger.frame = None;
                        this.tell(DebugCommand::Continue, cx);
                    }))
                    // After a fault there is only its end to go on to.
                    .child(if pause.fault { "Let it go" } else { "Go on" }),
            )
            .when(!pause.fault, |bar| {
                let step = |id, label, kind, cx: &mut Context<Self>| {
                    self.button(id, label, false, cx, move |this, cx| {
                        this.debugger.frame = None;
                        this.tell(DebugCommand::Step(kind), cx);
                    })
                    .border_1()
                    .border_color(rgb(LINE))
                };
                bar.child(step("debug-over", "Step over", StepKind::Over, cx))
                    .child(step("debug-into", "Step into", StepKind::Into, cx))
                    .child(step("debug-out", "Step out", StepKind::Out, cx))
            })
            .child(
                div()
                    .text_color(rgb(YELLOW))
                    .child(format!("Held. {}", pause.reason)),
            );

        // The calls it was in, innermost first.
        let calls = div()
            .id("debug-calls")
            .track_scroll(&self.debugger.calls)
            .flex_1()
            .min_w(px(240.0))
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(rgb(LINE))
            .p_2()
            .child(heading("Calls, innermost first"))
            .children(pause.frames.iter().enumerate().map(|(index, frame)| {
                let colour = if in_the_app(frame) { 0xe6e6e6 } else { DIM };
                div()
                    .id(("call", index))
                    .px_1()
                    .cursor_pointer()
                    .when(index == chosen, |line| line.bg(rgb(0x264f78)))
                    .hover(|line| line.bg(rgb(0x333333)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.debugger.frame = Some(index);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_color(rgb(colour))
                            .child(format!("{index}: {}", frame.function)),
                    )
                    .children(frame.place.clone().map(|place| faint(place).pl_4()))
            }));

        // What the chosen call holds.
        let values = |title: &'static str, values: &[String], name: &'static str| {
            let lines: Vec<Div> = values
                .iter()
                .enumerate()
                .map(|(index, value)| {
                    div()
                        .flex()
                        .gap_2()
                        .child(faint(format!("{name} {index}")).w(px(72.0)).flex_none())
                        .child(div().child(value.clone()))
                })
                .collect();
            div()
                .child(heading(title))
                .when(lines.is_empty(), |list| list.child(faint("none")))
                .children(lines)
        };
        let frame = pause.frames.get(chosen).cloned().unwrap_or_default();
        let held = div()
            .id("debug-values")
            .w(px(250.0))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(rgb(LINE))
            .p_2()
            .child(values("Variables", &frame.locals, "local"))
            .child(values("Working values", &frame.stack, "value"))
            .child(values("Globals", &pause.globals, "global"));

        // Its memory, a part at a time.
        let focused = self.debugger.address_focus.is_focused(window);
        let typed = self.debugger.address.clone();
        let field = div()
            .id("debug-address")
            .track_focus(&self.debugger.address_focus)
            .on_key_down(cx.listener(Self::on_address_key))
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.debugger.address_focus, cx);
            }))
            .w(px(150.0))
            .px_2()
            .flex()
            .items_center()
            .rounded_sm()
            .bg(rgb(0x1a1a1a))
            .border_1()
            .border_color(rgb(if focused { BLUE } else { LINE }))
            .when(typed.is_empty() && !focused, |field| {
                field.text_color(rgb(DIM)).child("address, then enter")
            })
            .when(!typed.is_empty() || focused, |field| {
                field.child(SharedString::from(typed))
            })
            .when(focused, |field| {
                field.child(div().w(px(1.0)).h_3().bg(rgb(0xe6e6e6)))
            });
        let at = memory.as_ref().map(|part| part.address);
        let step =
            |id: &'static str, label: &'static str, to: Option<u64>, cx: &mut Context<Self>| {
                div()
                    .id(id)
                    .px_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|button| button.bg(rgb(0x3a3a3a)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(to) = to {
                            this.show_memory(to, cx);
                        }
                    }))
                    .child(label)
            };
        let shown = platform_host::MEMORY_SHOWN as u64;
        let lines = memory.as_ref().map(hex_lines).unwrap_or_default();
        let memory_pane = div()
            .id("debug-memory")
            .w(px(560.0))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(heading(format!("Memory, {} bytes", pause.memory_size)).pt_0())
                    .child(div().flex_1())
                    .child(step(
                        "debug-back",
                        "◀",
                        at.map(|at| at.saturating_sub(shown)),
                        cx,
                    ))
                    .child(field)
                    .child(step(
                        "debug-on",
                        "▶",
                        at.map(|at| at.saturating_add(shown)),
                        cx,
                    )),
            )
            .when(memory.is_none(), |pane| {
                pane.child(faint("Type an address to see what is there."))
            })
            .when(memory.is_some() && lines.is_empty(), |pane| {
                pane.child(faint("There is no memory at that address."))
            })
            .when(
                at.is_some() && at == pause.memory.as_ref().map(|part| part.address),
                |pane| pane.child(faint("The top of the app's own stack:")),
            )
            .children(
                lines
                    .into_iter()
                    .map(|line| div().whitespace_nowrap().child(line)),
            );

        let strip = self.breakpoint_strip(breakpoints, window, cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(bar)
            .child(strip)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(calls)
                    .child(held)
                    .child(memory_pane),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_read_as_it_is_usually_written() {
        assert_eq!(address_of("0x1f40"), Some(0x1f40));
        assert_eq!(address_of(" 0XFF "), Some(255));
        assert_eq!(address_of("1f40h"), Some(0x1f40));
        assert_eq!(address_of("8000"), Some(8000));
        assert_eq!(address_of("1_048_576"), Some(1_048_576));
        assert_eq!(address_of("stack"), None);
        assert_eq!(address_of(""), None);
    }

    #[test]
    fn memory_is_laid_out_sixteen_bytes_to_a_line() {
        let part = MemoryPart {
            address: 0xfff0,
            bytes: b"Hello, memory!\x00\xff\x01".to_vec(),
        };
        assert_eq!(
            hex_lines(&part),
            [
                "0000fff0  48 65 6c 6c 6f 2c 20 6d 65 6d 6f 72 79 21 00 ff  Hello, memory!··",
                "00010000  01                                               ·",
            ]
        );
    }
}
