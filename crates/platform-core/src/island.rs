//! Islands: apps that are given part of a document's page.
//!
//! An island is an app like any other, and thinks it has a page: it numbers
//! its nodes as it likes and puts them in its root, node 0. Here its changes
//! are rewritten into the page's numbering before they are shown
//! ([`Part`]): its root is the document's node it was given, and each node
//! it creates gets a number from a range kept for that island, which the
//! document's own nodes and other islands' never have.
//!
//! The rewriting is also where an island is held to its part of the page.
//! It may change the nodes it created, and which of them are in the node it
//! was given. It may not change that node itself, and it has no way to name
//! any other: a number it did not create is no node at all.
//!
//! Nothing here runs an app or knows what does. The browser runs each
//! island on a thread of its own and a web page in a worker of its own;
//! both bring what the island commits here.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::tree::{MAX_NODES, Mutation, NodeId, ROOT, Tree, TreeError, kind_of};
use crate::{Event, EventKind, NodeKind};

/// Where the numbers given to islands' nodes begin. Each island of a page
/// has [`ID_SPAN`] of them; sixteen islands use up the rest of the numbers.
pub const ID_BASE: NodeId = 0x8000_0000;
pub const ID_SPAN: NodeId = 0x0800_0000;

/// The numbers kept for the nodes of a page's island number `index`.
pub fn ids_of(index: usize) -> Range<NodeId> {
    let start = ID_BASE + ID_SPAN * index as NodeId;
    start..start.saturating_add(ID_SPAN - 1)
}

/// Which island of a page the node numbered `id` would belong to, if it was
/// made by one.
pub fn island_of(id: NodeId) -> Option<usize> {
    let index = id.checked_sub(ID_BASE)? / ID_SPAN;
    Some(index as usize)
}

/// One island's part of a page: what the island has built there, and how
/// its numbers for nodes map to the page's.
struct Graft {
    /// The node the island was given: its root.
    mount: NodeId,
    /// The page as far as it concerns the island, in the page's numbers:
    /// the node it was given, what that is inside, and what the island has
    /// built. A change is tried here before it is passed on, so the browser
    /// is never sent one it would refuse.
    built: Tree,
    /// How many of `built`'s nodes are not the island's.
    outside: usize,
    to_page: HashMap<NodeId, NodeId>,
    to_island: HashMap<NodeId, NodeId>,
    ids: Range<NodeId>,
    next: NodeId,
    /// Numbers in `ids` that the document used itself.
    taken: HashSet<NodeId>,
}

/// What an island is told when it changes the node it was given.
const NOT_ITS_OWN: &str = "it tried to change node 0, which here is part of the page it was \
                           put in: an app for part of a page may only put nodes inside it";

impl Graft {
    /// Prepares for an island at `mount` in `page`, whose nodes are to be
    /// numbered from `ids`.
    fn new(page: &Tree, mount: NodeId, ids: Range<NodeId>) -> Result<Self, String> {
        let kind = match page.node(mount).map(|node| node.kind) {
            Some(kind @ (NodeKind::Box | NodeKind::Scroll)) if mount != ROOT => kind,
            _ => return Err("the node it was given cannot be given to an app".into()),
        };
        // What the node is inside, innermost first.
        let mut around = Vec::new();
        let mut attached = false;
        let mut outer = page.parent(mount);
        while let Some(id) = outer {
            if id == ROOT {
                attached = true;
                break;
            }
            if around.len() >= page.len() {
                break;
            }
            around.push(id);
            outer = page.parent(id);
        }
        let mut built = Tree::new();
        let mut parent = attached.then_some(ROOT);
        for (id, kind) in around
            .into_iter()
            .rev()
            .map(|id| (id, NodeKind::Box))
            .chain([(mount, kind)])
        {
            let mut batch = vec![Mutation::CreateNode { id, kind }];
            batch.extend(parent.map(|parent| Mutation::AppendChild { parent, child: id }));
            built
                .apply(batch)
                .map_err(|_| "the node it was given is too deep in the page".to_owned())?;
            parent = Some(id);
        }
        let taken = page
            .nodes()
            .map(|(id, _)| id)
            .filter(|id| ids.contains(id))
            .collect();
        Ok(Self {
            mount,
            outside: built.len(),
            built,
            to_page: HashMap::new(),
            to_island: HashMap::new(),
            next: ids.start,
            ids,
            taken,
        })
    }

