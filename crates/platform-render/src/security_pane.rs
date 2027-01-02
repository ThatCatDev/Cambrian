//! The developer tools' Security pane: where the page's code runs and
//! what holds it there, what it is allowed, what it was refused, and how
//! near it is to each thing it may only have so much of.
//!
//! Nothing here is asked of the app. The origin and the process are what
//! the browser recorded when it started the app, whether the operating
//! system confines the process is asked of the operating system, the
//! refusals are the browser's own, and the amounts are what the browser
//! counted.

use design::{Glyph, Icon, Tone, space};
use gpui::{Context, Div, div, prelude::*, px};
use platform_host::{FUEL_PER_CALL, MAX_APP_SIZE, MAX_MEMORY, MAX_NODES, TIME_PER_CALL};

use crate::devtools::{DevTools, shorten};
use crate::faults::Confinement;
use crate::network::Progress;
use crate::performance_pane::{Measures, size, span};
use crate::tool_parts::{faint, heading, meter, mono};

/// The most refusals listed, the newest.
const MAX_REFUSALS: usize = 100;

/// How near an amount is to what is allowed of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Near {
    Far,
    /// Half of it or more.
    Close,
    /// Nine tenths or more.
    AtIt,
}

/// Something the page may only have or do so much of.
#[derive(Debug, PartialEq)]
pub(crate) struct Limit {
    pub(crate) name: &'static str,
    /// What part of what is allowed is used, from 0 to 1.
    pub(crate) part: f32,
    /// The amounts, in words.
    pub(crate) said: String,
}

impl Limit {
    fn new(name: &'static str, used: f64, allowed: f64, said: String) -> Self {
        let part = if allowed > 0.0 { used / allowed } else { 0.0 };
        Self {
            name,
            part: (part as f32).clamp(0.0, 1.0),
            said,
        }
    }

    pub(crate) fn near(&self) -> Near {
        match self.part {
            part if part >= 0.9 => Near::AtIt,
            part if part >= 0.5 => Near::Close,
            _ => Near::Far,
        }
    }
}

/// What the browser has counted of a page, to set against what it allows.
pub(crate) struct Counted<'a> {
    /// What running the app has cost; a document has no such thing.
    pub(crate) measures: Option<&'a Measures>,
    pub(crate) nodes: usize,
    /// Bytes in the origin's store, and how many it may hold.
    pub(crate) store: Option<(usize, usize)>,
    /// Requests waiting for an answer, and how many may be.
    pub(crate) requests: Option<(usize, usize)>,
}

/// Each limit the page is under and how near it is to it, nearest first.
pub(crate) fn limits(counted: &Counted) -> Vec<Limit> {
    let mut limits = Vec::new();
    if let Some(measures) = counted.measures {
        limits.push(Limit::new(
            "memory",
            measures.memory as f64,
            MAX_MEMORY as f64,
            format!(
                "{} of the {} an app may have",
                size(measures.memory),
                size(MAX_MEMORY as u64)
            ),
        ));
        let longest = measures.calls.iter().map(|call| call.micros).max();
        let allowed = TIME_PER_CALL.as_micros() as u64;
        limits.push(Limit::new(
            "time in one call",
            longest.unwrap_or(0) as f64,
            allowed as f64,
            match longest {
                Some(longest) => format!(
                    "the longest of the last {} took {} of the {} one may take",
                    measures.calls.len(),
                    span(longest),
                    span(allowed)
                ),
                None => "the app has not been called yet".to_owned(),
            },
        ));
        let heaviest = measures.calls.iter().map(|call| call.fuel).max();
        limits.push(Limit::new(
            "work in one call",
            heaviest.unwrap_or(0) as f64,
            FUEL_PER_CALL as f64,
            match heaviest {
                Some(heaviest) => format!(
                    "the heaviest of the last {} did {:.1} % of the work one may do",
                    measures.calls.len(),
                    heaviest as f64 / FUEL_PER_CALL as f64 * 100.0
                ),
                None => "the app has not been called yet".to_owned(),
            },
        ));
        if let Some(startup) = &measures.startup {
            limits.push(Limit::new(
                "the app's size",
                startup.size as f64,
                MAX_APP_SIZE as f64,
                format!(
                    "{} of the {} an app may be",
                    size(startup.size),
                    size(MAX_APP_SIZE as u64)
                ),
            ));
        }
    }
    limits.push(Limit::new(
        "nodes",
        counted.nodes as f64,
        MAX_NODES as f64,
        format!("{} of the {MAX_NODES} a page may have", counted.nodes),
    ));
    if let Some((used, quota)) = counted.store {
        limits.push(Limit::new(
            "the origin's store",
            used as f64,
            quota as f64,
            format!(
                "{} of the {} an origin may keep",
                size(used as u64),
                size(quota as u64)
            ),
        ));
    }
    if let Some((waiting, allowed)) = counted.requests {
        limits.push(Limit::new(
            "requests at once",
            waiting as f64,
            allowed as f64,
            format!("{waiting} waiting, of the {allowed} an origin's pages may have"),
        ));
    }
    // The nearest to its limit first; those as near stay in this order.
    limits.sort_by(|one, other| other.part.total_cmp(&one.part));
    limits
}

