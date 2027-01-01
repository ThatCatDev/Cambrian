//! What a document carries of its app's start, so that the app builds the
//! page the document showed. How it is made and played back is the
//! browser's (`platform-host`'s `replay`).

use serde::{Deserialize, Serialize};

use crate::{Request, Response};

/// The most random bytes a recording holds.
pub const MAX_RANDOM: usize = 64 << 10;
/// The most readings of the clock.
pub const MAX_CLOCK: usize = 4096;
/// The most answered requests.
pub const MAX_ANSWERS: usize = 64;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Recording {
    /// The random bytes handed over, in the order they were.
    pub random: Vec<u8>,
    /// What the clock read each time it was asked, in nanoseconds.
    pub clock: Vec<u64>,
    /// The requests made and what came back.
    pub answers: Vec<(Request, Result<Response, String>)>,
}

impl Recording {
    /// Whether the recording is within what one may hold.
    pub fn check(&self) -> Result<(), String> {
        let within = self.random.len() <= MAX_RANDOM
            && self.clock.len() <= MAX_CLOCK
            && self.answers.len() <= MAX_ANSWERS;
        match within {
            true => Ok(()),
            false => Err("its recording of the app's start is too large".into()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.random.is_empty() && self.clock.is_empty() && self.answers.is_empty()
    }
}
