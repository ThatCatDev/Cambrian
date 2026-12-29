//! The tracker's list of issues, with a search box and a filter by state.

use browser_ui::prelude::*;
use tracker_ui::{Issue, Section, Status};

struct Board {
    issues: Result<Vec<Issue>, String>,
    loaded: bool,
    /// Only issues in this state are listed; `None` lists them all.
    only: Option<Status>,
    search: String,
}

impl Board {
    fn listed(&self) -> Vec<&Issue> {
        let search = self.search.trim().to_lowercase();
        let Ok(issues) = &self.issues else {
            return Vec::new();
        };
        issues
            .iter()
            .filter(|issue| self.only.is_none_or(|only| issue.status == only))
            .filter(|issue| {
                search.is_empty()
                    || issue.title.to_lowercase().contains(&search)
                    || issue.labels.iter().any(|label| label.contains(&search))
            })
            .collect()
    }

    fn row(issue: &Issue, compact: bool) -> Element<Self> {
        div()
            .role(Role::ListItem)
            .link(format!("issue.wasm?id={}", issue.id))
            .flex_row()
            .items_center()
            .gap(12.0)
            .p_xy(16.0, if compact { 6.0 } else { 12.0 })
            .hover(|style| style.bg(rgb(0xf3f6f9)))
            .cursor_pointer()
            .child(
                text(format!("#{}", issue.id))
                    .w(36.0)
                    .text_color(rgb(tracker_ui::DIM)),
            )
            .child(
                div()
                    .flex_col()
                    .flex_1()
                    .gap(2.0)
                    .child(text(issue.title.clone()).font_weight(600))
                    .child(
                        text(format!(
                            "{} · {} · {} comments",
                            issue.author,
                            issue.day,
                            issue.comments.len()
                        ))
                        .text_size(12.0)
                        .text_color(rgb(tracker_ui::DIM)),
                    ),
            )
            .children(
                issue
                    .labels
                    .iter()
                    .map(|label| tracker_ui::label_tag(label)),
            )
            .child(tracker_ui::status_tag(issue.status))
    }
}

impl Render for Board {
    fn start(&mut self, cx: &mut Context) {
        // Nothing here is worth showing before the issues are.
        cx.wait_to_render();
        cx.fetch(
            Request::get(tracker_ui::ISSUES),
            |this: &mut Self, response, cx| {
                this.issues = tracker_ui::issues(response);
                this.loaded = true;
                cx.notify();
            },
        );
    }

    fn render(&mut self) -> Element<Self> {
        let filter = |label: &str, only: Option<Status>, chosen: bool| {
            tracker_ui::button(label, chosen, move |this: &mut Self, cx| {
                this.only = only;
                cx.notify();
            })
        };
        let filters = div()
            .flex_row()
            .items_center()
            .gap(8.0)
            .child(filter("All", None, self.only.is_none()))
            .children(
                Status::ALL
                    .into_iter()
                    .map(|status| filter(status.name(), Some(status), self.only == Some(status))),
            )
            .child(div().flex_1())
            .child(
                tracker_ui::field(&self.search, "Search issues")
                    .w(220.0)
                    .on_text_changed(|this: &mut Self, text, cx| {
                        this.search = text.to_owned();
                        cx.notify();
                    }),
            );

        let compact = tracker_ui::compact();
        let listed = self.listed();
        let list = match (&self.issues, self.loaded) {
            (_, false) => tracker_ui::notice("Fetching the issues…"),
            (Err(error), _) => tracker_ui::notice(format!("The issues could not be had: {error}")),
            (Ok(_), _) if listed.is_empty() => tracker_ui::notice("No issues match."),
            (Ok(_), _) => tracker_ui::card()
                .role(Role::List)
                .children(listed.iter().map(|issue| Self::row(issue, compact))),
        };
        let count = match self.loaded {
            true => format!("{} shown", listed.len()),
            false => String::new(),
        };

        tracker_ui::page(
            Section::Issues,
            div()
                .flex_col()
                .gap(16.0)
                .child(tracker_ui::heading("Issues"))
                .child(filters)
                .child(text(count).text_size(12.0).text_color(rgb(tracker_ui::DIM)))
                .child(list),
        )
    }
}

browser_ui::app!(Board, |url| Board {
    issues: Ok(Vec::new()),
    loaded: false,
    only: None,
    search: tracker_ui::parameter(&url, "search").unwrap_or_default(),
});
