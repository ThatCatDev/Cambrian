//! How an app's calls are answered, apart from the engine that runs it.
//!
//! An app queues changes and commits them, says things, and asks for
//! things. How many of each it may, and how what it prints becomes lines,
//! is the same whether Wasmtime runs it in the browser or a web browser's
//! own engine runs it in a page.

use std::time::Duration;

use crate::{Mutation, Voice};

/// How long one call into an app may take.
pub const MAX_CALL: Duration = Duration::from_secs(5);
/// The largest app that is loaded, in bytes once it is unpacked, and the
/// most that all the apps one document names may be together. All of an
/// app is held in memory before it starts, and a compressed body of under a
/// kilobyte can unpack to a gigabyte.
pub const MAX_APP_SIZE: usize = 256 << 20;
/// The most requests an app may have waiting for answers.
pub const MAX_REQUESTS_IN_FLIGHT: usize = 32;
/// The most changes an app may queue before committing them.
pub const MAX_PENDING_MUTATIONS: usize = 1_000_000;
/// The longest line of an app's output that is kept whole.
pub const MAX_LINE: usize = 4096;
/// How many lines of output an app may have passed on in a second. What it
/// says beyond that is counted and dropped.
pub const MAX_LINES_PER_SECOND: u32 = 400;
/// The most random bytes handed over in one call.
pub const MAX_RANDOM_BYTES: u64 = 1 << 16;
/// How finely an app is told the time that has passed: no finer, so that
/// it cannot time the machine it runs on.
pub const CLOCK_STEP: Duration = Duration::from_millis(1);

/// Why an app over `most` bytes is not loaded.
pub fn too_large(most: usize) -> String {
    format!(
        "it is over {} MiB unpacked, the most an app may be",
        most >> 20
    )
}

/// Why an app that would bring the apps of its page over `most` bytes is
/// not loaded.
pub fn together_too_large(most: usize) -> String {
    format!(
        "with the page's other apps it is over {} MiB unpacked, the most they may be together",
        most >> 20
    )
}

/// A line an app said, to be passed on.
pub type Line = (Voice, String);

/// What an app has asked for and not yet been given, and how much it has
/// been saying.
#[derive(Default)]
pub struct Calls {
    /// Changes made since the last commit.
    pending: Vec<Mutation>,
    /// Requests the app has made and not yet had answered.
    in_flight: usize,
    /// The unfinished line of standard output, and of standard error.
    partial: [Vec<u8>; 2],
    /// When the second being counted began, and the lines passed on in it.
    second: Option<Duration>,
    lines: u32,
    dropped: u64,
}

