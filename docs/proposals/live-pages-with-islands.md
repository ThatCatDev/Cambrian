# Proposal: islands in live pages

**Status:** a proposal. Nothing here is built, and the names (`preload`, `tell`, `told`) are suggestions.

A live page is rendered by its server: the server holds the state and streams changes, and the page has no code. This proposal lets such a page hand a box to an app, so that the part that has to run on the user's machine (a chart that animates, a drawing, a game) can, while the server goes on owning everything else. It came out of [issue 10](https://github.com/ThatCatDev/Cambrian/issues/10).

## The rule it rests on

![What crosses the network for a live page with an island, and what stays on the user's machine](../images/proposal-live-islands-wire.svg)

- **The server says what the page is**, and says so when something changes. It is never told of a frame, a hover, or a drag inside an app.
- **The browser moves the page's own nodes.** A change may carry `transition` or `animation`, and the browser draws every frame in between from its own clock. If another change comes while a node is moving, it eases from where it is.
- **An app moves what it draws itself**, on the user's machine, with frames it asks the browser for (the request of issue 10).

So no frame crosses the network, in either direction. The stream has no frame message and is to get none.

## Why a proposal is needed

Today a document has one or the other. One that says where its events go (`events …`) may not name an app, for the whole page or for a box of it, and the reverse: the browser refuses it with "it says where its events go and names an app; a document has one or the other" (`crates/platform-core/src/document/stream.rs`).

| | Code on the user's machine | The server can change the page |
| --- | --- | --- |
| A live page | No | Yes |
| A document with islands | Yes, in the boxes given to apps | No: the document ends |
| **Proposed** | Yes, in the boxes given to apps | Yes |

## What is proposed

![A live page that gains a chart drawn by an app, step by step](../images/proposal-live-islands-timeline.svg)

### 1. A live page may have islands

The rule above goes. A document with `events` may give boxes to apps with `app=`, as a document that ends can. Who hears of what follows from who made the node, which is the rule islands have already:

- a node the document made, with `listens=`, is posted to the server;
- a node an app made is the app's, and the server does not hear of it.

An `app` line for the whole page stays apart from `events`: a page an app takes over has nothing left for a server to change.

### 2. The stream may add and remove islands

`append` and `replace` may bring a box with `app=`, and the app starts in it then. `remove`, or a `replace` of what it is in, stops the app, and what it held is gone. `set` on the box changes its style and leaves the app alone.

- **Sixteen at once**, as now, counted as they stand and not over the life of the page. A seventeenth is refused as a change that breaks the document.
- **The app is named by its address**, at the page's own origin, and the stream never carries its bytes. Fetched by address it is compiled once and kept, it has an origin for the rules about what an app may reach, and the Network pane, the debugger and replay know where it came from.
- **A page sent afresh keeps its apps.** When the connection breaks the server sends the whole page again. A box with the same name and the same app as one already running keeps that app as it is.

### 3. The server can tell an island something: `tell`

```text
tell chart "[3, 9, 4, 12]"
```

The app in the box named `chart` gets an event, `told`, with that text. What the text means is between the server and the app. This is how a chart gets new points without being replaced.

- Text told before the app has started is kept for it, as presses are today, and handed over in order once it runs.
- `tell` to a box with no app is a mistake in the document, and is said in the Console.

The other way needs nothing new. An app may already ask its own origin for things, so it can post to its server as any app does.

### 4. Naming an app early: `preload`

```text
document 1
events /board/events?session=7f3a
preload chart.wasm
```

The browser fetches and compiles the app while the rest of the page arrives, so that it is ready when a box asks for it. Without the line, the first time a visitor meets an app costs one more trip to the server than bytes in the stream would. With it, most of that is won back. Later visits are faster by address either way, since nothing is downloaded or compiled again.

## What is not proposed

- **Bytes of an app in the stream.** See 2. If measuring later shows very small apps for which the one trip is most of the wait, carrying those could be added then.
- **A frame message in the stream**, or frames sent to the server.
- **Frames for nodes that are not surfaces.** The page's own nodes have `transition` and `animation`.
- **Taking `transition` and `animation` away** in favour of apps. A page with no code could then not move at all, every fade would wake an app sixty times a second, and reduce motion would be each app's business instead of the browser's.

## How the two kinds of motion stay together

A box eased by the server's change and a chart drawn by an app are on one page and must not drift.

- **One clock.** The browser reads the time once for each frame it paints. That time moves every styled node and is the time the app is given with its frame.
- **One frame.** The browser gives the app its frame, takes the drawing, and moves the styled nodes before it paints. A drawing that comes late is shown in the next frame; styled nodes do not wait for it.
- **One set of settings.** Reduce motion, a hidden tab and a node off the screen hold both back by the same test.

In other browsers the page's script uses the time `requestAnimationFrame` gives, which is the time the browser's own animations run by.

## In what order

Each step is useful without the next.

1. Islands in a live page as it first arrives (1).
2. Adding and removing them by a change, and keeping them when the page is sent afresh (2).
3. `tell` and `told` (3).
4. `preload` (4).

The frame request of issue 10 is apart from all four. A live page with an island that only takes presses and redraws needs none of it.

Each step also needs the page for [other browsers](../other-browsers.md), `examples/live-go`, and [Documents](../documents.md).

## Open questions

- **Text or bytes for `tell`?** Text fits a stream written as text. A compiled stream could carry bytes.
- **How much is kept for an app that has not started?** Presses are kept up to 256.
- **May an app post to the page's `events` address**, so the server hears of it in the page's own session, or does it use an address of its own?
- **What does a recording hold** for a live page with islands: what was told, as well as what was pressed?
- **A new event for apps changes `wit/ui.wit`**, as the frame event does. What the host does with an app built against the older one has to be settled for both together.
