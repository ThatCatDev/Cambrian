//! What the tracker's parts share: its data, its look and its side bar.
//!
//! Every part is an app of its own and gets a copy of this built into it.
//! They share no memory; what one part changes, the others find in the
//! origin's store.

use browser_ui::prelude::*;
use browser_ui::storage;
use serde::Deserialize;

/// Where the example server keeps the tracker's data.
pub const ISSUES: &str = "/tracker/issues.json";

pub const INK: u32 = 0x1f2328;
pub const DIM: u32 = 0x57606a;
pub const LINE: u32 = 0xd0d7de;
pub const PAPER: u32 = 0xffffff;
pub const WASH: u32 = 0xf5f5f2;
pub const BLUE: u32 = 0x2f6fb5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Open,
    InProgress,
    Done,
}

impl Status {
    pub const ALL: [Self; 3] = [Self::Open, Self::InProgress, Self::Done];

    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::InProgress => "In progress",
            Self::Done => "Done",
        }
    }

    pub fn colour(self) -> u32 {
        match self {
            Self::Open => 0x1a7f37,
            Self::InProgress => 0x9a6700,
            Self::Done => 0x8250df,
        }
    }

    fn stored(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::InProgress => "in-progress",
            Self::Done => "done",
        }
    }

    fn from_stored(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.stored() == text)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Comment {
    pub author: String,
    pub day: String,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Issue {
    pub id: u32,
    pub title: String,
    pub status: Status,
    pub author: String,
    pub day: String,
    pub labels: Vec<String>,
    pub body: String,
    pub comments: Vec<Comment>,
}

/// Reads the server's list of issues and lays over it what was changed here:
/// the server in this example keeps nothing, so changes live in the store.
pub fn issues(response: Result<Response, String>) -> Result<Vec<Issue>, String> {
    let response = response?;
    if response.status != 200 {
        return Err(format!("The server answered {}.", response.status));
    }
    let mut issues: Vec<Issue> =
        serde_json::from_slice(&response.body).map_err(|error| error.to_string())?;
    for issue in &mut issues {
        if let Some(status) = status_set_here(issue.id) {
            issue.status = status;
        }
        issue.comments.extend(comments_made_here(issue.id));
    }
    Ok(issues)
}

fn status_key(id: u32) -> String {
    format!("tracker/status/{id}")
}

fn comments_key(id: u32) -> String {
    format!("tracker/comments/{id}")
}

fn status_set_here(id: u32) -> Option<Status> {
    Status::from_stored(&storage::get_text(&status_key(id))?)
}

pub fn set_status(id: u32, status: Status) {
    let _ = storage::set(&status_key(id), status.stored());
}

/// Comments are kept one to a line.
fn comments_made_here(id: u32) -> Vec<Comment> {
    let kept = storage::get_text(&comments_key(id)).unwrap_or_default();
    let author = name();
    kept.lines()
        .map(|line| Comment {
            author: author.clone(),
            day: "just now".into(),
            text: line.to_owned(),
        })
        .collect()
}

pub fn add_comment(id: u32, text: &str) {
    let mut kept = storage::get_text(&comments_key(id)).unwrap_or_default();
    kept.push_str(&text.replace('\n', " "));
    kept.push('\n');
    let _ = storage::set(&comments_key(id), kept);
}

/// Forgets every change made here, for the issues given.
pub fn forget_changes(ids: impl IntoIterator<Item = u32>) {
    for id in ids {
        storage::remove(&status_key(id));
        storage::remove(&comments_key(id));
    }
}

const NAME: &str = "tracker/name";
const COMPACT: &str = "tracker/compact";

/// Who the person using the tracker says they are.
pub fn name() -> String {
    storage::get_text(NAME)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "You".into())
}

pub fn set_name(name: &str) {
    let _ = storage::set(NAME, name);
}

/// Whether lists are drawn with less room around each row.
pub fn compact() -> bool {
    storage::get(COMPACT).is_some()
}

pub fn set_compact(compact: bool) {
    match compact {
        true => drop(storage::set(COMPACT, "yes")),
        false => storage::remove(COMPACT),
    }
}

/// The value of `name` in the query of `url`.
pub fn parameter(url: &str, name: &str) -> Option<String> {
    let (_, query) = url.split_once('?')?;
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(key, value)| (key == name).then(|| value.to_owned()))
}

