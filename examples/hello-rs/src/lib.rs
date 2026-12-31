use browser_ui::prelude::*;

struct Hello {
    count: i64,
}

impl Render for Hello {
    fn render(&mut self) -> Element<Self> {
        div()
            .flex_col()
            .gap(12.0)
            .p(24.0)
            .child(text(format!("Pressed {} times", self.count)).text_size(28.0))
            .child(
                div()
                    .role(Role::Button)
                    .p_xy(16.0, 10.0)
                    .rounded(8.0)
                    .bg(rgb(0x2f6fb5))
                    .text_color(rgb(0xffffff))
                    .hover(|style| style.bg(rgb(0x3b82d0)))
                    .transition(140)
                    .on_click(|this: &mut Self, cx| {
                        this.count += 1;
                        cx.notify();
                    })
                    .child(text("Press me")),
            )
    }
}

browser_ui::app!(Hello, |_url| Hello { count: 0 });
