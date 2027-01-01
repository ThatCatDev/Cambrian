//! The icons, drawn on a sixteen-point square with one weight of line.
//!
//! They are files in `icons/`, built into the program. For GPUI to find
//! them the application is started with [`Assets`]:
//! `application().with_assets(design::Assets)`.

use std::borrow::Cow;

use gpui::{
    App, AssetSource, IntoElement, Pixels, RenderOnce, Rgba, SharedString, Styled, Window, svg,
};

use crate::scale::size;

macro_rules! icons {
    ($($name:ident => $file:literal,)*) => {
        /// One of the browser's icons.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Icon {
            $($name,)*
        }

        impl Icon {
            /// Every icon, in the order they are listed.
            pub const ALL: &[Icon] = &[$(Icon::$name,)*];

            /// The path GPUI asks [`Assets`] for.
            pub fn path(self) -> &'static str {
                match self {
                    $(Icon::$name => concat!("icons/", $file, ".svg"),)*
                }
            }

            /// The icon's name, as its file is called.
            pub fn name(self) -> &'static str {
                match self {
                    $(Icon::$name => $file,)*
                }
            }

            fn bytes(self) -> &'static [u8] {
                match self {
                    $(Icon::$name => include_bytes!(concat!("../icons/", $file, ".svg")),)*
                }
            }
        }
    };
}

icons! {
    Back => "back",
    Forward => "forward",
    Home => "home",
    Reload => "reload",
    Close => "close",
    Plus => "plus",
    Minus => "minus",
    Maximise => "maximise",
    Restore => "restore",
    Menu => "menu",
    Star => "star",
    StarFilled => "star-filled",
    Lock => "lock",
    LockOpen => "lock-open",
    Info => "info",
    Warning => "warning",
    Check => "check",
    Search => "search",
    Download => "download",
    ChevronDown => "chevron-down",
    ChevronRight => "chevron-right",
    Tools => "tools",
    Sound => "sound",
    SoundOff => "sound-off",
    Pin => "pin",
    Globe => "globe",
}

/// Where GPUI finds the icons.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(Icon::ALL
            .iter()
            .find(|icon| icon.path() == path)
            .map(|icon| Cow::Borrowed(icon.bytes())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Icon::ALL
            .iter()
            .map(|icon| icon.path())
            .filter(|icon| icon.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}

/// An icon in a colour, at one of the two sizes unless told otherwise.
#[derive(IntoElement)]
pub struct Glyph {
    icon: Icon,
    colour: Rgba,
    size: Pixels,
}

impl Glyph {
    pub fn new(icon: Icon, colour: Rgba) -> Self {
        Self {
            icon,
            colour,
            size: size::ICON,
        }
    }

    /// For inside a field or beside small text.
    pub fn small(mut self) -> Self {
        self.size = size::ICON_SMALL;
        self
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for Glyph {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        svg()
            .path(self.icon.path())
            .flex_none()
            .size(self.size)
            .text_color(self.colour)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_found_and_is_a_drawing() {
        for icon in Icon::ALL {
            let bytes = Assets.load(icon.path()).unwrap().unwrap_or_default();
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.starts_with("<svg"), "{}", icon.name());
            assert!(text.contains("viewBox=\"0 0 16 16\""), "{}", icon.name());
        }
        assert!(Assets.load("icons/nothing.svg").unwrap().is_none());
        assert_eq!(Assets.list("icons/").unwrap().len(), Icon::ALL.len());
    }
}