    /// How many nodes the island has, in the page or not.
    fn nodes(&self) -> usize {
        self.built.len() - self.outside
    }

    /// The island's own number for a node of the page, if it made it.
    fn island_id(&self, page_id: NodeId) -> Option<NodeId> {
        self.to_island.get(&page_id).copied()
    }

    /// Whether the island's node `id` is there and listens for `kind`.
    fn listens(&self, id: NodeId, kind: EventKind) -> bool {
        let page_id = self.to_page.get(&id);
        page_id.is_some_and(|&page_id| self.built.listens(page_id, kind))
    }

    /// Rewrites one commit of the island's into the page's numbers. An
    /// error is why the island must be stopped: the commit, and anything
    /// more from the island, is not to be passed on.
    fn translate(&mut self, batch: Vec<Mutation>) -> Result<Vec<Mutation>, String> {
        let mut translated = Vec::with_capacity(batch.len());
        for change in batch {
            let change = self.rewrite(change)?;
            // Found before the node goes: what goes with it.
            let removed = match &change {
                Mutation::Remove { id } => self.inside(*id),
                _ => Vec::new(),
            };
            self.built
                .apply(vec![change.clone()])
                .map_err(|error| self.in_its_terms(error).to_string())?;
            for id in removed {
                if let Some(own) = self.to_island.remove(&id) {
                    self.to_page.remove(&own);
                }
            }
            translated.push(change);
        }
        Ok(translated)
    }

    /// The node and everything in it, in the page's numbers.
    fn inside(&self, id: NodeId) -> Vec<NodeId> {
        let mut found = Vec::new();
        let mut left = vec![id];
        while let Some(id) = left.pop() {
            if let Some(node) = self.built.node(id) {
                found.push(id);
                left.extend(&node.children);
            }
        }
        found
    }

    fn rewrite(&mut self, change: Mutation) -> Result<Mutation, String> {
        use Mutation as M;
        Ok(match change {
            M::CreateNode { id, kind } => {
                if id == ROOT || self.to_page.contains_key(&id) {
                    return Err(TreeError::NodeExists(id).to_string());
                }
                let page_id = self.fresh()?;
                self.to_page.insert(id, page_id);
                self.to_island.insert(page_id, id);
                M::CreateNode { id: page_id, kind }
            }
            M::SetText { id, text } => M::SetText {
                id: self.own(id)?,
                text,
            },
            M::SetStyle { id, style } => M::SetStyle {
                id: self.own(id)?,
                style,
            },
            M::SetStateStyle { id, state, style } => M::SetStateStyle {
                id: self.own(id)?,
                state,
                style,
            },
            M::SetSemantics { id, semantics } => M::SetSemantics {
                id: self.own(id)?,
                semantics,
            },
            M::SetDrawing { id, commands } => M::SetDrawing {
                id: self.own(id)?,
                commands,
            },
            M::SetLink { id, url } => M::SetLink {
                id: self.own(id)?,
                url,
            },
            M::AppendChild { parent, child } => M::AppendChild {
                parent: self.place(parent)?,
                child: self.own(child)?,
            },
            M::InsertBefore {
                parent,
                child,
                before,
            } => M::InsertBefore {
                parent: self.place(parent)?,
                child: self.own(child)?,
                before: self.own(before)?,
            },
            M::Remove { id } => M::Remove { id: self.own(id)? },
            M::Listen { id, kind } => M::Listen {
                id: self.own(id)?,
                kind,
            },
            M::Unlisten { id, kind } => M::Unlisten {
                id: self.own(id)?,
                kind,
            },
        })
    }

    /// The page's number for a node the island may change: one it made.
    fn own(&self, id: NodeId) -> Result<NodeId, String> {
        if id == ROOT {
            return Err(NOT_ITS_OWN.into());
        }
        let page_id = self.to_page.get(&id).copied();
        page_id.ok_or_else(|| TreeError::UnknownNode(id).to_string())
    }

