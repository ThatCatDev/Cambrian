//! What the browser draws of a window's own frame, because its tabs sit
//! where the title bar would be.
//!
//! macOS draws the window's buttons itself, over the start of the bar. On
//! Windows and on most Linux desktops the browser draws them at the end.
//! Some Linux desktops keep a title bar of their own above the browser's
//! bar, and then there is nothing to draw.

use gpui::{
    AnyElement, App, CursorStyle, Decorations, Div, InteractiveElement as _, IntoElement as _,
    MouseButton, ParentElement as _, Pixels, ResizeEdge, Styled as _, TitlebarOptions, Window,
    WindowControlArea, WindowDecorations, WindowOptions, div, prelude::FluentBuilder as _, px,
};

use crate::{Icon, IconButton, Theme, size, space, text};

/// The same options, for a window whose first row is the browser's own.
pub fn without_title_bar(options: WindowOptions) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            appears_transparent: true,
            // Twenty from the edge: nearer than about sixteen and macOS
            // clips its buttons, so that they are no longer round.
            traffic_light_position: Some(gpui::point(px(20.0), px(13.0))),
            title: options.titlebar.and_then(|titlebar| titlebar.title),
        }),
        // Linux alone asks this of a program; the others take no notice.
        window_decorations: Some(WindowDecorations::Client),
        ..options
    }
}

/// Whether the browser draws the window's buttons.
fn is_drawn_here(window: &Window) -> bool {
    cfg!(windows) || matches!(window.window_decorations(), Decorations::Client { .. })
}

/// The room a window's first row leaves at its start, which on macOS holds
/// the window's buttons.
pub fn start(window: &Window) -> Pixels {
    match cfg!(target_os = "macos") && !window.is_fullscreen() {
        true => px(96.0),
        false => space::BASE,
    }
}

/// Makes a row move the window when it is dragged, as a title bar does.
/// Whatever in the row is to be pressed itself must block the mouse
/// (`block_mouse_except_scroll`).
pub fn moves_window(row: Div, window: &Window) -> Div {
    if !is_drawn_here(window) {
        return row;
    }
    if cfg!(windows) {
        // Windows moves the window itself when it is told where the row is.
        return row.window_control_area(WindowControlArea::Drag);
    }
    row.on_mouse_down(MouseButton::Left, |event, window, _| {
        match event.click_count {
            2 => window.zoom_window(),
            _ => window.start_window_move(),
        }
    })
    .on_mouse_down(MouseButton::Right, |event, window, _| {
        window.show_window_menu(event.position);
    })
}

/// The window's buttons, for the end of its first row, where the browser
/// draws them. `close` is what the last one does.
pub fn window_buttons(
    window: &Window,
    theme: Theme,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Option<Div> {
    is_drawn_here(window).then(|| buttons(window.is_maximized(), theme, close))
}

/// The buttons whether or not this system needs them. For showing them off.
pub fn buttons(
    maximised: bool,
    theme: Theme,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    type Act = Box<dyn Fn(&mut Window, &mut App)>;
    let button = |id: &'static str, icon, label: &'static str, area, act: Act| {
        let button = IconButton::new(id, icon, theme).named(id).label(label);
        div()
            .flex_none()
            // Windows presses these buttons itself when it is told where
            // they are, and shows its own choice of layouts over the middle
            // one.
            .when(cfg!(windows), |place| place.window_control_area(area))
            .child(match cfg!(windows) {
                true => button,
                false => button.on_click(move |_, window, cx| act(window, cx)),
            })
    };
    let (icon, label) = match maximised {
        true => (Icon::Restore, "Restore the window"),
        false => (Icon::Maximise, "Maximise the window"),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::TIGHT)
        .block_mouse_except_scroll()
        .child(button(
            "window-minimise",
            Icon::Minus,
            "Minimise the window",
            WindowControlArea::Min,
            Box::new(|window, _| window.minimize_window()),
        ))
        .child(button(
            "window-maximise",
            icon,
            label,
            WindowControlArea::Max,
            Box::new(|window, _| window.zoom_window()),
        ))
        .child(button(
            "window-close",
            Icon::Close,
            "Close the window",
            WindowControlArea::Close,
            Box::new(close),
        ))
}

/// A title bar, for a window with no row of the browser's own in its place.
/// `None` where the system draws one.
pub fn title_bar(
    title: &'static str,
    window: &Window,
    theme: Theme,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Option<Div> {
    // Windows gives such a window a title bar of its own.
    if cfg!(windows) {
        return None;
    }
    let buttons = window_buttons(window, theme, close)?;
    let bar = div()
        .flex()
        .flex_none()
        .items_center()
        .h(size::BAR)
        .pl(space::WIDE)
        .pr(space::BASE)
        .bg(theme.bar)
        .border_b_1()
        .border_color(theme.line)
        .text_size(text::BODY)
        .text_color(theme.text)
        .child(div().flex_1().child(title))
        .child(buttons);
    Some(moves_window(bar, window))
}

/// The edges of a window that the browser draws the frame of: dragging one
/// resizes the window. They go over everything else in the window.
pub fn edges(window: &Window) -> Vec<AnyElement> {
    const SIDE: Pixels = px(5.0);
    const CORNER: Pixels = px(10.0);
    let Decorations::Client { tiling } = window.window_decorations() else {
        return Vec::new();
    };
    if window.is_maximized() || window.is_fullscreen() {
        return Vec::new();
    }
    use ResizeEdge as Edge;
    let (top, bottom, left, right) = (!tiling.top, !tiling.bottom, !tiling.left, !tiling.right);
    let (upright, across) = (CursorStyle::ResizeUpDown, CursorStyle::ResizeLeftRight);
    let (falling, rising) = (
        CursorStyle::ResizeUpLeftDownRight,
        CursorStyle::ResizeUpRightDownLeft,
    );
    let side = || div().absolute();
    // An edge that is against the side of the screen stays where it is. The
    // corners come last, over the ends of the sides.
    [
        (
            top,
            Edge::Top,
            upright,
            side().top_0().left_0().right_0().h(SIDE),
        ),
        (
            bottom,
            Edge::Bottom,
            upright,
            side().bottom_0().left_0().right_0().h(SIDE),
        ),
        (
            left,
            Edge::Left,
            across,
            side().left_0().top_0().bottom_0().w(SIDE),
        ),
        (
            right,
            Edge::Right,
            across,
            side().right_0().top_0().bottom_0().w(SIDE),
        ),
        (
            top && left,
            Edge::TopLeft,
            falling,
            side().top_0().left_0().size(CORNER),
        ),
        (
            top && right,
            Edge::TopRight,
            rising,
            side().top_0().right_0().size(CORNER),
        ),
        (
            bottom && left,
            Edge::BottomLeft,
            rising,
            side().bottom_0().left_0().size(CORNER),
        ),
        (
            bottom && right,
            Edge::BottomRight,
            falling,
            side().bottom_0().right_0().size(CORNER),
        ),
    ]
    .into_iter()
    .filter(|(free, ..)| *free)
    .map(|(_, edge, cursor, place)| {
        place
            .occlude()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            })
            .into_any_element()
    })
    .collect()
}
