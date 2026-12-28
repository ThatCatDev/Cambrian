//! A counter, written with the Rust SDK.

use browser_ui::prelude::*;

struct Counter {
    count: i64,
    name: String,
}

impl Counter {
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
            .child(text(self.count.to_string()).label(format!("Count: {}", self.count)).text_size(72.0).bold())
            .child(
                div()
                    .gap(12.0)
                    .child(Self::button("−", "Subtract one", |this, cx| {
                        this.count -= 1;
                        cx.notify();
                    }))
                    .child(Self::button("Reset", "Reset to zero", |this, cx| {
                        this.count = 0;
                        cx.notify();
                    }))
                    .child(Self::button("+", "Add one", |this, cx| {
                        this.count += 1;
                        cx.notify();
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

browser_ui::app!(Counter, |_url| Counter { count: 0, name: String::new() });
