//! The colours of the browser's own interface.
//!
//! The interface follows the system's light or dark and takes a tint from
//! the page under it: [`Theme::tinted`]. Every other colour is worked out
//! from the bar's.

use gpui::Rgba;

/// A colour as red, green and blue.
pub type Rgb = (u8, u8, u8);

/// The browser's own dark, used when no page has a colour to give.
pub const NIGHT: Rgb = (11, 13, 17);
/// The browser's own light, for the same when the system is set to light.
pub const DAY: Rgb = (255, 255, 255);

/// The bar in light with no tint: a little greyer than a white page.
const DAY_BAR: Rgb = (242, 242, 242);

const BLACK: Rgb = (0, 0, 0);
const WHITE: Rgb = (255, 255, 255);
const INK: Rgb = (16, 20, 26);
const SNOW: Rgb = (242, 245, 251);

/// The least contrast text may have with what it is on.
pub const TEXT_CONTRAST: f32 = 4.5;
/// The least contrast a mark or a control's edge may have with what it is on.
pub const MARK_CONTRAST: f32 = 3.0;

/// The colours the interface is drawn in, over one page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// Whether the bar is pale, with dark text on it.
    pub light: bool,
    /// The bar: a shade of the page.
    pub bar: Rgba,
    /// The line under the bar, and the rules inside panels.
    pub line: Rgba,
    pub text: Rgba,
    /// Text that matters less.
    pub dim: Rgba,
    /// What cannot be used just now.
    pub off: Rgba,
    /// Fields, and controls on the bar that the pointer is over.
    pub pill: Rgba,
    /// What the pointer is over, inside a panel.
    pub hover: Rgba,
    /// Panels that drop down from the bar.
    pub sheet: Rgba,
    /// The edge of a field or a panel.
    pub edge: Rgba,
    pub selection: Rgba,
    /// The one colour that means "this is the thing to act on".
    pub accent: Rgba,
    /// Text and marks on the accent.
    pub on_accent: Rgba,
    /// The mark of a page that came safely.
    pub good: Rgba,
    pub warning: Rgba,
    /// What went wrong, or cannot be undone.
    pub danger: Rgba,
}

impl Theme {
    /// The colours for an interface over a page whose top is `page`. With
    /// no page colour to go by, it is the browser's own dark.
    pub fn of(page: Option<Rgb>) -> Self {
        let page = page.unwrap_or(NIGHT);
        // A shade of the page, not the page: the bar has to read as the
        // browser's. Pale pages give a slightly greyer bar, black ones a
        // slightly lifted one, and colours a deeper one.
        let bar = match luminance(page) {
            brightness if brightness > 0.8 => mix(page, BLACK, 0.05),
            brightness if brightness < 0.02 => mix(page, WHITE, 0.04),
            _ => mix(page, BLACK, 0.22),
        };
        Self::on(bar)
    }

    /// The colours for an interface in the system's light or dark, tinted
    /// by the page under it. Dark stays dark and light stays light,
    /// whatever the page: the page gives its hue, and more of it the more
    /// colour it has. With no page it is the system's colour alone.
    pub fn tinted(page: Option<Rgb>, dark: bool) -> Self {
        let Some(page) = page else {
            return Self::of_system(dark);
        };
        let (most, least) = (
            page.0.max(page.1).max(page.2),
            page.0.min(page.1).min(page.2),
        );
        let colour = match most {
            0 => 0.0,
            most => f32::from(most - least) / f32::from(most),
        };
        Self::on(match dark {
            true => mix(NIGHT, page, 0.06 + 0.2 * colour),
            false => mix(DAY_BAR, page, 0.03 + 0.15 * colour),
        })
    }

