//! What every pane of the developer tools draws the same way: its type,
//! its headings, its toolbars, the fields that are typed into and the
//! small marks, all in the colours and sizes of the design system.
//!
//! The tools are the browser's own, so they follow the system's light or
//! dark and not the page they are looking at: a page's colour says
//! nothing about the tools, and a tool that changed colour with every
//! page would be harder to read.

use design::{Field, Fit, Icon, IconButton, Meter, Theme, Tone, radius, size, space, text};
use gpui::{
    Div, ElementId, FocusHandle, FontWeight, Rgba, SharedString, Stateful, Window,
    WindowAppearance, div, prelude::*, px,
};

/// The tools' colours: the system's light or dark.
pub(crate) fn theme_of(window: &Window) -> Theme {
    let dark = matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    Theme::of_system(dark)
}

/// The fixed-width face, for what is read character by character: code,
/// addresses, bytes and what an app printed.
pub(crate) fn mono<E: Styled>(element: E) -> E {
    element.font_family(text::MONO_FACE)
}

/// A faint wash of a signal's colour, to lie behind a line that is about it.
pub(crate) fn wash(theme: &Theme, colour: Rgba) -> Rgba {
    design::theme::blend(theme.bar, colour, 0.12)
}

/// The name of a group of lines in a pane.
pub(crate) fn heading(text: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .pt(space::BASE)
        .pb(space::TIGHT)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(text.into())
}

/// The name of a smaller group, under a node's details.
pub(crate) fn subheading(text: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .pt(space::BASE)
        .text_color(theme.dim)
        .child(text.into())
}

/// Words that explain, and matter less than what they are about.
pub(crate) fn faint(text: impl Into<SharedString>, theme: Theme) -> Div {
    div().text_color(theme.dim).child(text.into())
}

/// The row of controls along the top of a pane.
pub(crate) fn toolbar(theme: Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::TIGHT)
        .px(space::BASE)
        .py(space::TIGHT)
        .bg(theme.sheet)
        .border_b(design::EDGE)
        .border_color(theme.line)
}

/// A short upright rule between two groups of controls in a toolbar.
pub(crate) fn divider(theme: Theme) -> Div {
    div()
        .w(size::RULE)
        .h(space::PANEL)
        .mx(space::TIGHT)
        .flex_none()
        .bg(theme.line)
}

/// A button as small as the tools' rows are: the design system's button
/// at the height of a step and with the small type, since a toolbar here
/// holds many more of them than the browser's bar does.
pub(crate) fn compact(button: Stateful<Div>) -> Stateful<Div> {
    button
        .h(size::STEP)
        .px(space::BASE)
        .text_size(text::SMALL)
        .whitespace_nowrap()
}

/// A field that is typed into, with words in it while it is empty. It is
/// as wide as the room it is given unless told otherwise.
pub(crate) fn field(
    id: impl Into<ElementId>,
    typed: &str,
    hint: &'static str,
    focus: &FocusHandle,
    window: &Window,
    theme: Theme,
) -> Stateful<Div> {
    let focused = focus.is_focused(window);
    Field::new(id, theme)
        .focused(focused)
        .element()
        .track_focus(focus)
        .flex_1()
        .min_w_0()
        .h(size::STEP)
        .px(space::BASE)
        // What is typed and the caret after it are one run.
        .gap(px(0.0))
        .text_size(text::SMALL)
        .whitespace_nowrap()
        .when(typed.is_empty() && !focused, |field| {
            field.child(div().text_color(theme.dim).child(hint))
        })
        .when(!typed.is_empty() || focused, |field| {
            // What was typed is read letter by letter.
            field.child(mono(div()).child(SharedString::from(typed.to_owned())))
        })
        .when(focused, |field| {
            field.child(div().w(px(1.0)).h(text::BODY).flex_none().bg(theme.text))
        })
}

/// A small cross that takes away the thing it sits beside.
pub(crate) fn remove_button(id: impl Into<ElementId>, theme: Theme) -> IconButton {
    IconButton::new(id, Icon::Close, theme)
        .fit(Fit::Tab)
        .label("Remove")
}

/// A word or two of code with a cross after it: a breakpoint, a rule.
pub(crate) fn token(theme: Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(space::TIGHT)
        .pl(space::BASE)
        .rounded(radius::CONTROL)
        .bg(theme.pill)
        .border(design::EDGE)
        .border_color(theme.edge)
}

/// How much of something is used, as a line of a fixed width that fills.
pub(crate) fn meter(part: f32, tone: Tone, width: f32, theme: Theme) -> Div {
    div()
        .w(px(width))
        .flex_none()
        .child(Meter::new(Some(part), theme).tone(tone))
}
