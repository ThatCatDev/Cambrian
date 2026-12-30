//! Easing a node from one look to another.
//!
//! A node with `transition` in its style does not jump when its colours,
//! opacity, corner radius or border width change: it is drawn part of the
//! way there on each frame until the time is up. One with `appear` fades
//! in when it is first drawn. Nothing else about a node is eased, so
//! nothing is ever laid out twice for the sake of this.
//!
//! What is kept is what was last aimed for. A change is noticed by
//! comparing that with what the node's style asks for now, which is why
//! neither the app nor a document's server has to say that anything is to
//! move: they set the style, as they always did.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use platform_host::{Color, Node, NodeId, StyleProp};

/// The longest a node may take over it, whatever was asked.
const LONGEST: Duration = Duration::from_secs(10);

/// The parts of a node's look that can be eased.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Look {
    pub background: Option<[f32; 4]>,
    pub border_color: Option<[f32; 4]>,
    pub text_color: Option<[f32; 4]>,
    pub opacity: Option<f32>,
    pub corner_radius: Option<f32>,
    pub border_width: Option<f32>,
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
    )
}

fn channels(colour: Color) -> [f32; 4] {
    [colour.r, colour.g, colour.b, colour.a].map(|channel| f32::from(channel) / 255.0)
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
            let (from, to) = match (from, to) {
                (None, None) => return None,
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
        }
    }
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
        node.style
            .iter()
            .any(|prop| matches!(prop, StyleProp::Transition(_) | StyleProp::Appear(_)))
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
            }
        });
        if moving.to != to {
            *moving = Moving {
                from: moving.at(now).0,
                to,
                since: now,
                lasts: transition,
            };
        }
        match still {
            true => (to, false),
            false => moving.at(now),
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
}