    /// Every colour, worked out from the bar's.
    fn on(bar: Rgb) -> Self {
        // Text is whichever of the two inks reads better on the bar, and it
        // has to read on a field and a panel too. A page of a middling
        // colour gives a bar that neither ink reads on, so the bar is
        // deepened until the pale ink does.
        let surfaces = |bar: Rgb| {
            let dark_first = contrast(bar, SNOW) >= contrast(bar, INK);
            [!dark_first, dark_first].into_iter().find_map(|light| {
                let text = if light { INK } else { SNOW };
                let (pill, sheet) = match light {
                    true => (mix(bar, WHITE, 0.85), mix(bar, WHITE, 0.6)),
                    false => (mix(bar, WHITE, 0.08), mix(bar, WHITE, 0.05)),
                };
                [bar, pill, sheet]
                    .iter()
                    .all(|under| contrast(*under, text) >= TEXT_CONTRAST + 0.5)
                    .then_some((light, text, pill, sheet))
            })
        };
        let mut bar = bar;
        let (light, text, pill, sheet) = loop {
            match surfaces(bar) {
                Some(found) => break found,
                None => bar = mix(bar, BLACK, 0.06),
            }
        };
        // Quiet text is the text thinned towards the bar, but never so far
        // that it stops being readable on the bar, a field or a panel.
        let quiet = |most: f32, least: f32| {
            let mut amount = most;
            while amount > 0.0 {
                let colour = mix(text, bar, amount);
                if [bar, pill, sheet]
                    .iter()
                    .all(|under| contrast(*under, colour) >= least)
                {
                    return colour;
                }
                amount -= 0.02;
            }
            text
        };
        // A signal keeps its hue while it can be told from the bar, the
        // field and the panel. Where it cannot, on a strongly coloured
        // page, it is said in the text colour instead.
        let signal = |on_light: Rgb, on_dark: Rgb| {
            let colour = if light { on_light } else { on_dark };
            match [bar, pill, sheet]
                .iter()
                .all(|under| contrast(*under, colour) >= TEXT_CONTRAST)
            {
                true => colour,
                false => text,
            }
        };
        let accent = signal((29, 79, 216), (122, 167, 255));
        Self {
            light,
            bar: rgba(bar),
            line: rgba(mix(bar, text, 0.09)),
            text: rgba(text),
            dim: rgba(quiet(0.38, TEXT_CONTRAST)),
            off: rgba(mix(text, bar, 0.7)),
            pill: rgba(pill),
            hover: rgba(mix(bar, text, 0.1)),
            sheet: rgba(sheet),
            edge: rgba(mix(bar, text, 0.16)),
            selection: rgba(mix(bar, (74, 144, 217), 0.45)),
            accent: rgba(accent),
            on_accent: rgba(match contrast(accent, INK) > contrast(accent, SNOW) {
                true => INK,
                false => WHITE,
            }),
            good: rgba(signal((11, 107, 95), (127, 227, 207))),
            warning: rgba(signal((138, 90, 0), (240, 180, 90))),
            danger: rgba(signal((176, 32, 24), (255, 150, 140))),
        }
    }

    /// The colours with no page to go by, in the system's light or dark.
    pub fn of_system(dark: bool) -> Self {
        Self::of(Some(if dark { NIGHT } else { DAY }))
    }

    /// The colours for a window that is not the one being used: the same
    /// bar, with what is on it drawn more quietly.
    pub fn resting(mut self) -> Self {
        self.text = self.dim;
        self.dim = blend(self.dim, self.bar, 0.3);
        self.accent = self.dim;
        self.good = self.dim;
        self
    }

    /// The shadow under a panel that floats over the page: soft, and
    /// dropped a little, so the light seems to come from above.
    pub fn shadow(&self) -> Vec<gpui::BoxShadow> {
        let dark = |alpha: f32| gpui::Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.0,
            a: alpha,
        };
        let weight = if self.light { 1.0 } else { 1.8 };
        vec![
            gpui::BoxShadow {
                color: dark(0.10 * weight),
                offset: gpui::point(gpui::px(0.0), gpui::px(8.0)),
                blur_radius: gpui::px(24.0),
                spread_radius: gpui::px(-4.0),
                inset: false,
            },
            gpui::BoxShadow {
                color: dark(0.08 * weight),
                offset: gpui::point(gpui::px(0.0), gpui::px(2.0)),
                blur_radius: gpui::px(8.0),
                spread_radius: gpui::px(0.0),
                inset: false,
            },
        ]
    }

    /// The ring around whatever the keyboard is on.
    pub fn ring(&self) -> Vec<gpui::BoxShadow> {
        vec![gpui::BoxShadow {
            color: self.accent.into(),
            offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
            blur_radius: gpui::px(0.0),
            spread_radius: crate::scale::size::RING,
            inset: false,
        }]
    }

    /// The accent with the pointer over it.
    pub fn accent_hover(&self) -> Rgba {
        blend(self.accent, self.on_accent, 0.12)
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::of(None)
    }
}

/// A colour as GPUI takes it.
pub fn rgba((r, g, b): Rgb) -> Rgba {
    Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: 1.0,
    }
}

