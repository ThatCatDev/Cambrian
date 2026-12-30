//! The sizes everything is built from. A part takes its spacing, corners
//! and heights from here and from nowhere else.

use gpui::{Pixels, px};

/// Gaps and padding. Everything is a multiple of eight, with the half
/// step of four allowed: 4, 8, 12, 16, 24, 32.
pub mod space {
    use super::{Pixels, px};

    /// The half step: between controls that sit in a row, and between a
    /// mark and the thing it belongs to.
    pub const TIGHT: Pixels = px(4.0);
    /// The step: between the parts inside one control.
    pub const BASE: Pixels = px(8.0);
    /// The inner side padding of a field or a row, and the padding of a
    /// panel.
    pub const PANEL: Pixels = px(12.0);
    pub const WIDE: Pixels = px(16.0);
    /// Between groups that have nothing to do with each other.
    pub const APART: Pixels = px(24.0);
    /// Around a whole page of the browser's own.
    pub const FAR: Pixels = px(32.0);
}

/// How round corners are, on the same grid.
pub mod radius {
    use super::{Pixels, px};

    /// Marks and the smallest buttons.
    pub const MARK: Pixels = px(4.0);
    /// Controls: buttons, fields, tabs, rows.
    pub const CONTROL: Pixels = px(8.0);
    /// Panels that float over the page.
    pub const PANEL: Pixels = px(12.0);
    /// Fully round: what is on the bar's row, where the tabs and the
    /// address are pills. A circle on a square button.
    pub const ROUND: Pixels = px(9999.0);
}

/// Heights and widths with a meaning.
pub mod size {
    use super::{Pixels, px};

    /// The one bar above the page.
    pub const BAR: Pixels = px(40.0);
    /// A control on the bar or in a panel.
    pub const CONTROL: Pixels = px(32.0);
    /// A button that steps a number up or down.
    pub const STEP: Pixels = px(24.0);
    /// A control inside a field or a row.
    pub const CONTROL_SMALL: Pixels = px(20.0);
    /// The smallest a button is drawn.
    pub const CONTROL_TINY: Pixels = px(16.0);
    /// The least room a button takes a press in, however small it is drawn.
    pub const HIT: Pixels = px(24.0);
    /// How thick the focus ring is. Lines (this, a rule, an edge) are not
    /// on the grid: they are as thin as they can be and still be seen.
    pub const RING: Pixels = px(2.0);
    pub const ICON: Pixels = px(16.0);
    pub const ICON_SMALL: Pixels = px(12.0);
    /// A rule between groups.
    pub const RULE: Pixels = px(1.0);
}

/// Sizes of type. The face is the system's own: the bar should look like it
/// belongs to the machine it runs on.
pub mod text {
    use super::{Pixels, px};

    /// The heading of a whole page of the browser's own.
    pub const TITLE: Pixels = px(20.0);
    /// Everything, unless there is a reason.
    pub const BODY: Pixels = px(14.0);
    /// Shortcuts, counts and second lines.
    pub const SMALL: Pixels = px(12.0);
    /// Addresses, code and measurements: a fixed-width face the system has.
    #[cfg(target_os = "macos")]
    pub const MONO_FACE: &str = "Menlo";
    #[cfg(target_os = "windows")]
    pub const MONO_FACE: &str = "Consolas";
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub const MONO_FACE: &str = "DejaVu Sans Mono";

    /// The height of a line as a multiple of its size: one line in a
    /// control, and lines of a sentence that wraps.
    pub const LINE_TIGHT: f32 = 1.25;
    pub const LINE: f32 = 1.45;

    /// Numerals that are all one width, for numbers in columns and numbers
    /// that change in place.
    pub fn numerals() -> gpui::FontFeatures {
        gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".to_owned(), 1)]))
    }
}

/// The line under the bar and the edge of a field are this thick.
pub const EDGE: Pixels = px(1.0);

/// How long things take to change, and how. Motion says that something
/// answered or where something came from; nothing moves for its own sake,
/// and GPUI stills all of it when the system asks for less motion.
pub mod motion {
    use std::time::Duration;

    use gpui::Animation;

    /// A panel opening from the control that opened it.
    pub const PANEL: Duration = Duration::from_millis(160);
    /// The bar taking a new page's colour.
    pub const COLOUR: Duration = Duration::from_millis(260);
    /// One sweep of the loading line.
    pub const SWEEP: Duration = Duration::from_millis(1400);

    /// Quick away and slow to settle.
    pub fn ease(delta: f32) -> f32 {
        1.0 - (1.0 - delta).powi(5)
    }

    /// A panel coming into view: it fades in as it opens. `id` is the
    /// panel's own, so that it plays once each time the panel is opened.
    pub fn arriving<E>(id: impl Into<gpui::ElementId>, panel: E) -> gpui::AnimationElement<E>
    where
        E: gpui::IntoElement + gpui::Styled + 'static,
    {
        use gpui::AnimationExt as _;
        panel.with_animation(id, once(PANEL), |panel, along| panel.opacity(along))
    }

    /// Something that happens once.
    pub fn once(duration: Duration) -> Animation {
        Animation::new(duration).with_easing(ease)
    }
}
