//! The parts the browser's own interface is built from.
//!
//! Each takes the [`Theme`] it is drawn in, so the same part sits on any
//! page's bar. A part that can be pressed is given what to do with
//! `on_click`; one that needs more than a press (dragging, keys, focus) is
//! turned into its element with `element()` and given the rest there.

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, Rgba, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder, relative,
};

use crate::icon::{Glyph, Icon};
use crate::scale::{EDGE, radius, size, space, text};
use crate::theme::Theme;

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// The small label that appears beside a control the pointer rests on: what
/// it does, and the keys that do the same.
pub struct Tip {
    label: SharedString,
    keys: Option<SharedString>,
    theme: Theme,
}

impl Tip {
    pub fn new(label: impl Into<SharedString>, theme: Theme) -> Self {
        Self {
            label: label.into(),
            keys: None,
            theme,
        }
    }

    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into());
        self
    }

    /// The label as it is drawn, for showing it without waiting for the
    /// pointer.
    pub fn element(&self) -> Div {
        let theme = self.theme;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::BASE)
            .h(size::STEP)
            .px(space::BASE)
            .rounded(radius::CONTROL)
            .border(EDGE)
            .border_color(theme.edge)
            .bg(theme.sheet)
            .shadow(theme.shadow())
            .text_size(text::SMALL)
            .text_color(theme.text)
            .child(self.label.clone())
            .when_some(self.keys.clone(), |tip, keys| {
                tip.child(div().text_color(theme.dim).child(keys))
            })
    }
}

impl gpui::Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().pt(space::BASE).child(self.element())
    }
}

/// Makes a part one that the keyboard can reach and a screen reader can
/// name: Tab stops on it, Return or Space presses it, a ring shows where
/// the keyboard is, and resting the pointer on it says what it does.
fn reachable(
    part: Stateful<Div>,
    theme: Theme,
    label: Option<SharedString>,
    keys: Option<SharedString>,
    enabled: bool,
) -> Stateful<Div> {
    part.when(enabled, |part| {
        part.focusable()
            .tab_stop(true)
            .focus_visible(|style| style.border(size::RING).border_color(theme.accent))
            // A press with the pointer leaves the keyboard where it was:
            // a part that goes away once pressed (a menu's row, a prompt's
            // answer) would otherwise take the keyboard away with it.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default();
            })
    })
    .when_some(label, |part, label| {
        let said = label.clone();
        part.role(gpui::Role::Button)
            .aria_label(said)
            .when_some(keys.clone(), |part, keys| part.aria_keyshortcuts(keys))
            .tooltip(move |_, cx| {
                let (label, keys) = (label.clone(), keys.clone());
                gpui::AppContext::new(cx, |_| {
                    let tip = Tip::new(label, theme);
                    match keys {
                        Some(keys) => tip.keys(keys),
                        None => tip,
                    }
                })
                .into()
            })
    })
}

/// What a signal is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Nothing in particular.
    Plain,
    /// The thing to act on.
    Accent,
    Good,
    Warning,
    Danger,
}

impl Tone {
    pub fn colour(self, theme: &Theme) -> Rgba {
        match self {
            Tone::Plain => theme.dim,
            Tone::Accent => theme.accent,
            Tone::Good => theme.good,
            Tone::Warning => theme.warning,
            Tone::Danger => theme.danger,
        }
    }
}

/// How big a button with only an icon is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// On the bar.
    Bar,
    /// In a row of a panel, with an edge: a step up or down.
    Step,
    /// Inside a field.
    Field,
    /// Inside a tab.
    Tab,
}

/// A button that is only an icon.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    name: Option<&'static str>,
    icon: Icon,
    theme: Theme,
    fit: Fit,
    enabled: bool,
    selected: bool,
    hovered: bool,
    colour: Option<Rgba>,
    label: Option<SharedString>,
    keys: Option<SharedString>,
    on_click: Option<OnClick>,
}

impl IconButton {
    pub fn new(id: impl Into<ElementId>, icon: Icon, theme: Theme) -> Self {
        Self {
            id: id.into(),
            name: None,
            icon,
            theme,
            fit: Fit::Bar,
            enabled: true,
            selected: false,
            hovered: false,
            colour: None,
            label: None,
            keys: None,
            on_click: None,
        }
    }

