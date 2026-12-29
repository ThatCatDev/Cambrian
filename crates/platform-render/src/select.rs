//! Selecting the text of a page with the pointer, across the nodes that
//! hold it, in the order they are drawn.

use std::collections::HashMap;
use std::ops::Range;

use gpui::{Pixels, Point, Rgba, TextLayout};
use platform_host::{NodeId, Tree};

/// What the Edit menu can do to a page or a field in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// The colour behind selected text.
pub const COLOUR: Rgba = Rgba {
    r: 0.23,
    g: 0.51,
    b: 0.96,
    a: 0.35,
};

/// A place in the page's text: a node, and how far into its text in bytes.
type Place = (NodeId, usize);

#[derive(Default)]
pub struct Selection {
    /// The text nodes drawn in the frame being drawn or just drawn, in
    /// order, and where each one's text was laid out.
    order: Vec<NodeId>,
    layouts: HashMap<NodeId, TextLayout>,
    /// Each text node's place in the order of the frame before, which is
    /// what a frame being drawn goes by.
    rank: HashMap<NodeId, usize>,
    /// Where the selection began and where it has got to.
    ends: Option<(Place, Place)>,
    /// A press on text is held, and moving the pointer extends from it.
    pressing: bool,
    /// The press last made moved across text.
    dragged: bool,
}

/// The nearest place at or before `index` that is between two characters.
fn settle(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// The word around `index` in `text`, or the run of whatever else is there.
fn word_at(text: &str, index: usize) -> Range<usize> {
    let index = settle(text, index);
    let is_word = |character: char| character.is_alphanumeric() || character == '_';
    let kind = text[index..]
        .chars()
        .next()
        .or_else(|| text[..index].chars().next_back())
        .map(is_word);
    let start = text[..index]
        .char_indices()
        .rev()
        .take_while(|(_, character)| Some(is_word(*character)) == kind)
        .last()
        .map_or(index, |(at, _)| at);
    let end = text[index..]
        .char_indices()
        .find(|(_, character)| Some(is_word(*character)) != kind)
        .map_or(text.len(), |(at, _)| index + at);
    start..end
}

impl Selection {
    /// A frame is about to be drawn: the text nodes are counted afresh.
    pub fn begin_frame(&mut self) {
        self.rank = self
            .order
            .drain(..)
            .enumerate()
            .map(|(rank, id)| (id, rank))
            .collect();
    }

    /// A text node is being drawn, next in order, laid out as `layout` says.
    pub fn laid(&mut self, id: NodeId, layout: TextLayout) {
        self.order.push(id);
        self.layouts.insert(id, layout);
    }

    pub fn clear(&mut self) {
        self.ends = None;
        self.pressing = false;
        self.dragged = false;
        let drawn = &self.order;
        self.layouts.retain(|id, _| drawn.contains(id));
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_none_or(|(from, to)| from == to)
    }

    /// Whether the press last made selected text by moving across it.
    pub fn just_dragged(&self) -> bool {
        self.dragged && !self.is_empty()
    }

    pub fn select_all(&mut self) {
        self.ends = match (self.order.first(), self.order.last()) {
            (Some(first), Some(last)) => Some(((*first, 0), (*last, usize::MAX))),
            _ => None,
        };
    }

    /// The text under `position` in the window, if any is.
    fn hit(&self, position: Point<Pixels>) -> Option<Place> {
        self.order.iter().find_map(|id| {
            let layout = self.layouts.get(id)?;
            if !layout.bounds().contains(&position) {
                return None;
            }
            let (Ok(index) | Err(index)) = layout.index_for_position(position);
            Some((*id, index))
        })
    }

    /// The button went down at `position`, for the `count`th time in a row:
    /// once puts the start of a selection there, twice takes the word,
    /// three times all the node's text. Off any text, nothing is selected.
    pub fn pressed(&mut self, position: Point<Pixels>, count: usize, tree: &Tree) {
        self.dragged = false;
        self.pressing = false;
        let Some((id, index)) = self.hit(position) else {
            self.ends = None;
            return;
        };
        let text = tree.node(id).map_or("", |node| node.text.as_str());
        self.ends = Some(match count {
            0 | 1 => {
                self.pressing = true;
                ((id, index), (id, index))
            }
            2 => {
                let word = word_at(text, index);
                ((id, word.start), (id, word.end))
            }
            _ => ((id, 0), (id, text.len())),
        });
    }

    /// The pointer moved to `position` with the button held. Returns
    /// whether the selection changed.
    pub fn dragged(&mut self, position: Point<Pixels>) -> bool {
        if !self.pressing {
            return false;
        }
        let (Some(to), Some((from, was))) = (self.hit(position), self.ends) else {
            return false;
        };
        if to == was {
            return false;
        }
        self.ends = Some((from, to));
        self.dragged = true;
        true
    }

    pub fn released(&mut self) {
        self.pressing = false;
        if self.is_empty() {
            self.ends = None;
        }
    }

    /// The two ends in the order they come in the page, each with its
    /// node's place in `rank`.
    fn in_order(
        &self,
        rank: impl Fn(NodeId) -> Option<usize>,
    ) -> Option<((usize, usize), (usize, usize))> {
        let (from, to) = self.ends?;
        let (from, to) = ((rank(from.0)?, from.1), (rank(to.0)?, to.1));
        Some((from.min(to), from.max(to)))
    }

    /// The part of a text node being drawn that is selected.
    pub fn drawn(&self, id: NodeId, text: &str) -> Option<Range<usize>> {
        let at = *self.rank.get(&id)?;
        let (start, end) = self.in_order(|id| self.rank.get(&id).copied())?;
        if at < start.0 || at > end.0 {
            return None;
        }
        let from = if at == start.0 {
            settle(text, start.1)
        } else {
            0
        };
        let to = if at == end.0 {
            settle(text, end.1)
        } else {
            text.len()
        };
        (from < to).then_some(from..to)
    }

    /// The selected text, a line to a node.
    pub fn text(&self, tree: &Tree) -> String {
        let place = |id: NodeId| self.order.iter().position(|drawn| *drawn == id);
        let Some((start, end)) = self.in_order(place) else {
            return String::new();
        };
        let mut lines = Vec::new();
        for (at, id) in self.order.iter().enumerate().take(end.0 + 1).skip(start.0) {
            let Some(node) = tree.node(*id) else {
                continue;
            };
            let text = node.text.as_str();
            let from = if at == start.0 {
                settle(text, start.1)
            } else {
                0
            };
            let to = if at == end.0 {
                settle(text, end.1)
            } else {
                text.len()
            };
            if from < to {
                lines.push(&text[from..to]);
            }
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_what_is_around_a_place_in_text() {
        let text = "one two-three  four";
        assert_eq!(word_at(text, 1), 0..3);
        assert_eq!(word_at(text, 4), 4..7);
        // On what joins words, just that.
        assert_eq!(word_at(text, 7), 7..8);
        assert_eq!(word_at(text, 14), 13..15);
        // At the very end, the last word.
        assert_eq!(word_at(text, text.len()), 15..19);
        assert_eq!(word_at("", 0), 0..0);
        // Never inside a character.
        assert_eq!(word_at("añb", 2), 0..4);
    }
}