/// A colour as red, green and blue, without how see-through it is.
pub fn rgb_of(colour: Rgba) -> Rgb {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    (channel(colour.r), channel(colour.g), channel(colour.b))
}

/// A colour as `0xRRGGBB`.
pub fn hex(colour: Rgba) -> u32 {
    let (r, g, b) = rgb_of(colour);
    u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

/// `from` moved `amount` of the way to `to`.
pub fn blend(from: Rgba, to: Rgba, amount: f32) -> Rgba {
    rgba(mix(rgb_of(from), rgb_of(to), amount))
}

/// How much two colours stand apart, from 1 (the same) to 21 (black on
/// white), as the accessibility guidelines measure it.
pub fn contrast_of(one: Rgba, other: Rgba) -> f32 {
    contrast(rgb_of(one), rgb_of(other))
}

/// How bright a colour looks, from 0 to 1.
pub fn luminance((r, g, b): Rgb) -> f32 {
    let linear = |channel: u8| {
        let channel = f32::from(channel) / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn contrast(one: Rgb, other: Rgb) -> f32 {
    let (one, other) = (luminance(one), luminance(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

/// `from` moved `amount` of the way to `to`.
pub fn mix(from: Rgb, to: Rgb, amount: f32) -> Rgb {
    let channel = |from: u8, to: u8| {
        (f32::from(from) + (f32::from(to) - f32::from(from)) * amount).round() as u8
    };
    (
        channel(from.0, to.0),
        channel(from.1, to.1),
        channel(from.2, to.2),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pages across the whole range: every sixth step of each channel.
    fn pages() -> impl Iterator<Item = Rgb> {
        let steps = || (0..=255u16).step_by(15).map(|value| value as u8);
        steps().flat_map(move |r| steps().flat_map(move |g| steps().map(move |b| (r, g, b))))
    }

    #[test]
    fn a_white_page_gives_a_pale_bar_that_is_not_the_pages_own_white() {
        assert_eq!(hex(Theme::of(Some(WHITE)).bar), 0xf2f2f2);
        assert!(Theme::of(Some(WHITE)).light);
        assert!(!Theme::default().light);
    }

    #[test]
    fn text_can_be_read_wherever_it_is_put_over_any_page() {
        for page in pages() {
            let look = Theme::of(Some(page));
            for (name, under) in [
                ("bar", look.bar),
                ("field", look.pill),
                ("panel", look.sheet),
            ] {
                for (what, colour) in [
                    ("text", look.text),
                    ("quiet text", look.dim),
                    ("accent", look.accent),
                    ("good", look.good),
                    ("warning", look.warning),
                    ("danger", look.danger),
                ] {
                    let stands_out = contrast_of(under, colour);
                    assert!(
                        stands_out >= TEXT_CONTRAST - 0.01,
                        "{what} on the {name} over {page:?}: {stands_out}"
                    );
                }
            }
            assert!(
                contrast_of(look.accent, look.on_accent) >= TEXT_CONTRAST - 0.01,
                "text on the accent over {page:?}"
            );
        }
    }

    #[test]
    fn signals_keep_their_hue_over_plain_pages() {
        for page in [WHITE, NIGHT, BLACK, (250, 248, 242), (30, 34, 39)] {
            let look = Theme::of(Some(page));
            assert_ne!(look.accent, look.text, "{page:?}");
            assert_ne!(look.good, look.text, "{page:?}");
            assert_ne!(look.warning, look.text, "{page:?}");
            assert_ne!(look.danger, look.text, "{page:?}");
        }
    }

    #[test]
    fn a_tinted_bar_keeps_to_the_systems_light_or_dark() {
        for page in [
            (255, 255, 255),
            (0, 0, 0),
            (232, 85, 45),
            (250, 204, 21),
            (128, 128, 128),
        ] {
            let dark = Theme::tinted(Some(page), true);
            let light = Theme::tinted(Some(page), false);
            assert!(!dark.light, "{page:?} gave a pale bar in dark");
            assert!(light.light, "{page:?} gave a deep bar in light");
        }
        // A page with a colour shows in the bar; one without does not.
        let ember = Theme::tinted(Some((232, 85, 45)), true).bar;
        assert!(ember.r > ember.b);
        assert_eq!(Theme::tinted(None, true), Theme::of_system(true));
    }
}
