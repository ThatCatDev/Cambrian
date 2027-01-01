//! A window that shows the design system: its colours, sizes, icons and
//! parts, each in its states, over any page colour.
//!
//! `cargo run -p gallery` opens it. `--story=NAME` starts on one story and
//! `--page=RRGGBB` over one page colour, for looking at one thing again and
//! again while it is worked on. `--size=WIDTHxHEIGHT` sets the window's size.

mod stories;

use design::theme::{self, Rgb};
use design::{Assets, Theme, radius, size, space, text};
use gpui::{
    App, Bounds, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, WindowBounds, WindowOptions, div, prelude::*, px,
    size as extent,
};
use gpui_platform::application;

use stories::Story;

/// Page colours to try the parts over. The first is no page at all.
const PAGES: &[(&str, Option<Rgb>)] = &[
    ("Night", None),
    ("White", Some((255, 255, 255))),
    ("Paper", Some((250, 248, 242))),
    ("Slate", Some((30, 34, 39))),
    ("Black", Some((0, 0, 0))),
    ("Ocean", Some((11, 31, 58))),
    ("Moss", Some((46, 125, 80))),
    ("Ember", Some((232, 85, 45))),
    ("Sun", Some((250, 204, 21))),
    ("Grey", Some((128, 128, 128))),
];

struct Gallery {
    story: Story,
    page: Option<Rgb>,
    /// Whether the system is taken to be set to dark.
    dark: bool,
}

impl Gallery {
    /// What the command line asked to start on.
    fn from_arguments(arguments: impl Iterator<Item = String>) -> Self {
        let mut gallery = Self {
            story: Story::ALL[0],
            page: None,
            dark: true,
        };
        for argument in arguments {
            if let Some(name) = argument.strip_prefix("--story=") {
                match Story::ALL.iter().find(|story| story.slug() == name) {
                    Some(story) => gallery.story = *story,
                    None => eprintln!(
                        "no story called {name}; there are: {}",
                        Story::ALL.map(Story::slug).join(", ")
                    ),
                }
            } else if let Some(mode) = argument.strip_prefix("--mode=") {
                match mode {
                    "light" => gallery.dark = false,
                    "dark" => gallery.dark = true,
                    _ => eprintln!("--mode takes light or dark, not {mode}"),
                }
            } else if let Some(colour) = argument.strip_prefix("--page=") {
                match parse_colour(colour) {
                    Some(colour) => gallery.page = Some(colour),
                    None => eprintln!("--page takes a colour as RRGGBB, not {colour}"),
                }
            }
        }
        gallery
    }
}

/// `RRGGBB`, with or without a `#`, as a colour.
fn parse_colour(text: &str) -> Option<Rgb> {
    let text = text.strip_prefix('#').unwrap_or(text);
    if text.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(text, 16).ok()?;
    Some(((value >> 16) as u8, (value >> 8) as u8, value as u8))
}

