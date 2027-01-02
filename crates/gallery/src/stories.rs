//! The stories: one for each foundation and each part, showing it in every
//! state it has, on the surface it is used on.

use design::theme::{self, Rgb};
use design::{
    Button, Chip, Field, Fit, Glyph, Icon, IconButton, MenuRow, Meter, Notice, Setting, Tab,
    TabMark, Theme, Tone, Trust, TrustMark, Weight, panel, radius, rule, size, space, text,
};
use gpui::{
    AnyElement, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement, Pixels, Rgba,
    SharedString, Styled, div, px,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Story {
    Colour,
    Type,
    Scale,
    Icons,
    IconButtons,
    Buttons,
    Fields,
    Tabs,
    Menus,
    Notices,
    Chips,
    Settings,
    Bar,
}

impl Story {
    pub const ALL: [Story; 13] = [
        Story::Colour,
        Story::Type,
        Story::Scale,
        Story::Icons,
        Story::IconButtons,
        Story::Buttons,
        Story::Fields,
        Story::Tabs,
        Story::Menus,
        Story::Notices,
        Story::Chips,
        Story::Settings,
        Story::Bar,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Story::Colour => "Colour",
            Story::Type => "Type",
            Story::Scale => "Space and shape",
            Story::Icons => "Icons",
            Story::IconButtons => "Icon buttons",
            Story::Buttons => "Buttons",
            Story::Fields => "Fields",
            Story::Tabs => "Tabs",
            Story::Menus => "Menus and panels",
            Story::Notices => "Notices",
            Story::Chips => "Chips and meters",
            Story::Settings => "Settings",
            Story::Bar => "The bar",
        }
    }

    /// The name `--story=` takes.
    pub fn slug(self) -> &'static str {
        match self {
            Story::Colour => "colour",
            Story::Type => "type",
            Story::Scale => "scale",
            Story::Icons => "icons",
            Story::IconButtons => "icon-buttons",
            Story::Buttons => "buttons",
            Story::Fields => "fields",
            Story::Tabs => "tabs",
            Story::Menus => "menus",
            Story::Notices => "notices",
            Story::Chips => "chips",
            Story::Settings => "settings",
            Story::Bar => "bar",
        }
    }

    pub fn group(self) -> &'static str {
        match self {
            Story::Colour | Story::Type | Story::Scale | Story::Icons => "Foundations",
            Story::Bar => "Together",
            _ => "Parts",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Story::Colour => {
                "Nothing here is a fixed colour. The bar takes a shade of the page under it, and the rest is worked out from that shade so that text can always be read. Choose a page above to see them move."
            }
            Story::Type => {
                "The system's own face, in three sizes. Weight says what matters; size is kept for the difference between a heading, a line and a note."
            }
            Story::Scale => {
                "Gaps, corners and heights each come from a short list. A part that needs a size not on it is a reason to ask whether the list is wrong."
            }
            Story::Icons => {
                "Drawn on a sixteen-point square with one weight of line, and coloured like the text beside them."
            }
            Story::IconButtons => {
                "A button that is only an icon, in the four places one can be: on the bar, stepping a number, inside a field, inside a tab."
            }
            Story::Buttons => {
                "A button with words. A group has at most one main button: the answer the browser expects."
            }
            Story::Fields => {
                "The box an address is shown and typed in. The active tab is its field, so the field also says how the page came."
            }
            Story::Tabs => {
                "The tabs that are not being looked at. They stay quiet until the pointer comes."
            }
            Story::Menus => {
                "Panels drop down from the bar and float over the page, a step lighter than the bar and with an edge and a shadow to lift them off it."
            }
            Story::Notices => {
                "A band under the bar for a question about the page, or something that should not be missed. One sentence, then the answers, with the expected one last."
            }
            Story::Chips => {
                "A chip labels a thing in a word or two. A meter says how far along something is."
            }
            Story::Settings => {
                "One thing that can be set, in a list of them: what it is called, what it does, and the control that sets it at the end of the row."
            }
            Story::Bar => {
                "The one row above the page: back, forward and home, the tabs with the active one as the address, and the menu. Forty points tall, so that nearly all of the window is the page."
            }
        }
    }

    pub fn show(self, look: Theme, frame: Theme, page: Option<Rgb>) -> Vec<AnyElement> {
        let page = theme::rgba(page.unwrap_or(theme::NIGHT));
        match self {
            Story::Colour => colour(look, frame),
            Story::Type => type_sizes(look, frame),
            Story::Scale => scale(look, frame),
            Story::Icons => icons(look, frame),
            Story::IconButtons => icon_buttons(look, frame),
            Story::Buttons => buttons(look, frame),
            Story::Fields => fields(look, frame),
            Story::Tabs => tabs(look, frame),
            Story::Menus => menus(look, frame, page),
            Story::Notices => notices(look, frame),
            Story::Chips => chips(look, frame),
            Story::Settings => settings(look, frame),
            Story::Bar => bar(look, frame, page),
        }
    }
}

/// One thing shown, with what it is called and when to use it.
fn specimen(
    frame: Theme,
    label: &'static str,
    note: &'static str,
    body: impl IntoElement,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(space::BASE)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(space::TIGHT)
                .child(div().font_weight(FontWeight::MEDIUM).child(label))
                .child(
                    div()
                        .max_w(px(620.0))
                        .text_size(text::SMALL)
                        .text_color(frame.dim)
                        .child(note),
                ),
        )
        .child(body)
        .into_any_element()
}

/// A stretch of bar to show parts on.
fn on_bar(look: Theme, frame: Theme) -> Div {
    on(look.bar, look, frame)
}

/// A stretch of some surface to show parts on.
fn on(surface: Rgba, look: Theme, frame: Theme) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_end()
        .gap(space::APART)
        .p(space::WIDE)
        .rounded(radius::PANEL)
        .border_1()
        .border_color(frame.edge)
        .bg(surface)
        .text_color(look.text)
}