    /// The name tests find it by.
    pub fn named(mut self, name: &'static str) -> Self {
        self.name = Some(name);
        self
    }

    /// What it does, in a word or two. An icon says nothing to a screen
    /// reader and little to someone new, so every icon button has one: it
    /// is what is read out, and what shows when the pointer rests on it.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// The keys that do the same, shown beside the label.
    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into());
        self
    }

    pub fn fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }

    /// One that cannot be pressed just now is drawn fainter and does nothing.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Whether what it opens is open.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Drawn as with the pointer over it. For showing the part off.
    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    /// The icon's colour, when it says something: a kept bookmark's star.
    pub fn colour(mut self, colour: Rgba) -> Self {
        self.colour = Some(colour);
        self
    }

    pub fn on_click(
        mut self,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(on_click));
        self
    }

    pub fn element(self) -> Stateful<Div> {
        let theme = self.theme;
        let on_bar = matches!(self.fit, Fit::Bar);
        let (side, corner, glyph) = match self.fit {
            Fit::Bar => (size::CONTROL, radius::ROUND, size::ICON),
            Fit::Step => (size::STEP, radius::CONTROL, size::ICON_SMALL),
            Fit::Field => (size::CONTROL_SMALL, radius::ROUND, size::ICON_SMALL),
            Fit::Tab => (size::CONTROL_TINY, radius::ROUND, size::ICON_SMALL),
        };
        // On the bar an icon is as strong as text; inside something else
        // it waits quietly until the pointer comes.
        let resting = match (self.enabled, on_bar || self.fit == Fit::Step) {
            (false, _) => theme.off,
            (true, true) => theme.text,
            (true, false) => theme.dim,
        };
        let colour = self.colour.unwrap_or(resting);
        let lit = match self.fit {
            Fit::Bar => theme.pill,
            Fit::Step => theme.hover,
            Fit::Field | Fit::Tab => theme.edge,
        };
        let name = self.name;
        let shown_lit = self.enabled && (self.selected || self.hovered);
        // A small button is drawn small and pressed large: the press is
        // taken by a square around the drawing.
        let room = if side < size::HIT { size::HIT } else { side };
        let drawn = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(side)
            .rounded(corner)
            .when(self.fit == Fit::Step, |button| {
                button.border(EDGE).border_color(theme.edge)
            })
            .when(shown_lit, |button| button.bg(lit))
            .when(self.enabled, |button| {
                button.group_hover("icon-button", |style| style.bg(lit))
            })
            .child(Glyph::new(self.icon, colour).size(glyph));
        let button = div()
            .id(self.id)
            .group("icon-button")
            .when_some(name, |button, name| {
                button.debug_selector(move || name.to_owned())
            })
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(room)
            .rounded(corner)
            .child(drawn)
            .when_some(
                self.on_click.filter(|_| self.enabled),
                |button, on_click| button.on_click(on_click),
            );
        reachable(button, theme, self.label, self.keys, self.enabled)
    }
}

impl RenderOnce for IconButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.element()
    }
}

/// How much a button asks to be pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// The answer the browser expects. At most one in a group.
    Main,
    /// Any other answer.
    Plain,
    /// One that should not draw the eye: a link-like action in a row.
    Quiet,
}