/// `WIDTHxHEIGHT` as a window's size, within reason.
fn parse_size(text: &str) -> Option<(f32, f32)> {
    let (width, height) = text.split_once('x')?;
    let side = |text: &str| {
        text.parse::<f32>()
            .ok()
            .filter(|side| (320.0..=4000.0).contains(side))
    };
    Some((side(width)?, side(height)?))
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The gallery's own frame is the browser's dark, whatever page the
        // parts are being tried over.
        let frame = Theme::default();
        let look = Theme::tinted(self.page, self.dark);

        let modes = [("Dark", true), ("Light", false)].map(|(name, dark)| {
            let chosen = dark == self.dark;
            div()
                .id(name)
                .block_mouse_except_scroll()
                .flex()
                .flex_none()
                .items_center()
                .h(size::STEP)
                .px(space::BASE)
                .rounded(radius::CONTROL)
                .text_size(text::SMALL)
                .text_color(if chosen { frame.text } else { frame.dim })
                .when(chosen, |mode| mode.bg(frame.pill))
                .hover(|style| style.bg(frame.pill))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.dark = dark;
                    cx.notify();
                }))
                .child(name)
        });

        let pages = PAGES.iter().enumerate().map(|(index, (name, page))| {
            let chosen = *page == self.page;
            let page = *page;
            div()
                .id(("page", index))
                .block_mouse_except_scroll()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::BASE)
                .h(size::STEP)
                .pl(space::TIGHT)
                .pr(space::BASE)
                .rounded(radius::CONTROL)
                .text_size(text::SMALL)
                .text_color(if chosen { frame.text } else { frame.dim })
                .when(chosen, |swatch| swatch.bg(frame.pill))
                .hover(|style| style.bg(frame.pill))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.page = page;
                    cx.notify();
                }))
                .child(
                    div()
                        .flex_none()
                        .size(px(16.0))
                        .rounded_full()
                        .border_1()
                        .border_color(frame.edge)
                        .bg(theme::rgba(page.unwrap_or(theme::NIGHT))),
                )
                .child(*name)
        });

        let mut list = div()
            .id("stories")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(196.0))
            .h_full()
            .py(space::PANEL)
            .gap(space::TIGHT)
            .border_r_1()
            .border_color(frame.line)
            .overflow_y_scroll();
        let mut group = "";
        for (index, story) in Story::ALL.iter().enumerate() {
            if story.group() != group {
                group = story.group();
                list = list.child(
                    div()
                        .px(space::WIDE)
                        .pt(if index == 0 { px(0.0) } else { space::WIDE })
                        .pb(space::TIGHT)
                        .text_size(text::SMALL)
                        .text_color(frame.dim)
                        .child(group),
                );
            }
            let chosen = *story == self.story;
            let story = *story;
            list = list.child(
                div()
                    .id(("story", index))
                    .flex()
                    .flex_none()
                    .items_center()
                    .mx(space::BASE)
                    .px(space::BASE)
                    .h(size::CONTROL)
                    .rounded(radius::CONTROL)
                    .text_size(text::BODY)
                    .text_color(if chosen { frame.text } else { frame.dim })
                    .when(chosen, |row| {
                        row.bg(frame.pill).font_weight(FontWeight::MEDIUM)
                    })
                    .hover(|style| style.bg(frame.pill))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.story = story;
                        cx.notify();
                    }))
                    .child(story.name()),
            );
        }

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(frame.bar)
            .text_color(frame.text)
            .text_size(text::BODY)
            .child(
                // The top row, which is the window's title bar as well.
                design::frame::moves_window(div(), window)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::TIGHT)
                    .h(size::BAR)
                    .pl(design::frame::start(window))
                    .pr(space::PANEL)
                    .border_b_1()
                    .border_color(frame.line)
                    .child(
                        div()
                            .flex_none()
                            .pr(space::WIDE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Gallery"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_none()
                            .pr(space::BASE)
                            .text_size(text::SMALL)
                            .text_color(frame.dim)
                            .child("Over a page that is"),
                    )
                    .children(modes)
                    .child(div().flex_none().w(space::BASE))
                    .children(pages)
                    .children(design::frame::window_buttons(window, frame, |window, _| {
                        window.remove_window()
                    })),
            )
            .child(
                div().flex().flex_1().min_h_0().child(list).child(
                    div()
                        .id("story")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(space::APART)
                                .max_w(px(860.0))
                                .px(px(32.0))
                                .pt(space::APART)
                                .pb(px(64.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(space::BASE)
                                        .child(
                                            div()
                                                .text_size(text::TITLE)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(self.story.name()),
                                        )
                                        .child(
                                            div()
                                                .max_w(px(620.0))
                                                .text_color(frame.dim)
                                                .child(self.story.about()),
                                        ),
                                )
                                .children(self.story.show(look, frame, self.page)),
                        ),
                ),
            )
            .children(design::frame::edges(window))
    }
}

fn main() {
    application().with_assets(Assets).run(|cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let (width, height) = std::env::args()
            .find_map(|argument| parse_size(argument.strip_prefix("--size=")?))
            .unwrap_or((1100.0, 750.0));
        let bounds = Bounds::centered(None, extent(px(width), px(height)), cx);
        cx.open_window(
            design::frame::without_title_bar(WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Gallery".into()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            |_, cx| cx.new(|_| Gallery::from_arguments(std::env::args().skip(1))),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_chooses_the_story_and_the_page() {
        let arguments = ["--story=buttons", "--page=#ff8800"].map(str::to_owned);
        let gallery = Gallery::from_arguments(arguments.into_iter());
        assert_eq!(gallery.story.slug(), "buttons");
        assert_eq!(gallery.page, Some((255, 136, 0)));

        let gallery = Gallery::from_arguments(["--story=nothing".to_owned()].into_iter());
        assert_eq!(gallery.story, Story::ALL[0]);
        assert_eq!(parse_colour("12345"), None);
        assert_eq!(parse_colour("zzzzzz"), None);
        assert_eq!(parse_size("900x1000"), Some((900.0, 1000.0)));
        assert_eq!(parse_size("900"), None);
        assert_eq!(parse_size("1x1"), None);
    }

    #[test]
    fn every_story_has_a_name_of_its_own() {
        let mut slugs: Vec<_> = Story::ALL.iter().map(|story| story.slug()).collect();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), Story::ALL.len());
    }
}
