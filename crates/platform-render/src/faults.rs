//! Things made to go wrong on purpose, from the developer tools, to see
//! what an app or a live page does about them.
//!
//! They are kept for an origin, by the browser, and apply to whatever of
//! that origin runs until they are taken off or the browser closes. None
//! of them gives an app anything it could not meet anyway: a request that
//! fails, a store that is full, a server that goes quiet.

use std::sync::{Arc, Mutex};

/// The most rules kept for an origin.
pub const MAX_RULES: usize = 32;
/// The longest a request is held up, in milliseconds.
pub const MAX_DELAY: u64 = 60_000;

/// What is done to a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// It fails, as if the server could not be reached.
    Fail,
    /// It is answered with this status and nothing else, and not sent.
    Status(u16),
    /// It is sent this many milliseconds late.
    Delay(u64),
}

/// What is done to the requests whose address has `pattern` in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// Part of an address, or `*` for every request.
    pub pattern: String,
    pub action: Action,
}

impl Rule {
    /// Reads a rule as it is typed: part of an address, then `fail`, a
    /// status (`503`), or `delay` and milliseconds.
    pub fn parse(line: &str) -> Result<Self, String> {
        let mut words = line.split_whitespace();
        let how = "Type part of an address, then: fail, a status such as 503, or delay 2000.";
        let (Some(pattern), Some(action)) = (words.next(), words.next()) else {
            return Err(how.into());
        };
        let action = match (action, words.next()) {
            ("fail", None) => Action::Fail,
            ("delay", Some(time)) => match time.parse::<u64>() {
                Ok(time) if (1..=MAX_DELAY).contains(&time) => Action::Delay(time),
                _ => {
                    return Err(format!("A delay is in milliseconds, up to {MAX_DELAY}."));
                }
            },
            (status, None) => match status.parse::<u16>() {
                Ok(status) if (100..=599).contains(&status) => Action::Status(status),
                _ => return Err(how.into()),
            },
            _ => return Err(how.into()),
        };
        if words.next().is_some() || pattern.len() > 256 {
            return Err(how.into());
        }
        Ok(Self {
            pattern: pattern.to_owned(),
            action,
        })
    }

    pub fn matches(&self, url: &str) -> bool {
        self.pattern == "*" || url.contains(&self.pattern)
    }

    /// The rule as it is typed.
    pub fn typed(&self) -> String {
        match self.action {
            Action::Fail => format!("{} fail", self.pattern),
            Action::Status(status) => format!("{} {status}", self.pattern),
            Action::Delay(time) => format!("{} delay {time}", self.pattern),
        }
    }
}

/// What is made to go wrong for one origin.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    /// For the requests its apps and documents make. The first that
    /// matches a request is the one that applies.
    pub rules: Vec<Rule>,
    /// The store takes nothing more, as if it were full.
    pub storage_full: bool,
    /// Compiled code kept from earlier visits is not used: every app is
    /// compiled afresh.
    pub skip_code: bool,
    /// Apps are started with random numbers and a clock that are the same
    /// every time.
    pub repeatable: bool,
}

impl Faults {
    /// Adds a rule, in place of one for the same part of an address.
    pub fn add(&mut self, rule: Rule) -> Result<(), String> {
        self.rules.retain(|kept| kept.pattern != rule.pattern);
        if self.rules.len() >= MAX_RULES {
            return Err(format!("No more than {MAX_RULES} rules are kept."));
        }
        self.rules.push(rule);
        Ok(())
    }

    /// What is done to a request for `url`, if anything.
    pub fn for_request(&self, url: &str) -> Option<Action> {
        let rule = self.rules.iter().find(|rule| rule.matches(url))?;
        Some(rule.action)
    }

    pub fn any(&self) -> bool {
        *self != Self::default()
    }

    /// Reads one fault as it is given on the command line: a rule, or
    /// `storage-full`, `skip-code` or `repeatable`.
    pub fn set(&mut self, given: &str) -> Result<(), String> {
        match given.trim() {
            "storage-full" => self.storage_full = true,
            "skip-code" => self.skip_code = true,
            "repeatable" => self.repeatable = true,
            rule => self.add(Rule::parse(rule)?)?,
        }
        Ok(())
    }
}

