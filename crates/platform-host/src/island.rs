//! Islands: apps that are given part of a document's page.
//!
//! An island is an app like any other, and thinks it has a page: it numbers
//! its nodes as it likes and puts them in its root, node 0. Here its changes
//! are rewritten into the page's numbering before the browser sees them
//! ([`Graft`]): its root is the document's node it was given, and each node
//! it creates gets a number from a range kept for that island, which the
//! document's own nodes and other islands' never have.
//!
//! The rewriting is also where an island is held to its part of the page.
//! It may change the nodes it created, and which of them are in the node it
//! was given. It may not change that node itself, and it has no way to name
//! any other: a number it did not create is no node at all.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::document::{Island, check_islands};
use crate::tree::{MAX_NODES, Mutation, NodeId, ROOT, Tree, TreeError, kind_of};
use crate::{AppHandle, AppHost, AppUpdate, Event, EventKind, NodeKind, Request, Response, start};

/// Where the numbers given to islands' nodes begin. Each island of a page
/// has [`ID_SPAN`] of them; sixteen islands use up the rest of the numbers.
pub(crate) const ID_BASE: NodeId = 0x8000_0000;
pub(crate) const ID_SPAN: NodeId = 0x0800_0000;

/// The numbers kept for the nodes of a page's island number `index`.
pub(crate) fn ids_of(index: usize) -> Range<NodeId> {
    let start = ID_BASE + ID_SPAN * index as NodeId;
    start..start.saturating_add(ID_SPAN - 1)
}

/// Which island of a page the node numbered `id` would belong to, if it was
/// made by one.
pub(crate) fn island_of(id: NodeId) -> Option<usize> {
    let index = id.checked_sub(ID_BASE)? / ID_SPAN;
    Some(index as usize)
}

