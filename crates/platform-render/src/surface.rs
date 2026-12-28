//! Draws what an app put in a surface.
//!
//! Everything here comes from an app, so every number is treated as
//! arbitrary: not-a-number, infinite and enormous values are skipped or
//! clamped rather than passed to the renderer.

use gpui::{
    App, BorderStyle, Bounds, ContentMask, FontWeight, PathBuilder, Pixels, SharedString,
    TextAlign, TextRun, Window, point, px, quad, size,
};
use platform_host::{DrawCommand, PathSegment, Point, Rectangle, TextLine};

/// Coordinates further than this from a surface's corner are not drawn.
const MAX_COORDINATE: f32 = 100_000.0;
/// The most characters of one line that are drawn.
const MAX_LINE_CHARACTERS: usize = 4096;

/// Draws `commands` inside `bounds`, in order, clipped to it. Everything is
/// `zoom` times the size the app gave.
pub(crate) fn paint(
    commands: &[DrawCommand],
    bounds: Bounds<Pixels>,
    zoom: f32,
    window: &mut Window,
    cx: &mut App,
) {
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for command in commands {
            match command {
                DrawCommand::Rectangle(rectangle) => {
                    paint_rectangle(rectangle, bounds, zoom, window);
                }
                DrawCommand::FillPath(path) => {
                    let builder = PathBuilder::fill();
                    paint_path(builder, &path.segments, path.color, bounds, zoom, window);
                }
                DrawCommand::StrokePath(path) => {
                    let Some(width) = finite(path.width) else {
                        continue;
                    };
                    let builder = PathBuilder::stroke(px(width.clamp(0.0, 1000.0) * zoom));
                    paint_path(builder, &path.segments, path.color, bounds, zoom, window);
                }
                DrawCommand::Text(line) => paint_text(line, bounds, zoom, window, cx),
            }
        }
    });
}

fn finite(value: f32) -> Option<f32> {
    value.is_finite().then_some(value)
}

/// Where a surface's point is in the window, if it is a usable point.
fn place(at: Point, bounds: Bounds<Pixels>, zoom: f32) -> Option<gpui::Point<Pixels>> {
    let x = finite(at.x)?.clamp(-MAX_COORDINATE, MAX_COORDINATE);
    let y = finite(at.y)?.clamp(-MAX_COORDINATE, MAX_COORDINATE);
    Some(bounds.origin + point(px(x * zoom), px(y * zoom)))
}

fn paint_rectangle(rectangle: &Rectangle, bounds: Bounds<Pixels>, zoom: f32, window: &mut Window) {
    let Some(origin) = place(rectangle.origin, bounds, zoom) else {
        return;
    };
    let (Some(width), Some(height)) = (finite(rectangle.size.width), finite(rectangle.size.height))
    else {
        return;
    };
    let extent = size(
        px(width.clamp(0.0, MAX_COORDINATE) * zoom),
        px(height.clamp(0.0, MAX_COORDINATE) * zoom),
    );
    let radius = finite(rectangle.corner_radius).unwrap_or(0.0);
    let fill = rectangle
        .fill
        .map_or(gpui::transparent_black(), crate::color);
    let (border_width, border_color) = match rectangle.border {
        Some((width, color)) if width.is_finite() => {
            (width.clamp(0.0, MAX_COORDINATE), crate::color(color))
        }
        _ => (0.0, gpui::transparent_black()),
    };
    window.paint_quad(quad(
        Bounds::new(origin, extent),
        px(radius.clamp(0.0, MAX_COORDINATE) * zoom),
        fill,
        px(border_width * zoom),
        border_color,
        BorderStyle::default(),
    ));
}

fn paint_path(
    mut builder: PathBuilder,
    segments: &[PathSegment],
    color: platform_host::Color,
    bounds: Bounds<Pixels>,
    zoom: f32,
    window: &mut Window,
) {
    let place = |at| place(at, bounds, zoom);
    let mut drew = false;
    for segment in segments {
        // A segment with an unusable point is left out; the rest still draws.
        let done = match *segment {
            PathSegment::MoveTo(to) => place(to).map(|to| builder.move_to(to)),
            PathSegment::LineTo(to) => place(to).map(|to| builder.line_to(to)),
            PathSegment::QuadTo((control, to)) => place(control)
                .zip(place(to))
                .map(|(control, to)| builder.curve_to(to, control)),
            PathSegment::CubicTo((first, second, to)) => place(first)
                .zip(place(second))
                .zip(place(to))
                .map(|((first, second), to)| builder.cubic_bezier_to(to, first, second)),
            PathSegment::Close => {
                builder.close();
                Some(())
            }
        };
        drew |= done.is_some() && !matches!(segment, PathSegment::MoveTo(_) | PathSegment::Close);
    }
    if !drew {
        return;
    }
    // A path the tessellator cannot make sense of is simply not drawn.
    if let Ok(path) = builder.build() {
        window.paint_path(path, crate::color(color));
    }
}

fn paint_text(
    line: &TextLine,
    bounds: Bounds<Pixels>,
    zoom: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(origin) = place(line.origin, bounds, zoom) else {
        return;
    };
    let Some(text_size) = finite(line.size) else {
        return;
    };
    let text_size = px(text_size.clamp(1.0, 1024.0) * zoom);
    // One line: anything that would break it or cannot be shown becomes a space.
    let text: String = line
        .text
        .chars()
        .take(MAX_LINE_CHARACTERS)
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    if text.is_empty() {
        return;
    }
    let mut font = window.text_style().font();
    font.weight = FontWeight(f32::from(line.weight.clamp(100, 900)));
    let run = TextRun {
        len: text.len(),
        font,
        color: crate::color(line.color),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window
        .text_system()
        .shape_line(SharedString::from(text), text_size, &[run], None);
    // Glyphs that fail to draw are left out.
    let _ = shaped.paint(origin, text_size * 1.25, TextAlign::Left, None, window, cx);
}