/// One origin's faults, as the browser and the tools share them.
pub type Shared = Arc<Mutex<Faults>>;

/// What an origin's store holds, for the tools to show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoreSnapshot {
    /// Every key and its value, in the keys' order.
    pub values: Vec<(String, Vec<u8>)>,
    /// Bytes used, counting keys and values, and how many may be.
    pub used: usize,
    pub quota: usize,
    /// How many apps' compiled code is kept for the origin, and its size.
    pub code_files: usize,
    pub code_bytes: u64,
}

/// What the tools can have done to an origin.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolAction {
    /// Sets a value in the store.
    Set(String, Vec<u8>),
    Remove(String),
    /// Removes everything in the store.
    Clear,
    /// Removes the compiled code kept for the origin.
    ClearCode,
    /// The faults were changed, and are to be applied.
    FaultsChanged,
    /// A live page's connection is dropped, as if the network had.
    DropStream,
    /// A live page's server is not heard for this long.
    StallStream(std::time::Duration),
}

/// How the process a page's code runs in is held, and what it is doing.
#[derive(Debug, Clone, PartialEq)]
pub struct Confinement {
    pub process_id: u32,
    /// Whether the operating system confines the process, or `None`
    /// where it cannot be asked.
    pub sandboxed: Option<bool>,
    /// How many apps and documents of the origin the process holds.
    pub pages: usize,
    /// How many of their requests wait for an answer, and how many may.
    pub requests_waiting: usize,
    pub requests_allowed: usize,
}

/// What the browser gives the tools to work on a page's origin with.
pub struct OriginTools {
    /// The origin, as the browser recorded it.
    pub origin: String,
    /// Asks how the origin's process is held, now.
    pub confinement: Box<dyn Fn() -> Confinement>,
    pub faults: Shared,
    /// Reads the store as it is.
    pub store: Box<dyn Fn() -> StoreSnapshot>,
    /// Does something, or says why it could not.
    pub act: Box<dyn Fn(ToolAction) -> Result<(), String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_read_as_typed_and_written_back_the_same() {
        for typed in ["api/ fail", "issues.json 503", "* delay 2000"] {
            assert_eq!(Rule::parse(typed).unwrap().typed(), typed);
        }
        let rule = Rule::parse("  /save   delay   250 ").unwrap();
        assert_eq!(
            (rule.pattern.as_str(), rule.action),
            ("/save", Action::Delay(250))
        );
        for wrong in [
            "",
            "api/",
            "api/ explode",
            "api/ 99",
            "api/ 600",
            "api/ delay",
            "api/ delay 0",
            "api/ delay 600000",
            "api/ fail now",
            "api/ 503 again",
        ] {
            assert!(Rule::parse(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn the_first_rule_that_matches_a_request_applies() {
        let mut faults = Faults::default();
        assert!(!faults.any());
        faults.set("issues.json 503").unwrap();
        faults.set("* delay 100").unwrap();
        assert_eq!(
            faults.for_request("http://localhost/tracker/issues.json"),
            Some(Action::Status(503))
        );
        assert_eq!(
            faults.for_request("http://localhost/other"),
            Some(Action::Delay(100))
        );
        // A rule for the same part of an address takes the old one's place.
        faults.set("issues.json fail").unwrap();
        assert_eq!(faults.rules.len(), 2);
        assert_eq!(faults.for_request("/issues.json"), Some(Action::Delay(100)));
        faults.rules.remove(0);
        assert_eq!(faults.for_request("/issues.json"), Some(Action::Fail));
        assert_eq!(faults.for_request("/other"), None);

        faults.set("storage-full").unwrap();
        faults.set("repeatable").unwrap();
        faults.set("skip-code").unwrap();
        assert!(faults.storage_full && faults.repeatable && faults.skip_code && faults.any());
        assert!(faults.set("nonsense").is_err());
        for number in 0..MAX_RULES {
            let _ = faults.set(&format!("part{number} fail"));
        }
        assert_eq!(faults.rules.len(), MAX_RULES);
    }
}
