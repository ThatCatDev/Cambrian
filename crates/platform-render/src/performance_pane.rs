//! The developer tools' Performance: what starting the app took, what
//! each call into it cost against what a call is allowed, how much memory
//! it has, how often it commits, and, while it is profiled, where in its
//! code the time goes.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use design::{Meter, Theme, Tone, space};
use gpui::{Context, Div, SharedString, div, prelude::*, px, relative};
use platform_host::code::Compiled;
use platform_host::{CallCost, FUEL_PER_CALL, MAX_MEMORY, Moved, Profile, Startup, TIME_PER_CALL};

use crate::devtools::DevTools;
use crate::tool_parts::{faint, heading, mono, toolbar};

/// How many calls are kept, and how many are listed.
const MAX_CALLS: usize = 500;
const MAX_LISTED: usize = 120;
/// How long back commits are counted for their rate.
const RATE_OVER: Duration = Duration::from_secs(5);
/// The narrowest a function is drawn, as a part of the chart's width, and
/// how deep the chart goes.
const NARROWEST: f32 = 0.003;
const DEEPEST: u32 = 64;
/// The most bars drawn.
const MAX_BARS: usize = 3000;
/// The height of a row of the chart.
const ROW: f32 = 18.0;
/// How many functions are listed by the time found in them.
const HEAVIEST: usize = 12;

/// What is known of how an app is doing.
#[derive(Default)]
pub(crate) struct Measures {
    pub startup: Option<Startup>,
    /// How an app that started on slower code was moved to better code, or
    /// why it was not.
    pub better: Option<Result<Moved, String>>,
    /// How long after the page was opened its first commit came.
    pub first_commit: Option<Duration>,
    /// The latest calls, oldest first, and how many there have been.
    pub calls: VecDeque<CallCost>,
    pub called: u64,
    /// The microseconds all of them took.
    pub busy: u64,
    /// The bytes of memory the app has.
    pub memory: u64,
    /// Commits that changed nothing, how many changes there have been in
    /// all, and the most in one commit.
    pub empty_commits: u64,
    pub changes: u64,
    pub largest_commit: usize,
    /// When the latest commits came, for their rate.
    recent: VecDeque<Duration>,
    pub profiling: bool,
    pub profile: Option<Arc<Profile>>,
}

impl Measures {
    /// A call has ended. Says so if it came close to what a call may cost.
    pub fn called(&mut self, cost: CallCost) -> Option<String> {
        self.called += 1;
        self.busy += cost.micros;
        self.memory = cost.memory;
        let warning = close_to_the_limit(&cost);
        self.calls.push_back(cost);
        if self.calls.len() > MAX_CALLS {
            self.calls.pop_front();
        }
        warning
    }

    pub fn committed(&mut self, at: Duration, changes: usize) {
        self.first_commit.get_or_insert(at);
        self.changes += changes as u64;
        self.largest_commit = self.largest_commit.max(changes);
        if changes == 0 {
            self.empty_commits += 1;
        }
        self.recent.push_back(at);
        while self
            .recent
            .front()
            .is_some_and(|first| at.saturating_sub(*first) > RATE_OVER)
        {
            self.recent.pop_front();
        }
    }

    /// Commits a second, over the last few seconds, as of `now`.
    pub fn commit_rate(&self, now: Duration) -> f32 {
        let counted = self
            .recent
            .iter()
            .filter(|at| now.saturating_sub(**at) <= RATE_OVER)
            .count();
        counted as f32 / RATE_OVER.as_secs_f32()
    }
}

/// What part of the time and of the work a call may take this one took.
fn parts_used(cost: &CallCost) -> (f32, f32) {
    let time = cost.micros as f32 / TIME_PER_CALL.as_micros() as f32;
    let fuel = cost.fuel as f32 / FUEL_PER_CALL as f32;
    (time, fuel)
}

