//! Easing a node from one look to another.
//!
//! A node with `transition` in its style does not jump when its colours,
//! opacity, corner radius, border width, offset or size in pixels change:
//! it is drawn part of the way there on each frame until the time is up.
//! One with `appear` fades in when it is first drawn. One with an
//! `animation` passes through that animation's frames by itself, once, a
//! number of times, or for as long as it is there.
//!
//! What is kept is what was last aimed for. A change is noticed by
//! comparing that with what the node's style asks for now, which is why
//! neither the app nor a document's server has to say that anything is to
//! move: they set the style, as they always did.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use platform_host::{Animation, Color, Keyframe, Length, Node, NodeId, StyleProp};

/// The longest a node may take over a change, whatever was asked.
const LONGEST: Duration = Duration::from_secs(10);
/// The shortest and longest one run of an animation may be.
const RUN: (Duration, Duration) = (Duration::from_millis(50), Duration::from_secs(60));
/// The most frames of an animation that are looked at.
const FRAMES: usize = 32;

/// The parts of a node's look that can be eased.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Look {
    pub background: Option<[f32; 4]>,
    pub border_color: Option<[f32; 4]>,
    pub text_color: Option<[f32; 4]>,
    pub opacity: Option<f32>,
    pub corner_radius: Option<f32>,
    pub border_width: Option<f32>,
    pub offset_x: Option<f32>,
    pub offset_y: Option<f32>,
    /// In pixels; a size said any other way is not eased.
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// Degrees clockwise.
    pub rotate: Option<f32>,
}

/// Whether a property is one of those a [`Look`] holds.
pub fn eased(prop: &StyleProp) -> bool {
    matches!(
        prop,
        StyleProp::Background(_)
            | StyleProp::BorderColor(_)
            | StyleProp::TextColor(_)
            | StyleProp::Opacity(_)
            | StyleProp::CornerRadius(_)
            | StyleProp::BorderWidth(_)
            | StyleProp::OffsetX(_)
            | StyleProp::OffsetY(_)
            | StyleProp::Rotate(_)
            | StyleProp::Width(Length::Px(_))
            | StyleProp::Height(Length::Px(_))
    )
}

fn channels(colour: Color) -> [f32; 4] {
    [colour.r, colour.g, colour.b, colour.a].map(|channel| f32::from(channel) / 255.0)
}

fn pixels(length: Length) -> Option<f32> {
    match length {
        Length::Px(pixels) => finite(pixels),
        _ => None,
    }
}

fn finite(value: f32) -> Option<f32> {
    value.is_finite().then_some(value)
}

