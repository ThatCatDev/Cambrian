//! The commits an app has made, kept so that the page can be shown as it
//! was after any of them, and so that a node's changes can be traced to
//! what the app was told just before.

use std::collections::VecDeque;
use std::time::Duration;

use crate::{Mutation, NodeId, Tree};

use super::console::{kind_of_change, kinds_of};

/// The most commits kept.
const MAX_MOMENTS: usize = 2000;
/// The most they may weigh together: roughly, changes and what they carry.
const MAX_WEIGHT: usize = 400_000;
/// The most of a node's changes listed.
const MAX_TRACED: usize = 40;

/// One commit, and what came before it.
pub struct Moment {
    /// Which of the app's commits it is, counted from one.
    pub number: u64,
    /// When it came, into the page's life.
    pub at: Duration,
    /// What the app had just been told, in a few words.
    pub cause: String,
    /// Its changes summed up by kind.
    pub summary: String,
    batch: Vec<Mutation>,
    /// Whether it built the page anew.
    anew: bool,
    weight: usize,
}

/// A change to one node, for the list of them.
#[derive(Debug, PartialEq)]
pub struct Traced {
    pub number: u64,
    pub cause: String,
    /// What changed about the node, by kind.
    pub what: String,
}

pub struct History {
    /// The page before the oldest commit kept.
    base: Tree,
    moments: VecDeque<Moment>,
    weight: usize,
}

/// Roughly how much a commit takes to keep.
fn weight_of(batch: &[Mutation]) -> usize {
    let each = |mutation: &Mutation| match mutation {
        Mutation::SetText { text, .. } => 1 + text.len() / 16,
        Mutation::SetStyle { style, .. } | Mutation::SetStateStyle { style, .. } => 1 + style.len(),
        Mutation::SetDrawing { commands, .. } => 1 + commands.len() * 4,
        _ => 1,
    };
    4 + batch.iter().map(each).sum::<usize>()
}

/// The nodes a change is about.
fn about(mutation: &Mutation) -> [Option<NodeId>; 2] {
    match mutation {
        Mutation::CreateNode { id, .. }
        | Mutation::SetText { id, .. }
        | Mutation::SetStyle { id, .. }
        | Mutation::SetStateStyle { id, .. }
        | Mutation::SetSemantics { id, .. }
        | Mutation::SetDrawing { id, .. }
        | Mutation::SetLink { id, .. }
        | Mutation::Remove { id }
        | Mutation::Listen { id, .. }
        | Mutation::Unlisten { id, .. } => [Some(*id), None],
        Mutation::AppendChild { parent, child } | Mutation::InsertBefore { parent, child, .. } => {
            [Some(*child), Some(*parent)]
        }
    }
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    pub fn new() -> Self {
        Self {
            base: Tree::new(),
            moments: VecDeque::new(),
            weight: 0,
        }
    }

    /// Keeps a commit, letting go of the oldest if there are too many.
    pub fn push(&mut self, number: u64, at: Duration, cause: &str, batch: &[Mutation], anew: bool) {
        let weight = weight_of(batch);
        self.weight += weight;
        self.moments.push_back(Moment {
            number,
            at,
            cause: cause.to_owned(),
            summary: kinds_of(batch),
            batch: batch.to_vec(),
            anew,
            weight,
        });
        // The newest is always kept, whatever it weighs.
        while self.moments.len() > 1
            && (self.moments.len() > MAX_MOMENTS || self.weight > MAX_WEIGHT)
        {
            let Some(oldest) = self.moments.pop_front() else {
                break;
            };
            self.weight -= oldest.weight;
            if oldest.anew {
                self.base = Tree::new();
            }
            // It was applied to the page when it came, so it applies.
            let _ = self.base.apply(oldest.batch);
        }
    }

    pub fn moments(&self) -> impl DoubleEndedIterator<Item = &Moment> + ExactSizeIterator {
        self.moments.iter()
    }

    /// The numbers of the oldest and newest commits kept.
    pub fn span(&self) -> Option<(u64, u64)> {
        Some((self.moments.front()?.number, self.moments.back()?.number))
    }

    /// The page as it was after commit `number`, if that is still kept.
    pub fn tree_at(&self, number: u64) -> Option<Tree> {
        let (oldest, newest) = self.span()?;
        if !(oldest..=newest).contains(&number) {
            return None;
        }
        let mut tree = self.base.clone();
        for moment in self
            .moments
            .iter()
            .take_while(|moment| moment.number <= number)
        {
            if moment.anew {
                tree = Tree::new();
            }
            let _ = tree.apply(moment.batch.clone());
        }
        Some(tree)
    }

    /// The commits that changed `node`, newest first, with what the app
    /// had just been told.
    pub fn changes_to(&self, node: NodeId) -> Vec<Traced> {
        let mut traced = Vec::new();
        for moment in self.moments.iter().rev() {
            let mut kinds: Vec<&str> = Vec::new();
            for mutation in &moment.batch {
                let [first, second] = about(mutation);
                let kind = match mutation {
                    // To the node put in, it is being put somewhere; to the
                    // one it is put in, it is a new child.
                    Mutation::AppendChild { .. } | Mutation::InsertBefore { .. }
                        if second == Some(node) =>
                    {
                        "new child"
                    }
                    Mutation::AppendChild { .. } | Mutation::InsertBefore { .. } => "placed",
                    other => kind_of_change(other),
                };
                if (first == Some(node) || second == Some(node)) && !kinds.contains(&kind) {
                    kinds.push(kind);
                }
            }
            if !kinds.is_empty() {
                traced.push(Traced {
                    number: moment.number,
                    cause: moment.cause.clone(),
                    what: kinds.join(", "),
                });
                if traced.len() >= MAX_TRACED {
                    break;
                }
            }
        }
        traced
    }
}

