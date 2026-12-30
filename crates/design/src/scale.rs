//! The sizes everything is built from. A part takes its spacing, corners
//! and heights from here and from nowhere else.

use gpui::{Pixels, px};

/// Gaps and padding, on a four-point grid with two half steps.
pub mod space {
    use super::{Pixels, px};

    /// Between a mark and the thing it belongs to.
    pub const HAIR: Pixels = px(2.0);
    /// Between controls that sit in a row.
    pub const TIGHT: Pixels = px(4.0);
    pub const SNUG: Pixels = px(6.0);
    /// Between the parts inside one control.
    pub const BASE: Pixels = px(8.0);
    /// The inner side padding of a field or a row.
    pub const ROOMY: Pixels = px(10.0);
    /// The padding of a panel.
    pub const PANEL: Pixels = px(12.0);
    pub const WIDE: Pixels = px(16.0);
    /// Between groups that have nothing to do with each other.
    pub const APART: Pixels = px(24.0);
}

/// How round corners are.
pub mod radius {
    use super::{Pixels, px};

    /// Marks and the smallest buttons.
    pub const MARK: Pixels = px(2.0);
    /// Controls: buttons, fields, tabs, rows.
    pub const CONTROL: Pixels = px(6.0);
    /// Panels that float over the page.
    pub const PANEL: Pixels = px(8.0);
}

/// Heights and widths with a meaning.
pub mod size {
    use super::{Pixels, px};

    /// The one bar above the page.
    pub const BAR: Pixels = px(40.0);
    /// A control on the bar or in a panel.
    pub const CONTROL: Pixels = px(28.0);
    /// A button that steps a number up or down.
    pub const STEP: Pixels = px(24.0);
    /// A control inside a field or a row.
    pub const CONTROL_SMALL: Pixels = px(20.0);
    /// The smallest thing that can be pressed.
    pub const CONTROL_TINY: Pixels = px(16.0);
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
    /// Addresses, code and measurements.
    pub const MONO_FACE: &str = "Menlo";
}

/// The line under the bar and the edge of a field are this thick.
pub const EDGE: Pixels = px(1.0);