/// A part in one state, with the state's name under it.
fn state(look: Theme, name: &'static str, part: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(space::BASE)
        .child(div().flex().items_center().h(size::CONTROL).child(part))
        .child(
            div()
                .text_size(text::SMALL)
                .text_color(look.dim)
                .child(name),
        )
}

fn hex(colour: Rgba) -> String {
    format!("#{:06x}", theme::hex(colour))
}

fn colour(look: Theme, frame: Theme) -> Vec<AnyElement> {
    let row = |name: &'static str, colour: Rgba, used: &'static str, on: Option<Rgba>| {
        div()
            .flex()
            .items_center()
            .gap(space::PANEL)
            .h(px(44.0))
            .child(
                div()
                    .flex_none()
                    .w(px(56.0))
                    .h(px(32.0))
                    .rounded(radius::CONTROL)
                    .border_1()
                    .border_color(frame.edge)
                    .bg(colour),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(96.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(name),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(76.0))
                    .font_family(text::MONO_FACE)
                    .text_size(text::SMALL)
                    .text_color(frame.dim)
                    .child(hex(colour)),
            )
            .child(div().flex_1().min_w_0().text_color(frame.dim).child(used))
            .child(
                div()
                    .flex_none()
                    .w(px(120.0))
                    .text_size(text::SMALL)
                    .text_color(frame.dim)
                    .child(match on {
                        Some(under) => {
                            format!("{:.1} to 1 on the bar", theme::contrast_of(under, colour))
                        }
                        None => String::new(),
                    }),
            )
    };
    let group = |rows: Vec<Div>| {
        div()
            .flex()
            .flex_col()
            .px(space::WIDE)
            .py(space::BASE)
            .rounded(radius::PANEL)
            .border_1()
            .border_color(frame.edge)
            .children(rows)
    };
    let bar = Some(look.bar);
    vec![
        specimen(
            frame,
            "Surfaces",
            "What things sit on. The bar is the shade of the page; a field and a panel are steps away from it.",
            group(vec![
                row("bar", look.bar, "The bar above the page.", None),
                row(
                    "pill",
                    look.pill,
                    "Fields, and a bar control under the pointer.",
                    None,
                ),
                row(
                    "sheet",
                    look.sheet,
                    "Panels that drop from the bar, and notices.",
                    None,
                ),
                row(
                    "hover",
                    look.hover,
                    "A row under the pointer, inside a panel.",
                    None,
                ),
                row("selection", look.selection, "Selected text.", None),
            ]),
        ),
        specimen(
            frame,
            "Lines",
            "Where one thing ends. Never used for text.",
            group(vec![
                row(
                    "line",
                    look.line,
                    "Under the bar, and rules inside panels.",
                    None,
                ),
                row("edge", look.edge, "Around a field or a panel.", None),
            ]),
        ),
        specimen(
            frame,
            "Ink",
            "Text and icons. The first two are held to 4.5 to 1 on every surface.",
            group(vec![
                row(
                    "text",
                    look.text,
                    "Everything, unless there is a reason.",
                    bar,
                ),
                row(
                    "dim",
                    look.dim,
                    "Text that matters less: the rest of an address, shortcuts.",
                    bar,
                ),
                row(
                    "off",
                    look.off,
                    "What cannot be used just now. Not held to a contrast.",
                    bar,
                ),
            ]),
        ),
        specimen(
            frame,
            "Signals",
            "Each means one thing. Over a strongly coloured page a signal that could not be read gives way to the text colour.",
            group(vec![
                row(
                    "accent",
                    look.accent,
                    "The thing to act on: focus, the main button, a kept bookmark.",
                    bar,
                ),
                row("on_accent", look.on_accent, "Words on the accent.", None),
                row("good", look.good, "A page that came safely.", bar),
                row(
                    "warning",
                    look.warning,
                    "A page that did not, and anything to be careful of.",
                    bar,
                ),
                row(
                    "danger",
                    look.danger,
                    "What went wrong, or cannot be undone.",
                    bar,
                ),
            ]),
        ),
    ]
}