/// The tracker's pages, as the side bar lists them.
#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    Overview,
    Issues,
    Settings,
}

/// A page of the tracker: the side bar, and beside it what the page is for.
pub fn page<V: 'static>(section: Section, content: Element<V>) -> Element<V> {
    div()
        .size_full()
        .flex_row()
        .bg(rgb(WASH))
        .text_color(rgb(INK))
        .child(side_bar(section))
        .child(
            scroll()
                .flex_1()
                .h_full()
                .flex_col()
                .child(div().flex_col().gap(16.0).p_xy(40.0, 32.0).child(content)),
        )
}

fn side_bar<V: 'static>(section: Section) -> Element<V> {
    let entry = |label: &str, to: &str, this: Section| {
        let current = this == section;
        div()
            .role(Role::Link)
            .link(to)
            .p_xy(12.0, 8.0)
            .rounded(6.0)
            .bg(rgb(if current { 0xe4e9ee } else { 0xeceeeb }))
            .hover(|style| style.bg(rgb(0xe4e9ee)))
            .cursor_pointer()
            .child(text(label).font_weight(if current { 700 } else { 400 }))
    };
    div()
        .flex_col()
        .gap(4.0)
        .w(200.0)
        .h_full()
        .p(16.0)
        .bg(rgb(0xeceeeb))
        .child(
            text("Tracker")
                .role(Role::Heading)
                .text_size(18.0)
                .bold()
                .p_xy(12.0, 10.0),
        )
        .child(entry("Overview", "index.page", Section::Overview))
        .child(entry("Issues", "board.wasm", Section::Issues))
        .child(entry("Settings", "settings.wasm", Section::Settings))
        .child(div().flex_1())
        .child(
            text(format!("Signed in as {}", name()))
                .text_size(12.0)
                .text_color(rgb(DIM))
                .p_xy(12.0, 4.0),
        )
        .child(
            text("← All examples")
                .link("../index.page")
                .text_size(12.0)
                .text_color(rgb(BLUE))
                .p_xy(12.0, 4.0),
        )
}

pub fn heading<V: 'static>(title: impl Into<String>) -> Element<V> {
    text(title).role(Role::Heading).text_size(28.0).bold()
}

/// A small coloured tag saying what state an issue is in.
pub fn status_tag<V: 'static>(status: Status) -> Element<V> {
    div()
        .p_xy(8.0, 2.0)
        .rounded(10.0)
        .bg(rgb(status.colour()))
        .child(
            text(status.name())
                .text_size(12.0)
                .text_color(rgb(PAPER))
                .font_weight(600),
        )
}

pub fn label_tag<V: 'static>(label: &str) -> Element<V> {
    div()
        .p_xy(8.0, 2.0)
        .rounded(10.0)
        .border(1.0)
        .border_color(rgb(LINE))
        .child(text(label).text_size(12.0).text_color(rgb(DIM)))
}

/// A white box with a thin edge, to put things in.
pub fn card<V: 'static>() -> Element<V> {
    div()
        .flex_col()
        .bg(rgb(PAPER))
        .border(1.0)
        .border_color(rgb(LINE))
        .rounded(8.0)
}

pub fn button<V: 'static>(
    label: &str,
    chosen: bool,
    on_click: impl Fn(&mut V, &mut Context) + 'static,
) -> Element<V> {
    div()
        .role(Role::Button)
        .p_xy(12.0, 6.0)
        .rounded(6.0)
        .border(1.0)
        .border_color(rgb(if chosen { BLUE } else { LINE }))
        .bg(rgb(if chosen { BLUE } else { PAPER }))
        .hover(|style| style.border_color(rgb(BLUE)))
        .text_color(rgb(if chosen { PAPER } else { INK }))
        .cursor_pointer()
        .on_click(on_click)
        .child(text(label).text_size(14.0))
}

pub fn field<V: 'static>(value: &str, label: &str) -> Element<V> {
    text_input(value)
        .label(label)
        .p_xy(12.0, 8.0)
        .rounded(6.0)
        .bg(rgb(PAPER))
        .border(1.0)
        .border_color(rgb(LINE))
        .focus(|style| style.border_color(rgb(BLUE)))
}

/// What a part shows while its data is on the way, or in place of it.
pub fn notice<V: 'static>(message: impl Into<String>) -> Element<V> {
    text(message).text_color(rgb(DIM))
}