/// A button with words on it.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    name: Option<&'static str>,
    label: SharedString,
    theme: Theme,
    weight: Weight,
    icon: Option<Icon>,
    enabled: bool,
    hovered: bool,
    on_click: Option<OnClick>,
    selected: bool,
    chooses: bool,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, theme: Theme) -> Self {
        Self {
            id: id.into(),
            name: None,
            label: label.into(),
            theme,
            selected: false,
            chooses: false,
            weight: Weight::Plain,
            icon: None,
            enabled: true,
            hovered: false,
            on_click: None,
        }
    }

    pub fn named(mut self, name: &'static str) -> Self {
        self.name = Some(name);
        self
    }

    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }

    /// An icon before the words.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Drawn as with the pointer over it. For showing the part off.
    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub fn on_click(
        mut self,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(on_click));
        self
    }

    /// Whether what it switches is on.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Marks it as opening a list to choose from: its words are what is
    /// chosen now, and a chevron follows them. What has more than two
    /// choices is chosen this way, never by pressing through them.
    pub fn chooses(mut self) -> Self {
        self.chooses = true;
        self
    }

    pub fn element(self) -> Stateful<Div> {
        let theme = self.theme;
        let (fill, lit, ink, edge) = match self.weight {
            Weight::Main => (
                Some(theme.accent),
                theme.accent_hover(),
                theme.on_accent,
                None,
            ),
            Weight::Plain => (Some(theme.pill), theme.hover, theme.text, Some(theme.edge)),
            Weight::Quiet => (None, theme.hover, theme.text, None),
        };
        // One that is switched on is filled like a field and written in the
        // accent: found at a glance, without shouting as the thing to press
        // does, since several may be on at once.
        let (fill, lit, ink, edge) = match self.selected && self.weight != Weight::Main {
            true => (
                Some(theme.pill),
                theme.hover,
                theme.accent,
                Some(theme.edge),
            ),
            false => (fill, lit, ink, edge),
        };
        // One that cannot be pressed keeps its shape and loses its colour.
        let (fill, ink, edge) = match self.enabled {
            true => (fill, ink, edge),
            false => (
                fill.map(|_| theme.hover),
                theme.off,
                edge.map(|_| theme.line),
            ),
        };
        let name = self.name;
        div()
            .id(self.id)
            .when_some(name, |button, name| {
                button.debug_selector(move || name.to_owned())
            })
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(space::BASE)
            .h(size::CONTROL)
            .px(space::PANEL)
            .rounded(radius::CONTROL)
            .border(EDGE)
            .border_color(edge.or(fill).unwrap_or(gpui::transparent_black().into()))
            .when_some(fill, |button, fill| button.bg(fill))
            .when(self.enabled && self.hovered, |button| button.bg(lit))
            .when(self.enabled, |button| button.hover(|style| style.bg(lit)))
            .text_size(text::BODY)
            .when(self.weight == Weight::Main, |button| {
                button.font_weight(FontWeight::MEDIUM)
            })
            .text_color(ink)
            .when_some(self.icon, |button, icon| {
                button.child(Glyph::new(icon, ink).small())
            })
            .child(self.label)
            .when(self.chooses, |button| {
                button.child(Glyph::new(Icon::ChevronDown, ink).small())
            })
            .when_some(
                self.on_click.filter(|_| self.enabled),
                |button, on_click| button.on_click(on_click),
            )
            .when(self.enabled, |button| {
                button
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|style| style.border(size::RING).border_color(theme.accent))
                    // As for every part: a press leaves the keyboard be.
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.prevent_default();
                    })
            })
            .role(gpui::Role::Button)
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.element()
    }
}

/// The box something is typed into, or an address is shown in. What goes
/// inside is the caller's: a mark, the text, small buttons at the end.
#[derive(IntoElement)]
pub struct Field {
    id: ElementId,
    theme: Theme,
    focused: bool,
    round: bool,
    tone: Option<Tone>,
    children: Vec<AnyElement>,
}

impl Field {
    /// The least room the address takes in the row of tabs: enough to read
    /// an address in, and to type one.
    pub const ADDRESS_NARROWEST: Pixels = gpui::px(320.0);

    /// The most it takes: past this an address is no easier to read.
    pub const ADDRESS_WIDEST: Pixels = gpui::px(720.0);

    pub fn new(id: impl Into<ElementId>, theme: Theme) -> Self {
        Self {
            id: id.into(),
            theme,
            focused: false,
            round: false,
            tone: None,
            children: Vec::new(),
        }
    }

    /// Whether typing goes here: its edge takes the accent.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Fully rounded: the address, which is the tab being looked at and
    /// sits in the row of tabs, which are rounded the same.
    pub fn round(mut self) -> Self {
        self.round = true;
        self
    }