    /// The page's number for a node the island may put nodes in: one it
    /// made, or the one it was given.
    fn place(&self, id: NodeId) -> Result<NodeId, String> {
        match id {
            ROOT => Ok(self.mount),
            id => self.own(id),
        }
    }

    /// A number of the page's that no node has.
    fn fresh(&mut self) -> Result<NodeId, String> {
        // The tree's own limit on nodes is far below the numbers there are,
        // so a free one is found long before the search gives up.
        for _ in 0..=self.to_island.len() + self.taken.len() {
            let id = self.next;
            self.next = match id + 1 {
                next if next < self.ids.end => next,
                _ => self.ids.start,
            };
            if !self.to_island.contains_key(&id) && !self.taken.contains(&id) {
                return Ok(id);
            }
        }
        Err(TreeError::TooManyNodes.to_string())
    }

    /// An error about the page's numbers, in the island's own.
    fn in_its_terms(&self, error: TreeError) -> TreeError {
        let own = |id: NodeId| match id {
            id if id == self.mount => ROOT,
            id => self.to_island.get(&id).copied().unwrap_or(id),
        };
        match error {
            TreeError::UnknownNode(id) => TreeError::UnknownNode(own(id)),
            TreeError::NodeExists(id) => TreeError::NodeExists(own(id)),
            TreeError::Cycle(id) => TreeError::Cycle(own(id)),
            TreeError::CannotHaveChildren(id) => TreeError::CannotHaveChildren(own(id)),
            TreeError::CannotHaveText(id) => TreeError::CannotHaveText(own(id)),
            TreeError::CannotBeDrawnIn(id) => TreeError::CannotBeDrawnIn(own(id)),
            TreeError::NotAChild { parent, node } => TreeError::NotAChild {
                parent: own(parent),
                node: own(node),
            },
            TreeError::TooLarge(id) => TreeError::TooLarge(own(id)),
            other => other,
        }
    }
}

/// Keeps an event for an app that has not started, up to `most` of them.
pub fn keep_event(kept: &mut Vec<(NodeId, Event)>, node: NodeId, event: Event, most: usize) {
    // Only the latest size or position matters.
    if matches!(event, Event::Resized(_) | Event::PointerMoved(_)) {
        let same = std::mem::discriminant(&event);
        kept.retain(|(kept, old)| *kept != node || std::mem::discriminant(old) != same);
    }
    if kept.len() < most {
        kept.push((node, event));
    }
}

/// The most events kept for one island that has not started.
pub const MAX_KEPT_EVENTS: usize = 256;

/// Which island an event on a node the document made is for, and the
/// island's own number for the node it is about.
///
/// A node the document put in an island's part of the page, if it listens
/// for `kind`, stands for a node the island will make: the one numbered as
/// far from the island's root as this is from the node the island was
/// given. That is how a press on what the document drew reaches the app
/// that takes its place.
pub fn stands_for(
    tree: &Tree,
    named: &[crate::document::Island],
    node: NodeId,
    kind: EventKind,
) -> Option<(usize, NodeId)> {
    if !tree.listens(node, kind) {
        return None;
    }
    let mut found = None;
    let mut outer = tree.parent(node);
    for _ in 0..tree.len() {
        let id = outer?;
        found = named.iter().position(|island| island.node == id);
        if found.is_some() {
            break;
        }
        outer = tree.parent(id);
    }
    let index = found?;
    Some((index, node.checked_sub(named[index].node)?))
}

/// What the islands of one page share: the page their document built, and
/// how much they have added to it between them.
#[derive(Default)]
pub struct Whole {
    /// The document's own nodes, those that are still there.
    pub tree: Tree,
    /// How many nodes the islands have made between them, so that together
    /// with the document's they stay within what one tree may hold.
    pub island_nodes: usize,
}

impl Whole {
    /// Takes a finished document's page into the islands' keeping.
    pub fn new(tree: Tree) -> Self {
        Self {
            tree,
            island_nodes: 0,
        }
    }
}