/// One island's part of a page: what the island has built there, and how
/// its numbers for nodes map to the page's.
pub(crate) struct Graft {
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
    pub(crate) fn new(page: &Tree, mount: NodeId, ids: Range<NodeId>) -> Result<Self, String> {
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
    pub(crate) fn nodes(&self) -> usize {
        self.built.len() - self.outside
    }

    /// The island's own number for a node of the page, if it made it.
    pub(crate) fn island_id(&self, page_id: NodeId) -> Option<NodeId> {
        self.to_island.get(&page_id).copied()
    }

    /// Whether the island's node `id` is there and listens for `kind`.
    pub(crate) fn listens(&self, id: NodeId, kind: EventKind) -> bool {
        let page_id = self.to_page.get(&id);
        page_id.is_some_and(|&page_id| self.built.listens(page_id, kind))
    }

    /// Rewrites one commit of the island's into the page's numbers. An
    /// error is why the island must be stopped: the commit, and anything
    /// more from the island, is not to be passed on.
    pub(crate) fn translate(&mut self, batch: Vec<Mutation>) -> Result<Vec<Mutation>, String> {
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Keeps an event for an app that has not started, up to `most` of them.
pub(crate) fn keep_event(kept: &mut Vec<(NodeId, Event)>, node: NodeId, event: Event, most: usize) {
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
const MAX_KEPT_EVENTS: usize = 256;

/// The islands of one document: which have started, and what is being
/// waited for on behalf of the rest.
#[derive(Default)]
pub(crate) struct Islands {
    /// As the document named them. An island's place here is its number.
    named: Vec<Island>,
    /// Where each has got to, in the same order.
    slots: Vec<Slot>,
    /// The components asked for, by the address the document gave.
    components: HashMap<String, Component>,
    /// Set once the document is whole, which is when islands may start.
    page: Option<Arc<Mutex<Page>>>,
}

struct Slot {
    state: SlotState,
    /// Events from before the island started, in its own numbers.
    kept: Vec<(NodeId, Event)>,
}

enum SlotState {
    /// Its component, or the end of the document, is still to come.
    Waiting,
    Started(Arc<Shared>),
    /// It could not be had. The document's part of the page stays.
    GaveUp,
}

enum Component {
    Asked,
    Arrived(Vec<u8>),
    /// It could not be fetched, which has been said once.
    Missing,
}

/// What a page's islands share.
struct Page {
    /// The document's own nodes, those that are still there.
    tree: Tree,
    /// How many nodes the islands have made between them, so that together
    /// with the document's they stay within what one tree may hold.
    island_nodes: usize,
    /// Requests that are waiting for an answer, by the number the browser
    /// knows each by: whose it is, and that island's own number for it.
    requests: HashMap<u32, (usize, u32)>,
    next_request: u32,
}

/// What an island's thread and the process's own share about it.
struct Shared {
    state: Mutex<State>,
    /// The running app. Taken away to end it.
    app: Mutex<Option<AppHandle>>,
}

struct State {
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

impl Islands {
    pub(crate) fn is_empty(&self) -> bool {
        self.named.is_empty()
    }

    /// Forgets every island, ending those that run.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Takes the islands a document has named so far (`named` only ever
    /// grows), and gives the addresses to ask the browser for: each one
    /// once.
    pub(crate) fn note(&mut self, named: &[Island]) -> Vec<String> {
        let mut wanted = Vec::new();
        for island in named.iter().skip(self.named.len()) {
            let state = match self.components.get(&island.url) {
                Some(Component::Missing) => SlotState::GaveUp,
                Some(_) => SlotState::Waiting,
                None => {
                    self.components.insert(island.url.clone(), Component::Asked);
                    wanted.push(island.url.clone());
                    SlotState::Waiting
                }
            };
            let kept = Vec::new();
            self.slots.push(Slot { state, kept });
            self.named.push(island.clone());
        }
        wanted
    }

    /// Takes the browser's answer about the component at `url`. Returns
    /// what there is to say about it, if anything.
    pub(crate) fn arrived(&mut self, url: &str, found: bool, payload: Vec<u8>) -> Option<String> {
        // One that was not asked for, or came twice, is ignored.
        let component = self.components.get_mut(url)?;
        if !matches!(component, Component::Asked) {
            return None;
        }
        if found {
            *component = Component::Arrived(payload);
            return None;
        }
        *component = Component::Missing;
        for (island, slot) in self.named.iter().zip(&mut self.slots) {
            if island.url == url {
                slot.state = SlotState::GaveUp;
                slot.kept.clear();
            }
        }
        let why = String::from_utf8_lossy(&payload);
        Some(format!(
            "The app `{url}` for part of the page could not be loaded: {why}"
        ))
    }

    /// Called when the document is whole, with the page it built: checks
    /// its islands against it and takes the page into their keeping.
    pub(crate) fn begin(&mut self, tree: &mut Tree) -> Result<(), String> {
        if self.page.is_some() {
            return Ok(());
        }
        check_islands(tree, &self.named)?;
        self.page = Some(Arc::new(Mutex::new(Page {
            tree: std::mem::take(tree),
            island_nodes: 0,
            requests: HashMap::new(),
            next_request: 0,
        })));
        Ok(())
    }

    /// Starts every island that can be started now: the document is whole
    /// and the island's component has arrived. Each is an app of its own,
    /// told it was loaded from `url`, the page's address.
    pub(crate) fn start_ready(&mut self, host: &(impl AppHost + Clone), url: &str) {
        let Some(page) = &self.page else {
            return;
        };
        for (index, (island, slot)) in self.named.iter().zip(&mut self.slots).enumerate() {
            let component = match (&slot.state, self.components.get(&island.url)) {
                (SlotState::Waiting, Some(Component::Arrived(component))) => component,
                _ => continue,
            };
            let graft = match Graft::new(&lock(page).tree, island.node, ids_of(index)) {
                Ok(graft) => graft,
                Err(why) => {
                    slot.state = SlotState::GaveUp;
                    slot.kept.clear();
                    host.update(AppUpdate::Notice(format!(
                        "The app `{}` for part of the page was not started: {why}",
                        island.url
                    )));
                    continue;
                }
            };
            let shared = Arc::new(Shared {
                state: Mutex::new(State {
                    graft,
                    phase: Phase::Starting(Vec::new()),
                    took_over: false,
                    counted: 0,
                }),
                app: Mutex::new(None),
            });
            let app = start(
                component.clone(),
                url.to_owned(),
                IslandHost {
                    inner: host.clone(),
                    url: island.url.clone(),
                    index,
                    mount: island.node,
                    page: page.clone(),
                    shared: shared.clone(),
                },
            );
            app.send_kept(std::mem::take(&mut slot.kept));
            // It may have failed already, on its own thread.
            let state = lock(&shared.state);
            if !matches!(state.phase, Phase::Stopped) {
                *lock(&shared.app) = Some(app);
            }
            drop(state);
            slot.state = SlotState::Started(shared);
        }
        // A component nobody is waiting for any more is let go.
        let (named, slots) = (&self.named, &self.slots);
        self.components.retain(|url, component| {
            let waiting = |(island, slot): (&Island, &Slot)| {
                island.url == *url && matches!(slot.state, SlotState::Waiting)
            };
            !matches!(component, Component::Arrived(_)) || named.iter().zip(slots).any(waiting)
        });
    }

    /// Passes an event for a node of the page to the island it is for.
    /// `tree` is the page while the document is still arriving.
    pub(crate) fn event(&mut self, tree: &Tree, node: NodeId, event: Event) {
        // A node an island made: the island knows it by its own number.
        let made_by = island_of(node).and_then(|index| self.slots.get(index));
        if let Some(Slot {
            state: SlotState::Started(shared),
            ..
        }) = made_by
        {
            let own = lock(&shared.state).graft.island_id(node);
            if let Some(own) = own {
                if let Some(app) = &*lock(&shared.app) {
                    app.send_event(own, event);
                }
                return;
            }
        }
        // A node the document made. If it is in an island's part of the
        // page and listens, it stands for a node the island will make: the
        // one numbered as far from the island's root as this is from the
        // node the island was given.
        let page = self.page.as_ref().map(|page| lock(page));
        let tree = page.as_ref().map_or(tree, |page| &page.tree);
        if !tree.listens(node, kind_of(&event)) {
            return;
        }
        let mut found = None;
        let mut outer = tree.parent(node);
        for _ in 0..tree.len() {
            let Some(id) = outer else { break };
            found = self.named.iter().position(|island| island.node == id);
            if found.is_some() {
                break;
            }
            outer = tree.parent(id);
        }
        let Some(index) = found else {
            return;
        };
        let Some(own) = node.checked_sub(self.named[index].node) else {
            return;
        };
        let slot = &mut self.slots[index];
        match &slot.state {
            SlotState::Waiting => keep_event(&mut slot.kept, own, event, MAX_KEPT_EVENTS),
            // Started, and perhaps not yet in its part of the page. It is
            // given the event when it is, if it listens for it then.
            SlotState::Started(shared) => {
                if let Some(app) = &*lock(&shared.app) {
                    app.send_kept(vec![(own, event)]);
                }
            }
            SlotState::GaveUp => {}
        }
    }

    /// Passes on the browser's answer to a request one of the islands made.
    pub(crate) fn response(&self, id: u32, response: Result<Response, String>) {
        let Some(page) = &self.page else {
            return;
        };
        let Some((index, own)) = lock(page).requests.remove(&id) else {
            return;
        };
        if let Some(Slot {
            state: SlotState::Started(shared),
            ..
        }) = self.slots.get(index)
            && let Some(app) = &*lock(&shared.app)
        {
            app.send_response(own, response);
        }
    }
}

impl Drop for Islands {
    fn drop(&mut self) {
        // An island's thread holds what is shared about it, so its app has
        // to be taken out for the thread to end.
        for slot in &self.slots {
            if let SlotState::Started(shared) = &slot.state {
                lock(&shared.app).take();
            }
        }
    }
}

/// What an island is given: what any app is, with its changes rewritten
/// into its part of the page, and its start-up held back until it can
/// replace what the document put there in one go.
struct IslandHost<H> {
    inner: H,
    /// Where its component is, as the document wrote it.
    url: String,
    /// Its number among the page's islands.
    index: usize,
    /// The node it was given.
    mount: NodeId,
    page: Arc<Mutex<Page>>,
    shared: Arc<Shared>,
}

impl<H: AppHost> IslandHost<H> {
    /// Ends the island. What it has put on the page stays as it is; the
    /// rest of the page is not touched.
    fn stop(&self, state: &mut State, reason: &str) {
        if matches!(state.phase, Phase::Stopped) {
            return;
        }
        state.phase = Phase::Stopped;
        lock(&self.shared.app).take();
        let url = &self.url;
        self.inner.update(AppUpdate::Notice(match state.took_over {
            true => format!("The app `{url}` for part of the page stopped: {reason}"),
            false => format!(
                "The app `{url}` for part of the page stopped before it took over: {reason}"
            ),
        }));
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

const TOO_MANY_NODES: &str = "the page would have more nodes than a page may";

impl<H: AppHost> AppHost for IslandHost<H> {
    fn update(&self, update: AppUpdate) {
        let mut state = lock(&self.shared.state);
        let batch = match update {
            AppUpdate::Commit(batch) => batch,
            AppUpdate::Stopped(reason) => return self.stop(&mut state, &reason),
            // What an island says is its page's to pass on.
            said @ AppUpdate::Said(..) => {
                drop(state);
                return self.inner.update(said);
            }
            // Not something an app says for itself.
            AppUpdate::Takeover(_)
            | AppUpdate::Notice(_)
            | AppUpdate::Lost
            | AppUpdate::Owner { .. }
            | AppUpdate::Paused(_)
            | AppUpdate::Memory(_)
            | AppUpdate::Resumed
            | AppUpdate::Answered(_)
            | AppUpdate::Breakpoints(_)
            | AppUpdate::Started(_)
            | AppUpdate::Called(_)
            | AppUpdate::Profiling(_)
            | AppUpdate::Profile(_)
            | AppUpdate::Heard(_)
            | AppUpdate::Session(_) => return,
        };
        if matches!(state.phase, Phase::Stopped) {
            return;
        }
        let changes = match state.graft.translate(batch) {
            Ok(changes) => changes,
            Err(why) => return self.stop(&mut state, &why),
        };
        if let Phase::Starting(gathered) = &mut state.phase {
            return gathered.extend(changes);
        }
        let mut page = lock(&self.page);
        let others = page.island_nodes - state.counted;
        let own = state.graft.nodes();
        if page.tree.len() + others + own > MAX_NODES {
            drop(page);
            return self.stop(&mut state, TOO_MANY_NODES);
        }
        page.island_nodes = others + own;
        state.counted = own;
        drop(page);
        self.inner.update(AppUpdate::Commit(changes));
    }

    fn started(&self) {
        let mut state = lock(&self.shared.state);
        let Phase::Starting(changes) = &mut state.phase else {
            return;
        };
        let changes = std::mem::take(changes);
        // What the document put there goes, and what the island built
        // comes, in one step.
        let mut page = lock(&self.page);
        let theirs = match page.tree.node(self.mount) {
            Some(node) => node.children.clone(),
            None => Vec::new(),
        };
        let going: usize = theirs.iter().map(|&id| count(&page.tree, id)).sum();
        let own = state.graft.nodes();
        if page.tree.len() - going + page.island_nodes + own > MAX_NODES {
            drop(page);
            return self.stop(&mut state, TOO_MANY_NODES);
        }
        let mut batch: Vec<Mutation> = theirs
            .into_iter()
            .map(|id| Mutation::Remove { id })
            .collect();
        // They are the document's nodes and children of one node, so they
        // can be removed.
        let _ = page.tree.apply(batch.clone());
        page.island_nodes += own;
        drop(page);
        state.counted = own;
        state.took_over = true;
        state.phase = Phase::Catching;
        batch.extend(changes);
        self.inner.update(AppUpdate::Commit(batch));
        self.inner.update(AppUpdate::Owner {
            node: self.mount,
            app: self.url.clone(),
        });
    }

    fn accepts_kept(&self, node: NodeId, event: &Event) -> bool {
        let state = lock(&self.shared.state);
        matches!(state.phase, Phase::Catching | Phase::Running)
            && state.graft.listens(node, kind_of(event))
    }

    fn kept_events_done(&self) {
        let mut state = lock(&self.shared.state);
        if matches!(state.phase, Phase::Catching) {
            state.phase = Phase::Running;
        }
    }

    fn fetch(&self, id: u32, request: Request) {
        // Islands number their requests without regard to each other; the
        // browser is given a number that is this one's alone.
        let mut page = lock(&self.page);
        let known_as = loop {
            let number = page.next_request;
            page.next_request = number.wrapping_add(1);
            if !page.requests.contains_key(&number) {
                break number;
            }
        };
        page.requests.insert(known_as, (self.index, id));
        drop(page);
        self.inner.fetch(known_as, request);
    }

    fn storage_get(&self, key: &str) -> Option<Vec<u8>> {
        self.inner.storage_get(key)
    }

    fn storage_set(&self, key: String, value: Vec<u8>) -> Result<(), String> {
        self.inner.storage_set(key, value)
    }

    fn storage_remove(&self, key: &str) {
        self.inner.storage_remove(key);
    }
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