/// What is said of the process the page's code runs in, and whether it
/// is as it should be.
pub(crate) fn confinement_said(confinement: &Confinement, is_app: bool) -> (bool, String) {
    let what = if is_app {
        "The app runs"
    } else {
        "The document is read"
    };
    let shared = match confinement.pages {
        0 | 1 => "which holds no other page".to_owned(),
        pages => {
            format!("which holds the origin's {pages} open pages and nothing of any other origin")
        }
    };
    let process = format!("{what} in process {}, {shared}.", confinement.process_id);
    match confinement.sandboxed {
        Some(true) => (
            true,
            format!(
                "{process} The operating system confines that process: it cannot open a file, make a connection or start a program. All it has is its connection to the browser."
            ),
        ),
        Some(false) => (
            false,
            format!(
                "{process} The operating system is NOT confining that process. Only WebAssembly stands between the page's code and this computer."
            ),
        ),
        None => (
            false,
            format!(
                "{process} Whether the operating system confines that process could not be read. A process that it does not confine refuses to run a page's code."
            ),
        ),
    }
}

impl DevTools {
    /// The Security pane.
    pub(crate) fn render_security(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let Some(app) = self.app.clone() else {
            return div();
        };
        let app = app.read(cx);
        let is_app = app.debugging.is_some();
        let tools = app.origin_tools.clone();
        let confinement = tools.as_ref().map(|tools| (tools.confinement)());
        let store = tools.as_ref().map(|tools| (tools.store)());
        let counted = Counted {
            measures: is_app.then_some(&app.performance),
            nodes: app.tree.len(),
            store: store.as_ref().map(|store| (store.used, store.quota)),
            requests: confinement
                .as_ref()
                .map(|held| (held.requests_waiting, held.requests_allowed)),
        };
        let limits = limits(&counted);
        let stopped = app.stopped.clone();
        let origin = tools.as_ref().map(|tools| tools.origin.clone());

        // What the browser would not do for the page, newest first.
        let mut refused: Vec<(String, String, String)> = self
            .network
            .exchanges()
            .into_iter()
            .rev()
            .filter_map(|exchange| match &exchange.progress {
                Progress::Refused(why) => Some((
                    format!(
                        "{}.{:03}",
                        exchange.started.as_secs(),
                        exchange.started.subsec_millis()
                    ),
                    format!("{} {}", exchange.method, shorten(&exchange.url)),
                    why.clone(),
                )),
                _ => None,
            })
            .take(MAX_REFUSALS)
            .collect();
        if let Some(reason) = &stopped {
            refused.insert(
                0,
                (String::new(), "the app itself".to_owned(), reason.clone()),
            );
        }

        let mut pane = div()
            .id("security")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(design::space::PANEL)
            .pb(design::space::BASE);

        pane = pane.child(heading("Origin", theme));
        pane = match origin {
            Some(origin) => pane.child(mono(div()).child(origin)).child(faint(
                "Everything the page asks for and keeps is counted against this, as the browser recorded it when the page was opened. The page cannot name another.", theme)),
            None => pane.child(faint("The browser recorded no origin for this page.", theme)),
        };

        pane = pane.child(heading("Where it runs", theme));
        pane = match &confinement {
            Some(confinement) => {
                let (as_it_should_be, said) = confinement_said(confinement, is_app);
                let mark = match as_it_should_be {
                    true => Glyph::new(Icon::Check, theme.good),
                    false => Glyph::new(Icon::Warning, theme.danger),
                };
                pane.child(
                    div()
                        .flex()
                        .gap(space::BASE)
                        .child(div().flex_none().pt(space::TIGHT).child(mark.small()))
                        .child(div().min_w_0().child(said)),
                )
            }
            None => pane.child(faint("The browser has no process for this page.", theme)),
        };

        pane = pane.child(heading("What it is allowed", theme));
        let rules: &[&str] = if is_app {
            &[
                "To change the page: only the tree of nodes the browser gave it. A change that breaks the tree's rules stops the app.",
                "To ask for things: requests to its own origin only, which the browser makes for it. A request to anywhere else is refused, and so are headers only a browser may set.",
                "To keep things: its origin's store, which no other origin can read.",
                "To know: how long it has been running, and random numbers. Not the time of day, nor anything about this computer.",
                "Nothing else. An app that uses a file, a socket, the environment or a way out of itself is stopped where it does.",
            ]
        } else {
            &[
                "A document runs nothing. The browser reads it and draws what it describes.",
                "What is done to the page is posted only to the address the document names at its own origin.",
                "A part of it given to an app is that app's to change and no more; the app runs under an app's rules.",
            ]
        };
        for rule in rules {
            pane = pane.child(
                div()
                    .flex()
                    .gap(space::BASE)
                    .child(div().flex_none().text_color(theme.dim).child("·"))
                    .child(div().min_w_0().child(*rule)),
            );
        }

        pane = pane.child(heading("What it was refused", theme));
        if refused.is_empty() {
            pane = pane.child(faint(
                "Nothing. The page has asked for nothing it may not have.",
                theme,
            ));
        }
        for (at, what, why) in refused {
            pane = pane.child(
                div()
                    .flex()
                    .gap(space::BASE)
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_none()
                            .text_color(theme.dim)
                            .child(at),
                    )
                    .child(
                        div()
                            .min_w_0()
                            // What was asked for is an address.
                            .child(mono(div()).child(what))
                            .child(div().text_color(theme.danger).child(why)),
                    ),
            );
        }