    /// An edge that says something about what was typed.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    pub fn element(self) -> Stateful<Div> {
        let theme = self.theme;
        let edge = match (self.tone, self.focused) {
            (Some(tone), _) => tone.colour(&theme),
            (None, true) => theme.accent,
            (None, false) => theme.edge,
        };
        div()
            .id(self.id)
            .flex()
            .items_center()
            .w_full()
            .h(size::CONTROL)
            .px(space::PANEL)
            .gap(space::BASE)
            .when(self.round, |field| field.rounded_full())
            .when(!self.round, |field| field.rounded(radius::CONTROL))
            .bg(theme.pill)
            .border(EDGE)
            .border_color(edge)
            .text_size(text::BODY)
            .text_color(theme.text)
            .overflow_hidden()
            .children(self.children)
    }
}

impl ParentElement for Field {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Field {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.element()
    }
}

/// What a tab shows before its title.
pub enum TabMark {
    /// The page is on its way.
    Loading,
    /// The site's own picture.
    Picture(AnyElement),
    /// The site gave none.
    Blank,
    /// The page stopped working.
    Fault,
}

/// What a tab is doing that can be heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Playing,
    /// It would be playing, and has been silenced.
    Muted,
}

/// A tab that is not the one being looked at. The one being looked at is
/// the address [`Field`].
#[derive(IntoElement)]
pub struct Tab {
    id: ElementId,
    label: SharedString,
    theme: Theme,
    mark: TabMark,
    hovered: bool,
    pinned: bool,
    even: bool,
    sound: Option<Sound>,
    close: Option<AnyElement>,
    on_click: Option<OnClick>,
}

impl Tab {
    /// The narrowest a tab gets: its picture and nothing else.
    pub const NARROWEST: Pixels = gpui::px(40.0);

    /// The widest a tab gets before its title is cut short.
    pub const WIDEST: Pixels = gpui::px(240.0);

    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, theme: Theme) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            theme,
            mark: TabMark::Blank,
            hovered: false,
            pinned: false,
            even: false,
            sound: None,
            close: None,
            on_click: None,
        }
    }

    /// Takes an even share of the row with the tabs beside it, as the
    /// tabs on the bar do. A pinned tab keeps to its picture regardless.
    pub fn even(mut self) -> Self {
        self.even = true;
        self
    }

    pub fn mark(mut self, mark: TabMark) -> Self {
        self.mark = mark;
        self
    }

    /// A pinned tab keeps its place at the start of the strip and shows
    /// only its picture.
    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    /// A speaker after the title while the page makes a sound.
    pub fn sound(mut self, sound: Option<Sound>) -> Self {
        self.sound = sound;
        self
    }

    /// The button that closes it: an [`IconButton`] with [`Fit::Tab`].
    pub fn close(mut self, close: impl IntoElement) -> Self {
        self.close = Some(close.into_any_element());
        self
    }

    /// Drawn as with the pointer over it. For showing the part off.
    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub fn on_click(
        mut self,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(on_click));
        self
    }

    pub fn element(self) -> Stateful<Div> {
        let theme = self.theme;
        let mark = match self.mark {
            TabMark::Loading => div()
                .flex_none()
                .size(space::BASE)
                .mx(space::TIGHT)
                .rounded_full()
                .bg(theme.accent)
                .into_any_element(),
            TabMark::Picture(picture) => picture,
            TabMark::Blank => Glyph::new(Icon::Globe, theme.dim).into_any_element(),
            TabMark::Fault => Glyph::new(Icon::Warning, theme.warning).into_any_element(),
        };
        let pinned = self.pinned;
        let label = self.label.clone();
        div()
            .id(self.id)
            .group("tab")
            .relative()
            .flex()
            .items_center()
            // Tabs give way to each other: each shrinks, down to its
            // picture alone, before any is pushed off the bar.
            .when(pinned, |tab| {
                tab.flex_none().justify_center().w(Self::NARROWEST)
            })
            .when(!pinned, |tab| {
                tab.flex_shrink(1.0)
                    .min_w(Self::NARROWEST)
                    .max_w(Self::WIDEST)
            })
            .when(self.even && !pinned, |tab| tab.flex_1())
            .overflow_hidden()
            .h(size::CONTROL)
            .px(space::PANEL)
            .gap(space::BASE)
            // Fully rounded, like the address it sits beside, and with no
            // fill of its own: it blends into the bar until the pointer comes.
            .rounded_full()
            .text_size(text::BODY)
            .text_color(theme.dim)
            .when(self.hovered, |tab| tab.bg(theme.pill))
            .hover(|style| style.bg(theme.pill))
            .child(div().flex_none().child(mark))
            .when(!pinned, |tab| {
                // Cut off, not ended with dots: in a narrow tab the dots
                // would be all there was.
                tab.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(self.label),
                )
            })
            .when_some(self.sound, |tab, sound| {
                let icon = match sound {
                    Sound::Playing => Icon::Sound,
                    Sound::Muted => Icon::SoundOff,
                };
                tab.child(Glyph::new(icon, theme.dim).small())
            })
            // The close button waits for the pointer and then lies over the
            // end of the title, so it takes no room from a narrow tab.
            .when(!pinned, |tab| {
                tab.children(self.close.map(|close| {
                    div()
                        .absolute()
                        .top(space::TIGHT)
                        .right(space::TIGHT)
                        .rounded(radius::MARK)
                        .bg(theme.pill)
                        .when(!self.hovered, |close| close.opacity(0.0))
                        .group_hover("tab", |style| style.opacity(1.0))
                        .child(close)
                }))
            })
            .aria_label(label)
            .when_some(self.on_click, |tab, on_click| tab.on_click(on_click))
            .focusable()
            .tab_stop(true)
            .focus_visible(|style| style.border(size::RING).border_color(theme.accent))
            .role(gpui::Role::Tab)
    }
}