impl Look {
    /// What the styles ask for, later ones over earlier.
    fn of<'a>(styles: impl IntoIterator<Item = &'a [StyleProp]>) -> Self {
        let mut look = Self::default();
        for prop in styles.into_iter().flatten() {
            match *prop {
                StyleProp::Background(colour) => look.background = Some(channels(colour)),
                StyleProp::BorderColor(colour) => look.border_color = Some(channels(colour)),
                StyleProp::TextColor(colour) => look.text_color = Some(channels(colour)),
                StyleProp::Opacity(opacity) => look.opacity = finite(opacity),
                StyleProp::CornerRadius(radius) => look.corner_radius = finite(radius),
                StyleProp::BorderWidth(width) => look.border_width = finite(width),
                StyleProp::OffsetX(by) => look.offset_x = finite(by),
                StyleProp::OffsetY(by) => look.offset_y = finite(by),
                StyleProp::Width(width) => look.width = pixels(width),
                StyleProp::Height(height) => look.height = pixels(height),
                StyleProp::Rotate(degrees) => look.rotate = finite(degrees),
                _ => {}
            }
        }
        look
    }

    /// The look `along` the way from `self` to `to`, 0 to 1.
    fn towards(self, to: Self, along: f32) -> Self {
        let number = |from: Option<f32>, to: Option<f32>, unset: f32| match (from, to) {
            (None, None) => None,
            (from, to) => {
                let (from, to) = (from.unwrap_or(unset), to.unwrap_or(unset));
                Some(from + (to - from) * along)
            }
        };
        // A colour that comes from nothing, or goes to it, keeps its hue
        // and only shows through more or less.
        let colour = |from: Option<[f32; 4]>, to: Option<[f32; 4]>| {
            let clear = |[r, g, b, _]: [f32; 4]| [r, g, b, 0.0];
            // A colour that cannot be seen is nothing too, whatever hue it
            // was written with: `#00000000` is not black on its way in.
            let seen = |colour: Option<[f32; 4]>| colour.filter(|colour| colour[3] > 0.0);
            let (from, to) = match (seen(from), seen(to)) {
                (None, None) => return to.or(from),
                (Some(from), Some(to)) => (from, to),
                (Some(from), None) => (from, clear(from)),
                (None, Some(to)) => (clear(to), to),
            };
            Some(std::array::from_fn(|channel| {
                from[channel] + (to[channel] - from[channel]) * along
            }))
        };
        Self {
            background: colour(self.background, to.background),
            border_color: colour(self.border_color, to.border_color),
            // Text with no colour of its own has its parent's, which is
            // not known here: there is nothing to ease from or to.
            text_color: match (self.text_color, to.text_color) {
                (Some(_), Some(_)) => colour(self.text_color, to.text_color),
                _ => to.text_color,
            },
            opacity: number(self.opacity, to.opacity, 1.0),
            corner_radius: number(self.corner_radius, to.corner_radius, 0.0),
            border_width: number(self.border_width, to.border_width, 0.0),
            offset_x: number(self.offset_x, to.offset_x, 0.0),
            offset_y: number(self.offset_y, to.offset_y, 0.0),
            rotate: number(self.rotate, to.rotate, 0.0),
            // A size that is not in pixels at both ends cannot be gone
            // between without laying the page out to find it.
            width: match (self.width, to.width) {
                (Some(_), Some(_)) => number(self.width, to.width, 0.0),
                _ => to.width,
            },
            height: match (self.height, to.height) {
                (Some(_), Some(_)) => number(self.height, to.height, 0.0),
                _ => to.height,
            },
        }
    }

    /// The look with what a frame says laid over it.
    fn with(mut self, frame: &Keyframe) -> Self {
        let over = |own: &mut Option<f32>, said: Option<f32>| {
            if let Some(said) = said.and_then(finite) {
                *own = Some(said);
            }
        };
        let colour = |own: &mut Option<[f32; 4]>, said: Option<Color>| {
            if let Some(said) = said {
                *own = Some(channels(said));
            }
        };
        colour(&mut self.background, frame.background);
        colour(&mut self.border_color, frame.border_color);
        colour(&mut self.text_color, frame.text_color);
        over(&mut self.opacity, frame.opacity);
        over(&mut self.corner_radius, frame.corner_radius);
        over(&mut self.border_width, frame.border_width);
        over(&mut self.offset_x, frame.offset_x);
        over(&mut self.offset_y, frame.offset_y);
        over(&mut self.width, frame.width);
        over(&mut self.height, frame.height);
        over(&mut self.rotate, frame.rotate);
        self
    }
}

/// How a node whose own look is `own` is drawn `passed` into `animation`,
/// and whether the animation has more to do.
fn animated(own: Look, animation: &Animation, passed: Duration) -> (Look, bool) {
    let run = Duration::from_millis(u64::from(animation.duration)).clamp(RUN.0, RUN.1);
    let runs = passed.as_secs_f64() / run.as_secs_f64();
    if animation.repeat != 0 && runs >= f64::from(animation.repeat) {
        return (own, false);
    }
    // How far through this run, turned round on every second one if the
    // animation goes there and back.
    let mut along = runs.fract() as f32;
    if animation.alternate && (runs as u64) % 2 == 1 {
        along = 1.0 - along;
    }
    // The frames in order, between the node's own look at either end.
    let mut frames: Vec<&Keyframe> = animation
        .frames
        .iter()
        .take(FRAMES)
        .filter(|frame| (0.0..=1.0).contains(&frame.at))
        .collect();
    frames.sort_by(|a, b| a.at.total_cmp(&b.at));
    let (mut before, mut after) = ((0.0, own), (1.0, own));
    for frame in frames {
        let stop = (frame.at, own.with(frame));
        match frame.at <= along {
            true => before = stop,
            false => {
                after = stop;
                break;
            }
        }
    }
    let span = after.0 - before.0;
    let between = match span > 0.0 {
        true => (along - before.0) / span,
        false => 0.0,
    };
    (before.1.towards(after.1, between), true)
}