/// The warning for a call that used half or more of what one may.
fn close_to_the_limit(cost: &CallCost) -> Option<String> {
    let (time, fuel) = parts_used(cost);
    let allowed = span(TIME_PER_CALL.as_micros() as u64);
    match (time >= 0.5, fuel >= 0.5) {
        (false, false) => None,
        (true, _) => Some(format!(
            "Told of {}, the app took {} of the {allowed} a call may take. Past that it is stopped.",
            cost.what,
            span(cost.micros),
        )),
        (false, true) => Some(format!(
            "Told of {}, the app did {} % of the work one call may do. Past that it is stopped.",
            cost.what,
            (fuel * 100.0) as u32,
        )),
    }
}

/// A length of time, in the unit that suits it.
pub(crate) fn span(micros: u64) -> String {
    match micros {
        0..1_000 => format!("{micros} µs"),
        1_000..10_000 => format!("{:.2} ms", micros as f64 / 1e3),
        10_000..1_000_000 => format!("{:.1} ms", micros as f64 / 1e3),
        _ => format!("{:.2} s", micros as f64 / 1e6),
    }
}

/// A size, in the unit that suits it.
pub(crate) fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} bytes"),
        1024..1_048_576 => format!("{:.1} KiB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MiB", bytes as f64 / 1_048_576.0),
    }
}

/// How the app's code was made ready, in words.
fn compiled_how(compiled: Compiled) -> &'static str {
    match compiled {
        Compiled::Kept => "its code was kept from an earlier visit, and read in",
        Compiled::Thoroughly => "compiled by the thorough compiler in",
        Compiled::Quickly => "compiled by the quick compiler, whose code is slower, in",
        Compiled::ForDebugging => "compiled to be debugged in",
    }
}

/// What came of the better code for an app that started on slower code, in
/// words.
fn better_how(better: Option<&Result<Moved, String>>, stopped: bool) -> String {
    match better {
        None if stopped => "from its next start: the app stopped before it was moved".into(),
        None => "being made; the app is moved to it when it is ready".into(),
        Some(Ok(moved)) => format!(
            "moved to the thorough compiler's {} after the app arrived; that held it up for {}, with {} of memory",
            span(moved.after),
            span(moved.micros),
            size(moved.bytes)
        ),
        Some(Err(reason)) => format!("from its next start, and not before: {reason}"),
    }
}

/// One function of the chart: which, how deep, and where across.
#[derive(Debug, PartialEq)]
pub(crate) struct Bar {
    pub frame: u32,
    pub depth: u32,
    pub left: f32,
    pub width: f32,
}

/// Lays the profile out as a chart: each function under the one that
/// called it, as wide as the time found in it. With `zoomed`, that
/// function fills the width and only what it called is shown under it.
pub(crate) fn chart(profile: &Profile, zoomed: Option<u32>) -> Vec<Bar> {
    let mut children: Vec<Vec<u32>> = vec![Vec::new(); profile.frames.len()];
    let mut roots = Vec::new();
    for (index, frame) in profile.frames.iter().enumerate() {
        match frame.parent {
            Some(parent) if (parent as usize) < index => {
                children[parent as usize].push(index as u32);
            }
            _ => roots.push(index as u32),
        }
    }
    let zoomed = zoomed.filter(|frame| (*frame as usize) < profile.frames.len());
    let tops = match zoomed {
        Some(frame) => vec![frame],
        None => roots,
    };
    let whole: u64 = tops
        .iter()
        .map(|top| profile.frames[*top as usize].total)
        .sum();
    if whole == 0 {
        return Vec::new();
    }
    let mut bars = Vec::new();
    // What is still to be placed: a function, its depth and its left edge.
    let mut left = 0.0;
    let mut waiting: Vec<(u32, u32, f32)> = Vec::new();
    for top in tops.iter().rev() {
        waiting.push((*top, 0, 0.0));
    }
    // The tops go side by side, in order.
    while let Some((frame, depth, mut at)) = waiting.pop() {
        let total = profile.frames[frame as usize].total;
        let width = total as f32 / whole as f32;
        if depth == 0 {
            at = left;
            left += width;
        }
        if width < NARROWEST || depth >= DEEPEST || bars.len() >= MAX_BARS {
            continue;
        }
        bars.push(Bar {
            frame,
            depth,
            left: at,
            width,
        });
        let mut edge = at;
        let mut inner = Vec::new();
        for child in &children[frame as usize] {
            inner.push((*child, depth + 1, edge));
            edge += profile.frames[*child as usize].total as f32 / whole as f32;
        }
        waiting.extend(inner.into_iter().rev());
    }
    bars
}

