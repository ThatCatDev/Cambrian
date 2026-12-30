//! An app to try the developer tools on. It says something as it starts,
//! and each button makes it print, log, or go wrong in a different way.
//! Open the tools (`cmd-alt-i`) on the Console to see what it says.
//! With `?panic` on its address it panics as it starts.

use browser_ui::console;
use browser_ui::prelude::*;

struct Talker {
    /// How many times a button has been pressed.
    presses: u32,
}

impl Talker {
    fn button(
        label: &str,
        colour: u32,
        on_click: impl Fn(&mut Self, &mut Context) + 'static,
    ) -> Element<Self> {
        div()
            .role(Role::Button)
            .label(label)
            .items_center()
            .p_xy(16.0, 10.0)
            .rounded(8.0)
            .bg(rgb(colour))
            .hover(|style| style.bg(rgb(0x3b82d0)))
            .text_color(rgb(0xffffff))
            .cursor_pointer()
            .on_click(on_click)
            .child(text(label))
    }

    fn pressed(&mut self, cx: &mut Context) -> u32 {
        self.presses += 1;
        cx.notify();
        self.presses
    }
}

/// Divides, and panics when asked to divide by nothing. Kept out of line so
/// that it is a frame of its own in the stack.
#[inline(never)]
fn share(total: u32, between: u32) -> u32 {
    if between == 0 {
        panic!("{total} cannot be shared between nobody");
    }
    total / between
}

/// Calls itself until the stack runs out.
#[inline(never)]
#[allow(unconditional_recursion)]
fn deeper(depth: u64) -> u64 {
    std::hint::black_box(deeper(std::hint::black_box(depth + 1)) + 1)
}

impl Render for Talker {
    fn render(&mut self) -> Element<Self> {
        div()
            .size_full()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(16.0)
            .bg(rgb(0xf5f5f2))
            .text_color(rgb(0x1f2328))
            .child(text("Something to look at in the Console").role(Role::Heading).text_size(22.0))
            .child(text(format!("Buttons pressed: {}", self.presses)))
            .child(
                div()
                    .gap(12.0)
                    .child(Self::button("Print", 0x2f6fb5, |this, cx| {
                        let presses = this.pressed(cx);
                        println!("printed to standard output, press {presses}");
                        eprintln!("printed to standard error, press {presses}");
                    }))
                    .child(Self::button("Log", 0x2f6fb5, |this, cx| {
                        let presses = this.pressed(cx);
                        console::debug(format!("a detail about press {presses}"));
                        console::info(format!("press {presses} happened"));
                        console::warn("this is worth a look");
                        console::error("this went wrong, but the app goes on");
                    }))
                    .child(Self::button("Say a lot", 0x2f6fb5, |this, cx| {
                        this.pressed(cx);
                        for line in 0..2000 {
                            println!("line {line} of 2000");
                        }
                    })),
            )
            .child(
                div()
                    .gap(12.0)
                    .child(Self::button("Panic", 0xb5412f, |this, cx| {
                        let presses = this.pressed(cx);
                        share(presses, 0);
                    }))
                    .child(Self::button("Run out of stack", 0xb5412f, |_, _| {
                        deeper(0);
                    }))
                    .child(Self::button("Never return", 0xb5412f, |_, _| {
                        loop {
                            std::hint::black_box(());
                        }
                    })),
            )
    }
}

browser_ui::app!(Talker, |url| {
    println!("started from {url}");
    console::info("ready");
    // `?panic` on the address goes wrong straight away, to show what the
    // tools make of an app that never gets as far as a page.
    if url.ends_with("?panic") {
        share(7, 0);
    }
    Talker { presses: 0 }
});