fn type_sizes(look: Theme, frame: Theme) -> Vec<AnyElement> {
    let line = |name: &'static str, size: Pixels, weight: FontWeight, sample: &'static str| {
        div()
            .flex()
            .items_baseline()
            .gap(space::WIDE)
            .child(
                div()
                    .flex_none()
                    .w(px(152.0))
                    .text_size(text::SMALL)
                    .text_color(look.dim)
                    .child(name),
            )
            .child(div().text_size(size).font_weight(weight).child(sample))
    };
    vec![
        specimen(
            frame,
            "Sizes",
            "Twenty for the heading of one of the browser's own pages, fourteen for everything, twelve for notes.",
            on_bar(look, frame)
                .flex_col()
                .items_start()
                .gap(space::WIDE)
                .children([
                    line(
                        "title · 20 semibold",
                        text::TITLE,
                        FontWeight::SEMIBOLD,
                        "History",
                    ),
                    line(
                        "body · 14",
                        text::BODY,
                        FontWeight::NORMAL,
                        "example.org wants to know your location.",
                    ),
                    line("body · 14 medium", text::BODY, FontWeight::MEDIUM, "Allow"),
                    line(
                        "body · 14 semibold",
                        text::BODY,
                        FontWeight::SEMIBOLD,
                        "Connection is secure",
                    ),
                    line(
                        "small · 12",
                        text::SMALL,
                        FontWeight::NORMAL,
                        "Visited 3 minutes ago",
                    ),
                ]),
        ),
        specimen(
            frame,
            "Measured things",
            "A fixed-width face is for what is read character by character: addresses in the tools, code, numbers in columns.",
            on_bar(look, frame)
                .flex_col()
                .items_start()
                .gap(space::BASE)
                .children([
                    div()
                        .font_family(text::MONO_FACE)
                        .text_size(text::SMALL)
                        .child("GET  200  1.2 kB  48 ms  /counter.wasm"),
                    div()
                        .font_family(text::MONO_FACE)
                        .text_size(text::SMALL)
                        .text_color(look.dim)
                        .child("0x00012a40  00 61 73 6d 01 00 00 00"),
                ]),
        ),
        specimen(
            frame,
            "An address",
            "The site is in the text colour and the rest of the address quieter, so the part that says where you are is the part that is read.",
            on_bar(look, frame).child(
                div().flex().child("example.org").child(
                    div()
                        .text_color(look.dim)
                        .child("/guide/getting-started?from=home"),
                ),
            ),
        ),
        specimen(
            frame,
            "Numbers that line up",
            "Numerals of one width wherever numbers sit in a column or change in place, so nothing shifts as they count.",
            on_bar(look, frame).flex_col().items_end().gap(space::TIGHT).children([
                div().font_features(text::numerals()).child("1,111 ms"),
                div().font_features(text::numerals()).child("48 ms"),
                div().font_features(text::numerals()).child("20,907 ms"),
            ]),
        ),
        specimen(
            frame,
            "Lines of a sentence",
            "A line is 1.45 times its size where a sentence wraps, and 1.25 in a control.",
            on_bar(look, frame).child(
                div()
                    .max_w(px(420.0))
                    .line_height(gpui::relative(text::LINE))
                    .child("What you send to this site, and what it sends back, cannot be read or changed on the way. Anyone between you and the site sees only that you are talking to it."),
            ),
        ),
    ]
}

fn scale(look: Theme, frame: Theme) -> Vec<AnyElement> {
    let gap = |name: &'static str, width: Pixels, used: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(space::WIDE)
            .h(size::STEP)
            .child(
                div()
                    .flex_none()
                    .w(px(64.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(name),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(36.0))
                    .text_size(text::SMALL)
                    .text_color(look.dim)
                    .child(format!("{}", f32::from(width))),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(32.0))
                    .child(div().w(width).h(px(12.0)).bg(look.accent)),
            )
            .child(div().text_color(look.dim).child(used))
    };
    let corner = |name: &'static str, round: Pixels, used: &'static str| {
        div()
            .flex()
            .flex_col()
            .gap(space::BASE)
            .w(px(180.0))
            .child(
                div()
                    .w(px(64.0))
                    .h(px(40.0))
                    .rounded(round)
                    .border_1()
                    .border_color(look.edge)
                    .bg(look.pill),
            )
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("{name} · {}", f32::from(round))),
            )
            .child(
                div()
                    .text_size(text::SMALL)
                    .text_color(look.dim)
                    .child(used),
            )
    };
    let height = |name: &'static str, tall: Pixels, used: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(space::WIDE)
            .child(
                div()
                    .flex_none()
                    .w(px(120.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(name),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(36.0))
                    .text_size(text::SMALL)
                    .text_color(look.dim)
                    .child(format!("{}", f32::from(tall))),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(72.0))
                    .h(tall)
                    .rounded(radius::MARK)
                    .bg(look.pill)
                    .border_1()
                    .border_color(look.edge),
            )
            .child(div().text_color(look.dim).child(used))
    };
    vec![
        specimen(
            frame,
            "Space",
            "Tight inside a group, wide between groups.",
            on_bar(look, frame)
                .flex_col()
                .items_start()
                .gap(space::TIGHT)
                .children([
                    gap(
                        "tight",
                        space::TIGHT,
                        "The half step. Controls in a row; a mark and what it belongs to.",
                    ),
                    gap(
                        "base",
                        space::BASE,
                        "The step. The parts inside one control; an icon and its word.",
                    ),
                    gap(
                        "panel",
                        space::PANEL,
                        "The padding of a panel, and the side padding of a field or a row.",
                    ),
                    gap("wide", space::WIDE, "Between things in a panel."),
                    gap("apart", space::APART, "Between groups."),
                    gap(
                        "far",
                        space::FAR,
                        "Around a whole page of the browser's own.",
                    ),
                ]),
        ),
        specimen(
            frame,
            "Corners",
            "Rounder as things get bigger, and never a full pill on a control.",
            on_bar(look, frame).items_start().children([
                corner("mark", radius::MARK, "Marks and the smallest buttons."),
                corner("control", radius::CONTROL, "Buttons, fields, tabs, rows."),
                corner("panel", radius::PANEL, "Panels that float over the page."),
            ]),
        ),
        specimen(
            frame,
            "Heights",
            "The bar is forty; what sits on it is twenty-eight, leaving six above and below.",
            on_bar(look, frame)
                .flex_col()
                .items_start()
                .gap(space::BASE)
                .children([
                    height("bar", size::BAR, "The one row above the page."),
                    height(
                        "control",
                        size::CONTROL,
                        "A control on the bar or in a panel.",
                    ),
                    height("step", size::STEP, "A button that steps a number."),
                    height(
                        "control small",
                        size::CONTROL_SMALL,
                        "A control inside a field.",
                    ),
                    height(
                        "control tiny",
                        size::CONTROL_TINY,
                        "The smallest thing that can be pressed.",
                    ),
                ]),
        ),
        specimen(
            frame,
            "Depth",
            "One shadow, for panels that float over the page: soft, and dropped a little. Nothing on the bar has one.",
            on(look.bar, look, frame).p(space::APART).child(
                design::panel(look)
                    .w(px(200.0))
                    .p(space::PANEL)
                    .child("A panel")
                    .child(
                        div()
                            .text_size(text::SMALL)
                            .text_color(look.dim)
                            .child("sheet, edge and shadow"),
                    ),
            ),
        ),
        specimen(
            frame,
            "Motion",
            "Three lengths and one curve, quick away and slow to settle. A panel opens in 160 ms from the control that opened it; the bar takes a new page's colour in 260; the loading line sweeps in 1400. Nothing else moves, and none of it does when the system asks for less motion.",
            on_bar(look, frame).items_center().children([
                design::Chip::new("panel · 160 ms", look),
                design::Chip::new("colour · 260 ms", look),
                design::Chip::new("sweep · 1400 ms", look),
            ]),
        ),
    ]
}