/// Fast at first and settling: the same curve the browser's own bar uses.
fn ease(along: f32) -> f32 {
    1.0 - (1.0 - along).powi(4)
}

struct Moving {
    from: Look,
    to: Look,
    since: Instant,
    lasts: Duration,
    /// The animation the node was last seen to have, and when it began.
    animation: Option<(Animation, Instant)>,
}

impl Moving {
    fn at(&self, now: Instant) -> (Look, bool) {
        let passed = now.saturating_duration_since(self.since);
        if passed >= self.lasts {
            return (self.to, false);
        }
        let along = passed.as_secs_f32() / self.lasts.as_secs_f32();
        (self.from.towards(self.to, ease(along)), true)
    }
}

/// How long a style asks for, under `which` of the two properties.
fn asked(style: &[StyleProp], which: fn(&StyleProp) -> Option<u32>) -> Duration {
    let millis = style.iter().rev().find_map(which).unwrap_or(0);
    Duration::from_millis(u64::from(millis)).min(LONGEST)
}

/// The nodes of one page that ease, and where each has got to.
#[derive(Default)]
pub struct Motion {
    nodes: HashMap<NodeId, Moving>,
    hovered: HashMap<NodeId, ()>,
}

impl Motion {
    /// Whether `node` eases at all. One that does not is drawn as ever.
    pub fn concerns(node: &Node) -> bool {
        node.style.iter().any(|prop| {
            matches!(
                prop,
                StyleProp::Transition(_)
                    | StyleProp::Appear(_)
                    | StyleProp::Animation(_)
                    // A turned node is drawn by hand, from its look.
                    | StyleProp::Rotate(_)
            )
        })
    }

    /// Notes the pointer coming to a node or leaving it.
    pub fn pointed(&mut self, id: NodeId, over: bool) {
        match over {
            true => self.hovered.insert(id, ()),
            false => self.hovered.remove(&id),
        };
    }

    /// How `node` is to be drawn at `now`, and whether it is still on its
    /// way, in which case another frame is wanted. With `still`, for a
    /// user who has asked for less motion, it is drawn as it is to end up.
    pub fn look(&mut self, id: NodeId, node: &Node, still: bool, now: Instant) -> (Look, bool) {
        let over: &[StyleProp] = match self.hovered.contains_key(&id) {
            true => &node.hover_style,
            false => &[],
        };
        let to = Look::of([node.style.as_slice(), over]);
        let transition = asked(&node.style, |prop| match prop {
            StyleProp::Transition(lasts) => Some(*lasts),
            _ => None,
        });
        let moving = self.nodes.entry(id).or_insert_with(|| {
            // First drawn: there, or fading in.
            let appear = asked(&node.style, |prop| match prop {
                StyleProp::Appear(lasts) => Some(*lasts),
                _ => None,
            });
            Moving {
                from: Look {
                    opacity: Some(0.0),
                    ..to
                },
                to,
                since: now,
                lasts: appear,
                animation: None,
            }
        });
        if moving.to != to {
            moving.from = moving.at(now).0;
            moving.to = to;
            moving.since = now;
            moving.lasts = transition;
        }
        // An animation begins when it is first seen, and afresh when it
        // is another.
        let wanted = node.style.iter().rev().find_map(|prop| match prop {
            StyleProp::Animation(animation) => Some(animation),
            _ => None,
        });
        if moving.animation.as_ref().map(|(running, _)| running) != wanted {
            moving.animation = wanted.map(|animation| (animation.clone(), now));
        }
        if still {
            return (to, false);
        }
        let (look, easing) = moving.at(now);
        match &moving.animation {
            Some((animation, began)) => {
                let (look, running) =
                    animated(look, animation, now.saturating_duration_since(*began));
                (look, easing || running)
            }
            None => (look, easing),
        }
    }

    /// Lets go of a node that is gone, or whose number is to be another's.
    pub fn forget(&mut self, id: NodeId) {
        self.nodes.remove(&id);
        self.hovered.remove(&id);
    }

