//! A counter, written with the Rust SDK. The count is kept in the origin's
//! store, so it is still there the next time the app is opened.

use browser_ui::prelude::*;
use browser_ui::storage;

struct Counter {
    count: i64,
    name: String,
}

/// The name the count is stored under.
const COUNT: &str = "counter-rs/count";

impl Counter {
    fn set(&mut self, count: i64, cx: &mut Context) {
        self.count = count;
        // A full store only means the count is not remembered.
        let _ = storage::set(COUNT, count.to_string());
        cx.notify();
    }

    fn button(
        label: &str,
        name: &str,
        on_click: impl Fn(&mut Self, &mut Context) + 'static,
    ) -> Element<Self> {
        div()
            .role(Role::Button)
            .label(name)
            .items_center()
            .justify_center()
            .min_w(44.0)
            .p_xy(16.0, 10.0)
            .rounded(8.0)
            .bg(rgb(0x2f6fb5))
            .hover(|style| style.bg(rgb(0x3b82d0)))
            .active(|style| style.bg(rgb(0x255a94)))
            .text_color(rgb(0xffffff))
            .text_size(18.0)
            .cursor_pointer()
            .on_click(on_click)
            .child(text(label))
    }
}

impl Render for Counter {
    fn render(&mut self) -> Element<Self> {
        let greeting = match self.name.trim() {
            "" => "A counter in Rust".to_owned(),
            name => format!("{name}'s counter in Rust"),
        };

        div()
            .size_full()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(20.0)
            .bg(rgb(0xf5f5f2))
            .text_color(rgb(0x1f2328))
            .child(text(greeting).role(Role::Heading).text_size(22.0))
            .child(
                text(self.count.to_string())
                    .label(format!("Count: {}", self.count))
                    .text_size(72.0)
                    .bold(),
            )
            .child(
                div()
                    .gap(12.0)
                    .child(Self::button("−", "Subtract one", |this, cx| {
                        this.set(this.count - 1, cx);
                    }))
                    .child(Self::button("Reset", "Reset to zero", |this, cx| {
                        this.set(0, cx);
                    }))
                    .child(Self::button("+", "Add one", |this, cx| {
                        this.set(this.count + 1, cx);
                    })),
            )
            .child(
                text_input(self.name.clone())
                    .label("Your name")
                    .w(240.0)
                    .p_xy(12.0, 8.0)
                    .rounded(8.0)
                    .bg(rgb(0xffffff))
                    .border(1.0)
                    .border_color(rgb(0xc8ccd1))
                    .focus(|style| style.border_color(rgb(0x2f6fb5)))
                    .on_text_changed(|this: &mut Self, text, _| {
                        // Names stay short; a longer edit is put back.
                        if text.chars().count() <= 20 {
                            this.name = text.to_owned();
                        }
                    }),
            )
    }
}

browser_ui::app!(Counter, |_url| Counter {
    count: storage::get_text(COUNT)
        .and_then(|count| count.parse().ok())
        .unwrap_or(0),
    name: String::new(),
});
