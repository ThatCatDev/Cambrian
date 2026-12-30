//! What a page answers to the browser's debugging port: the commands the
//! Debugger pane gives, typed as lines, each answered with a line of JSON.
//!
//! The port itself is the browser's (`--debug-port`); this is what a line
//! that came in on it means for one page. Nothing here does more than the
//! tools' panes do, and what is sent back is what they show.

use gpui::Context;
use platform_host::{DebugCommand, StepKind};
use serde_json::{Value, json};

use crate::AppView;

/// The most lines of the console sent at once.
const MAX_LINES: usize = 500;

/// What the port can be asked, for `help` and for a line not understood.
pub const COMMANDS: &str = "status; stack; pause; continue; step over|into|out; break PLACE; unbreak PLACE; breakpoints; memory [ADDRESS]; console [LINES]; tree; help";

/// Something asked of a page.
#[derive(Debug, PartialEq)]
pub(crate) enum Asked {
    Status,
    Stack,
    /// Something to tell the app's debugger, and the word for it.
    Tell(DebugCommand, &'static str),
    Breakpoints,
    /// The memory last shown.
    Memory,
    Console(usize),
    Tree,
    Help,
}

/// Reads a line as it came in.
pub(crate) fn asked(line: &str) -> Result<Asked, String> {
    let line = line.trim();
    let (verb, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    let place = |tell: fn(String) -> DebugCommand, word| match rest.is_empty() {
        true => Err(format!(
            "`{verb}` needs a place: a function's name, or a file and line such as lib.rs:46"
        )),
        false => Ok(Asked::Tell(tell(rest.to_owned()), word)),
    };
    let alone = |asked| match rest.is_empty() {
        true => Ok(asked),
        false => Err(format!("`{verb}` takes nothing after it")),
    };
    match verb {
        "status" => alone(Asked::Status),
        "stack" => alone(Asked::Stack),
        "pause" => alone(Asked::Tell(DebugCommand::Pause, "pause")),
        "continue" => alone(Asked::Tell(DebugCommand::Continue, "continue")),
        "step" => {
            let kind = match rest {
                "" | "over" => StepKind::Over,
                "into" => StepKind::Into,
                "out" => StepKind::Out,
                other => return Err(format!("`{other}` is not a way to step: over, into or out")),
            };
            Ok(Asked::Tell(DebugCommand::Step(kind), "step"))
        }
        "break" => place(DebugCommand::Break, "break"),
        "unbreak" => place(DebugCommand::Unbreak, "unbreak"),
        "breakpoints" => alone(Asked::Breakpoints),
        "memory" if rest.is_empty() => Ok(Asked::Memory),
        "memory" => {
            let address = match rest.strip_prefix("0x") {
                Some(hex) => u64::from_str_radix(hex, 16).ok(),
                None => rest.parse().ok(),
            };
            let address = address.ok_or_else(|| format!("`{rest}` is not an address"))?;
            Ok(Asked::Tell(DebugCommand::Memory { address }, "memory"))
        }
        "console" if rest.is_empty() => Ok(Asked::Console(50)),
        "console" => {
            let lines: usize = rest
                .parse()
                .map_err(|_| format!("`{rest}` is not a number of lines"))?;
            Ok(Asked::Console(lines.clamp(1, MAX_LINES)))
        }
        "tree" => alone(Asked::Tree),
        "help" => alone(Asked::Help),
        _ => Err(format!("`{verb}` is not understood. There is: {COMMANDS}")),
    }
}

/// An answer that something could not be done.
pub fn refusal(why: &str) -> String {
    json!({ "ok": false, "error": why }).to_string()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl AppView {
    /// Where the app is held, as the port says it.
    fn pause_said(&self) -> Value {
        let Some(pause) = &self.pause else {
            return json!({ "paused": false });
        };
        let frames: Vec<Value> = pause
            .frames
            .iter()
            .map(|frame| {
                json!({
                    "function": frame.function,
                    "place": frame.place,
                    "locals": frame.locals,
                    "stack": frame.stack,
                })
            })
            .collect();
        json!({
            "paused": true,
            "reason": pause.reason,
            "fault": pause.fault,
            "frames": frames,
            "globals": pause.globals,
            "memory_size": pause.memory_size,
        })
    }

    /// Answers a line that came in on the debugging port, with one line
    /// of JSON. A command for the app's debugger is passed on as the
    /// Debugger pane would pass it.
    pub fn remote(&mut self, line: &str, cx: &mut Context<Self>) -> String {
        let asked = match asked(line) {
            Ok(asked) => asked,
            Err(why) => return refusal(&why),
        };
        let mut answer = match asked {
            Asked::Status => json!({
                "app": self.debugging.is_some(),
                "debugging": self.debugging == Some(true),
                "paused": self.pause.is_some(),
                "stopped": self.stopped,
                "commits": self.commits,
                "nodes": self.tree.len(),
            }),
            Asked::Stack => self.pause_said(),
            Asked::Tell(command, word) => {
                let held = self.pause.as_ref();
                let refused = match (&command, self.debugging) {
                    (_, None) => Some("The tab shows a document, which runs nothing."),
                    (_, Some(false)) => Some(
                        "The app was not started to be debugged. Start the browser with --debug, or turn debugging on in the Debugger pane.",
                    ),
                    _ if self.stopped.is_some() => Some("The app has stopped."),
                    (DebugCommand::Continue | DebugCommand::Step(_), _) if held.is_none() => Some(
                        "The app is not held anywhere. `pause` holds it at the next thing it does.",
                    ),
                    (DebugCommand::Step(_), _) if held.is_some_and(|pause| pause.fault) => Some(
                        "This is where the app went wrong. It can be looked at, and `continue` lets it stop.",
                    ),
                    (DebugCommand::Memory { .. }, _) if held.is_none() => {
                        Some("Memory is read while the app is held.")
                    }
                    _ => None,
                };
                if let Some(why) = refused {
                    return refusal(why);
                }
                (self.send_debug)(command);
                cx.notify();
                json!({ "sent": word })
            }
            Asked::Breakpoints => {
                let list: Vec<Value> = self
                    .breakpoints
                    .iter()
                    .map(
                        |held| json!({ "asked": held.asked, "places": held.places, "at": held.at }),
                    )
                    .collect();
                json!({ "breakpoints": list })
            }
            Asked::Memory => match &self.memory {
                Some(part) => json!({ "address": part.address, "bytes": hex(&part.bytes) }),
                None => {
                    return refusal("No memory has been read. It is read while the app is held.");
                }
            },
            Asked::Console(lines) => {
                let skipped = self.journal.len().saturating_sub(lines);
                let list: Vec<Value> = self
                    .journal
                    .iter()
                    .skip(skipped)
                    .map(|entry| {
                        json!({
                            "at": (entry.at.as_secs_f64() * 1000.0).round() / 1000.0,
                            "kind": entry.kind.name(),
                            "text": entry.text,
                            "times": entry.times,
                        })
                    })
                    .collect();
                json!({ "lines": list })
            }
            Asked::Tree => json!({ "tree": platform_host::headless::page_text(&self.tree) }),
            Asked::Help => json!({ "commands": COMMANDS }),
        };
        answer["ok"] = json!(true);
        answer.to_string()
    }

    /// What the port should be told unasked, if the app has been held or
    /// let go since this was last called: a line of JSON.
    pub fn remote_event(&mut self) -> Option<String> {
        let now = (self.pause.is_some(), self.pauses);
        if now == self.remote_told {
            return None;
        }
        let was_held = self.remote_told.0;
        self.remote_told = now;
        let mut event = match (now.0, was_held) {
            (true, _) => self.pause_said(),
            (false, true) => json!({}),
            (false, false) => return None,
        };
        event["event"] = json!(if now.0 { "paused" } else { "resumed" });
        Some(event.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_read_as_what_the_debugger_pane_can_do() {
        let tell = |command, word| Ok(Asked::Tell(command, word));
        assert_eq!(asked(" status "), Ok(Asked::Status));
        assert_eq!(asked("continue"), tell(DebugCommand::Continue, "continue"));
        assert_eq!(
            asked("step"),
            tell(DebugCommand::Step(StepKind::Over), "step")
        );
        assert_eq!(
            asked("step into"),
            tell(DebugCommand::Step(StepKind::Into), "step")
        );
        assert_eq!(
            asked("break console-rs/src/lib.rs:46"),
            tell(
                DebugCommand::Break("console-rs/src/lib.rs:46".into()),
                "break"
            )
        );
        assert_eq!(
            asked("memory 0x10"),
            tell(DebugCommand::Memory { address: 16 }, "memory")
        );
        assert_eq!(asked("memory"), Ok(Asked::Memory));
        assert_eq!(asked("console"), Ok(Asked::Console(50)));
        assert_eq!(asked("console 100000"), Ok(Asked::Console(MAX_LINES)));
        for wrong in [
            "",
            "break",
            "step sideways",
            "memory here",
            "status now",
            "rm -rf",
        ] {
            assert!(asked(wrong).is_err(), "{wrong}");
        }
        let refused: Value = serde_json::from_str(&refusal("no")).unwrap();
        assert_eq!(refused, json!({ "ok": false, "error": "no" }));
    }
}
