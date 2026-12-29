//! Where a tab has been: the pages its engine showed and the apps and
//! documents shown in their place, in the order they were visited.
//!
//! The engine keeps a history of its own, of pages only. Apps and documents
//! reached from the address bar or from a link in another app never pass
//! through the engine, so the tab keeps the full list here and moves the
//! engine along its own history when a step lands on something it holds.

/// One place in a tab's history.
#[derive(Debug, Clone, PartialEq)]
enum Stop {
    /// A page shown by the engine. `engine` is its place in the engine's
    /// history, once the engine has reported it.
    Page { url: String, engine: Option<usize> },
    /// An app or document. `engine` is set when the engine followed a link
    /// there itself and so holds an entry for it.
    App { url: String, engine: Option<usize> },
}

impl Stop {
    fn engine(&self) -> Option<usize> {
        match self {
            Stop::Page { engine, .. } | Stop::App { engine, .. } => *engine,
        }
    }

    fn url(&self) -> &str {
        match self {
            Stop::Page { url, .. } | Stop::App { url, .. } => url,
        }
    }
}

/// What a step through the history arrives at.
#[derive(Debug, PartialEq)]
pub struct Step {
    /// The app or document to show, or `None` for the engine's page.
    pub app: Option<String>,
    /// How far the engine has to move through its own history; zero if it
    /// is already in the right place.
    pub engine_delta: i32,
}

#[derive(Debug, Default)]
pub struct History {
    stops: Vec<Stop>,
    /// The stop the tab is on. Meaningless while there are no stops.
    at: usize,
    /// Where the engine is in its own history, and how long that is.
    engine_at: Option<usize>,
    engine_length: usize,
}

impl History {
    pub fn can_go_back(&self) -> bool {
        self.at > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.at + 1 < self.stops.len()
    }

    /// Whether the tab is on a page of the engine's, not an app.
    pub fn on_page(&self) -> bool {
        matches!(self.stops.get(self.at), Some(Stop::Page { .. }))
    }

    /// Leaves the current stop for a new one, dropping what was ahead.
    fn advance(&mut self, stop: Stop) {
        if !self.stops.is_empty() {
            self.stops.truncate(self.at + 1);
        }
        self.stops.push(stop);
        self.at = self.stops.len() - 1;
    }

    /// The engine was asked to load `url` as a new page.
    pub fn page_requested(&mut self, url: String) {
        match self.stops.get_mut(self.at) {
            // The page asked for before has not arrived; this replaces it.
            Some(Stop::Page {
                url: awaited,
                engine: None,
            }) => *awaited = url,
            _ => self.advance(Stop::Page { url, engine: None }),
        }
    }

    /// An app or document from `url` is now showing. With `engine_is_there`
    /// the engine followed a link to it and reported what it found.
    pub fn app_shown(&mut self, url: String, engine_is_there: bool) {
        match self.stops.get_mut(self.at) {
            // Reloaded, or arrived at by going back or forward.
            Some(Stop::App { url: current, .. }) if *current == url => {}
            // The engine's entry for the URL turns out to be an app.
            Some(Stop::Page {
                url: current,
                engine,
            }) if engine_is_there && *current == url => {
                let engine = *engine;
                self.stops[self.at] = Stop::App { url, engine };
            }
            _ => self.advance(Stop::App { url, engine: None }),
        }
    }

    /// The engine reports where it is in its own history: at `position` of
    /// `length` entries, showing `url`. Returns whether that moved the tab
    /// to a different stop, as when a page navigates or goes back by itself.
    pub fn engine_moved(&mut self, position: usize, length: usize, url: String) -> bool {
        let (was, old_length) = (self.engine_at, self.engine_length);
        self.engine_at = Some(position);
        self.engine_length = length;
        let known = self
            .stops
            .iter()
            .position(|stop| stop.engine() == Some(position));
        let awaited = match self.stops.get(self.at) {
            Some(Stop::Page { url, engine: None }) => Some(url.clone()),
            _ => None,
        };

        if was == Some(position) {
            match (awaited, known) {
                // The page asked for took the place of the entry the engine
                // was on, as loading the same address again does.
                (Some(awaited), Some(replaced)) if awaited == url => {
                    self.stops[self.at] = Stop::Page {
                        url,
                        engine: Some(position),
                    };
                    self.stops.remove(replaced);
                    self.at -= usize::from(replaced < self.at);
                }
                // The same entry under a new address: a redirect, or the
                // page rewriting its own URL.
                (_, Some(known)) => {
                    if let Stop::Page { url: current, .. } = &mut self.stops[known] {
                        *current = url;
                    }
                }
                _ => {}
            }
            return false;
        }

        // The engine followed a link to an app, and its entry for it comes
        // after the app is already showing. That is the app's own entry,
        // not a page going somewhere by itself.
        if known.is_none()
            && let Some(Stop::App {
                url: shown,
                engine: engine @ None,
            }) = self.stops.get_mut(self.at)
            && *shown == url
        {
            *engine = Some(position);
            return false;
        }

        if awaited.is_some() {
            self.stops[self.at] = Stop::Page {
                url,
                engine: Some(position),
            };
            return false;
        }

        // A page that navigates adds an entry at the end, one past where
        // the engine was. Going forward to the last entry looks the same,
        // except that the entry is one already known, with the same address.
        let at_the_end = position + 1 == length;
        let one_on = was.is_none_or(|was| position == was + 1);
        let revisits = |stop: usize| length == old_length && self.stops[stop].url() == url;
        match known {
            Some(stop) if !(at_the_end && one_on && !revisits(stop)) => {
                let moved = self.at != stop;
                self.at = stop;
                moved
            }
            _ => {
                if !self.stops.is_empty() {
                    self.stops.truncate(self.at + 1);
                }
                // Entries the engine has just replaced.
                self.stops
                    .retain(|stop| stop.engine().is_none_or(|engine| engine < position));
                self.stops.push(Stop::Page {
                    url,
                    engine: Some(position),
                });
                self.at = self.stops.len() - 1;
                true
            }
        }
    }

