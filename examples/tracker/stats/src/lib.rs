//! How many issues are in each state, as bars. Made for a box on the
//! tracker's overview page: to this app, that box is the whole page.

use browser_ui::prelude::*;
use tracker_ui::{Issue, Status};

struct Stats {
    issues: Result<Vec<Issue>, String>,
    loaded: bool,
}

impl Render for Stats {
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
        let frame = div()
            .size_full()
            .flex_col()
            .justify_center()
            .gap(14.0)
            .p(20.0);
        let issues = match (&self.issues, self.loaded) {
            (_, false) => return frame.child(tracker_ui::notice("Counting…")),
            (Err(error), _) => return frame.child(tracker_ui::notice(error.clone())),
            (Ok(issues), _) => issues,
        };
        let total = issues.len().max(1) as f32;
        frame.children(Status::ALL.into_iter().map(|status| {
            let count = issues.iter().filter(|issue| issue.status == status).count();
            div()
                .flex_row()
                .items_center()
                .gap(12.0)
                .label(format!("{}: {count}", status.name()))
                .child(text(status.name()).w(96.0))
                .child(
                    div().flex_1().h(18.0).rounded(9.0).bg(rgb(0xeceeeb)).child(
                        div()
                            .h_full()
                            .w(fraction(count as f32 / total))
                            .rounded(9.0)
                            .bg(rgb(status.colour())),
                    ),
                )
                .child(text(count.to_string()).w(28.0).bold())
        }))
    }
}

browser_ui::app!(Stats, |_url| Stats {
    issues: Ok(Vec::new()),
    loaded: false,
});