impl RenderOnce for Tab {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.element()
    }
}

/// How a page came, as the address says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// Over an encrypted connection.
    Secure,
    /// In the clear, from another machine: anyone between could have read
    /// or changed it.
    NotSecure,
    /// From this machine, or not from anywhere.
    Local,
}

/// The mark at the start of the address that says how the page came.
#[derive(IntoElement)]
pub struct TrustMark {
    trust: Trust,
    theme: Theme,
}

impl TrustMark {
    pub fn new(trust: Trust, theme: Theme) -> Self {
        Self { trust, theme }
    }
}

impl RenderOnce for TrustMark {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let theme = self.theme;
        match self.trust {
            Trust::Secure => div()
                .flex()
                .flex_none()
                .child(Glyph::new(Icon::Lock, theme.good)),
            // The one that matters is said in words as well.
            Trust::NotSecure => div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::TIGHT)
                .text_color(theme.warning)
                .child(Glyph::new(Icon::LockOpen, theme.warning))
                .child("Not secure"),
            // This machine, or nothing loaded: nothing to warn of.
            Trust::Local => div()
                .flex()
                .flex_none()
                .child(Glyph::new(Icon::Info, theme.dim)),
        }
    }
}

/// A panel that drops down from the bar and floats over the page: the
/// menu, what is known of a site, suggestions. It comes with its edge and
/// shadow; the caller gives it a width, padding and what is in it.
pub fn panel(theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(radius::PANEL)
        .border(EDGE)
        .border_color(theme.edge)
        .bg(theme.sheet)
        .shadow(theme.shadow())
        .text_size(text::BODY)
        .text_color(theme.text)
}

/// A rule between the groups of a panel.
pub fn rule(theme: Theme) -> Div {
    div().flex_none().h(size::RULE).bg(theme.line)
}

/// One thing a menu offers, with the keys that do the same.
#[derive(IntoElement)]
pub struct MenuRow {
    id: ElementId,
    label: SharedString,
    keys: Option<SharedString>,
    theme: Theme,
    enabled: bool,
    hovered: bool,
    chosen: Option<bool>,
    on_click: Option<OnClick>,
}

