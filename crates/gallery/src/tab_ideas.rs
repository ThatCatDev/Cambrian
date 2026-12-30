//! Other ways the tabs could go, each built from the same parts and sizes
//! as the bar that ships, to be looked at side by side. None of these is
//! in the browser: they are here to be chosen between.

use design::{
    Fit, Glyph, Icon, IconButton, Tab, TabMark, Theme, Trust, TrustMark, panel, radius, size,
    space, text,
};
use gpui::{
    AnyElement, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Rgba,
    SharedString, Styled, div, prelude::FluentBuilder, px,
};

use crate::stories::specimen;

/// The tabs every idea is shown with: a title and whether it is loading.
const OPEN: [(&str, &str, bool); 5] = [
    ("GitHub", "github.com", false),
    ("Counter", "localhost:8765", false),
    ("Web browser - Wikipedia", "en.wikipedia.org", false),
    ("Inbox", "mail.example", true),
    ("Maps", "maps.example", false),
];
/// Which of them is being looked at.
const SHOWN: usize = 2;

fn picture(look: Theme, loading: bool) -> AnyElement {
    match loading {
        true => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(size::ICON)
            .child(div().size(space::BASE).rounded_full().bg(look.accent))
            .into_any_element(),
        false => Glyph::new(Icon::Globe, look.dim).into_any_element(),
    }
}

fn nav(look: Theme, key: &'static str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::TIGHT)
        .child(IconButton::new((key, 0usize), Icon::Back, look))
        .child(IconButton::new((key, 1usize), Icon::Forward, look).enabled(false))
        .child(IconButton::new((key, 2usize), Icon::Home, look))
}

/// The address as the bar shows it at rest: fully rounded, the page's
/// title and then its site.
fn address(look: Theme, typing: bool) -> Div {
    let (title, site, _) = OPEN[SHOWN];
    div()
        .flex()
        .items_center()
        .gap(space::BASE)
        .h(size::CONTROL)
        .px(space::PANEL)
        .rounded_full()
        .bg(look.pill)
        .border_1()
        .border_color(if typing { look.accent } else { look.edge })
        .text_size(text::BODY)
        .child(TrustMark::new(Trust::Secure, look))
        .when(!typing, |field| {
            field
                .child(picture(look, false))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(div().flex_none().text_color(look.dim).child(site))
        })
        .when(typing, |field| {
            field
                .child(div().flex_none().child(site))
                .child(
                    div()
                        .truncate()
                        .text_color(look.dim)
                        .child("/wiki/Web_browser"),
                )
                .child(div().w(px(1.0)).h(size::ICON).bg(look.text))
        })
}

fn bar(look: Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::TIGHT)
        .h(size::BAR)
        .px(space::BASE)
        .bg(look.bar)
        .border_b_1()
        .border_color(look.line)
        .text_color(look.text)
}

fn page(look: Theme, colour: Rgba) -> Div {
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .h(px(96.0))
        .bg(colour)
        .text_size(text::SMALL)
        .text_color(look.dim)
        .child("the page")
}

fn window(frame: Theme, inside: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(radius::PANEL)
        .border_1()
        .border_color(frame.edge)
        .overflow_hidden()
        .child(inside)
}

/// A few words under a picture, saying which moment it shows.
fn moment(frame: Theme, name: &'static str, shown: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(space::TIGHT)
        .child(shown)
        .child(
            div()
                .text_size(text::SMALL)
                .text_color(frame.dim)
                .child(name),
        )
}

fn moments(shown: impl IntoIterator<Item = Div>) -> Div {
    div().flex().flex_col().gap(space::WIDE).children(shown)
}

fn quiet_tab(look: Theme, key: &'static str, at: usize) -> Tab {
    let (title, _, loading) = OPEN[at];
    Tab::new((key, at), title, look)
        .mark(if loading {
            TabMark::Loading
        } else {
            TabMark::Blank
        })
        .close(IconButton::new((key, 100 + at), Icon::Close, look).fit(Fit::Tab))
}