impl Calls {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues a change. The error is why the app is stopped.
    pub fn push(&mut self, mutation: Mutation) -> Result<(), &'static str> {
        if self.pending.len() >= MAX_PENDING_MUTATIONS {
            return Err("too many changes without a commit");
        }
        self.pending.push(mutation);
        Ok(())
    }

    /// The changes queued, which are queued no longer.
    pub fn commit(&mut self) -> Vec<Mutation> {
        std::mem::take(&mut self.pending)
    }

    /// The app makes a request. The error is why it is stopped.
    pub fn asked(&mut self) -> Result<(), &'static str> {
        if self.in_flight >= MAX_REQUESTS_IN_FLIGHT {
            return Err("it made too many requests at once");
        }
        self.in_flight += 1;
        Ok(())
    }

    /// A request of the app's has been answered.
    pub fn answered(&mut self) {
        self.in_flight = self.in_flight.saturating_sub(1);
    }

    /// Something the app said, `now` into its life: the lines to pass on,
    /// which are none if it is saying too much.
    pub fn say(&mut self, now: Duration, voice: Voice, text: &str) -> Vec<Line> {
        let mut lines = Vec::new();
        self.say_into(now, voice, text, &mut lines);
        lines
    }

    fn say_into(&mut self, now: Duration, voice: Voice, text: &str, lines: &mut Vec<Line>) {
        if self
            .second
            .is_none_or(|second| now.saturating_sub(second) >= Duration::from_secs(1))
        {
            self.second = Some(now);
            self.lines = 0;
            let dropped = std::mem::take(&mut self.dropped);
            if dropped > 0 {
                let note = format!("{dropped} more lines were said too fast to keep.");
                lines.push((Voice::Warn, note));
            }
        }
        if self.lines >= MAX_LINES_PER_SECOND {
            self.dropped += 1;
            return;
        }
        self.lines += 1;
        let text = match text.char_indices().find(|(at, _)| *at >= MAX_LINE) {
            Some((end, _)) => format!("{}…", &text[..end]),
            None => text.to_owned(),
        };
        lines.push((voice, text));
    }

    /// Takes what the app wrote to an output stream (0 is standard output,
    /// 1 standard error), and gives each line it finishes.
    pub fn wrote(&mut self, now: Duration, stream: usize, bytes: &[u8]) -> Vec<Line> {
        let mut lines = Vec::new();
        let voice = [Voice::Out, Voice::Err][stream.min(1)];
        let stream = stream.min(1);
        for &byte in bytes {
            let full = self.partial[stream].len() >= MAX_LINE;
            if byte == b'\n' || full {
                let line = std::mem::take(&mut self.partial[stream]);
                self.say_into(now, voice, &String::from_utf8_lossy(&line), &mut lines);
            }
            if byte != b'\n' {
                self.partial[stream].push(byte);
            }
        }
        lines
    }

    /// What the app printed without ending the line.
    pub fn finish_lines(&mut self, now: Duration) -> Vec<Line> {
        let mut lines = Vec::new();
        for (stream, voice) in [Voice::Out, Voice::Err].into_iter().enumerate() {
            let line = std::mem::take(&mut self.partial[stream]);
            if !line.is_empty() {
                self.say_into(now, voice, &String::from_utf8_lossy(&line), &mut lines);
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_becomes_lines_and_too_much_of_it_is_dropped() {
        let now = Duration::ZERO;
        let mut calls = Calls::new();
        // A line is passed on when it ends, however it was written.
        let mut said = calls.wrote(now, 0, b"one\ntw");
        said.extend(calls.wrote(now, 1, b"oops"));
        said.extend(calls.wrote(now, 0, b"o\n"));
        assert_eq!(
            said,
            [
                (Voice::Out, "one".to_owned()),
                (Voice::Out, "two".to_owned())
            ]
        );
        // What is left when the app returns is a line too.
        assert_eq!(calls.finish_lines(now), [(Voice::Err, "oops".to_owned())]);
        // A line with no end is cut into pieces, not kept for ever.
        assert_eq!(calls.wrote(now, 0, &vec![b'x'; MAX_LINE * 2 + 10]).len(), 2);
        assert_eq!(calls.partial[0].len(), 10);
        // Only so many lines in a second are passed on.
        let mut calls = Calls::new();
        let mut passed = 0;
        for _ in 0..MAX_LINES_PER_SECOND * 2 {
            passed += calls.say(now, Voice::Out, "again").len();
        }
        assert_eq!(passed, MAX_LINES_PER_SECOND as usize);
        assert_eq!(calls.dropped, u64::from(MAX_LINES_PER_SECOND));
        // The next second says how many were dropped.
        let later = calls.say(Duration::from_secs(2), Voice::Out, "again");
        assert_eq!(later.len(), 2);
        assert_eq!(later[0].0, Voice::Warn);
    }

    #[test]
    fn only_so_much_may_be_waiting() {
        let mut calls = Calls::new();
        for _ in 0..MAX_REQUESTS_IN_FLIGHT {
            calls.asked().unwrap();
        }
        assert!(calls.asked().is_err());
        calls.answered();
        assert!(calls.asked().is_ok());
    }
}