    /// Lets go of every node `still_there` does not know.
    pub fn keep(&mut self, still_there: impl Fn(NodeId) -> bool) {
        self.nodes.retain(|id, _| still_there(*id));
        self.hovered.retain(|id, _| still_there(*id));
    }
}

#[cfg(test)]
mod tests {
    use platform_host::{InteractionState, Mutation, ROOT, Tree};

    use super::*;

    /// A node with that style, and that one for under the pointer.
    fn node_with(style: Vec<StyleProp>, hover: Vec<StyleProp>) -> Node {
        let mut tree = Tree::new();
        tree.apply(vec![
            Mutation::SetStyle { id: ROOT, style },
            Mutation::SetStateStyle {
                id: ROOT,
                state: InteractionState::Hover,
                style: hover,
            },
        ])
        .unwrap();
        tree.node(ROOT).unwrap().clone()
    }

    fn node(style: Vec<StyleProp>) -> Node {
        node_with(style, Vec::new())
    }

    fn grey(level: u8) -> StyleProp {
        StyleProp::Background(Color {
            r: level,
            g: level,
            b: level,
            a: 255,
        })
    }

    #[test]
    fn a_change_of_style_is_eased_and_ends_where_it_was_set() {
        let mut motion = Motion::default();
        let start = Instant::now();
        let after = |millis| start + Duration::from_millis(millis);
        let dark = node(vec![grey(0), StyleProp::Transition(200)]);
        let pale = node(vec![grey(255), StyleProp::Transition(200)]);

        // First drawn, it is simply there.
        assert_eq!(
            motion.look(7, &dark, false, start).0.background,
            Some([0.0, 0.0, 0.0, 1.0])
        );
        assert!(!motion.look(7, &dark, false, after(10)).1);

        // Set otherwise, it is part of the way there, then there.
        let (look, moving) = motion.look(7, &pale, false, after(100));
        assert!(moving && look.background == Some([0.0, 0.0, 0.0, 1.0]));
        let (look, moving) = motion.look(7, &pale, false, after(200));
        let level = look.background.unwrap()[0];
        assert!(moving && level > 0.5 && level < 1.0, "{level}");
        let (look, moving) = motion.look(7, &pale, false, after(301));
        assert!(!moving && look.background == Some([1.0; 4]));

        // Turned back half way, it sets off from where it had got to.
        motion.look(7, &dark, false, after(400));
        let (from, _) = motion.look(7, &dark, false, after(450));
        motion.look(7, &pale, false, after(450));
        assert_eq!(motion.look(7, &pale, false, after(450)).0, from);
    }

    #[test]
    fn a_node_fades_in_once_and_the_pointer_moves_it() {
        let mut motion = Motion::default();
        let start = Instant::now();
        let after = |millis| start + Duration::from_millis(millis);
        let fading = node_with(
            vec![grey(10), StyleProp::Appear(100), StyleProp::Transition(100)],
            vec![grey(200)],
        );

        assert_eq!(motion.look(3, &fading, false, start).0.opacity, Some(0.0));
        let (look, moving) = motion.look(3, &fading, false, after(100));
        assert!(!moving && look.opacity.is_none());

        motion.pointed(3, true);
        let (look, moving) = motion.look(3, &fading, false, after(150));
        assert!(moving && look.opacity.is_none());
        let (look, _) = motion.look(3, &fading, false, after(260));
        assert_eq!(look.background.unwrap()[0], 200.0 / 255.0);

        // Asked for less motion, it is where it is going at once; and a
        // number given to another node starts afresh.
        motion.pointed(3, false);
        let (look, moving) = motion.look(3, &fading, true, after(261));
        assert!(!moving && look.background.unwrap()[0] == 10.0 / 255.0);
        motion.forget(3);
        assert_eq!(
            motion.look(3, &fading, false, after(300)).0.opacity,
            Some(0.0)
        );
    }

    #[test]
    fn what_is_asked_for_is_bounded() {
        let style = [StyleProp::Transition(u32::MAX)];
        let lasts = asked(&style, |prop| match prop {
            StyleProp::Transition(lasts) => Some(*lasts),
            _ => None,
        });
        assert_eq!(lasts, LONGEST);
        assert!(
            Look::of([[StyleProp::Opacity(f32::NAN)].as_slice()])
                .opacity
                .is_none()
        );
    }