impl MenuRow {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, theme: Theme) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            keys: None,
            theme,
            enabled: true,
            hovered: false,
            chosen: None,
            on_click: None,
        }
    }

    /// Makes it one of a list to choose from, and says whether it is the
    /// one chosen: that one has a tick before it, and the others the room
    /// for one, so the words line up.
    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = Some(chosen);
        self
    }

    /// The keys that do the same, shown at the end of the row.
    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into());
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Drawn as with the pointer over it. For showing the part off.
    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub fn on_click(
        mut self,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(on_click));
        self
    }

    pub fn element(self) -> Stateful<Div> {
        let theme = self.theme;
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::APART)
            .mx(space::TIGHT)
            .px(space::PANEL)
            .h(size::CONTROL)
            .rounded(radius::CONTROL)
            .text_size(text::BODY)
            .text_color(if self.enabled { theme.text } else { theme.off })
            .when(self.enabled && self.hovered, |row| row.bg(theme.hover))
            .when(self.enabled, |row| row.hover(|style| style.bg(theme.hover)))
            .child(match self.chosen {
                None => self.label.into_any_element(),
                Some(chosen) => div()
                    .flex()
                    .items_center()
                    .gap(space::BASE)
                    .child(
                        Glyph::new(
                            Icon::Check,
                            match chosen {
                                true => theme.accent,
                                false => gpui::transparent_black().into(),
                            },
                        )
                        .small(),
                    )
                    .child(self.label)
                    .into_any_element(),
            })
            .when_some(self.keys, |row, keys| {
                row.child(
                    div()
                        .text_size(text::SMALL)
                        .text_color(if self.enabled { theme.dim } else { theme.off })
                        .child(keys),
                )
            })
            .when_some(self.on_click.filter(|_| self.enabled), |row, on_click| {
                row.on_click(on_click)
            })
            .when(self.enabled, |row| {
                row.focusable()
                    .tab_stop(true)
                    .focus_visible(|style| style.bg(theme.hover))
            })
            .role(gpui::Role::MenuItem)
    }
}

impl RenderOnce for MenuRow {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.element()
    }
}

/// A band under the bar that asks the user something about the page, or
/// tells them something they should not miss. It says it in a sentence and
/// offers its answers at the end.
#[derive(IntoElement)]
pub struct Notice {
    theme: Theme,
    tone: Tone,
    message: SharedString,
    answers: Vec<AnyElement>,
}

impl Notice {
    pub fn new(message: impl Into<SharedString>, theme: Theme) -> Self {
        Self {
            theme,
            tone: Tone::Plain,
            message: message.into(),
            answers: Vec::new(),
        }
    }

    /// A warning or a fault is marked at the start.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    /// An answer: a [`Button`]. The expected one goes last.
    pub fn answer(mut self, answer: impl IntoElement) -> Self {
        self.answers.push(answer.into_any_element());
        self
    }
}

impl RenderOnce for Notice {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let theme = self.theme;
        let mark = match self.tone {
            Tone::Plain | Tone::Accent => None,
            Tone::Good => Some(Icon::Check),
            Tone::Warning | Tone::Danger => Some(Icon::Warning),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::BASE)
            .px(space::PANEL)
            .py(space::BASE)
            .bg(theme.sheet)
            .border_b(EDGE)
            .border_color(theme.line)
            .text_size(text::BODY)
            .text_color(theme.text)
            .when_some(mark, |notice, mark| {
                notice.child(Glyph::new(mark, self.tone.colour(&theme)))
            })
            .child(div().flex_1().min_w_0().child(self.message))
            .children(self.answers)
    }
}

/// One thing that can be set, in a list of them: what it is called, what it
/// does, and at the end the control that sets it. The control is the
/// caller's: a [`Button`] that is `selected` while it is on, for what has two
/// states, or one that `chooses`, for more.
#[derive(IntoElement)]
pub struct Setting {
    title: SharedString,
    about: Option<SharedString>,
    name: Option<SharedString>,
    theme: Theme,
    control: Option<AnyElement>,
}

impl Setting {
    pub fn new(title: impl Into<SharedString>, theme: Theme) -> Self {
        Self {
            title: title.into(),
            about: None,
            name: None,
            theme,
            control: None,
        }
    }

    /// What it does, in a sentence or two, under what it is called.
    pub fn about(mut self, about: impl Into<SharedString>) -> Self {
        self.about = Some(about.into());
        self
    }

