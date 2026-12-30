//! Spinners. Each is a surface that draws a still picture once; the
//! browser turns it. The app sets a style and does nothing over time: no
//! timer runs, and no frame is drawn by this code.

use std::f32::consts::{FRAC_PI_2, TAU};

use browser_ui::prelude::*;

/// How long one turn takes at each speed, in milliseconds.
const SPEEDS: [(&str, u32); 3] = [("Slow", 2400), ("Steady", 1100), ("Fast", 550)];

const INK: u32 = 0x3b5fb0;
const FAINT: u32 = 0xd9dde6;

struct Spinners {
    /// Which of `SPEEDS`, or none while they are stopped.
    speed: Option<usize>,
}

/// An arc of a circle, clockwise from `from` for `sweep` radians, with
/// nought pointing up.
fn arc(center: Point, radius: f32, from: f32, sweep: f32) -> Path {
    let at = |angle: f32| {
        // Clockwise from the top, with y growing downwards.
        let angle = angle - FRAC_PI_2;
        pt(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        )
    };
    // Along the circle at `angle`, to reach for a curve's handles.
    let along = |angle: f32, reach: f32| {
        let angle = angle - FRAC_PI_2;
        (-angle.sin() * reach, angle.cos() * reach)
    };
    // A curve passes for an arc of up to a quarter turn.
    let pieces = (sweep.abs() / FRAC_PI_2).ceil().max(1.0);
    let step = sweep / pieces;
    let reach = radius * 4.0 / 3.0 * (step / 4.0).tan();
    let mut path = Path::new().move_to(at(from));
    for piece in 0..pieces as usize {
        let (start, end) = (
            from + step * piece as f32,
            from + step * (piece + 1) as f32,
        );
        let (leave, arrive) = (along(start, reach), along(end, -reach));
        let (from, to) = (at(start), at(end));
        path = path.cubic_to(
            pt(from.x + leave.0, from.y + leave.1),
            pt(to.x + arrive.0, to.y + arrive.1),
            to,
        );
    }
    path
}

/// A faint ring with three quarters of it inked.
fn ring(size: f32) -> Drawing {
    let (middle, width) = (pt(size / 2.0, size / 2.0), size / 8.0);
    let radius = size / 2.0 - width;
    Drawing::new()
        .stroke(arc(middle, radius, 0.0, TAU), width, rgb(FAINT))
        .stroke(arc(middle, radius, 0.0, TAU * 0.3), width, rgb(INK))
}

/// Dots round a circle, each fainter than the one before.
fn dots(size: f32) -> Drawing {
    let middle = size / 2.0;
    let (count, dot) = (8, size / 12.0);
    let radius = middle - dot * 1.5;
    (0..count).fold(Drawing::new(), |drawing, index| {
        let angle = TAU * index as f32 / count as f32 - FRAC_PI_2;
        let alpha = 255 * (index + 1) / count;
        drawing.circle(
            pt(middle + radius * angle.cos(), middle + radius * angle.sin()),
            dot,
            rgba(INK << 8 | alpha),
        )
    })
}

/// Two arcs facing each other.
fn pair(size: f32) -> Drawing {
    let (middle, width) = (pt(size / 2.0, size / 2.0), size / 10.0);
    let radius = size / 2.0 - width;
    Drawing::new()
        .stroke(arc(middle, radius, 0.0, TAU / 4.0), width, rgb(INK))
        .stroke(arc(middle, radius, TAU / 2.0, TAU / 4.0), width, rgb(0x17692e))
}

/// A square of four squares, which turns a quarter at a time.
fn tiles(size: f32) -> Drawing {
    let (tile, gap) = (size * 0.3, size * 0.06);
    let start = size / 2.0 - tile - gap / 2.0;
    let inks = [INK, 0x17692e, 0xb02018, 0x9a6700];
    (0..4).fold(Drawing::new(), |drawing, index| {
        let (column, row) = ((index % 2) as f32, (index / 2) as f32);
        drawing.rounded_rect(
            pt(start + column * (tile + gap), start + row * (tile + gap)),
            tile,
            tile,
            tile / 4.0,
            rgb(inks[index]),
        )
    })
}