fn icons(look: Theme, frame: Theme) -> Vec<AnyElement> {
    let tile = |icon: Icon| {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(space::BASE)
            .w(px(88.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(space::PANEL)
                    .h(px(40.0))
                    .child(Glyph::new(icon, look.text))
                    .child(Glyph::new(icon, look.dim).small()),
            )
            .child(
                div()
                    .text_size(text::SMALL)
                    .text_color(look.dim)
                    .child(icon.name()),
            )
    };
    vec![
        specimen(
            frame,
            "All of them",
            "Each at sixteen, as on the bar, and at twelve, as inside a field.",
            on_bar(look, frame)
                .items_start()
                .gap(space::WIDE)
                .children(Icon::ALL.iter().map(|icon| tile(*icon))),
        ),
        specimen(
            frame,
            "In colour",
            "An icon takes a signal's colour only when it is the signal.",
            on_bar(look, frame).items_center().children([
                Glyph::new(Icon::Lock, look.good),
                Glyph::new(Icon::LockOpen, look.warning),
                Glyph::new(Icon::Warning, look.danger),
                Glyph::new(Icon::StarFilled, look.accent),
                Glyph::new(Icon::Close, look.off),
            ]),
        ),
    ]
}

fn icon_buttons(look: Theme, frame: Theme) -> Vec<AnyElement> {
    let states = |fit: Fit, icon: Icon, name: &'static str| {
        let button = move |id: &'static str| {
            IconButton::new((name, id.len()), icon, look)
                .fit(fit)
                .label(name)
        };
        let mut shown = vec![
            state(look, "resting", button("r")),
            state(look, "pointer over", button("ho").hovered(true)),
        ];
        // Only a button that opens something can be shown as open.
        if matches!(fit, Fit::Bar | Fit::Step) {
            shown.push(state(look, "open", button("sel").selected(true)));
        }
        shown.push(state(look, "cannot be used", button("disa").enabled(false)));
        shown
    };
    vec![
        specimen(
            frame,
            "On the bar",
            "Back, forward, home, new tab and the menu. As strong as text, and lit while what it opens is open.",
            on_bar(look, frame).children(states(Fit::Bar, Icon::Back, "bar")),
        ),
        specimen(
            frame,
            "A step",
            "Steps a number up or down inside a panel. It has an edge because it sits in a row of text.",
            on(look.sheet, look, frame).children(states(Fit::Step, Icon::Plus, "step")),
        ),
        specimen(
            frame,
            "In a field",
            "Bookmark, reload and close, at the end of the address. Quiet until the pointer comes.",
            on(look.pill, look, frame)
                .children(states(Fit::Field, Icon::Reload, "field"))
                .child(state(
                    look,
                    "kept",
                    IconButton::new("kept", Icon::StarFilled, look)
                        .fit(Fit::Field)
                        .colour(look.accent),
                )),
        ),
        specimen(
            frame,
            "In a tab",
            "Closes the tab it is in.",
            on_bar(look, frame).children(states(Fit::Tab, Icon::Close, "tab")),
        ),
        specimen(
            frame,
            "What it says when the pointer rests on it",
            "Every icon button has a name, and the keys that do the same if there are any. The name is also what a screen reader says.",
            on(look.bar, look, frame).items_center().children([
                design::Tip::new("Back", look)
                    .keys(design::keys("⌘[", "Alt+Left"))
                    .element(),
                design::Tip::new("Reload this page", look)
                    .keys(design::keys("⌘R", "Ctrl+R"))
                    .element(),
                design::Tip::new("Keep this page", look).element(),
            ]),
        ),
        specimen(
            frame,
            "Where the keyboard is",
            "Tab moves along the bar and Return presses. The ring is the accent, two points thick along the control's own edge, and shows only for the keyboard. Press Tab here to see it.",
            on_bar(look, frame)
                .items_center()
                .gap(space::WIDE)
                .children([
                    div()
                        .size(size::CONTROL)
                        .rounded(radius::ROUND)
                        .flex()
                        .items_center()
                        .justify_center()
                        .border(size::RING)
                        .border_color(look.accent)
                        .child(Glyph::new(Icon::Home, look.text)),
                    div().child(IconButton::new("focus-a", Icon::Back, look).label("Back")),
                    div().child(IconButton::new("focus-b", Icon::Forward, look).label("Forward")),
                ]),
        ),
    ]
}