    fn frame(at: f32, opacity: f32) -> Keyframe {
        Keyframe {
            at,
            background: None,
            border_color: None,
            text_color: None,
            opacity: Some(opacity),
            corner_radius: None,
            border_width: None,
            offset_x: None,
            offset_y: None,
            width: None,
            height: None,
            rotate: None,
        }
    }

    #[test]
    fn an_animation_passes_through_its_frames_and_can_go_on_for_ever() {
        let mut motion = Motion::default();
        let start = Instant::now();
        let after = |millis| start + Duration::from_millis(millis);
        let pulse = |repeat, alternate| {
            node(vec![
                StyleProp::Opacity(1.0),
                StyleProp::OffsetX(10.0),
                StyleProp::Animation(Animation {
                    duration: 1000,
                    repeat,
                    alternate,
                    frames: vec![frame(0.5, 0.0)],
                }),
            ])
        };
        let opacity = |motion: &mut Motion, node: &Node, at| {
            let (look, moving) = motion.look(1, node, false, at);
            (look.opacity.unwrap(), moving)
        };

        // Its own look at either end of a run, the frame's in the middle,
        // and evenly between; what the frame does not say stays put.
        let for_ever = pulse(0, false);
        assert_eq!(opacity(&mut motion, &for_ever, start), (1.0, true));
        assert_eq!(opacity(&mut motion, &for_ever, after(250)), (0.5, true));
        assert_eq!(opacity(&mut motion, &for_ever, after(500)), (0.0, true));
        assert_eq!(opacity(&mut motion, &for_ever, after(750)), (0.5, true));
        assert_eq!(
            motion.look(1, &for_ever, false, after(750)).0.offset_x,
            Some(10.0)
        );
        // An hour on it is still going.
        assert!(opacity(&mut motion, &for_ever, after(3_600_250)).1);

        // Another animation starts afresh; a counted one comes to rest.
        let twice = pulse(2, false);
        assert_eq!(opacity(&mut motion, &twice, after(4_000_000)), (1.0, true));
        assert_eq!(opacity(&mut motion, &twice, after(4_001_250)), (0.5, true));
        assert_eq!(opacity(&mut motion, &twice, after(4_002_000)), (1.0, false));

        // Asked for less motion, the node is as its own style has it.
        let (look, moving) = motion.look(1, &for_ever, true, after(4_002_500));
        assert!(!moving && look.opacity == Some(1.0));
    }

    #[test]
    fn every_second_run_can_go_backwards_and_sizes_are_gone_between() {
        let own = Look {
            width: Some(100.0),
            ..Look::default()
        };
        let grow = Animation {
            duration: 1000,
            repeat: 0,
            alternate: true,
            frames: vec![Keyframe {
                width: Some(200.0),
                opacity: None,
                ..frame(1.0, 0.0)
            }],
        };
        let width = |millis| {
            animated(own, &grow, Duration::from_millis(millis))
                .0
                .width
                .unwrap()
        };
        assert_eq!(width(500), 150.0);
        // The second run comes back the way the first went.
        assert_eq!(width(1250), 175.0);
        assert_eq!(width(1750), 125.0);
        // A run is never shorter than the least, whatever was asked.
        let frantic = Animation {
            duration: 0,
            ..grow.clone()
        };
        assert_eq!(
            animated(own, &frantic, Duration::from_millis(25)).0.width,
            Some(150.0)
        );
    }

    #[test]
    fn a_colour_coming_from_clear_is_never_darker_than_it_ends() {
        let look = |background| Look {
            background: Some(background),
            ..Look::default()
        };
        let (clear, pale) = (look([0.0, 0.0, 0.0, 0.0]), look([0.87, 0.9, 0.93, 1.0]));
        for (from, to) in [(clear, pale), (pale, clear)] {
            let half = from.towards(to, 0.5).background.unwrap();
            assert_eq!(&half[..3], &[0.87, 0.9, 0.93]);
            assert_eq!(half[3], 0.5);
        }
        // And it ends unseen.
        assert_eq!(pale.towards(clear, 1.0).background.unwrap()[3], 0.0);
    }
}