#[cfg(test)]
mod tests {
    use crate::{NodeKind, ROOT};

    use super::*;

    fn text(id: NodeId, text: &str) -> Mutation {
        Mutation::SetText {
            id,
            text: text.into(),
        }
    }

    /// A page with one line of text, and then two changes to it.
    fn history() -> History {
        let mut history = History::new();
        let built = vec![
            Mutation::CreateNode {
                id: 1,
                kind: NodeKind::Text,
            },
            text(1, "none"),
            Mutation::AppendChild {
                parent: ROOT,
                child: 1,
            },
        ];
        history.push(1, Duration::ZERO, "the start", &built, false);
        history.push(
            2,
            Duration::from_secs(1),
            "a click on node 4",
            &[text(1, "one")],
            false,
        );
        history.push(
            3,
            Duration::from_secs(2),
            "a click on node 4",
            &[text(1, "two")],
            false,
        );
        history
    }

    #[test]
    fn the_page_can_be_had_as_it_was_after_any_commit() {
        let history = history();
        assert_eq!(history.span(), Some((1, 3)));
        let read = |number| {
            let tree = history.tree_at(number)?;
            Some(tree.node(1)?.text.clone())
        };
        assert_eq!(read(1).as_deref(), Some("none"));
        assert_eq!(read(2).as_deref(), Some("one"));
        assert_eq!(read(3).as_deref(), Some("two"));
        assert_eq!(read(0), None);
        assert_eq!(read(4), None);
    }

    #[test]
    fn a_node_s_changes_are_traced_to_what_the_app_was_told() {
        let history = history();
        let changes = history.changes_to(1);
        let told: Vec<(u64, &str, &str)> = changes
            .iter()
            .map(|change| (change.number, change.cause.as_str(), change.what.as_str()))
            .collect();
        assert_eq!(
            told,
            [
                (3, "a click on node 4", "text"),
                (2, "a click on node 4", "text"),
                (1, "the start", "create, text, placed"),
            ]
        );
        // The page itself only got a child.
        let root = history.changes_to(ROOT);
        assert_eq!(root.len(), 1);
        assert_eq!(root[0].what, "new child");
    }

    #[test]
    fn old_commits_are_folded_into_the_page_they_made() {
        let mut history = history();
        for number in 4..4 + MAX_MOMENTS as u64 {
            let line = format!("change {number}");
            history.push(number, Duration::ZERO, "a click", &[text(1, &line)], false);
        }
        let (oldest, newest) = history.span().unwrap();
        assert_eq!(newest - oldest + 1, MAX_MOMENTS as u64);
        assert!(history.tree_at(oldest - 1).is_none());
        // The oldest kept still stands on everything before it.
        let tree = history.tree_at(oldest).unwrap();
        assert_eq!(tree.node(1).unwrap().text, format!("change {oldest}"));
        assert_eq!(tree.node(ROOT).unwrap().children, [1]);
    }
}