fn buttons(look: Theme, frame: Theme) -> Vec<AnyElement> {
    let states = |weight: Weight, label: &'static str| {
        let button =
            move |id: &'static str| Button::new((label, id.len()), label, look).weight(weight);
        [
            state(look, "resting", button("r")),
            state(look, "pointer over", button("ho").hovered(true)),
            state(look, "cannot be used", button("dis").enabled(false)),
        ]
    };
    vec![
        specimen(
            frame,
            "Main",
            "The answer the browser expects. One in a group, and it goes last.",
            on(look.sheet, look, frame).children(states(Weight::Main, "Allow")),
        ),
        specimen(
            frame,
            "Plain",
            "Any other answer.",
            on(look.sheet, look, frame).children(states(Weight::Plain, "Block")),
        ),
        specimen(
            frame,
            "Quiet",
            "An action in a row that should not draw the eye until it is wanted.",
            on(look.sheet, look, frame).children(states(Weight::Quiet, "Clear all")),
        ),
        specimen(
            frame,
            "Switched on",
            "A word that turns something on and off. On, it is written in the accent and filled like a field; several can be on at once without competing with the thing to press.",
            on(look.sheet, look, frame).children([
                state(
                    look,
                    "off",
                    Button::new("off", "Preserve log", look).weight(Weight::Quiet),
                ),
                state(
                    look,
                    "on",
                    Button::new("on", "Preserve log", look)
                        .weight(Weight::Quiet)
                        .selected(true),
                ),
                state(
                    look,
                    "on, edged",
                    Button::new("on-plain", "Pick", look)
                        .weight(Weight::Plain)
                        .selected(true),
                ),
            ]),
        ),
        specimen(
            frame,
            "With an icon",
            "Only when the icon says something the word does not.",
            on(look.sheet, look, frame).items_center().children([
                Button::new("save", "Save as HAR", look).icon(Icon::Download),
                Button::new("tools", "Open Chromium's tools", look)
                    .icon(Icon::Tools)
                    .weight(Weight::Quiet),
            ]),
        ),
    ]
}

/// An address as the field shows it.
fn address(look: Theme, site: &'static str, rest: &'static str) -> Div {
    design::address_text(site, rest, look).flex_1()
}

/// The address at rest on the bar: the page's picture and title, then its
/// site more quietly. The address itself shows when the pointer comes.
fn resting(look: Theme, title: &'static str, site: &'static str) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(space::BASE)
        .child(Glyph::new(Icon::Globe, look.dim))
        .child(design::page_name(title, site, look))
}

fn fields(look: Theme, frame: Theme) -> Vec<AnyElement> {
    let ends = |id: &'static str| {
        div()
            .flex()
            .flex_none()
            .gap(space::TIGHT)
            .child(IconButton::new((id, 0usize), Icon::Star, look).fit(Fit::Field))
            .child(IconButton::new((id, 1usize), Icon::Reload, look).fit(Fit::Field))
    };
    let wide = |field: Field| div().w(px(520.0)).child(field);
    let narrow = |field: Field| div().w(Field::ADDRESS_NARROWEST).child(field);
    vec![
        specimen(
            frame,
            "The address, on the bar",
            "Fully rounded, because on the bar it is the tab being looked at and sits in the row of tabs. At rest it says what the page is: picture, title, site. With the pointer over it, or typed into, it is the address and its buttons.",
            on_bar(look, frame).flex_col().items_start().children([
                state(
                    look,
                    "at rest",
                    wide(
                        Field::new("bar-rest", look)
                            .round()
                            .child(TrustMark::new(Trust::Secure, look))
                            .child(resting(look, "Getting started", "example.org")),
                    ),
                ),
                state(
                    look,
                    "pointer over",
                    wide(
                        Field::new("bar-over", look)
                            .round()
                            .child(TrustMark::new(Trust::Secure, look))
                            .child(address(look, "example.org", "/guide/getting-started"))
                            .child(ends("bar-over-ends")),
                    ),
                ),
                state(
                    look,
                    "typed into",
                    wide(
                        Field::new("bar-typing", look)
                            .round()
                            .focused(true)
                            .child(TrustMark::new(Trust::Secure, look))
                            .child(address(look, "example.org", "/guide/getting-started"))
                            .child(ends("bar-typing-ends")),
                    ),
                ),
                state(
                    look,
                    "the least room it takes (320)",
                    narrow(
                        Field::new("bar-narrow", look)
                            .round()
                            .child(TrustMark::new(Trust::Secure, look))
                            .child(resting(look, "Getting started", "example.org")),
                    ),
                ),
            ]),
        ),
        specimen(
            frame,
            "The address, saying how the page came",
            "A lock for a page that came over an encrypted connection. Nothing more needs saying.",
            on_bar(look, frame).child(wide(
                Field::new("secure", look)
                    .round()
                    .child(TrustMark::new(Trust::Secure, look))
                    .child(address(look, "example.org", "/guide/getting-started"))
                    .child(ends("secure-ends")),
            )),
        ),
        specimen(
            frame,
            "Not secure",
            "Said in words as well as with the open lock: it is the one that matters.",
            on_bar(look, frame).child(wide(
                Field::new("clear", look)
                    .round()
                    .child(TrustMark::new(Trust::NotSecure, look))
                    .child(address(look, "old.example.net", "/login"))
                    .child(ends("clear-ends")),
            )),
        ),
        specimen(
            frame,
            "This machine",
            "A page from this machine, or one of the browser's own: nothing to warn of.",
            on_bar(look, frame).child(wide(
                Field::new("local", look)
                    .round()
                    .child(TrustMark::new(Trust::Local, look))
                    .child(address(look, "localhost:8765", "/counter.page"))
                    .child(ends("local-ends")),
            )),
        ),
        specimen(
            frame,
            "Being typed in",
            "The edge takes the accent while typing goes here.",
            on_bar(look, frame).child(wide(
                Field::new("typing", look)
                    .focused(true)
                    .child(div().flex_1().child("exam"))
                    .child(
                        div()
                            .text_size(text::SMALL)
                            .text_color(look.dim)
                            .child("Return to go"),
                    ),
            )),
        ),
        specimen(
            frame,
            "Looking for something",
            "Empty, it says what it is for, in the quiet colour.",
            on(look.sheet, look, frame).child(
                div().w(px(320.0)).child(
                    Field::new("search", look)
                        .child(Glyph::new(Icon::Search, look.dim).small())
                        .child(div().text_color(look.dim).child("Search history")),
                ),
            ),
        ),
        specimen(
            frame,
            "Something is wrong with it",
            "The edge says so, and the reason goes beside it in words.",
            on(look.sheet, look, frame)
                .flex_col()
                .items_start()
                .gap(space::BASE)
                .children([
                    div().w(px(320.0)).child(
                        Field::new("wrong", look)
                            .tone(Tone::Danger)
                            .child(div().flex_1().child("htp:/example")),
                    ),
                    div()
                        .text_size(text::SMALL)
                        .text_color(look.danger)
                        .child("That is not an address. It needs to start with http or https."),
                ]),
        ),
    ]
}