impl Spinners {
    /// One spinner with its name under it. `turning` is the animation
    /// that turns it, given how long a turn takes.
    fn spinner(
        &self,
        name: &str,
        picture: Drawing,
        size: f32,
        turning: fn(u32) -> browser_ui::Animate,
    ) -> Element<Self> {
        let mut drawn = surface(picture)
            .role(Role::Image)
            .label(format!("{name}, a spinner"))
            .w(size)
            .h(size);
        if let Some(speed) = self.speed {
            drawn = drawn.animate(turning(SPEEDS[speed].1));
        }
        div()
            .flex_col()
            .items_center()
            .gap(14.0)
            .w(150.0)
            .child(div().h(72.0).items_center().child(drawn))
            .child(text(name).text_size(13.0).text_color(rgb(0x6b7076)))
    }

    fn choice(
        &self,
        label: &str,
        chosen: bool,
        on_click: impl Fn(&mut Self, &mut Context) + 'static,
    ) -> Element<Self> {
        div()
            .role(Role::Button)
            .p_xy(14.0, 8.0)
            .rounded(8.0)
            .bg(rgb(if chosen { INK } else { 0xe9e9e4 }))
            .text_color(rgb(if chosen { 0xffffff } else { 0x1f2328 }))
            .hover(|style| style.bg(rgb(if chosen { 0x4a70c4 } else { 0xdfdfd9 })))
            .transition(140)
            .cursor_pointer()
            .on_click(on_click)
            .child(text(label))
    }
}

/// Round and round, evenly.
fn evenly(millis: u32) -> browser_ui::Animate {
    animation(millis)
        .forever()
        .frame(100.0, |at| at.rotate(360.0))
}

/// Round in four steps, resting between them.
fn by_quarters(millis: u32) -> browser_ui::Animate {
    (1..=4).fold(animation(millis * 2).forever(), |turning, quarter| {
        let (reached, angle) = (quarter as f32 * 25.0, quarter as f32 * 90.0);
        turning
            .frame(reached - 10.0, |at| at.rotate(angle))
            .frame(reached, |at| at.rotate(angle))
    })
}

/// There and back, fading at the far end.
fn swinging(millis: u32) -> browser_ui::Animate {
    animation(millis)
        .forever()
        .alternate()
        .frame(0.0, |at| at.rotate(-120.0))
        .frame(100.0, |at| at.rotate(120.0).opacity(0.35))
}

impl Render for Spinners {
    fn render(&mut self) -> Element<Self> {
        let speeds = SPEEDS.iter().enumerate().map(|(index, (label, _))| {
            self.choice(label, self.speed == Some(index), move |this, cx| {
                this.speed = Some(index);
                cx.notify();
            })
        });
        let stop = self.choice("Stopped", self.speed.is_none(), |this, cx| {
            this.speed = None;
            cx.notify();
        });

        div()
            .size_full()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(36.0)
            .p(32.0)
            .bg(rgb(0xf5f5f2))
            .text_color(rgb(0x1f2328))
            .child(
                div()
                    .flex_col()
                    .items_center()
                    .gap(8.0)
                    .child(text("Spinners").role(Role::Heading).text_size(28.0).bold())
                    .child(
                        text(
                            "Each is a still picture in a surface. The app set one \
                             style on it, and the browser does the turning.",
                        )
                        .text_color(rgb(0x6b7076)),
                    ),
            )
            .child(
                div()
                    .flex_wrap()
                    .justify_center()
                    .gap(24.0)
                    .child(self.spinner("A ring", ring(56.0), 56.0, evenly))
                    .child(self.spinner("Dots", dots(56.0), 56.0, evenly))
                    .child(self.spinner("A pair", pair(56.0), 56.0, evenly))
                    .child(self.spinner("Tiles, by quarters", tiles(56.0), 56.0, by_quarters))
                    .child(self.spinner("A ring that swings", ring(56.0), 56.0, swinging))
                    .child(self.spinner("Small", ring(20.0), 20.0, evenly)),
            )
            .child(div().gap(8.0).children(speeds).child(stop))
    }
}

browser_ui::app!(Spinners, |_url| Spinners { speed: Some(1) });
