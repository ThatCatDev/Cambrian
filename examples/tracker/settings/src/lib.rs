//! The tracker's settings. They are kept in the origin's store, where the
//! other parts find them.

use browser_ui::prelude::*;
use tracker_ui::Section;

struct Settings {
    name: String,
    compact: bool,
    /// The issues there are, to know which changes to forget.
    issues: Vec<u32>,
    forgotten: bool,
}

impl Render for Settings {
    fn start(&mut self, cx: &mut Context) {
        cx.fetch(
            Request::get(tracker_ui::ISSUES),
            |this: &mut Self, response, _| {
                if let Ok(issues) = tracker_ui::issues(response) {
                    this.issues = issues.iter().map(|issue| issue.id).collect();
                }
            },
        );
    }

    fn render(&mut self) -> Element<Self> {
        let setting = |title: &str, about: &str, control: Element<Self>| {
            tracker_ui::card()
                .gap(10.0)
                .p(16.0)
                .child(text(title).font_weight(600))
                .child(text(about).text_size(13.0).text_color(rgb(tracker_ui::DIM)))
                .child(div().flex_row().gap(8.0).child(control))
        };
        let density = div()
            .flex_row()
            .gap(8.0)
            .child(tracker_ui::button(
                "Roomy",
                !self.compact,
                |this: &mut Self, cx| {
                    this.compact = false;
                    tracker_ui::set_compact(false);
                    cx.notify();
                },
            ))
            .child(tracker_ui::button(
                "Compact",
                self.compact,
                |this: &mut Self, cx| {
                    this.compact = true;
                    tracker_ui::set_compact(true);
                    cx.notify();
                },
            ));
        let forget = tracker_ui::button(
            if self.forgotten {
                "Forgotten"
            } else {
                "Forget my changes"
            },
            false,
            |this: &mut Self, cx| {
                tracker_ui::forget_changes(this.issues.iter().copied());
                this.forgotten = true;
                cx.notify();
            },
        );

        tracker_ui::page(
            Section::Settings,
            div()
                .flex_col()
                .gap(16.0)
                .max_w(560.0)
                .child(tracker_ui::heading("Settings"))
                .child(setting(
                    "Your name",
                    "Shown beside the comments you write.",
                    tracker_ui::field(&self.name, "Your name")
                        .w(260.0)
                        .on_text_changed(|this: &mut Self, text, cx| {
                            if text.chars().count() <= 24 {
                                this.name = text.to_owned();
                                tracker_ui::set_name(text.trim());
                            }
                            cx.notify();
                        }),
                ))
                .child(setting(
                    "List density",
                    "How much room each issue gets in the list.",
                    density,
                ))
                .child(setting(
                    "Changes made here",
                    "States you set and comments you wrote are kept in this browser, \
                     not on the server.",
                    forget,
                )),
        )
    }
}

browser_ui::app!(Settings, |_url| Settings {
    name: match tracker_ui::name() {
        name if name == "You" => String::new(),
        name => name,
    },
    compact: tracker_ui::compact(),
    issues: Vec::new(),
    forgotten: false,
});