fn close(id: &'static str, look: Theme) -> IconButton {
    IconButton::new(id, Icon::Close, look).fit(Fit::Tab)
}

fn tabs(look: Theme, frame: Theme) -> Vec<AnyElement> {
    vec![
        specimen(
            frame,
            "Sharing the row",
            "On the bar the tabs split the row evenly, in the order they were opened, each at most 240 wide. The one being looked at is the address, which never has less than 320.",
            on_bar(look, frame)
                .flex_nowrap()
                .items_center()
                .gap(space::TIGHT)
                .child(
                    Tab::new("share-1", "Wikipedia", look)
                        .even()
                        .close(close("share-1-x", look)),
                )
                .child(
                    design::address_place().child(
                        Field::new("share-address", look)
                            .round()
                            .child(TrustMark::new(Trust::Secure, look))
                            .child(resting(look, "Getting started", "example.org")),
                    ),
                )
                .child(
                    Tab::new("share-2", "Counter", look)
                        .mark(TabMark::Loading)
                        .even()
                        .close(close("share-2-x", look)),
                )
                .child(
                    Tab::new("share-3", "Inbox", look)
                        .even()
                        .close(close("share-3-x", look)),
                )
                .into_any_element(),
        ),
        specimen(
            frame,
            "At rest",
            "The site's picture and its title, fully rounded and with no fill: a tab blends into the bar until the pointer comes, when it fills and shows a button to close it.",
            on_bar(look, frame).gap(space::TIGHT).children([
                Tab::new("one", "Wikipedia", look).close(close("one-x", look)),
                Tab::new("two", "Counter", look).close(close("two-x", look)),
            ]),
        ),
        specimen(
            frame,
            "States",
            "A dot in the accent while the page is on its way. A long title is cut short rather than pushing the others off.",
            on_bar(look, frame).children([
                state(
                    look,
                    "pointer over",
                    Tab::new("over", "Wikipedia", look)
                        .hovered(true)
                        .close(close("over-x", look)),
                ),
                state(
                    look,
                    "loading",
                    Tab::new("loading", "example.org", look)
                        .mark(TabMark::Loading)
                        .close(close("loading-x", look)),
                ),
                state(
                    look,
                    "long title",
                    Tab::new("long", "A very long title that does not fit in a tab", look)
                        .close(close("long-x", look)),
                ),
            ]),
        ),
        specimen(
            frame,
            "What a tab can say",
            "A speaker while the page makes a sound, crossed out when it has been silenced. A warning in place of the picture when the page has stopped working. A pinned tab is its picture alone, at the start of the strip.",
            on_bar(look, frame).children([
                state(
                    look,
                    "playing",
                    Tab::new("playing", "Radio", look)
                        .sound(Some(design::Sound::Playing))
                        .close(close("playing-x", look)),
                ),
                state(
                    look,
                    "silenced",
                    Tab::new("muted", "Radio", look)
                        .sound(Some(design::Sound::Muted))
                        .close(close("muted-x", look)),
                ),
                state(
                    look,
                    "stopped working",
                    Tab::new("fault", "example.org", look)
                        .mark(TabMark::Fault)
                        .close(close("fault-x", look)),
                ),
                state(
                    look,
                    "pinned",
                    Tab::new("pinned", "Mail", look).pinned(true),
                ),
            ]),
        ),
        specimen(
            frame,
            "Too many to fit",
            "Tabs give way to each other, each down to its picture alone, before the strip has to scroll. The close button shows under the pointer, so a narrow tab keeps its title.",
            on_bar(look, frame).child(
                div().flex().gap(space::TIGHT).w(px(420.0)).children(
                    [
                        "Wikipedia",
                        "Counter",
                        "A long title that will not fit",
                        "Docs",
                        "Mail",
                        "News",
                        "Maps",
                        "Music",
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(at, name)| {
                        Tab::new(("many", at), name, look)
                            .close(IconButton::new(("many-x", at), Icon::Close, look).fit(Fit::Tab))
                    }),
                ),
            ),
        ),
    ]
}

