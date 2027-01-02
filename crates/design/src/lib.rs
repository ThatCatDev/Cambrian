//! The browser's design system.
//!
//! - [`theme`]: the colours, worked out from the page under the bar.
//! - [`scale`]: spacing, corners, heights and type sizes.
//! - [`icon`]: the icons, and where GPUI finds them.
//! - [`frame`]: what the browser draws of a window's own frame.
//! - [`parts`]: buttons, fields, tabs, panels and the rest.
//!
//! `cargo run -p gallery` opens a window that shows all of it, over any
//! page colour.

pub mod frame;
pub mod icon;
pub mod parts;
pub mod scale;
pub mod theme;

pub use icon::{Assets, Glyph, Icon};
pub use parts::{
    Button, Chip, Field, Fit, IconButton, MenuRow, Meter, Notice, Setting, Sound, Tab, TabMark,
    Tip, Tone, Trust, TrustMark, Weight, address_place, address_text, page_name, panel, rule,
    tab_row,
};
pub use scale::{EDGE, motion, radius, size, space, text};
pub use theme::Theme;

/// How a shortcut is shown: `mac` in a Mac's signs, `other` in the names
/// that Windows and Linux print on their keys.
pub const fn keys(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}
