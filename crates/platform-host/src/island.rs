//! Islands: apps that are given part of a document's page.
//!
//! What an island may do to its part of the page, and how its changes are
//! rewritten into the page's numbers, is `platform_core::island`, which a
//! web page showing the document uses too. Here are the apps themselves:
//! which have started, each on a thread of its own, and what is being
//! waited for on behalf of the rest.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use platform_core::island::{Part, Whole, ids_of, island_of};

use crate::document::{Island, check_islands};
use crate::tree::{NodeId, Tree, kind_of};
use crate::{AppHandle, AppHost, AppUpdate, Event, Request, Response, start};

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
    /// The document's page, and how much the islands have added to it.
    whole: Whole,
    /// Requests that are waiting for an answer, by the number the browser
    /// knows each by: whose it is, and that island's own number for it.
    requests: HashMap<u32, (usize, u32)>,
    next_request: u32,
}

/// What an island's thread and the process's own share about it.
struct Shared {
    state: Mutex<Part>,
    /// The running app. Taken away to end it.
    app: Mutex<Option<AppHandle>>,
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
            whole: Whole::new(std::mem::take(tree)),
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
            let part = match Part::new(&lock(page).whole.tree, island.node, ids_of(index)) {
                Ok(part) => part,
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
                state: Mutex::new(part),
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
            if !state.stopped() {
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
            let own = lock(&shared.state).island_id(node);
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
        let tree = page.as_ref().map_or(tree, |page| &page.whole.tree);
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
    fn stop(&self, state: &mut Part, reason: &str) {
        let Some(took_over) = state.stop() else {
            return;
        };
        lock(&self.shared.app).take();
        let url = &self.url;
        self.inner.update(AppUpdate::Notice(match took_over {
            true => format!("The app `{url}` for part of the page stopped: {reason}"),
            false => format!(
                "The app `{url}` for part of the page stopped before it took over: {reason}"
            ),
        }));
    }
}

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
        let shown = state.commit(batch, &mut lock(&self.page).whole);
        match shown {
            Ok(Some(changes)) => self.inner.update(AppUpdate::Commit(changes)),
            Ok(None) => {}
            Err(why) => self.stop(&mut state, &why),
        }
    }

    fn started(&self) {
        let mut state = lock(&self.shared.state);
        // What the document put there goes, and what the island built
        // comes, in one step.
        let shown = state.started(&mut lock(&self.page).whole);
        match shown {
            Ok(Some(batch)) => {
                self.inner.update(AppUpdate::Commit(batch));
                self.inner.update(AppUpdate::Owner {
                    node: self.mount,
                    app: self.url.clone(),
                });
            }
            Ok(None) => {}
            Err(why) => self.stop(&mut state, &why),
        }
    }

    fn accepts_kept(&self, node: NodeId, event: &Event) -> bool {
        lock(&self.shared.state).accepts_kept(node, event)
    }

    fn kept_events_done(&self) {
        lock(&self.shared.state).kept_events_done();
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