fn menus(look: Theme, frame: Theme, page: Rgba) -> Vec<AnyElement> {
    let fact = |name: &'static str, value: &'static str| {
        div()
            .flex()
            .justify_between()
            .gap(space::WIDE)
            .text_size(text::SMALL)
            .child(div().text_color(look.dim).child(name))
            .child(value)
    };
    vec![
        specimen(
            frame,
            "The menu",
            "Rows with the keys that do the same, in groups divided by a rule. Shown over the page, as it floats.",
            on(page, look, frame).items_start().child(
                panel(look)
                    .w(px(248.0))
                    .py(space::TIGHT)
                    .child(MenuRow::new("new-tab", "New tab", look).keys(design::keys("⌘T", "Ctrl+T")))
                    .child(rule(look).my(space::TIGHT))
                    .child(MenuRow::new("find", "Find in page", look).keys(design::keys("⌘F", "Ctrl+F")).hovered(true))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .mx(space::TIGHT)
                            .px(space::PANEL)
                            .h(size::CONTROL)
                            .child("Zoom")
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::TIGHT)
                                    .child(IconButton::new("out", Icon::Minus, look).fit(Fit::Step))
                                    .child(
                                        div()
                                            .w(px(48.0))
                                            .flex()
                                            .justify_center()
                                            .text_size(text::SMALL)
                                            .child("100%"),
                                    )
                                    .child(IconButton::new("in", Icon::Plus, look).fit(Fit::Step)),
                            ),
                    )
                    .child(rule(look).my(space::TIGHT))
                    .child(MenuRow::new("history", "History", look).keys(design::keys("⌘Y", "Ctrl+H")))
                    .child(MenuRow::new("bookmarks", "Bookmarks", look).keys(design::keys("⌥⌘B", "Ctrl+Shift+O")))
                    .child(MenuRow::new("paste", "Paste and go", look).enabled(false))
                    .child(rule(look).my(space::TIGHT))
                    .child(MenuRow::new("tools", "Developer tools", look).keys(design::keys("⌥⌘I", "Ctrl+Shift+I"))),
            ),
        ),
        specimen(
            frame,
            "One of several",
            "What has more than two choices is a button that names the one chosen and opens a list of them all, the chosen one ticked. It is never a button that goes to the next on each press: nobody can see what the next is, or how many there are.",
            on(page, look, frame).items_start().children([
                Button::new("speed-shut", "Full speed", look)
                    .weight(Weight::Quiet)
                    .chooses()
                    .into_any_element(),
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(space::TIGHT)
                    .child(
                        Button::new("speed-open", "Slow 4G", look)
                            .weight(Weight::Quiet)
                            .selected(true)
                            .chooses(),
                    )
                    .child(
                        panel(look)
                            .w(px(168.0))
                            .py(space::TIGHT)
                            .child(MenuRow::new("full", "Full speed", look).chosen(false))
                            .child(rule(look).my(space::TIGHT))
                            .child(MenuRow::new("fast", "Fast 4G", look).chosen(false))
                            .child(MenuRow::new("slow", "Slow 4G", look).chosen(true))
                            .child(MenuRow::new("3g", "3G", look).chosen(false).hovered(true)),
                    )
                    .into_any_element(),
            ]),
        ),
        specimen(
            frame,
            "What is known of a site",
            "A panel with a heading in the signal's colour, what it means in a sentence, and the facts.",
            on(page, look, frame).items_start().children([
                panel(look)
                    .w(px(320.0))
                    .p(space::PANEL)
                    .gap(space::PANEL)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(look.good)
                            .child("Connection is secure"),
                    )
                    .child(
                        div()
                            .text_size(text::SMALL)
                            .text_color(look.dim)
                            .child("What you send to this site, and what it sends back, cannot be read or changed on the way."),
                    )
                    .child(rule(look))
                    .child(fact("Site", "example.org"))
                    .child(fact("Shown by", "Chromium")),
                panel(look)
                    .w(px(320.0))
                    .p(space::PANEL)
                    .gap(space::PANEL)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(look.warning)
                            .child("Connection is not secure"),
                    )
                    .child(
                        div()
                            .text_size(text::SMALL)
                            .text_color(look.dim)
                            .child("Anyone between you and this site can read and change what is sent. Do not type a password here."),
                    )
                    .child(rule(look))
                    .child(fact("Site", "old.example.net"))
                    .child(fact("Shown by", "Chromium")),
            ]),
        ),
    ]
}

fn notices(look: Theme, frame: Theme) -> Vec<AnyElement> {
    let band = |notice: Notice| {
        div()
            .rounded(radius::PANEL)
            .border_1()
            .border_color(frame.edge)
            .overflow_hidden()
            .child(notice)
    };
    vec![
        specimen(
            frame,
            "A question about the page",
            "Who is asking and for what, then the answers. The expected one is the main button and comes last.",
            band(
                Notice::new("example.org wants to know your location.", look)
                    .answer(Button::new("block", "Block", look))
                    .answer(Button::new("allow", "Allow", look).weight(Weight::Main)),
            ),
        ),
        specimen(
            frame,
            "Something to be careful of",
            "Marked at the start, and still one sentence.",
            band(
                Notice::new("This page is trying to download several files.", look)
                    .tone(Tone::Warning)
                    .answer(Button::new("stop", "Stop them", look))
                    .answer(Button::new("let", "Let it", look).weight(Weight::Main)),
            ),
        ),
        specimen(
            frame,
            "Something went wrong",
            "What happened, and what can be done about it.",
            band(
                Notice::new(
                    "The page's app stopped. What it showed is still here.",
                    look,
                )
                .tone(Tone::Danger)
                .answer(Button::new("again", "Start it again", look).weight(Weight::Main)),
            ),
        ),
        specimen(
            frame,
            "Something went right",
            "Only when the user was waiting to hear.",
            band(Notice::new("Saved to Downloads as network.har.", look).tone(Tone::Good)),
        ),
    ]
}

fn chips(look: Theme, frame: Theme) -> Vec<AnyElement> {
    let meter = |name: &'static str, meter: Meter| {
        div()
            .flex()
            .flex_col()
            .gap(space::BASE)
            .w(px(200.0))
            .child(meter)
            .child(
                div()
                    .text_size(text::SMALL)
                    .text_color(look.dim)
                    .child(name),
            )
    };
    vec![
        specimen(
            frame,
            "Chips",
            "The word in the signal's colour on a wash of it. Plain when it only names a kind.",
            on(look.sheet, look, frame)
                .items_center()
                .gap(space::BASE)
                .children([
                    Chip::new("Document", look),
                    Chip::new("App", look).tone(Tone::Accent),
                    Chip::new("200", look).tone(Tone::Good),
                    Chip::new("Slow", look).tone(Tone::Warning),
                    Chip::new("Failed", look).tone(Tone::Danger),
                ]),
        ),
        specimen(
            frame,
            "Meters",
            "A thin line that fills. A third of it filled, in the middle, when there is no telling how far along.",
            on(look.sheet, look, frame).items_start().children([
                meter("a quarter done", Meter::new(Some(0.25), look)),
                meter("nearly done", Meter::new(Some(0.9), look)),
                meter("no telling", Meter::new(None, look)),
                meter(
                    "close to a limit",
                    Meter::new(Some(0.8), look).tone(Tone::Warning),
                ),
            ]),
        ),
    ]
}

