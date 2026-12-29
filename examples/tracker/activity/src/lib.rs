//! The latest things said about issues. Made for a box on the tracker's
//! overview page.

use browser_ui::prelude::*;
use tracker_ui::Issue;

/// How many comments are shown.
const SHOWN: usize = 6;

struct Activity {
    issues: Result<Vec<Issue>, String>,
    loaded: bool,
}

impl Render for Activity {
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
        let frame = div().size_full().flex_col();
        let issues = match (&self.issues, self.loaded) {
            (_, false) => return frame.p(20.0).child(tracker_ui::notice("Listening…")),
            (Err(error), _) => return frame.p(20.0).child(tracker_ui::notice(error.clone())),
            (Ok(issues), _) => issues,
        };
        // What was said here comes last in each issue, and first in the list.
        let said = issues
            .iter()
            .rev()
            .flat_map(|issue| {
                issue
                    .comments
                    .iter()
                    .rev()
                    .map(move |comment| (issue, comment))
            })
            .filter(|(_, comment)| comment.day == "just now")
            .chain(
                issues
                    .iter()
                    .flat_map(|issue| issue.comments.iter().map(move |comment| (issue, comment)))
                    .filter(|(_, comment)| comment.day != "just now"),
            )
            .take(SHOWN);
        frame
            .role(Role::List)
            .children(said.map(|(issue, comment)| {
                div()
                    .role(Role::ListItem)
                    .link(format!("issue.wasm?id={}", issue.id))
                    .flex_col()
                    .gap(2.0)
                    .p_xy(16.0, 10.0)
                    .hover(|style| style.bg(rgb(0xf3f6f9)))
                    .cursor_pointer()
                    .child(
                        text(format!(
                            "{} on #{} {}",
                            comment.author, issue.id, issue.title
                        ))
                        .text_size(12.0)
                        .text_color(rgb(tracker_ui::DIM)),
                    )
                    .child(text(comment.text.clone()))
            }))
    }
}

browser_ui::app!(Activity, |_url| Activity {
    issues: Ok(Vec::new()),
    loaded: false,
});