        pane = pane.child(heading("How near it is to what it may have", theme));
        for limit in limits {
            let (tone, colour) = match limit.near() {
                Near::Far => (Tone::Accent, theme.dim),
                Near::Close => (Tone::Warning, theme.warning),
                Near::AtIt => (Tone::Danger, theme.danger),
            };
            let measure = div()
                .flex()
                .items_center()
                .gap(space::BASE)
                .child(div().w(px(152.0)).flex_none().child(limit.name))
                // A sliver even of nothing, to show that it is a measure.
                .child(meter(limit.part.max(2.0 / 120.0), tone, 120.0, theme))
                .child(
                    div()
                        .flex_none()
                        .text_color(colour)
                        .child(format!("{:.0} %", limit.part * 100.0)),
                );
            pane = pane
                .child(measure)
                .child(faint(limit.said, theme).pl(space::WIDE).pb(space::TIGHT));
        }
        div().flex().flex_col().flex_1().min_h_0().child(pane)
    }
}

#[cfg(test)]
mod tests {
    use platform_host::CallCost;

    use super::*;

    fn call(micros: u64, fuel: u64, memory: u64) -> CallCost {
        CallCost {
            what: "a click on node 3".into(),
            micros,
            fuel,
            memory,
            stopped: false,
        }
    }

    #[test]
    fn limits_are_listed_nearest_first_and_say_how_near() {
        let mut measures = Measures::default();
        measures.called(call(1_000, FUEL_PER_CALL / 100, 16 << 20));
        // A call that took most of the time one may.
        measures.called(call(4_600_000, FUEL_PER_CALL / 2, 32 << 20));
        let counted = Counted {
            measures: Some(&measures),
            nodes: 120,
            store: Some((3 << 20, 5 << 20)),
            requests: Some((0, 32)),
        };
        let limits = limits(&counted);
        let near: Vec<_> = limits
            .iter()
            .map(|limit| (limit.name, limit.near()))
            .collect();
        assert_eq!(
            near,
            [
                ("time in one call", Near::AtIt),
                ("the origin's store", Near::Close),
                ("work in one call", Near::Close),
                ("memory", Near::Far),
                ("nodes", Near::Far),
                ("requests at once", Near::Far),
            ]
        );
        assert_eq!(
            limits[0].said,
            "the longest of the last 2 took 4.60 s of the 5.00 s one may take"
        );
        assert_eq!(limits[3].said, "32.0 MiB of the 256.0 MiB an app may have");

        // Once it has started, its size is known.
        measures.startup = Some(platform_host::Startup {
            size: 64 << 20,
            compiled: Default::default(),
            compile: 0,
            start: 0,
        });
        let limits = super::limits(&Counted {
            measures: Some(&measures),
            nodes: 120,
            store: None,
            requests: None,
        });
        let app = limits.iter().find(|limit| limit.name == "the app's size");
        assert_eq!(app.unwrap().said, "64.0 MiB of the 256.0 MiB an app may be");

        // A document is measured by its nodes alone, and more than is
        // allowed is all of it.
        let document = Counted {
            measures: None,
            nodes: MAX_NODES * 2,
            store: None,
            requests: None,
        };
        let limits = super::limits(&document);
        assert_eq!(limits.len(), 1);
        assert_eq!((limits[0].part, limits[0].near()), (1.0, Near::AtIt));
    }

    #[test]
    fn a_process_that_is_not_confined_is_said_not_to_be() {
        let held = |sandboxed, pages| Confinement {
            process_id: 4242,
            sandboxed,
            pages,
            requests_waiting: 0,
            requests_allowed: 32,
        };
        let (fine, said) = confinement_said(&held(Some(true), 1), true);
        assert!(fine);
        assert!(said.starts_with("The app runs in process 4242, which holds no other page."));
        assert!(said.contains("cannot open a file"));
        let (fine, said) = confinement_said(&held(Some(false), 3), false);
        assert!(!fine);
        assert!(said.starts_with(
            "The document is read in process 4242, which holds the origin's 3 open pages"
        ));
        assert!(said.contains("NOT confining"));
        let (fine, said) = confinement_said(&held(None, 1), true);
        assert!(!fine && said.contains("could not be read"));
    }
}