/// The functions most time was found in themselves, whoever called them:
/// each with its microseconds.
pub(crate) fn heaviest(profile: &Profile) -> Vec<(String, u64)> {
    let mut by_name: std::collections::HashMap<&str, u64> = std::collections::HashMap::new();
    for frame in &profile.frames {
        if frame.own > 0 {
            *by_name.entry(&frame.name).or_default() += frame.own;
        }
    }
    let mut list: Vec<(String, u64)> = by_name
        .into_iter()
        .map(|(name, own)| (name.to_owned(), own))
        .collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list.truncate(HEAVIEST);
    list
}

/// A colour for a function, the same each time for the same name. These
/// tell the bars of the chart apart and mean nothing else, so they are
/// made from the name and are not the design system's.
fn colour(name: &str) -> gpui::Rgba {
    let hash = name.bytes().fold(2166136261u32, |hash, byte| {
        (hash ^ byte as u32).wrapping_mul(16777619)
    });
    // Warm and muted, so that white text reads on every one.
    let red = 0x8a + (hash & 0x3f);
    let green = 0x48 + ((hash >> 8) & 0x3f);
    let blue = 0x30 + ((hash >> 16) & 0x1f);
    gpui::rgb((red << 16) | (green << 8) | blue)
}

/// How the profile is being looked at.
#[derive(Default)]
pub(crate) struct PerformanceView {
    /// The function chosen in the chart.
    pub(crate) chosen: Option<u32>,
    /// The function the chart is zoomed to.
    pub(crate) zoomed: Option<u32>,
    /// Which profile those are of.
    pub(crate) of: Option<Arc<Profile>>,
}

/// A name and what is known of it, on one line.
fn fact(name: &'static str, value: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .flex()
        .gap(space::BASE)
        .child(
            div()
                .w(px(112.0))
                .flex_none()
                .text_color(theme.dim)
                .child(name),
        )
        .child(div().flex_1().min_w_0().child(value.into()))
}

impl DevTools {
    fn save_profile(&mut self, profile: Arc<Profile>, cx: &mut Context<Self>) {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let directory = home.map_or_else(std::env::temp_dir, |home| home.join("Downloads"));
        let chosen = cx.prompt_for_new_path(&directory, Some("app-profile.json"));
        cx.spawn(async move |_, _| {
            if let Ok(Ok(Some(path))) = chosen.await {
                let _ = std::fs::write(path, &profile.file);
            }
        })
        .detach();
    }

