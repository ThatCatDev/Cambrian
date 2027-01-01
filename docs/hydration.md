# Hydration, and why Cambrian needs less of it

On the web, a page that is rendered on a server and then made interactive in the browser has to be *hydrated*. Cambrian has a step that does the same job, an app [taking a document's page over](documents.md#a-page-its-app-takes-over), and it has less to do. This page says what hydration is, which of its jobs are not there in Cambrian and why, and what still has to be paid.

React is the comparison throughout, because its documentation says precisely what it does. What is said of React here is taken from the pages listed [at the end](#reacts-pages-this-was-checked-against), as they stood on 2027-01-01.

![From the first byte to a page that answers: React's server rendering and hydration, and a Cambrian document with its app](images/hydration-timelines.svg)

## What hydration is

A React app is components: functions that return a description of the interface. In the browser, React calls them, keeps a tree of what they returned, and makes DOM elements to match.

With server rendering the same components are called on the server first, and what they describe is sent as HTML. The browser shows that HTML as it arrives, before any script has loaded. That is what server rendering is for: the page can be read sooner, and it can be read by something that runs no script at all.

The HTML is only elements, though. The handlers are functions in the script, and the state is in React's tree, and neither is in the HTML. So when the script has loaded, the page calls `hydrateRoot`, and React:

1. **Renders the components again**, in the browser, to build its own tree.
2. **Attaches to the elements that are already there**, and does not make new ones.
3. **Attaches the event handlers**.

React's own words for it: "This process of rendering your components and attaching event handlers is known as 'hydration'."

Four things follow from that.

- **The two renders have to agree.** `hydrateRoot` "expects the rendered content to be identical with the server-rendered content". The causes of a difference that React lists are whitespace around the HTML, checks such as `typeof window !== 'undefined'`, browser-only APIs, and "rendering different data on the server and the client".
- **A difference is a fault, and it is not always put right.** React warns of it in development. It "recovers from some hydration errors", and says that "in the best case, they'll lead to a slowdown; in the worst case, event handlers can get attached to the wrong elements". It gives no promise that a differing attribute will be patched, because checking all the markup would cost too much. A difference that cannot be avoided, such as a time, can be silenced on one element with `suppressHydrationWarning`, and then the text is left as the server wrote it.
- **The data is needed twice.** The browser's render has to be given what the server's was given, or the two differ. So what the server used is sent a second time, beside the HTML that was made from it. React's example puts it in an inline script (`window.assetMap = …`) and reads it back when it hydrates.
- **Until it is done, a press finds no handler.** Links and forms are HTML's own and work at once. A handler written in a component does not exist in the page until React has attached it. React's reference pages promise no replay of what was pressed before then.

### What newer React does about the cost

React 18 and later make hydration cheaper and less of a wait. They do not remove it.

- **Streaming.** The server sends the part of the page outside any `<Suspense>` boundary first, with each boundary's fallback, and sends the rest as its data comes, with a small inline script that puts it in place. HTML is revealed before React has loaded in the browser.
- **Selective hydration.** A page is hydrated a boundary at a time and not all at once, so a part whose code has loaded need not wait for the rest. React "prioritizes the most urgent part of the screen based on the user interaction": a click on a part not yet hydrated has that part hydrated first. This is described in the React working group's overview and not in the reference pages, and a later note there says that replaying events was since removed for most cases.
- **Server Components.** A Server Component runs ahead of time, at build time or for each request, and only its output is sent. Its code is not in the bundle, so nothing of it is rendered again in the browser. It cannot use interactive APIs such as `useState`. The parts that are interactive are Client Components, and those are still in the bundle and still hydrated.

### What React gets for it

Server rendering with hydration gives one set of components that runs in both places, a page that any web browser shows before script loads, and all of the web: HTML's own links and forms, search engines, every device. Cambrian's documents are read by Cambrian, and by [other browsers](other-browsers.md) only through a script. That is not a like-for-like trade, and this page does not say it is.

## What Cambrian does instead

A [document](documents.md) can name an app. The document is shown as it arrives. The app is fetched meanwhile, started, and given the page.

1. **The document arrives and is shown.** It is read in the origin's app process, which sends the shell the same commits an app would. The process keeps a copy of the tree the document built (`Document::tree` in `crates/platform-host/src/process.rs`).
2. **The app is asked for.** The process tells the shell which app the document names (`WantsApp`). The shell fetches it, from the page's own origin only.
3. **Presses are kept.** An event on a node that listens for it goes to the app process. No app is running, so it is put in a queue (`keep_event` in `crates/platform-core/src/island.rs`).
4. **The app starts into a shadow tree.** When the document has all arrived and the app has too, the app is started (`take_over`). What it commits while its start-up runs is applied to a new tree in the app process and is not sent on.
5. **The two trees are compared.** When start-up ends (`TakingOver::started`), the shadow tree is compared with the document's, whole: every node by its number, with its kind, text, style and what it listens for.
   - **Equal:** nothing is sent. Nothing on screen changes. The Console says "The page's app took over. It built the page the document showed."
   - **Different:** the app's changes are sent as one `Takeover` step, and the shell builds the page anew from them.
6. **The kept presses are given to the app**, oldest first, each only if its node is in the app's tree and still listens. From then on the app is an app like any other.

![How an app takes a document's page over: its tree is compared with the document's, and the page changes only if they differ](images/hydration-takeover.svg)

The node numbers in the picture are for show.

## The jobs that are not there

### No second tree to rebuild in the page

React hydrates because there are two representations. HTML is what was sent; React's tree is what the app works with; the second has to be rebuilt and matched to the first, element by element.

In Cambrian there is one. A document is "the tree an app would build, written down as data": the same changes an app's commits are made of, applied through the path apps already use. The tree is the browser's, not the app's, and the app never holds a node. It names a node by a plain number that it chose itself. So nothing has to be found in the page and tied to an object in the app. An app that built the same tree already has the right numbers.

### No attaching of listeners

In React a handler is a function, and it has to be attached in the browser. In Cambrian the tree says which nodes are for the app: `listens=click` in a document is the same mark an app sets when it asks for clicks. The browser sees the press, looks at the mark, and tells the app the node's number. The app looks the number up in its own state.

So the document's button "listens" from the moment it is shown. Until the app runs, what it hears is kept.

### A difference is not a fault

React asks that the two renders agree, and treats a difference as a bug to be fixed, because it attaches to the old elements on the belief that they are right.

Cambrian does not attach to the old page. It compares the two trees and, if they differ, replaces the document's with the app's in one step. The page is never half one and half the other. What the browser holds about a node, where it is scrolled to and what was typed in it, stays with the node of the same number. The Console lists the nodes that differed, as something an author may want to know, not as an error.

The comparison is cheap because it is exact. Two trees are equal or they are not, and no node has to be matched with another by guessing.

### The data is not sent a second time

`browser-doc render app.wasm <url> page.pagec` runs the app's start-up ahead of time and writes down two things: the changes it committed, and what it was told while it made them. That is the random numbers it took, each reading of the clock, and the answer to each request (`Recording` in `crates/platform-core/src/replay.rs`).

In the browser the app is started with the same answers, in the same order, so it builds the same tree. A request that was answered in the recording is not made again. The answers the page was rendered from are the app's data, and they are in the document once. When start-up is over the app gets real answers.

### Code need not run for a reader

`app counter.wasm start=first-use` holds the app back until there is a kept event (`Document::ready`). The app is fetched, but a visit that only reads never starts it.

React's nearest thing is a Server Component, whose code never reaches the browser at all. Its reference pages describe no way to leave a Client Component that the server rendered unhydrated until it is used.

### An app can have only a box

A document can give single boxes to apps and keep the rest ([islands](documents.md#islands-apps-in-parts-of-a-page)). The rest of the page has no code behind it and nothing to take over. Each island app has its own node numbers, rewritten into the page's, and one that stops leaves the document and the other islands as they were.

## What is not free

Cambrian needs less hydration, not none.

- **The app still downloads, is made ready and runs its start-up.** The state an app works with is in its memory, and the only way it gets there is by running `init`. So start-up runs twice: once where the document was rendered, once in the browser. [Starting an app fast](starting-fast.md) has what the download and the compile cost. Hydration's first job, running the code to build its state, is still here. What is gone is the matching afterwards.
- **The comparison needs a whole start-up first.** Nothing of the app shows until its start-up has finished, and the shadow tree is held in the app process beside the document's until then.
- **The app starts only when the document has ended.** A long document is read as it arrives, but its app waits for the last byte.
- **A page that differs is built anew.** That is one step and not a failure, but it is a change on screen, and a reader may see it.
- **Replay covers what was recorded, and no more.** The origin's store is not recorded: the app reads the real one, since the server could not know it. Whatever the app builds from the store can differ from the document. A recording holds at most 64 answered requests, 4,096 readings of the clock and 64 KiB of random numbers. And an app that makes a secret from random numbers during start-up would get numbers its server already knows, so such an app should make it later or not be rendered ahead of time.
- **The queue is bounded.** At most 256 events are kept. Of sizes and pointer positions only the newest for a node is kept. A kept press is dropped if the app's tree has no such node, or the node no longer listens. If the app cannot be loaded, the kept events are dropped and the document stays as it is. An app that stops during its start-up also leaves the document's page where it is.
- **`start=first-use` moves the wait to the first press.** The app is compiled when it is started, so on a first visit the first press waits for the compile and the start-up. On a later visit the compiled code is kept and only start-up is left.
- **Islands have less of this.** An island always replaces what the document put in its box, even when it builds the same thing, and what was typed in a field there is lost. An island starts as soon as it can: there is no `start=first-use` for it. See [Current limits](limits.md).
- **Starting from a snapshot is not built.** Saving the app's memory after start-up, and starting from that, would remove the second start-up. It was tried. It freezes whatever start-up was told (the stored count, the random seed, the clock), loses requests made during start-up, and for apps the size of the examples saves almost nothing: 91 µs to instantiate and start the Rust counter against 70 µs from its snapshot, with the compile the same either way. [Documents](documents.md#starting-from-a-snapshot-tried-not-built-in) has all of it.
- **In another browser there is less again.** There the page is HTML made by a script, and the script itself has to load before a document shows. An app that takes a document over starts afresh, with no replay, and its first commit builds the page anew whether or not it is the same (`taking_over` in `web/src/lib.rs`). A press made before the page's app has started is not kept for it (`clicked` in `web/cambrian.js`); presses on an island are. See [In other browsers](other-browsers.md#what-is-not-the-same).

## Side by side

| Job | React: server rendering and hydration | Cambrian: a document and its app |
| --- | --- | --- |
| Show the page before code runs | The server's HTML, shown by the web browser as it arrives | The document, shown by the browser as it arrives |
| What was sent | HTML: a different thing from the tree React keeps | The changes an app would make: the same thing |
| Build the app's state | The components render again in the browser | The app's start-up runs again in the browser |
| Tie the app to what is on screen | React attaches to the elements that are there, which must match its render | Nothing to do: nodes are numbers the app chose |
| Event handlers | Attached to the elements during hydration | Not attached. `listens=` is in the tree, and the browser tells the app the node's number |
| A press before the code is ready | No handler yet. Links and forms work | Kept, up to 256, and given to the app after it takes over |
| The two renders differ | A bug to fix. React recovers from some; handlers can end up on the wrong elements | The app's tree replaces the document's in one step. The Console lists what differed |
| Data the first render used | Sent again beside the HTML, for the browser's render | Recorded in the document once, and replayed to the app as it starts |
| Time and random numbers | A cause of mismatches, to be avoided or silenced | Recorded and replayed |
| A visit that only reads | Server Components send no code. Client Components are hydrated | With `start=first-use` the app is fetched and never started |
| Part of a page | Hydrated a `<Suspense>` boundary at a time. Server Components are not hydrated | Islands: only the boxes given to apps have code |
| Skipping the second run | Not for Client Components | Not built. A snapshot was tried |

## The counter, step by step

The document from [Documents](documents.md#a-page-its-app-takes-over):

```text
document 1
app counter.wasm
row gap=8 {
    "0"
    "Add one" role=button listens=click
}
```

1. The first bytes arrive. The browser shows `0` and a button. No code has run.
2. The browser is told the page wants `counter.wasm`, and fetches it.
3. The reader presses "Add one". The button listens for clicks, so the press goes to the app process, where it is kept.
4. The app arrives and its start-up runs. It builds a row, a text and a button into the shadow tree.
5. The trees are compared.
   - If they are equal, nothing is sent. The page the reader is looking at is now the app's, and not a pixel has changed.
   - If they differ, the app's page replaces the document's in one step.
6. The kept press is given to the app. It adds one and commits. The page says `1`.

Trees are equal only if every node is the same, number and style included, so the document that comes out equal is the one made from the app:

```sh
browser-doc render counter.wasm https://example.org/counter.wasm counter.pagec
```

A document written by hand, like the one above, will most likely differ in some detail, and be replaced in step 5. That works too; it is only not invisible.

The examples have both kinds. `examples/docs/counter.page` is written by hand: it shows "…" where the count will be, and the Rust counter replaces it. `examples/build.sh` also renders `counter-rs.pagec` and `sketch-rs.pagec` from their apps with `browser-doc render`.

The Rust counter shows where replay stops. It keeps its count in the origin's store. Rendered ahead of time with an empty store, it builds `0`. For a reader whose store says 41, the app builds `41`, the trees differ, and the page goes from `0` to `41` in one step. The store is the one input that is not recorded.

In React the same page would send the HTML for `0` and a button, then the script for the counter, then render the counter again to find the button and attach its handler. A count kept in the browser's own storage could not be known to the server either, and reading it during the first render in the browser is the "rendering different data" mismatch.

## React's pages this was checked against

- [`hydrateRoot`](https://react.dev/reference/react-dom/client/hydrateRoot): what hydration attaches, that the output must be identical, the causes of mismatches, what React does about them, `suppressHydrationWarning`.
- [`renderToPipeableStream`](https://react.dev/reference/react-dom/server/renderToPipeableStream): the shell, streaming, errors on the server, and passing the server's data to the browser's render.
- [`<Suspense>`](https://react.dev/reference/react/Suspense): fallbacks in streamed HTML, and that streaming and selective hydration are built on it.
- [Server Components](https://react.dev/reference/rsc/server-components): that they render ahead of time, are not in the bundle and cannot use interactive APIs.
- [React v18.0](https://react.dev/blog/2022/03/29/react-v18): the streaming renderer, selective hydration, and recoverable errors in hydration.
- [New Suspense SSR Architecture in React 18](https://github.com/reactwg/react-18/discussions/37), from the React working group: the definition of hydration quoted above, selective hydration, and the note on replaying events.
