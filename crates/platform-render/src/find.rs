//! Find in page: searching the text of an app's tree.

use std::collections::HashMap;
use std::ops::Range;

use gpui::{HighlightStyle, Hsla, Rgba};
use platform_host::{NodeId, NodeKind, ROOT, Tree};

use crate::{FindStatus, MAX_DRAWN_DEPTH};

/// The longest query searched for, in characters.
const MAX_QUERY: usize = 256;
/// The most matches kept. A page with more shows this many.
const MAX_MATCHES: usize = 10_000;

/// A search of the page: what for, and where it was found.
pub(crate) struct Find {
    /// The query, with case folded away.
    needle: Vec<char>,
    /// Each match: the text node and the bytes of its text, in page order.
    matches: Vec<(NodeId, Range<usize>)>,
    /// Which of `matches` each node's are.
    by_node: HashMap<NodeId, Range<usize>>,
    current: usize,
}

impl Find {
    /// Searches `tree` for `query`. `None` if there is nothing to search for.
    pub(crate) fn new(query: &str, tree: &Tree) -> Option<Self> {
        let needle: Vec<char> = query.chars().take(MAX_QUERY).map(fold).collect();
        if needle.is_empty() {
            return None;
        }
        let mut find = Self {
            needle,
            matches: Vec::new(),
            by_node: HashMap::new(),
            current: 0,
        };
        find.search_again(tree);
        Some(find)
    }

    /// Searches again after the tree changed, staying on the same match by
    /// position where there still is one.
    pub(crate) fn search_again(&mut self, tree: &Tree) {
        self.matches.clear();
        self.by_node.clear();
        // Text in page order, as deep as is drawn.
        let mut stack = vec![(ROOT, 0)];
        while let Some((id, depth)) = stack.pop() {
            let Some(node) = tree.node(id) else {
                continue;
            };
            if node.kind == NodeKind::Text {
                let first = self.matches.len();
                for range in occurrences(&node.text, &self.needle) {
                    if self.matches.len() >= MAX_MATCHES {
                        break;
                    }
                    self.matches.push((id, range));
                }
                if self.matches.len() > first {
                    self.by_node.insert(id, first..self.matches.len());
                }
            }
            if depth < MAX_DRAWN_DEPTH {
                stack.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        self.current = self.current.min(self.matches.len().saturating_sub(1));
    }

    pub(crate) fn step(&mut self, forward: bool) {
        let total = self.matches.len();
        if total > 0 {
            let step = if forward { 1 } else { total - 1 };
            self.current = (self.current + step) % total;
        }
    }

    pub(crate) fn status(&self) -> FindStatus {
        let total = self.matches.len();
        FindStatus {
            current: if total == 0 { 0 } else { self.current + 1 },
            total,
        }
    }

    /// How to mark the matches in a text node, and whether the current match
    /// is among them.
    pub(crate) fn highlights(&self, id: NodeId) -> (Vec<(Range<usize>, HighlightStyle)>, bool) {
        let Some(indices) = self.by_node.get(&id) else {
            return (Vec::new(), false);
        };
        let mark = |background: u32| HighlightStyle {
            background_color: Some(opaque(background)),
            color: Some(opaque(0x000000)),
            ..HighlightStyle::default()
        };
        let highlights = indices
            .clone()
            .map(|index| {
                let background = if index == self.current {
                    0xff9632
                } else {
                    0xffe45c
                };
                (self.matches[index].1.clone(), mark(background))
            })
            .collect();
        (highlights, indices.contains(&self.current))
    }
}

fn opaque(hex: u32) -> Hsla {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: 1.0,
    }
    .into()
}

/// A character with its case folded away, near enough for searching.
fn fold(character: char) -> char {
    character.to_lowercase().next().unwrap_or(character)
}

/// Where `needle` occurs in `text`, as byte ranges that do not overlap.
fn occurrences(text: &str, needle: &[char]) -> Vec<Range<usize>> {
    let folded: Vec<(usize, char)> = text
        .char_indices()
        .map(|(at, character)| (at, fold(character)))
        .collect();
    let mut found = Vec::new();
    let mut start = 0;
    while start + needle.len() <= folded.len() {
        let window = &folded[start..start + needle.len()];
        if window
            .iter()
            .map(|&(_, character)| character)
            .eq(needle.iter().copied())
        {
            let end = folded
                .get(start + needle.len())
                .map_or(text.len(), |&(at, _)| at);
            found.push(folded[start].0..end);
            start += needle.len();
        } else {
            start += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use platform_host::Mutation;

    use super::*;

    fn tree_of(texts: &[&str]) -> Tree {
        let mut tree = Tree::new();
        let mut batch = Vec::new();
        for (index, text) in texts.iter().enumerate() {
            let id = index as NodeId + 1;
            batch.extend([
                Mutation::CreateNode {
                    id,
                    kind: NodeKind::Text,
                },
                Mutation::SetText {
                    id,
                    text: (*text).into(),
                },
                Mutation::AppendChild {
                    parent: ROOT,
                    child: id,
                },
            ]);
        }
        tree.apply(batch).unwrap();
        tree
    }

    #[test]
    fn finds_text_whatever_its_case_and_however_wide_its_characters() {
        let needle: Vec<char> = "é b".chars().collect();
        assert_eq!(occurrences("café bar, CAFÉ BAR", &needle), [3..7, 14..18]);
        let aa: Vec<char> = "aa".chars().collect();
        // Matches do not overlap.
        assert_eq!(occurrences("aaaaa", &aa), [0..2, 2..4]);
        assert!(occurrences("", &aa).is_empty());
        assert!(occurrences("a", &aa).is_empty());
    }

    #[test]
    fn steps_through_matches_in_page_order_and_goes_round() {
        let tree = tree_of(&["One fish", "two FISH, red fish", "no match"]);
        assert!(Find::new("", &tree).is_none());
        let mut find = Find::new("Fish", &tree).unwrap();
        assert_eq!(
            find.status(),
            FindStatus {
                current: 1,
                total: 3
            }
        );
        let (marks, current) = find.highlights(2);
        assert_eq!(
            marks
                .iter()
                .map(|(range, _)| range.clone())
                .collect::<Vec<_>>(),
            [4..8, 14..18]
        );
        assert!(!current);
        assert!(find.highlights(1).1);
        assert!(find.highlights(3).0.is_empty());

        find.step(false);
        assert_eq!(find.status().current, 3);
        find.step(true);
        assert_eq!(find.status().current, 1);

        // The page changed: fewer matches, and the current one stays in range.
        find.step(false);
        find.search_again(&tree_of(&["fish"]));
        assert_eq!(
            find.status(),
            FindStatus {
                current: 1,
                total: 1
            }
        );

        let nothing = Find::new("whale", &tree).unwrap();
        assert_eq!(nothing.status(), FindStatus::default());
    }
}
