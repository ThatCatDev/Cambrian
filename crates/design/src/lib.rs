//! The browser's design system.
//!
//! - [`theme`]: the colours, worked out from the page under the bar.
//! - [`scale`]: spacing, corners, heights and type sizes.
//! - [`icon`]: the icons, and where GPUI finds them.
//! - [`parts`]: buttons, fields, tabs, panels and the rest.
//!
//! `cargo run -p gallery` opens a window that shows all of it, over any
//! page colour.

pub mod icon;
pub mod parts;
pub mod scale;
pub mod theme;

pub use icon::{Assets, Glyph, Icon};
pub use parts::{
    Button, Chip, Field, Fit, IconButton, MenuRow, Meter, Notice, Sound, Tab, TabMark, Tip, Tone,
    Trust, TrustMark, Weight, address_place, address_text, page_name, panel, rule, tab_row,
};
pub use scale::{EDGE, motion, radius, size, space, text};
pub use theme::Theme;