/// What ships: the tab being looked at is the address, in the middle, and
/// the others sit either side of it.
fn as_now(look: Theme, colour: Rgba) -> Div {
    let key = "now";
    div()
        .flex()
        .flex_col()
        .child(
            bar(look)
                .child(nav(look, key))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .justify_end()
                        .gap(space::TIGHT)
                        .children((0..SHOWN).map(|at| quiet_tab(look, key, at))),
                )
                .child(div().w(gpui::relative(0.36)).child(address(look, false)))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .gap(space::TIGHT)
                        .children((SHOWN + 1..OPEN.len()).map(|at| quiet_tab(look, key, at)))
                        .child(IconButton::new((key, 3usize), Icon::Plus, look)),
                )
                .child(IconButton::new((key, 4usize), Icon::Menu, look)),
        )
        .child(page(look, colour))
}

/// Every tab the same shape and width, in the order they were opened. The
/// one being looked at is filled. Pressing it, or ⌘L, opens it out into
/// the address where it stands.
fn even(look: Theme, colour: Rgba, typing: bool) -> Div {
    let key = if typing { "even-typing" } else { "even" };
    let tabs = OPEN.iter().enumerate().map(|(at, (title, _, loading))| {
        let shown = at == SHOWN;
        if shown && typing {
            return div()
                .flex_1()
                .flex_basis(px(240.0))
                .min_w_0()
                .child(address(look, true))
                .into_any_element();
        }
        div()
            .id((key, at))
            .flex()
            .flex_1()
            // The one being looked at keeps room for its title; the others
            // share what is left.
            .when(shown, |tab| tab.min_w(px(200.0)).max_w(px(280.0)))
            .when(!shown, |tab| tab.min_w_0().max_w(px(200.0)))
            .items_center()
            .gap(space::BASE)
            .h(size::CONTROL)
            .px(space::PANEL)
            .rounded(radius::CONTROL)
            .text_size(text::BODY)
            .text_color(if shown { look.text } else { look.dim })
            .when(shown, |tab| {
                tab.bg(look.pill)
                    .border_1()
                    .border_color(look.edge)
                    .font_weight(FontWeight::MEDIUM)
            })
            .hover(|style| style.bg(look.pill))
            .child(div().flex_none().child(picture(look, *loading)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(*title),
            )
            .when(shown, |tab| {
                tab.child(IconButton::new((key, 100 + at), Icon::Close, look).fit(Fit::Tab))
            })
            .into_any_element()
    });
    div()
        .flex()
        .flex_col()
        .child(
            bar(look)
                .child(nav(look, key))
                .child(div().flex_none().w(space::TIGHT))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(space::TIGHT)
                        .children(tabs)
                        .child(IconButton::new((key, 3usize), Icon::Plus, look)),
                )
                .child(IconButton::new((key, 4usize), Icon::Menu, look)),
        )
        .child(page(look, colour))
}

/// The tabs down the side, the bar left to the address alone. Narrow, the
/// rail is pictures; opened, it has titles.
fn rail(look: Theme, colour: Rgba, open: bool) -> Div {
    let key = if open { "rail-open" } else { "rail" };
    let rows = OPEN.iter().enumerate().map(|(at, (title, _, loading))| {
        let shown = at == SHOWN;
        div()
            .id((key, at))
            .flex()
            .flex_none()
            .items_center()
            .gap(space::BASE)
            .h(size::CONTROL)
            .when(open, |row| row.px(space::BASE))
            .when(!open, |row| row.w(size::CONTROL).justify_center())
            .rounded(radius::CONTROL)
            .text_size(text::BODY)
            .text_color(if shown { look.text } else { look.dim })
            .when(shown, |row| row.bg(look.pill))
            .hover(|style| style.bg(look.pill))
            .child(div().flex_none().child(picture(look, *loading)))
            .when(open, |row| {
                row.child(div().flex_1().min_w_0().truncate().child(*title))
                    .when(shown, |row| {
                        row.child(IconButton::new((key, 100 + at), Icon::Close, look).fit(Fit::Tab))
                    })
            })
    });
    div()
        .flex()
        .flex_col()
        .child(
            bar(look)
                .child(nav(look, key))
                .child(div().flex_1())
                .child(div().w(gpui::relative(0.44)).child(address(look, false)))
                .child(div().flex_1())
                .child(IconButton::new((key, 4usize), Icon::Menu, look)),
        )
        .child(
            div()
                .flex()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .gap(space::TIGHT)
                        .p(space::TIGHT)
                        .when(open, |rail| rail.w(px(208.0)))
                        .bg(look.bar)
                        .border_r_1()
                        .border_color(look.line)
                        .text_color(look.text)
                        .children(rows)
                        .child(
                            div()
                                .flex()
                                .when(!open, |row| row.justify_center())
                                .child(IconButton::new((key, 3usize), Icon::Plus, look)),
                        ),
                )
                .child(page(look, colour).h(px(232.0))),
        )
}