    /// Goes one stop back or forward, if there is one.
    pub fn step(&mut self, forward: bool) -> Option<Step> {
        let target = if forward {
            self.at.checked_add(1).filter(|&to| to < self.stops.len())?
        } else {
            self.at.checked_sub(1)?
        };
        self.at = target;
        let stop = &self.stops[target];
        // An app the engine never went to leaves the engine where it is.
        let engine_delta = match (stop.engine(), self.engine_at) {
            (Some(to), Some(from)) if to != from => {
                self.engine_at = Some(to);
                to as i32 - from as i32
            }
            _ => 0,
        };
        let app = match stop {
            Stop::App { url, .. } => Some(url.clone()),
            Stop::Page { .. } => None,
        };
        Some(Step { app, engine_delta })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(delta: i32) -> Option<Step> {
        Some(Step {
            app: None,
            engine_delta: delta,
        })
    }

    fn app(url: &str, delta: i32) -> Option<Step> {
        Some(Step {
            app: Some(url.into()),
            engine_delta: delta,
        })
    }

    #[test]
    fn documents_reached_without_the_engine_are_stops_of_their_own() {
        let mut history = History::default();
        history.app_shown("index.page".into(), false);
        assert!(!history.can_go_back());
        history.app_shown("about.page".into(), false);
        assert!(history.can_go_back() && !history.can_go_forward());

        assert_eq!(history.step(false), app("index.page", 0));
        // Showing what a step arrived at adds nothing.
        history.app_shown("index.page".into(), false);
        assert!(!history.can_go_back() && history.can_go_forward());
        assert_eq!(history.step(false), None);
        assert_eq!(history.step(true), app("about.page", 0));
        assert_eq!(history.step(true), None);
    }

    #[test]
    fn the_engines_entry_for_an_app_may_come_after_the_app_is_showing() {
        let mut history = History::default();
        history.page_requested("links".into());
        history.engine_moved(0, 1, "links".into());
        // The app is up before the engine says it got there.
        history.app_shown("index.page".into(), false);
        assert!(!history.engine_moved(1, 2, "index.page".into()));
        assert!(!history.on_page());
        // Said again, as engines do, it is still the app's entry.
        assert!(!history.engine_moved(1, 2, "index.page".into()));
        assert!(!history.on_page());
        // Back is the linking page, one entry back for the engine.
        let step = history.step(false).expect("a step back");
        assert_eq!((step.engine_delta, step.app), (-1, None));
    }

    #[test]
    fn going_somewhere_new_drops_what_was_ahead() {
        let mut history = History::default();
        history.app_shown("a".into(), false);
        history.app_shown("b".into(), false);
        history.step(false);
        history.app_shown("c".into(), false);
        assert!(!history.can_go_forward());
        assert_eq!(history.step(false), app("a", 0));
    }

    #[test]
    fn steps_move_the_engine_only_as_far_as_its_own_pages() {
        let mut history = History::default();
        history.page_requested("one".into());
        assert!(!history.engine_moved(0, 1, "one".into()));
        // A document over the page, then a page the document links to.
        history.app_shown("doc".into(), false);
        history.page_requested("two".into());
        assert!(!history.engine_moved(1, 2, "two".into()));
        assert!(history.on_page());

        // Back to the document: the engine stays on its second page.
        assert_eq!(history.step(false), app("doc", 0));
        // Back to the first page: the engine goes back one.
        assert_eq!(history.step(false), page(-1));
        assert!(!history.engine_moved(0, 2, "one".into()));
        assert_eq!(history.step(true), app("doc", 0));
        assert_eq!(history.step(true), page(1));
    }

    #[test]
    fn a_page_that_navigates_adds_a_stop_and_one_that_goes_back_moves_the_tab() {
        let mut history = History::default();
        history.page_requested("one".into());
        history.engine_moved(0, 1, "one".into());
        // The page follows a link.
        assert!(history.engine_moved(1, 2, "two".into()));
        assert!(history.can_go_back());
        // The page calls `history.back()`.
        assert!(history.engine_moved(0, 2, "one".into()));
        assert!(!history.can_go_back() && history.can_go_forward());
        // A redirect on the same entry moves nothing.
        assert!(!history.engine_moved(0, 2, "one/".into()));
        // A link from there replaces what was ahead.
        assert!(history.engine_moved(1, 2, "three".into()));
        assert!(!history.can_go_forward());
        assert_eq!(history.step(false), page(-1));
    }

    #[test]
    fn a_link_the_engine_followed_to_an_app_is_one_stop_the_engine_shares() {
        let mut history = History::default();
        history.page_requested("one".into());
        history.engine_moved(0, 1, "one".into());
        assert!(history.engine_moved(1, 2, "app".into()));
        history.app_shown("app".into(), true);
        assert!(!history.on_page());
        history.page_requested("two".into());
        history.engine_moved(2, 3, "two".into());

        // Back to the app takes the engine to its entry for it.
        assert_eq!(history.step(false), app("app", -1));
        assert_eq!(history.step(false), page(-1));
        assert_eq!(history.step(false), None);
    }

    #[test]
    fn loading_the_same_address_again_does_not_add_a_stop() {
        let mut history = History::default();
        history.page_requested("one".into());
        history.engine_moved(0, 1, "one".into());
        history.page_requested("one".into());
        assert!(!history.engine_moved(0, 1, "one".into()));
        assert!(!history.can_go_back());
    }
}