    /// What it is called where it is written down, as in a file or on a
    /// command line. Shown last, in the fixed-width face.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The control that sets it, at the end of the row.
    pub fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }
}

impl RenderOnce for Setting {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let theme = self.theme;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PANEL)
            .px(space::PANEL)
            .py(space::BASE)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(space::TIGHT)
                    .child(
                        div()
                            .text_size(text::BODY)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(self.title),
                    )
                    .when_some(self.about, |words, about| {
                        words.child(
                            div()
                                .text_size(text::SMALL)
                                .line_height(relative(text::LINE))
                                .text_color(theme.dim)
                                .child(about),
                        )
                    })
                    .when_some(self.name, |words, name| {
                        words.child(
                            div()
                                .text_size(text::SMALL)
                                .font_family(text::MONO_FACE)
                                .text_color(theme.dim)
                                .child(name),
                        )
                    }),
            )
            .children(self.control)
    }
}

/// A word or two that labels something: what kind of page this is, how a
/// request went.
#[derive(IntoElement)]
pub struct Chip {
    label: SharedString,
    theme: Theme,
    tone: Tone,
}

impl Chip {
    pub fn new(label: impl Into<SharedString>, theme: Theme) -> Self {
        Self {
            label: label.into(),
            theme,
            tone: Tone::Plain,
        }
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let theme = self.theme;
        let colour = match self.tone {
            Tone::Plain => theme.text,
            tone => tone.colour(&theme),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(size::CONTROL_SMALL)
            .px(space::BASE)
            .rounded(radius::CONTROL)
            // A wash of its own colour, so the word stays the darkest thing.
            .bg(crate::theme::blend(theme.sheet, colour, 0.12))
            .text_size(text::SMALL)
            .font_weight(FontWeight::MEDIUM)
            .text_color(colour)
            .child(self.label)
    }
}

/// How far along something is, from 0 to 1, or that it is under way with
/// no telling how far.
#[derive(IntoElement)]
pub struct Meter {
    theme: Theme,
    done: Option<f32>,
    tone: Tone,
}

impl Meter {
    pub fn new(done: Option<f32>, theme: Theme) -> Self {
        Self {
            theme,
            done,
            tone: Tone::Accent,
        }
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

impl RenderOnce for Meter {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let theme = self.theme;
        let colour = self.tone.colour(&theme);
        // With no telling how far, a third of the track is filled.
        let (start, width) = match self.done {
            Some(done) => (0.0, done.clamp(0.0, 1.0)),
            None => (1.0 / 3.0, 1.0 / 3.0),
        };
        div()
            .relative()
            .w_full()
            .h(space::TIGHT)
            .rounded_full()
            .bg(theme.edge)
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(start))
                    .w(relative(width))
                    .rounded_full()
                    .bg(colour),
            )
    }
}

/// What the address says at rest: the page's title, then its site more
/// quietly. The site is never the part that is cut short.
pub fn page_name(
    title: impl Into<SharedString>,
    site: impl Into<SharedString>,
    theme: Theme,
) -> Div {
    div()
        .flex()
        .min_w_0()
        .gap(space::BASE)
        .overflow_hidden()
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(title.into()),
        )
        .child(div().flex_none().text_color(theme.dim).child(site.into()))
}

/// The address written out: the site, which is what matters, then the
/// rest of it more quietly and cut short if there is no room.
pub fn address_text(
    site: impl Into<SharedString>,
    rest: impl Into<SharedString>,
    theme: Theme,
) -> Div {
    div()
        .flex()
        .min_w_0()
        .overflow_hidden()
        .child(
            div()
                .flex_none()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(site.into()),
        )
        .child(div().truncate().text_color(theme.dim).child(rest.into()))
}

/// The row the tabs share on the bar, in the order they were opened.
pub fn tab_row() -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(space::TIGHT)
}

/// The address's place in the row of tabs: a share like any tab's, but
/// never less than an address needs.
pub fn address_place() -> Div {
    div()
        .flex_1()
        .flex_basis(Field::ADDRESS_NARROWEST)
        .min_w(Field::ADDRESS_NARROWEST)
        .max_w(Field::ADDRESS_WIDEST)
}
