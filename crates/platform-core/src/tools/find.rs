//! Find in page: searching the text of a page's tree.

use std::collections::HashMap;
use std::ops::Range;

use crate::{NodeId, NodeKind, ROOT, Tree};

/// The longest query searched for, in characters.
const MAX_QUERY: usize = 256;
/// The most matches kept. A page with more shows this many.
const MAX_MATCHES: usize = 10_000;

/// A search of the page: what for, and where it was found.
pub struct Find {
    /// The query, with case folded away.
    needle: Vec<char>,
    /// Each match: the text node and the bytes of its text, in page order.
    matches: Vec<(NodeId, Range<usize>)>,
    /// Which of `matches` each node's are.
    by_node: HashMap<NodeId, Range<usize>>,
    current: usize,
    /// How deep in the page text is looked for: as deep as it is drawn.
    depth: usize,
}

impl Find {
    /// Searches `tree` for `query`, as far down as `depth`. `None` if
    /// there is nothing to search for.
    pub fn new(query: &str, tree: &Tree, depth: usize) -> Option<Self> {
        let needle: Vec<char> = query.chars().take(MAX_QUERY).map(fold).collect();
        if needle.is_empty() {
            return None;
        }
        let mut find = Self {
            needle,
            matches: Vec::new(),
            by_node: HashMap::new(),
            current: 0,
            depth,
        };
        find.search_again(tree);
        Some(find)
    }

    /// Searches again after the tree changed, staying on the same match by
    /// position where there still is one.
    pub fn search_again(&mut self, tree: &Tree) {
        self.matches.clear();
        self.by_node.clear();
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
            if depth < self.depth {
                stack.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        self.current = self.current.min(self.matches.len().saturating_sub(1));
    }

    /// Goes to the next match, or the one before, and round at the ends.
    pub fn step(&mut self, forward: bool) {
        let total = self.matches.len();
        if total > 0 {
            let step = if forward { 1 } else { total - 1 };
            self.current = (self.current + step) % total;
        }
    }

    /// Which match is the current one, counting from 1, and how many
    /// there are. Both are 0 when nothing matches.
    pub fn status(&self) -> (usize, usize) {
        let total = self.matches.len();
        (if total == 0 { 0 } else { self.current + 1 }, total)
    }

    /// The matches in a text node, as the bytes of its text, and of each
    /// whether it is the current one.
    pub fn marks(&self, id: NodeId) -> Vec<(Range<usize>, bool)> {
        let Some(indices) = self.by_node.get(&id) else {
            return Vec::new();
        };
        indices
            .clone()
            .map(|index| (self.matches[index].1.clone(), index == self.current))
            .collect()
    }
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
    use super::*;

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
}