/// The bar holds the address and a count of the tabs; the tabs themselves
/// are a list that drops from the count.
fn counted(look: Theme, colour: Rgba) -> Div {
    let key = "counted";
    let count: SharedString = OPEN.len().to_string().into();
    let rows = OPEN.iter().enumerate().map(|(at, (title, site, loading))| {
        let shown = at == SHOWN;
        div()
            .id((key, at))
            .flex()
            .items_center()
            .gap(space::BASE)
            .mx(space::TIGHT)
            .px(space::BASE)
            .h(size::CONTROL)
            .rounded(radius::CONTROL)
            .when(shown, |row| row.bg(look.hover))
            .hover(|style| style.bg(look.hover))
            .child(div().flex_none().child(picture(look, *loading)))
            .child(
                div()
                    .flex_none()
                    .max_w(gpui::relative(0.6))
                    .truncate()
                    .when(shown, |name| name.font_weight(FontWeight::MEDIUM))
                    .child(*title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(look.dim)
                    .child(*site),
            )
            .child(IconButton::new((key, 100 + at), Icon::Close, look).fit(Fit::Tab))
    });
    div()
        .flex()
        .flex_col()
        .child(
            bar(look)
                .child(nav(look, key))
                .child(div().flex_1())
                .child(div().w(gpui::relative(0.44)).child(address(look, false)))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .gap(space::TIGHT)
                        .child(
                            div()
                                .id((key, 50usize))
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(size::CONTROL)
                                .rounded(radius::CONTROL)
                                .bg(look.pill)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(20.0))
                                        .rounded(radius::MARK)
                                        .border_1()
                                        .border_color(look.text)
                                        .text_size(text::SMALL)
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(count),
                                ),
                        )
                        .child(IconButton::new((key, 3usize), Icon::Plus, look)),
                )
                .child(IconButton::new((key, 4usize), Icon::Menu, look)),
        )
        .child(
            div()
                .relative()
                .flex()
                .child(page(look, colour).h(px(232.0)))
                .child(
                    div().absolute().top(space::TIGHT).right(px(96.0)).child(
                        panel(look)
                            .w(px(360.0))
                            .py(space::TIGHT)
                            .gap(px(0.0))
                            .children(rows),
                    ),
                ),
        )
}

pub fn tab_ideas(look: Theme, frame: Theme, colour: Rgba) -> Vec<AnyElement> {
    vec![
        specimen(
            frame,
            "1. Centred address (tried, and dropped)",
            "The tab being looked at is the address, in the middle of the window; the others sit either side and shrink to their pictures. Nothing to learn, but which side a tab is on changes as you move between them, and titles are the first thing to go.",
            window(frame, as_now(look, colour)),
        ),
        specimen(
            frame,
            "2. Even tabs (what the browser does)",
            "Every tab shares the row, in the order they were opened, so a tab is always where you left it. The one being looked at is the address, filled, and never narrower than an address needs. In the browser the tabs are fully rounded and the address shows the page's title at rest; this picture was the sketch for it.",
            moments([
                moment(frame, "at rest", window(frame, even(look, colour, false))),
                moment(
                    frame,
                    "typing an address",
                    window(frame, even(look, colour, true)),
                ),
            ]),
        ),
        specimen(
            frame,
            "3. A rail down the side",
            "The tabs leave the bar for a narrow rail, which is pictures until it is opened and then has titles. The bar is left to the address, always in the middle. Any number of tabs fits, and wide screens have the room; it costs forty points of the page's width.",
            moments([
                moment(frame, "narrow", window(frame, rail(look, colour, false))),
                moment(frame, "opened", window(frame, rail(look, colour, true))),
            ]),
        ),
        specimen(
            frame,
            "4. A count, and a list",
            "The bar holds the address and a count of the tabs; pressing the count drops the list, which can also be searched from the address. The quietest bar there is and the most page, but every change of tab is two presses or a shortcut.",
            window(frame, counted(look, colour)),
        ),
    ]
}
