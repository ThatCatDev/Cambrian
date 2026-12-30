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

/// Where a drawing is in the window, and how it is turned there.
#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub bounds: Bounds<Pixels>,
    pub zoom: f32,
    /// Sine and cosine of the turn about the middle of `bounds`.
    turn: (f32, f32),
}

impl Frame {
    /// `degrees` clockwise; anything unusable is no turn.
    pub(crate) fn new(bounds: Bounds<Pixels>, zoom: f32, degrees: f32) -> Self {
        let degrees = if degrees.is_finite() {
            degrees % 360.0
        } else {
            0.0
        };
        Self {
            bounds,
            zoom,
            turn: degrees.to_radians().sin_cos(),
        }
    }

    fn turned(&self) -> bool {
        self.turn != (0.0, 1.0)
    }

    /// Where a point of the window is once turned.
    fn turn(&self, at: gpui::Point<Pixels>) -> gpui::Point<Pixels> {
        if !self.turned() {
            return at;
        }
        let (sin, cos) = self.turn;
        let middle = self.bounds.center();
        let (x, y) = (f32::from(at.x - middle.x), f32::from(at.y - middle.y));
        middle + point(px(x * cos - y * sin), px(x * sin + y * cos))
    }
}

/// Draws `commands` in order, each `zoom` times the size the app gave and
/// turned as `frame` says; clipped to the frame's bounds if `clipped`.
/// Text is drawn upright whatever the turn.
pub(crate) fn paint(
    commands: &[DrawCommand],
    frame: Frame,
    clipped: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let Frame { bounds, zoom, .. } = frame;
    let mut draw = |window: &mut Window| {
        for command in commands {
            match command {
                DrawCommand::Rectangle(rectangle) if frame.turned() => {
                    paint_turned_rectangle(rectangle, frame, window);
                }
                DrawCommand::Rectangle(rectangle) => {
                    paint_rectangle(rectangle, bounds, zoom, window);
                }
                DrawCommand::FillPath(path) => {
                    let builder = PathBuilder::fill();
                    paint_path(builder, &path.segments, path.color, frame, window);
                }
                DrawCommand::StrokePath(path) => {
                    let Some(width) = finite(path.width) else {
                        continue;
                    };
                    let builder = PathBuilder::stroke(px(width.clamp(0.0, 1000.0) * zoom));
                    paint_path(builder, &path.segments, path.color, frame, window);
                }
                DrawCommand::Text(line) => paint_text(line, bounds, zoom, window, cx),
            }
        }
    };
    match clipped {
        true => window.with_content_mask(Some(ContentMask { bounds }), draw),
        false => draw(window),
    }
}

/// A rectangle that is turned cannot be drawn as one: it is drawn as its
/// outline, filled, and its border as that outline stroked.
fn paint_turned_rectangle(rectangle: &Rectangle, frame: Frame, window: &mut Window) {
    let (Some(x), Some(y), Some(width), Some(height)) = (
        finite(rectangle.origin.x),
        finite(rectangle.origin.y),
        finite(rectangle.size.width),
        finite(rectangle.size.height),
    ) else {
        return;
    };
    let (width, height) = (
        width.clamp(0.0, MAX_COORDINATE),
        height.clamp(0.0, MAX_COORDINATE),
    );
    let radius = finite(rectangle.corner_radius).unwrap_or(0.0);
    if let Some(fill) = rectangle.fill {
        let outline = rounded(x, y, width, height, radius);
        paint_path(PathBuilder::fill(), &outline, fill, frame, window);
    }
    if let Some((border, color)) = rectangle.border
        && border.is_finite()
        && border > 0.0
    {
        // A border is inside its box: the line runs half its width in.
        let border = border.min(width.min(height) / 2.0);
        let inset = border / 2.0;
        let outline = rounded(
            x + inset,
            y + inset,
            width - border,
            height - border,
            radius - inset,
        );
        let builder = PathBuilder::stroke(px(border * frame.zoom));
        paint_path(builder, &outline, color, frame, window);
    }
}

/// The outline of a rectangle with round corners.
fn rounded(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Vec<PathSegment> {
    let radius = radius.clamp(0.0, width.min(height) / 2.0);
    let (right, bottom) = (x + width, y + height);
    let at = |x, y| Point { x, y };
    if radius == 0.0 {
        return vec![
            PathSegment::MoveTo(at(x, y)),
            PathSegment::LineTo(at(right, y)),
            PathSegment::LineTo(at(right, bottom)),
            PathSegment::LineTo(at(x, bottom)),
            PathSegment::Close,
        ];
    }
    // How far a curve's handles reach for it to pass for a quarter circle.
    let reach = radius * 0.552_284_8;
    vec![
        PathSegment::MoveTo(at(x + radius, y)),
        PathSegment::LineTo(at(right - radius, y)),
        PathSegment::CubicTo((
            at(right - radius + reach, y),
            at(right, y + radius - reach),
            at(right, y + radius),
        )),
        PathSegment::LineTo(at(right, bottom - radius)),
        PathSegment::CubicTo((
            at(right, bottom - radius + reach),
            at(right - radius + reach, bottom),
            at(right - radius, bottom),
        )),
        PathSegment::LineTo(at(x + radius, bottom)),
        PathSegment::CubicTo((
            at(x + radius - reach, bottom),
            at(x, bottom - radius + reach),
            at(x, bottom - radius),
        )),
        PathSegment::LineTo(at(x, y + radius)),
        PathSegment::CubicTo((
            at(x, y + radius - reach),
            at(x + radius - reach, y),
            at(x + radius, y),
        )),
        PathSegment::Close,
    ]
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
    frame: Frame,
    window: &mut Window,
) {
    let place = |at| place(at, frame.bounds, frame.zoom).map(|at| frame.turn(at));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_clockwise_about_the_middle() {
        let bounds = Bounds::new(point(px(100.0), px(100.0)), size(px(40.0), px(20.0)));
        let near = |a: gpui::Point<Pixels>, x: f32, y: f32| {
            (f32::from(a.x) - x).abs() < 0.001 && (f32::from(a.y) - y).abs() < 0.001
        };
        // The middle of the right edge goes to below the middle.
        let quarter = Frame::new(bounds, 1.0, 90.0);
        assert!(near(
            quarter.turn(point(px(140.0), px(110.0))),
            120.0,
            130.0
        ));
        // The middle stays; no turn, and a turn that is no number, move nothing.
        assert!(near(quarter.turn(bounds.center()), 120.0, 110.0));
        for degrees in [0.0, 360.0, f32::NAN] {
            assert!(!Frame::new(bounds, 1.0, degrees).turned());
        }
    }

    #[test]
    fn a_round_cornered_outline_keeps_inside_its_rectangle() {
        for segment in rounded(10.0, 10.0, 40.0, 20.0, 99.0) {
            let points = match segment {
                PathSegment::MoveTo(to) | PathSegment::LineTo(to) => vec![to],
                PathSegment::CubicTo((first, second, to)) => vec![first, second, to],
                _ => vec![],
            };
            for at in points {
                assert!((10.0..=50.0).contains(&at.x) && (10.0..=30.0).contains(&at.y));
            }
        }
    }
}