fn settings(look: Theme, frame: Theme) -> Vec<AnyElement> {
    let switch = |id: &'static str, on: bool| {
        Button::new(id, if on { "On" } else { "Off" }, look).selected(on)
    };
    let list = || {
        on(look.bar, look, frame)
            .flex_col()
            .flex_nowrap()
            .items_stretch()
            .gap(space::TIGHT)
            .w(px(560.0))
    };
    vec![
        specimen(
            frame,
            "On or off",
            "What has two states is set by a button that says which it is in, lit while it is on. The name it is written down by comes last, in the fixed-width face.",
            list().children([
                Setting::new("See-through bar", look)
                    .about(
                        "The bar lets what is behind the window show through, tinted by the page.",
                    )
                    .name("see-through-bar")
                    .control(switch("setting-off", false)),
                Setting::new("Remembered answers", look)
                    .about("What a site was allowed is kept, and can be taken back.")
                    .name("remembered-answers")
                    .control(switch("setting-on", true)),
            ]),
        ),
        specimen(
            frame,
            "One of several",
            "More than two choices are chosen from a list: the button names the one chosen. A setting that needs no explaining is its name and its control alone.",
            list().children([
                Setting::new("Search with", look)
                    .about("Who is asked when what is typed in the address is not an address.")
                    .control(Button::new("setting-choose", "DuckDuckGo", look).chooses()),
                Setting::new("Open the last tabs at the start", look)
                    .control(switch("setting-bare", true)),
            ]),
        ),
    ]
}

/// The whole bar, as the browser draws it, over a stretch of page.
/// The bar as the browser draws it: the tabs share the row evenly in the
/// order they were opened, and the one being looked at is the address.
fn whole_bar(
    look: Theme,
    page: Rgba,
    trust: Trust,
    site: &'static str,
    title: &'static str,
    name: &'static str,
) -> Div {
    let label: SharedString = name.into();
    let tab = |at: usize, title: &'static str, mark: TabMark| {
        Tab::new((name, at), title, look)
            .mark(mark)
            .even()
            .close(IconButton::new((name, 20 + at), Icon::Close, look).fit(Fit::Tab))
    };
    div()
        .flex()
        .flex_col()
        .w_full()
        .child(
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
                .child(IconButton::new((name, 0usize), Icon::Back, look))
                .child(IconButton::new((name, 1usize), Icon::Forward, look).enabled(false))
                .child(IconButton::new((name, 2usize), Icon::Home, look))
                .child(div().flex_none().w(space::TIGHT))
                .child(
                    design::tab_row()
                        .child(tab(3, "Wikipedia", TabMark::Blank))
                        .child(
                            design::address_place().child(
                                Field::new((name, 5usize), look)
                                    .round()
                                    .child(TrustMark::new(trust, look))
                                    .child(resting(look, title, site)),
                            ),
                        )
                        .child(tab(9, "Counter", TabMark::Loading))
                        .child(tab(10, "Inbox", TabMark::Blank))
                        .child(IconButton::new((name, 11usize), Icon::Plus, look)),
                )
                .child(IconButton::new((name, 12usize), Icon::Menu, look)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(120.0))
                .bg(page)
                .text_size(text::SMALL)
                .text_color(look.dim)
                .child(label),
        )
}

fn bar(look: Theme, frame: Theme, page: Rgba) -> Vec<AnyElement> {
    let window = |bar: Div| {
        div()
            .rounded(radius::PANEL)
            .border_1()
            .border_color(frame.edge)
            .overflow_hidden()
            .child(bar)
    };
    vec![
        specimen(
            frame,
            "Over the page chosen above",
            "The bar is the system's light or dark, chosen above, tinted by the page under it.",
            window(whole_bar(
                look,
                page,
                Trust::Secure,
                "example.org",
                "Getting started",
                "the page",
            )),
        ),
        specimen(
            frame,
            "Over a white page",
            "The bar keeps to the system's light or dark. A page with no colour of its own gives it no tint.",
            window(whole_bar(
                Theme::tinted(Some((255, 255, 255)), !look.light),
                theme::rgba((255, 255, 255)),
                Trust::NotSecure,
                "old.example.net",
                "Sign in",
                "a white page",
            )),
        ),
        specimen(
            frame,
            "Over a coloured page",
            "The page's colour tints the bar, more the more colour the page has, without taking it out of light or dark.",
            window(whole_bar(
                Theme::tinted(Some((232, 85, 45)), !look.light),
                theme::rgba((232, 85, 45)),
                Trust::Secure,
                "example.org",
                "Sale",
                "a coloured page",
            )),
        ),
        specimen(
            frame,
            "With no page",
            "The system's light or dark with no tint, for a new tab and the browser's own pages.",
            window(whole_bar(
                Theme::of_system(!look.light),
                Theme::of_system(!look.light).bar,
                Trust::Local,
                "localhost:8765",
                "Counter",
                "no page",
            )),
        ),
        specimen(
            frame,
            "The window's buttons",
            "On Windows and Linux the bar ends with them: in an ordinary window, and in one that fills the screen. macOS draws its own at the start of the bar.",
            div()
                .flex()
                .gap(space::APART)
                .child(div().id("window-ordinary").child(design::frame::buttons(
                    false,
                    look,
                    |_, _| {},
                )))
                .child(
                    div()
                        .id("window-filling-the-screen")
                        .child(design::frame::buttons(true, look, |_, _| {})),
                ),
        ),
    ]
}