/// One island's part of a page, from before its app starts until it stops.
pub struct Part {
    graft: Graft,
    phase: Phase,
    /// Whether its part of the page is its own yet.
    took_over: bool,
    /// How many of its nodes are counted in the page's total.
    counted: usize,
}

enum Phase {
    /// Start-up is running. What the app commits is gathered, not shown.
    Starting(Vec<Mutation>),
    /// Its part of the page is its own, and the events kept for it are
    /// being given to it.
    Catching,
    Running,
    Stopped,
}

const TOO_MANY_NODES: &str = "the page would have more nodes than a page may";

impl Part {
    /// Prepares for an island at `mount` in `page`, whose nodes are to be
    /// numbered from `ids`.
    pub fn new(page: &Tree, mount: NodeId, ids: Range<NodeId>) -> Result<Self, String> {
        Ok(Self {
            graft: Graft::new(page, mount, ids)?,
            phase: Phase::Starting(Vec::new()),
            took_over: false,
            counted: 0,
        })
    }

    /// The node the island was given.
    pub fn mount(&self) -> NodeId {
        self.graft.mount
    }

    /// The island's own number for a node of the page, if it made it.
    pub fn island_id(&self, page_id: NodeId) -> Option<NodeId> {
        self.graft.island_id(page_id)
    }

    /// Whether the island has stopped.
    pub fn stopped(&self) -> bool {
        matches!(self.phase, Phase::Stopped)
    }

    /// Takes one commit of the island's. Gives the changes to show now, in
    /// the page's numbers: none while the island is starting, when they
    /// are gathered for [`Part::started`], and none from one that has
    /// stopped. An error is why the island must be stopped.
    pub fn commit(
        &mut self,
        batch: Vec<Mutation>,
        page: &mut Whole,
    ) -> Result<Option<Vec<Mutation>>, String> {
        if self.stopped() {
            return Ok(None);
        }
        let changes = self.graft.translate(batch)?;
        if let Phase::Starting(gathered) = &mut self.phase {
            gathered.extend(changes);
            return Ok(None);
        }
        let others = page.island_nodes - self.counted;
        let own = self.graft.nodes();
        if page.tree.len() + others + own > MAX_NODES {
            return Err(TOO_MANY_NODES.into());
        }
        page.island_nodes = others + own;
        self.counted = own;
        Ok(Some(changes))
    }

    /// The island's start-up has finished. Gives the one batch in which
    /// what the document put in its part of the page goes and what the
    /// island built comes; nothing if it was not starting. An error is why
    /// the island must be stopped.
    pub fn started(&mut self, page: &mut Whole) -> Result<Option<Vec<Mutation>>, String> {
        let Phase::Starting(changes) = &mut self.phase else {
            return Ok(None);
        };
        let changes = std::mem::take(changes);
        let mount = self.graft.mount;
        let theirs = match page.tree.node(mount) {
            Some(node) => node.children.clone(),
            None => Vec::new(),
        };
        let going: usize = theirs.iter().map(|&id| count(&page.tree, id)).sum();
        let own = self.graft.nodes();
        if page.tree.len() - going + page.island_nodes + own > MAX_NODES {
            return Err(TOO_MANY_NODES.into());
        }
        let mut batch: Vec<Mutation> = theirs
            .into_iter()
            .map(|id| Mutation::Remove { id })
            .collect();
        // They are the document's nodes and children of one node, so they
        // can be removed.
        let _ = page.tree.apply(batch.clone());
        page.island_nodes += own;
        self.counted = own;
        self.took_over = true;
        self.phase = Phase::Catching;
        batch.extend(changes);
        Ok(Some(batch))
    }

    /// Whether an event kept from before the island started is to be
    /// given to it: its part of the page is its own, and its node `node`
    /// listens for such.
    pub fn accepts_kept(&self, node: NodeId, event: &Event) -> bool {
        matches!(self.phase, Phase::Catching | Phase::Running)
            && self.graft.listens(node, kind_of(event))
    }

