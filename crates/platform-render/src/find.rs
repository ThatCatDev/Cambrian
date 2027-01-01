//! Find in page: how the matches in a page's text are marked. The search
//! itself is `platform_core::tools::find`.

use std::ops::Range;

use gpui::{HighlightStyle, Hsla, Rgba};
use platform_host::{NodeId, Tree};

use crate::{FindStatus, MAX_DRAWN_DEPTH};

/// A search of the page: what for, and where it was found.
pub(crate) struct Find(platform_core::tools::find::Find);

impl Find {
    /// Searches `tree` for `query`. `None` if there is nothing to search for.
    pub(crate) fn new(query: &str, tree: &Tree) -> Option<Self> {
        platform_core::tools::find::Find::new(query, tree, MAX_DRAWN_DEPTH).map(Self)
    }

    /// Searches again after the tree changed, staying on the same match by
    /// position where there still is one.
    pub(crate) fn search_again(&mut self, tree: &Tree) {
        self.0.search_again(tree);
    }

    pub(crate) fn step(&mut self, forward: bool) {
        self.0.step(forward);
    }

    pub(crate) fn status(&self) -> FindStatus {
        let (current, total) = self.0.status();
        FindStatus { current, total }
    }

    /// How to mark the matches in a text node, and whether the current match
    /// is among them.
    pub(crate) fn highlights(&self, id: NodeId) -> (Vec<(Range<usize>, HighlightStyle)>, bool) {
        let mark = |background: u32| HighlightStyle {
            background_color: Some(opaque(background)),
            color: Some(opaque(0x000000)),
            ..HighlightStyle::default()
        };
        let marks = self.0.marks(id);
        let current = marks.iter().any(|(_, current)| *current);
        let highlights = marks
            .into_iter()
            .map(|(range, current)| (range, mark(if current { 0xff9632 } else { 0xffe45c })))
            .collect();
        (highlights, current)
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

#[cfg(test)]
mod tests {
    use platform_host::{Mutation, NodeKind, ROOT};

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
