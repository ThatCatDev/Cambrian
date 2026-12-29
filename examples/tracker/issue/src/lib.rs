//! One issue: what it says, what has been said about it, and its state.
//! The issue is named in the address: `issue.wasm?id=7`.

use browser_ui::prelude::*;
use tracker_ui::{Comment, Issue, Section, Status};

struct Detail {
    id: Option<u32>,
    issue: Result<Option<Issue>, String>,
    loaded: bool,
    /// The comment being written.
    draft: String,
}

impl Detail {
    fn comment(comment: &Comment) -> Element<Self> {
        tracker_ui::card()
            .gap(6.0)
            .p(14.0)
            .child(
                text(format!("{} · {}", comment.author, comment.day))
                    .text_size(12.0)
                    .text_color(rgb(tracker_ui::DIM)),
            )
            .child(text(comment.text.clone()))
    }

    fn shown(&self, issue: &Issue) -> Element<Self> {
        let id = issue.id;
        let states = div()
            .flex_row()
            .items_center()
            .gap(8.0)
            .child(text("State").text_color(rgb(tracker_ui::DIM)))
            .children(Status::ALL.into_iter().map(|status| {
                tracker_ui::button(
                    status.name(),
                    issue.status == status,
                    move |this: &mut Self, cx| {
                        tracker_ui::set_status(id, status);
                        if let Ok(Some(issue)) = &mut this.issue {
                            issue.status = status;
                        }
                        cx.notify();
                    },
                )
            }));
        let writing = div()
            .flex_row()
            .items_center()
            .gap(8.0)
            .child(
                tracker_ui::field(&self.draft, "Add a comment")
                    .flex_1()
                    .on_text_changed(|this: &mut Self, text, cx| {
                        this.draft = text.to_owned();
                        cx.notify();
                    }),
            )
            .child(tracker_ui::button(
                "Comment",
                true,
                move |this: &mut Self, cx| {
                    let said = this.draft.trim().to_owned();
                    if said.is_empty() {
                        return;
                    }
                    tracker_ui::add_comment(id, &said);
                    if let Ok(Some(issue)) = &mut this.issue {
                        issue.comments.push(Comment {
                            author: tracker_ui::name(),
                            day: "just now".into(),
                            text: said,
                        });
                    }
                    this.draft.clear();
                    cx.notify();
                },
            ));

        div()
            .flex_col()
            .gap(16.0)
            .max_w(760.0)
            .child(
                text("← Issues")
                    .link("board.wasm")
                    .text_color(rgb(tracker_ui::BLUE)),
            )
            .child(tracker_ui::heading(format!(
                "{} #{}",
                issue.title, issue.id
            )))
            .child(
                div()
                    .flex_row()
                    .items_center()
                    .gap(8.0)
                    .child(tracker_ui::status_tag(issue.status))
                    .children(
                        issue
                            .labels
                            .iter()
                            .map(|label| tracker_ui::label_tag(label)),
                    )
                    .child(
                        text(format!("opened by {} on {}", issue.author, issue.day))
                            .text_size(12.0)
                            .text_color(rgb(tracker_ui::DIM)),
                    ),
            )
            .child(tracker_ui::card().p(16.0).child(text(issue.body.clone())))
            .child(states)
            .child(
                text(format!("{} comments", issue.comments.len()))
                    .role(Role::Heading)
                    .text_size(18.0)
                    .bold(),
            )
            .children(issue.comments.iter().map(Self::comment))
            .child(writing)
    }
}

impl Render for Detail {
    fn start(&mut self, cx: &mut Context) {
        // Nothing here is worth showing before the issues are.
        cx.wait_to_render();
        cx.fetch(
            Request::get(tracker_ui::ISSUES),
            |this: &mut Self, response, cx| {
                this.issue = tracker_ui::issues(response)
                    .map(|issues| issues.into_iter().find(|issue| Some(issue.id) == this.id));
                this.loaded = true;
                cx.notify();
            },
        );
    }

    fn render(&mut self) -> Element<Self> {
        let content = match (&self.issue, self.loaded) {
            (_, false) => tracker_ui::notice("Fetching the issue…"),
            (Err(error), _) => tracker_ui::notice(format!("The issue could not be had: {error}")),
            (Ok(None), _) => tracker_ui::notice("There is no such issue."),
            (Ok(Some(issue)), _) => self.shown(issue),
        };
        tracker_ui::page(Section::Issues, content)
    }
}

browser_ui::app!(Detail, |url| Detail {
    id: tracker_ui::parameter(&url, "id").and_then(|id| id.parse().ok()),
    issue: Ok(None),
    loaded: false,
    draft: String::new(),
});