    /// What starting took, the memory, the commits and the calls.
    fn measures_column(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let theme = self.theme;
        let app = self.app.as_ref().expect("checked by the caller").read(cx);
        let measures = &app.performance;
        let download = self
            .network
            .exchanges()
            .first()
            .and_then(|first| Some((first.name().to_owned(), first.took?)));
        let mut column = div()
            .id("performance-measures")
            .w(px(520.0))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_r(design::EDGE)
            .border_color(theme.line)
            .p(space::BASE)
            .child(heading("Starting", theme));
        if let Some((name, took)) = download {
            column = column.child(fact(
                "download",
                format!("{} for {name}", span(took.as_micros() as u64)),
                theme,
            ));
        }
        column = match &measures.startup {
            Some(startup) => column
                .child(fact(
                    "code",
                    format!(
                        "{}, {} {}",
                        size(startup.size),
                        compiled_how(startup.compiled),
                        span(startup.compile)
                    ),
                    theme,
                ))
                .when(startup.compiled == Compiled::Quickly, |column| {
                    let how = better_how(measures.better.as_ref(), app.stopped().is_some());
                    column.child(fact("better code", how, theme))
                })
                .child(fact(
                    "start-up code",
                    format!("{}, before it was told to start", span(startup.start)),
                    theme,
                )),
            None => column.child(faint("Not started yet.", theme)),
        };
        if let Some(first) = measures
            .calls
            .front()
            .filter(|_| measures.called as usize <= MAX_CALLS)
        {
            column = column.child(fact("the start", span(first.micros), theme));
        }
        if let Some(at) = measures.first_commit {
            column = column.child(fact(
                "first commit",
                format!("{} after the app arrived", span(at.as_micros() as u64)),
                theme,
            ));
        }

        let part = measures.memory as f32 / MAX_MEMORY as f32;
        column = column
            .child(heading("Memory", theme))
            .child(fact(
                "now",
                format!(
                    "{} of the {} an app may have ({:.1} %)",
                    size(measures.memory),
                    size(MAX_MEMORY as u64),
                    part * 100.0
                ),
                theme,
            ))
            .child(
                div()
                    .py(space::TIGHT)
                    .child(
                        Meter::new(Some(part.max(0.004)), theme).tone(if part >= 0.5 {
                            Tone::Warning
                        } else {
                            Tone::Accent
                        }),
                    ),
            )
            .child(faint(
                "An app's memory only grows, so this is also its most.",
                theme,
            ));

        let commits = app.commits;
        let rate = measures.commit_rate(app.opened.elapsed());
        column = column
            .child(heading("Commits", theme))
            .child(fact(
                "so far",
                format!(
                    "{commits}, {:.1} a second lately, {} changes in all, {} in the largest",
                    rate, measures.changes, measures.largest_commit
                ), theme))
            .when(measures.empty_commits > 0, |column| {
                column.child(
                    fact(
                        "changed nothing",
                        format!(
                            "{} commits: the app was told something and committed, with no change to the page",
                            measures.empty_commits
                        ), theme)
                    .text_color(theme.warning),
                )
            });

        let mean = measures.busy.checked_div(measures.called).unwrap_or(0);
        column = column.child(heading("Calls", theme)).child(fact(
            "so far",
            format!(
                "{}, {} in all, {} each on average",
                measures.called,
                span(measures.busy),
                span(mean)
            ),
            theme,
        ));
        column = column.child(
            div()
                .flex()
                .gap(space::BASE)
                .pt(space::TIGHT)
                .text_color(theme.dim)
                .child(div().w(px(80.0)).flex_none().child("time"))
                .child(div().w(px(72.0)).flex_none().child("of 5 s"))
                .child(div().w(px(72.0)).flex_none().child("of work"))
                .child("told of"),
        );
        // Newest first.
        column.children(measures.calls.iter().rev().take(MAX_LISTED).map(|cost| {
            let (time, fuel) = parts_used(cost);
            let close = time >= 0.5 || fuel >= 0.5;
            div()
                .flex()
                .gap(design::space::BASE)
                .when(close, |row| row.text_color(theme.warning))
                .child(div().w(px(80.0)).flex_none().child(span(cost.micros)))
                .child(
                    div()
                        .w(px(72.0))
                        .flex_none()
                        .child(format!("{:.1} %", time * 100.0)),
                )
                .child(
                    div()
                        .w(px(72.0))
                        .flex_none()
                        .child(format!("{:.1} %", fuel * 100.0)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(cost.what.clone()),
                )
        }))
    }

    /// Where the time went: the chart, the chosen function and the
    /// functions most time was found in.
    fn profile_column(&mut self, profile: Arc<Profile>, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let view = &mut self.performance;
        if !view.of.as_ref().is_some_and(|of| Arc::ptr_eq(of, &profile)) {
            view.of = Some(profile.clone());
            view.chosen = None;
            view.zoomed = None;
        }
        let (chosen, zoomed) = (view.chosen, view.zoomed);
        let bars = chart(&profile, zoomed);
        let found: u64 = profile
            .frames
            .iter()
            .filter(|frame| frame.parent.is_none())
            .map(|frame| frame.total)
            .sum();
        let rows = bars.iter().map(|bar| bar.depth + 1).max().unwrap_or(0);
        let part_of = |micros: u64| match found {
            0 => 0.0,
            _ => micros as f32 * 100.0 / found as f32,
        };

        // The names of functions, small enough that most bars hold theirs.
        let drawn = mono(div())
            .relative()
            .w_full()
            .h(px(rows as f32 * ROW))
            .text_size(design::text::SMALL)
            .children(bars.iter().map(|bar| {
                let frame = &profile.frames[bar.frame as usize];
                let index = bar.frame;
                div()
                    .id(("profile-bar", index as usize))
                    .absolute()
                    .left(relative(bar.left))
                    .w(relative(bar.width))
                    .top(px(bar.depth as f32 * ROW))
                    .h(px(ROW - 1.0))
                    .px(design::space::TIGHT)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .border_r(design::EDGE)
                    .border_color(theme.bar)
                    .bg(colour(&frame.name))
                    // White reads on every colour the bars are given.
                    .text_color(gpui::white())
                    .cursor_pointer()
                    .when(chosen == Some(index), |bar| {
                        bar.bg(theme.accent).text_color(theme.on_accent)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.performance.chosen = Some(index);
                        cx.notify();
                    }))
                    // Too narrow for a name says nothing rather than a letter.
                    .when(bar.width >= 0.03, |bar| bar.child(frame.name.clone()))
            }));

        let about = match chosen.and_then(|chosen| profile.frames.get(chosen as usize)) {
            Some(frame) => {
                let caller = frame
                    .parent
                    .and_then(|parent| profile.frames.get(parent as usize))
                    .map_or_else(
                        || "called by the browser".to_owned(),
                        |parent| format!("called by {}", parent.name),
                    );
                div()
                    .child(mono(div()).child(frame.name.clone()))
                    .child(faint(format!(
                        "{} in it and what it called ({:.1} %), {} in itself ({:.1} %), {caller}",
                        span(frame.total),
                        part_of(frame.total),
                        span(frame.own),
                        part_of(frame.own),
                    ), theme))
            }
            None => div().child(faint(
                "Each function is under the one that called it, as wide as the time found in it. \
                 Click one for its figures.",
                theme,
            )),
        };
        let zoom = div()
            .flex()
            .gap(space::BASE)
            .pt(space::TIGHT)
            .when(chosen.is_some() && chosen != zoomed, |zoom| {
                zoom.child(
                    self.plain_button("profile-zoom", "Zoom to it", false, cx, |this, _| {
                        this.performance.zoomed = this.performance.chosen;
                    }),
                )
            })
            .when(zoomed.is_some(), |zoom| {
                zoom.child(self.plain_button(
                    "profile-whole",
                    "Whole profile",
                    false,
                    cx,
                    |this, _| {
                        this.performance.zoomed = None;
                    },
                ))
            });

        let heavy = heaviest(&profile);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                div()
                    .flex_none()
                    .px(space::BASE)
                    .py(space::TIGHT)
                    .border_b(design::EDGE)
                    .border_color(theme.line)
                    .child(faint(
                        format!(
                            "Profiled for {}: found running {} times, {} in all.{}",
                            span(profile.lasted),
                            profile.samples,
                            span(found),
                            if profile.cut {
                                " It ran for longer than is sampled; the rest is not here."
                            } else {
                                ""
                            }
                        ),
                        theme,
                    ))
                    .child(about)
                    .child(zoom),
            )
            .child(
                div()
                    .id("profile-chart")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(design::space::BASE)
                    .child(drawn)
                    .child(heading("Most time in the function itself", theme))
                    .children(heavy.into_iter().map(|(name, own)| {
                        div()
                            .flex()
                            .gap(design::space::BASE)
                            .child(div().w(px(80.0)).flex_none().child(span(own)))
                            .child(
                                div()
                                    .w(px(60.0))
                                    .flex_none()
                                    .text_color(theme.dim)
                                    .child(format!("{:.1} %", part_of(own))),
                            )
                            .child(
                                mono(div())
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(name),
                            )
                    })),
            )
    }

    /// The Performance pane.
    pub(crate) fn render_performance(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let Some(app) = self.app.clone() else {
            return div();
        };
        let app = app.read(cx);
        let (profiling, profile) = (app.performance.profiling, app.performance.profile.clone());
        let stopped = app.stopped.is_some();
        match app.debugging {
            None => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(faint(
                    "This page is a document. Nothing in it runs, so there is nothing to measure.",
                    theme,
                )),
            Some(debugged) => {
                let can_profile = !debugged && !stopped;
                let saved = profile.clone().filter(|profile| !profile.file.is_empty());
                let state = match (debugged, profiling) {
                    _ if stopped => "The app has stopped.",
                    (true, _) => {
                        "An app being debugged is not profiled: its code cannot be sampled."
                    }
                    (false, true) => {
                        "Profiling. The app is sampled about every millisecond while its code runs."
                    }
                    (false, false) => "Profile it to see where in its code the time goes.",
                };
                let bar = toolbar(theme).gap(space::BASE).when(can_profile, |bar| {
                    let toggle = move |this: &mut Self, cx: &mut Context<Self>| {
                        if let Some(app) = &this.app {
                            (app.read(cx).send_profile)(!profiling);
                        }
                    };
                    bar.child(match profiling {
                        // Stopping ends something that is under way.
                        true => self
                            .plain_button("profile-toggle", "Stop", false, cx, toggle)
                            .border_color(theme.danger)
                            .text_color(theme.danger),
                        false => self.main_button("profile-toggle", "Profile", cx, toggle),
                    })
                });
                let bar = bar
                    .child(faint(state, theme))
                    .child(div().flex_1())
                    .when_some(saved, |bar, profile| {
                        bar.child(self.button(
                            "profile-save",
                            "Save profile…",
                            false,
                            cx,
                            move |this, cx| this.save_profile(profile.clone(), cx),
                        ))
                    });
                let measures = self.measures_column(cx);
                let right = match profile {
                    Some(profile) if !profile.frames.is_empty() => self.profile_column(profile, cx),
                    Some(_) => div().flex_1().min_w_0().p(space::BASE).child(faint(
                        "The app's code was not found running while it was profiled: it was idle, \
                         or what it did took less than a millisecond.",
                        theme,
                    )),
                    None => div().flex_1().min_w_0().p(space::BASE).child(faint(
                        "No profile yet. Start one, use the page, and stop it: the chart of where \
                         the time went is drawn here, and can be saved for the Firefox Profiler.",
                        theme,
                    )),
                };
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(bar)
                    .child(div().flex().flex_1().min_h_0().child(measures).child(right))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_came_of_the_better_code() {
        assert!(better_how(None, false).starts_with("being made"));
        assert!(better_how(None, true).contains("stopped before"));
        let moved = Moved {
            after: 2_500_000,
            micros: 510,
            bytes: 2 << 20,
        };
        assert_eq!(
            better_how(Some(&Ok(moved)), true),
            "moved to the thorough compiler's 2.50 s after the app arrived; that held it up for 510 µs, with 2.0 MiB of memory"
        );
        assert_eq!(
            better_how(Some(&Err("it changes its tables".into())), false),
            "from its next start, and not before: it changes its tables"
        );
    }
    use platform_host::ProfileFrame;

    fn frame(name: &str, parent: Option<u32>, own: u64, total: u64) -> ProfileFrame {
        ProfileFrame {
            name: name.into(),
            parent,
            own,
            total,
        }
    }

    fn sample() -> Profile {
        Profile {
            frames: vec![
                frame("on-event", None, 0, 800),
                frame("draw", Some(0), 200, 600),
                frame("measure", Some(1), 400, 400),
                frame("tidy", Some(0), 200, 200),
                frame("init", None, 200, 200),
                // Too little to be drawn.
                frame("blink", Some(0), 0, 0),
            ],
            ..Profile::default()
        }
    }

    #[test]
    fn a_profile_is_laid_out_with_each_function_under_its_caller() {
        let bars = chart(&sample(), None);
        let at = |frame: u32| bars.iter().find(|bar| bar.frame == frame).unwrap();
        assert_eq!(bars.len(), 5);
        assert_eq!((at(0).depth, at(0).left, at(0).width), (0, 0.0, 0.8));
        assert_eq!((at(4).depth, at(4).left, at(4).width), (0, 0.8, 0.2));
        assert_eq!((at(1).depth, at(1).left, at(1).width), (1, 0.0, 0.6));
        assert_eq!((at(3).depth, at(3).left), (1, 0.6));
        assert_eq!((at(2).depth, at(2).left, at(2).width), (2, 0.0, 0.4));
    }

    #[test]
    fn zoomed_to_a_function_the_chart_is_of_it_alone() {
        let bars = chart(&sample(), Some(1));
        assert_eq!(bars.len(), 2);
        assert_eq!((bars[0].frame, bars[0].depth, bars[0].width), (1, 0, 1.0));
        assert_eq!((bars[1].frame, bars[1].depth), (2, 1));
        assert!((bars[1].width - 2.0 / 3.0).abs() < 1e-6);
        // One that is not there shows the whole.
        assert_eq!(chart(&sample(), Some(99)).len(), 5);
        assert!(chart(&Profile::default(), None).is_empty());
    }

    #[test]
    fn the_heaviest_functions_are_counted_whoever_called_them() {
        let mut profile = sample();
        profile.frames.push(frame("measure", Some(3), 100, 100));
        let heavy = heaviest(&profile);
        assert_eq!(heavy[0], ("measure".to_owned(), 500));
        assert_eq!(heavy.len(), 4);
        assert!(heavy.iter().all(|(name, _)| name != "on-event"));
    }

    #[test]
    fn a_call_that_uses_half_of_what_one_may_is_warned_of() {
        let mut measures = Measures::default();
        let cost = |micros, fuel| CallCost {
            what: "a click on node 4".into(),
            micros,
            fuel,
            memory: 1 << 20,
            stopped: false,
        };
        assert_eq!(measures.called(cost(40_000, 1_000_000)), None);
        let slow = measures.called(cost(2_600_000, 1_000_000)).unwrap();
        assert!(slow.contains("took 2.60 s of the 5.00 s"), "{slow}");
        let busy = measures
            .called(cost(900_000, FUEL_PER_CALL / 4 * 3))
            .unwrap();
        assert!(busy.contains("did 75 % of the work"), "{busy}");
        assert_eq!((measures.called, measures.memory), (3, 1 << 20));
        assert_eq!(measures.busy, 3_540_000);
    }

    #[test]
    fn commits_are_counted_with_their_rate_and_the_ones_that_change_nothing() {
        let mut measures = Measures::default();
        for tenth in 0..20u64 {
            measures.committed(Duration::from_millis(tenth * 100), (tenth % 2) as usize * 3);
        }
        assert_eq!(measures.first_commit, Some(Duration::ZERO));
        assert_eq!((measures.empty_commits, measures.changes), (10, 30));
        assert_eq!(measures.largest_commit, 3);
        assert_eq!(measures.commit_rate(Duration::from_millis(1900)), 4.0);
        // Long after, it is no longer committing.
        assert_eq!(measures.commit_rate(Duration::from_secs(60)), 0.0);
    }

    #[test]
    fn times_and_sizes_are_said_in_the_unit_that_suits_them() {
        assert_eq!(span(850), "850 µs");
        assert_eq!(span(3_210), "3.21 ms");
        assert_eq!(span(52_475), "52.5 ms");
        assert_eq!(span(4_999_000), "5.00 s");
        assert_eq!(size(900), "900 bytes");
        assert_eq!(size(96_660), "94.4 KiB");
        assert_eq!(size(256 << 20), "256.0 MiB");
    }
}