    /// The events kept for the island have all been given to it.
    pub fn kept_events_done(&mut self) {
        if matches!(self.phase, Phase::Catching) {
            self.phase = Phase::Running;
        }
    }

    /// Ends the island. What it has put on the page stays as it is. Says
    /// whether its part of the page had become its own, or nothing if it
    /// had stopped already.
    pub fn stop(&mut self) -> Option<bool> {
        if self.stopped() {
            return None;
        }
        self.phase = Phase::Stopped;
        Some(self.took_over)
    }
}

/// How many nodes there are in `id` and everything inside it.
fn count(tree: &Tree, id: NodeId) -> usize {
    let mut found = 0;
    let mut left = vec![id];
    while let Some(id) = left.pop() {
        if let Some(node) = tree.node(id) {
            found += 1;
            left.extend(&node.children);
        }
    }
    found
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::StyleProp;

    fn create(id: NodeId, kind: NodeKind) -> Mutation {
        Mutation::CreateNode { id, kind }
    }

    fn append(parent: NodeId, child: NodeId) -> Mutation {
        Mutation::AppendChild { parent, child }
    }

    fn text(id: NodeId, text: &str) -> Mutation {
        let text = text.to_owned();
        Mutation::SetText { id, text }
    }

    /// A page with two boxes for islands, 2 and 4, each with a line of the
    /// document's inside, and a line of the document's between them.
    fn page() -> Tree {
        let mut page = Tree::new();
        page.apply(vec![
            create(1, NodeKind::Scroll),
            append(ROOT, 1),
            create(2, NodeKind::Box),
            append(1, 2),
            create(3, NodeKind::Text),
            text(3, "between"),
            append(1, 3),
            create(4, NodeKind::Scroll),
            append(1, 4),
            create(5, NodeKind::Text),
            append(4, 5),
        ])
        .unwrap();
        page
    }

    fn graft(page: &Tree, mount: NodeId, index: usize) -> Graft {
        Graft::new(page, mount, ids_of(index)).unwrap()
    }

    #[test]
    fn an_islands_nodes_are_renumbered_into_the_page() {
        let mut page = page();
        let mut first = graft(&page, 2, 0);
        let mut second = graft(&page, 4, 1);
        // Both number their nodes the same way, as apps do.
        let build = |label: &str| {
            vec![
                create(1, NodeKind::Box),
                create(2, NodeKind::Text),
                text(2, label),
                append(1, 2),
                append(0, 1),
                Mutation::Listen {
                    id: 2,
                    kind: EventKind::Click,
                },
            ]
        };
        let a = first.translate(build("first")).unwrap();
        let b = second.translate(build("second")).unwrap();
        let (a1, a2) = (ID_BASE, ID_BASE + 1);
        assert_eq!(
            a,
            [
                create(a1, NodeKind::Box),
                create(a2, NodeKind::Text),
                text(a2, "first"),
                append(a1, a2),
                append(2, a1),
                Mutation::Listen {
                    id: a2,
                    kind: EventKind::Click
                },
            ]
        );
        // The browser, which has one tree, takes both.
        page.apply(a).unwrap();
        page.apply(b).unwrap();
        assert_eq!(page.node(2).unwrap().children, [a1]);
        let b1 = ID_BASE + ID_SPAN;
        assert_eq!(page.node(4).unwrap().children, [5, b1]);
        assert_eq!(page.node(b1 + 1).unwrap().text, "second");
        assert_eq!((first.nodes(), second.nodes()), (2, 2));

        // An event for a node of the page finds the island and its number.
        assert_eq!(island_of(a2), Some(0));
        assert_eq!(island_of(b1 + 1), Some(1));
        assert_eq!(island_of(3), None);
        assert_eq!(first.island_id(a2), Some(2));
        assert_eq!(first.island_id(b1), None);
        assert_eq!(first.island_id(2), None);
        assert!(first.listens(2, EventKind::Click));
        assert!(!first.listens(1, EventKind::Click));
        assert!(!first.listens(0, EventKind::Click));

        // A node that goes takes its number with it, and what was in it.
        let gone = first.translate(vec![Mutation::Remove { id: 1 }]).unwrap();
        assert_eq!(gone, [Mutation::Remove { id: a1 }]);
        assert_eq!(first.island_id(a2), None);
        assert_eq!(first.nodes(), 0);
        page.apply(gone).unwrap();
        // The island's number is free again; the page's is a new one.
        let again = first.translate(vec![create(2, NodeKind::Text)]).unwrap();
        assert_eq!(again, [create(ID_BASE + 2, NodeKind::Text)]);
        page.apply(again).unwrap();
    }

    #[test]
    fn an_island_can_change_only_what_it_made() {
        let page = page();
        let refused = |batch: Vec<Mutation>| {
            let mut island = graft(&page, 2, 0);
            island
                .translate(vec![create(1, NodeKind::Box), append(0, 1)])
                .unwrap();
            island.translate(batch).unwrap_err()
        };
        // The node it was given is the page's, not its own.
        let style = vec![StyleProp::Opacity(0.0)];
        for change in [
            Mutation::SetStyle { id: 0, style },
            Mutation::Remove { id: 0 },
            Mutation::SetLink {
                id: 0,
                url: Some("https://elsewhere.example/".into()),
            },
            Mutation::Listen {
                id: 0,
                kind: EventKind::Click,
            },
            append(1, 0),
            Mutation::InsertBefore {
                parent: 0,
                child: 1,
                before: 0,
            },
        ] {
            assert_eq!(refused(vec![change.clone()]), NOT_ITS_OWN, "{change:?}");
        }
        // The document's nodes, and the other island's, are not there for
        // it at all: not by their own numbers, nor by the page's for them.
        for id in [3, 4, 5, ID_BASE, ID_BASE + ID_SPAN] {
            for change in [
                text(id, "mine now"),
                Mutation::Remove { id },
                append(1, id),
                append(id, 1),
            ] {
                assert_eq!(
                    refused(vec![change.clone()]),
                    format!("node {id} does not exist"),
                    "{change:?}"
                );
            }
        }
        // Its own mistakes are told in its own numbers.
        assert_eq!(
            refused(vec![create(1, NodeKind::Text)]),
            "node 1 already exists"
        );
        assert_eq!(
            refused(vec![create(0, NodeKind::Text)]),
            "node 0 already exists"
        );
        assert_eq!(refused(vec![text(1, "x")]), "node 1 cannot have text");
        assert_eq!(
            refused(vec![create(2, NodeKind::Text), append(2, 1)]),
            "node 2 cannot have children"
        );
        assert_eq!(
            refused(vec![append(1, 1)]),
            "node 1 cannot be placed inside itself"
        );
    }

    #[test]
    fn an_island_is_held_to_the_pages_depth_and_never_given_a_number_in_use() {
        // The document used a number from the island's range itself.
        let mut page = page();
        page.apply(vec![create(ID_BASE, NodeKind::Text), append(1, ID_BASE)])
            .unwrap();
        let mut island = graft(&page, 2, 0);
        let made = island.translate(vec![create(1, NodeKind::Box)]).unwrap();
        assert_eq!(made, [create(ID_BASE + 1, NodeKind::Box)]);

        // Depth is counted from the top of the page, not of the island.
        let mut page = Tree::new();
        let mut batch = Vec::new();
        for id in 1..=200 {
            batch.extend([create(id, NodeKind::Box), append(id - 1, id)]);
        }
        page.apply(batch).unwrap();
        let mut island = graft(&page, 200, 0);
        let mut batch = Vec::new();
        for id in 1..=100 {
            batch.extend([create(id, NodeKind::Box), append(id - 1, id)]);
        }
        let error = island.translate(batch).unwrap_err();
        assert!(error.starts_with("the tree is nested more than"), "{error}");

        // Only a node with children can be given to an app.
        assert!(Graft::new(&page, 0, ids_of(0)).is_err());
        assert!(Graft::new(&page, 999, ids_of(0)).is_err());
        let last = ids_of(crate::document::MAX_ISLANDS - 1);
        assert_eq!(last.end, NodeId::MAX);
    }
}
