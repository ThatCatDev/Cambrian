# Documents

A document is the tree an app would build, written down as data. Nothing in it runs. It exists so that a page that only needs to be read costs no code, and so that a page can be on screen before its code has arrived.

## Two ways to write one

```mermaid
flowchart LR
    page[".page<br/>markup, written by people<br/>text/vnd.browser.document"]
    pagec[".pagec<br/>stream of changes, binary<br/>application/vnd.browser.document-stream"]
    app[An app]

    page -->|browser-doc compile| pagec
    app -->|browser-doc render| pagec
    page --> reader[Reader in the app process]
    pagec --> reader
    reader -->|the same commits an app makes| tree[The tree]
```

**Markup** looks like this:

```text
document 1
column gap=12 padding=24 max-width=640 {
    "A heading" role=heading text-size=28 text-weight=700
    "A paragraph is just a string."
    "A link" link=/elsewhere text-color=#2f6fb5
}
```

**A stream of changes** is the batches of changes an app's commits would be, recorded one after another. Because it is the same thing an app produces, the browser applies it through the path apps already use.

Both are read **as they arrive**: the top of a long page shows while the rest downloads. Both are read **in the origin's sandboxed app process**, not in the shell, because parsing bytes from the internet is exactly the kind of work that should happen in a sandbox.

## A page its app takes over

A document can name an app. The document shows first; the app arrives later and takes the page over.

```text
document 1
app counter.wasm
row gap=8 {
    "0"
    "Add one" role=button listens=click
}
```

```mermaid
sequenceDiagram
    participant U as User
    participant S as Shell
    participant P as App process
    participant W as wasm

    S->>P: document bytes, as they arrive
    P-->>S: commits
    Note over U,S: the page is readable now
    P-->>S: WantsApp (counter.wasm)
    S->>S: fetch counter.wasm (same origin only)
    U->>S: clicks "Add one"
    S->>P: Event (click)
    Note over P: no app yet: the event is queued
    S->>P: Attach (the wasm)
    P->>W: init(url)
    Note over P: the app builds its page into a SHADOW tree
    alt shadow tree equals the document's tree
        Note over P: nothing is sent. Nothing on screen changes.
    else they differ
        P-->>S: Update (Takeover: build the page anew, in one step)
    end
    P->>W: on-event(click), from the queue
    W-->>S: commit: "1"
```

The points that make this work:

- **`listens=`** marks the nodes that are for the app. They do nothing until the app runs.
- **Events are queued, not lost** (up to 256). After takeover each is delivered if its node still exists and still listens.
- **Takeover is one step.** The page is never half the document's and half the app's. Scroll positions and typed text stay with nodes of the same number.
- **The app always wins.** If what it builds differs from the document, its version replaces the document's. There is no "mismatch" failure.
- **`start=first-use`** fetches and compiles the app but does not start it until the first queued event. A visit that only reads runs no code.

This is the platform's answer to server rendering and hydration on the web. It is simpler because a document already *is* the list of changes an app would make. [Hydration, and why Cambrian needs less of it](hydration.md) sets the two side by side, with what still has to be paid.

## Making the document from the app

`browser-doc render app.wasm <url> page.pagec` runs the app once, ahead of time, and writes down what it built.

```mermaid
flowchart TB
    subgraph build [Build time: browser-doc render]
        run[Run the app's start-up] --> rec["Record what it was told:<br/>random numbers, clock readings,<br/>answers to its requests"]
        run --> changes[The changes it committed]
        rec --> file[page.pagec]
        changes --> file
    end

    subgraph visit [Visit time: browser]
        file --> show[Show the changes: page visible at once]
        file --> replay[Start the app, telling it the SAME answers]
        replay --> same[It builds the same page: takeover changes nothing]
        same --> live[From now on, real answers]
    end
```

An app would normally build a slightly different page each run (a different random seed, a different time). **Record and replay** removes that: the document carries the answers the app was given while it was rendered, and the browser gives the same answers while the app starts, then switches to real ones. A request answered in the recording is not made again, so the recording also hands the app its data.

The origin's store is not recorded. The app reads the real one, and if that changes what it builds, the page is replaced by takeover as above.

## Starting from a snapshot (tried, not built in)

An app that takes a page over runs its start-up to build a page the document already showed. The alternative is to run start-up once ahead of time, save the app's memory, and start from that without calling `init`. This was tried with Wizer, which is now part of Wasmtime: the `wasmtime-wizer` crate, 52.0.1, with its `wasmtime` and `component-model` features, used as a library from a throwaway program that is not in this repository.

What works:

- It takes the components `examples/build.sh` produces as they are, both `counter-rs` and `sketch-rs` (Rust, wit-bindgen) and `counter-go` (TinyGo 0.45). The result is a valid component with the same imports and exports, 3 to 8 percent larger.
- The rule that start-up may not call imports belongs to the command line tool. As a library, `Wizer::run_component` instantiates the component through a function the caller gives it, so the caller provides the imports and sees every call. `init` is named with its argument: `init("http://…/counter.wasm")`. The calls recorded for `counter-rs` were one `storage.get`, one random seed, and the 53 tree calls ending in `commit`, which is exactly what a stream-of-changes document holds. TinyGo's runtime also reads a random number, the clock and the environment while the component is instantiated, before `init`; those are taken once too.
- Started from the snapshot with no call to `init`, a click on "+" gave the same four calls as the original app after its `init` (`storage.set`, `set-text`, `set-semantics`, `commit`), in Rust and in Go. Starting the snapshot makes no calls to the browser at all.
- Nodes are plain numbers and `wit/ui.wit` has no resources, so there is nothing of the interface's to carry over except the tree, which the document supplies.

What does not, and why it is not built in:

- **What start-up was told is frozen.** The count read from the store while taking the snapshot (41) was still the count after starting from it with an empty store. The same goes for the URL, the random seed and the clock. A snapshot is only right while those inputs are what they were, so it needs the record of start-up inputs to be checked before it is used, with a normal start otherwise. A snapshot taken by the developer and served to everyone would also give every user the same hash seed.
- **Requests made during start-up are lost.** The app remembers asking; the new browser-side state does not, and no answer comes. They would have to be made again, or start-up that makes one refused.
- **`init` is still exported and must not be called.** The browser calls it on every start today. Called again on a snapshot, the Rust SDK starts over, but the Go counter kept its old state (its count, and node numbers that carried on from 11). Skipping it needs a start path in `runtime.rs` that takes its tree from the document, and a mark on the snapshot saying which URL and inputs it was taken with. Wizer would remove the export, but in 52.0.1 it does not when `init` is named with an argument, which is the only way to name ours.
- **It saves no time for apps this size.** Instantiating and starting took 91 µs for the Rust counter and 70 µs from its snapshot; 70 and 67 for Go. Compiling the component dominates and is the same either way. The gain is that start-up does not run twice.
- Not checked: an app that holds a WASI handle from start-up (it printed, say). Handles live outside the memory that is saved, so the number it kept would mean nothing afterwards. Wizer also refuses components that change tables, drop data segments, instantiate a module twice or nest components that contain modules; none of ours do.

So: the tool is ready and the open work is the browser's, and it sits on top of recording start-up inputs. `browser-doc snapshot` could then write the snapshot and the document from one run, which would also make the two agree by construction.

## Islands: apps in parts of a page

A document can keep most of the page for itself and hand single boxes to apps.

```text
document 1
"Two counters" role=heading
row gap=24 {
    box app=counter.wasm height=300 { "A counter is on its way." }
    box app=counter.wasm height=300 { "So is another." }
}
```

![A document with two boxes given to apps, and how their node numbers are kept apart](images/islands.svg)

Each island app believes it has a whole page: its root is the box it was given. The app process renumbers its nodes into the page's numbers before the shell sees them (the numbers in the picture are illustrative). So the shell still has one ordinary tree, and an app has no way to name a node it did not create.

The renumbering, and the rule that holds an island to its box, are in the shared core (`crates/platform-core/src/island.rs`), so a page shown in [another browser](other-browsers.md) runs its islands by the same rules, down to a press on what the document drew in a box being kept for the app that takes it.

An island app that breaks a rule or crashes stops alone. The document and the other islands carry on. Up to sixteen islands per document, none inside another. Their apps may be 256 MiB together, counted unpacked; an app there is no room for is not loaded, and its box keeps what the document drew.

The tracker example (`examples/tracker`) uses all of this: its overview is a document with two islands, and its other pages are separate apps reached by links.

## Live pages: a document that never ends

A server need not end a document. If it keeps the connection, what it sends later changes the page: the browser applies each change as it arrives, for as long as the tab is open. And the document can say where the browser is to post what the user does. Together they make a page that is fully interactive with no code in it: the server holds all the state, and the page is a view of it.

```text
document 1
events /counter/events?session=7f3a
column gap=12 {
    "0" name=count text-size=40
    "Add one" name=add role=button listens=click
    input name=note
    column name=log {}
}
```

and later, down the same connection, whenever the server likes:

```text
set count "1"
append log { "Added at 10:42" }
replace log { "Cleared" }
remove add
```

| Change | What it does |
| --- | --- |
| `set NAME …` | Changes the node itself: a string for its text, styles, `role`, `label`, `link`. Styles said are added to those it has. One line. |
| `append NAME { … }` | Adds nodes at the end of those inside it. |
| `replace NAME { … }` | Puts nodes in place of all those inside it. |
| `remove NAME` | Takes the node away, with everything inside it. |

Each is shown whole, when all of it has arrived, never half.

```mermaid
sequenceDiagram
    participant U as You
    participant B as Browser
    participant S as Server

    B->>S: GET /counter.page
    S-->>B: document 1, events /counter/events?session=7f3a, the page
    Note over B: shown as it arrives. The connection stays open.
    U->>B: presses "Add one"
    B->>S: POST /counter/events?session=7f3a<br/>{"node":"add","event":"click","fields":{"note":""}}
    S-->>B: 204
    S-->>B: set count "1"  (down the open document)
    Note over B: the page changes
    S-->>B: a line break now and then: still here
```

The address after `events` is at the document's own origin, written from the root. The server makes it up, so it can put in it whatever tells one open page from another. Events are posted one at a time, in order, as JSON. A press carries `fields`: the text of every named `input` on the page, so a form needs no code to be sent. A node with `listens=text-changed` is told of typing as it happens (only the newest, if the server is slower than the typing).

What the browser promises:

- **No limit on how long or how much.** A document may arrive for days. What is bounded is the page: 50,000 nodes at once, and a megabyte of text in any one. A server that keeps adding must also take away.
- **A server that goes is noticed.** If the connection breaks, or nothing at all arrives for a minute, the page stays as it is and the browser asks for the document again: after a second, then two, four, up to thirty. The server sends the page afresh from what it knows. A server with nothing to say sends a line break now and then.
- **Nothing runs.** The page is still only a tree. Find, zoom, selection, the keyboard and the developer tools work as on any document, and the posts show in the Network pane.

- **A page can arrive in parts.** Since the server may change the page whenever it likes, it can send what it knows at once with a loader where the rest will be, and replace the loader when a database has answered. The tracker example does this for its list and for each issue; how is in [`examples/live-go`](../examples/live-go/README.md#showing-something-while-the-rest-is-fetched).

What it costs: every press is a trip to the server, so the page answers as fast as the network; the server keeps a connection and its state for each open tab; and what you do on such a page is sent to its server as you do it, which a document that ends never does.

A compiled stream can do the same: a frame says where events go, each later frame is a batch of changes, and nodes are known by their numbers.

`examples/live.py` is a whole server for one such page in about two hundred lines of Python: a clock, a count and messages shared by every window that has it open, and a count each window has to itself. `examples/live-go` is the same page in Go, with nothing but the standard library, and laid out as a larger one would be: a package that builds the markup from values, one that serves any page made of components (sessions, events, the stream), and the page itself as a component a file. Any language that can hold a connection open and write text can serve one. The Go server has a second page, `/live/tracker.page`, an issue tracker run entirely this way: one address, with the server putting the list, an issue or a form in each window's page and telling each only what it shows.

## Easing a change

A page changes by having a node's style set again, or by the pointer coming to a node that has a `hover:` style. Either way the node jumps to its new look unless it says how long it should take. And a node can change by itself, with nobody setting anything, if it has an animation.

```text
row name=row-6 padding=12,16 corner-radius=10 hover:background=#f3f5f8
    transition=140 appear=260 { … }

box width=12 height=12 corner-radius=6 background=#17692e
    animation="1100 forever alternate; 100% opacity=0.25" { }
```

| Style | What it does |
| --- | --- |
| `transition=MS` | When what can be eased (below) changes, the node is drawn part of the way there on each frame for that many milliseconds. At most ten seconds. |
| `appear=MS` | The node fades in over that many milliseconds when it is first drawn. |
| `animation="…"` | The node passes through a run of frames by itself: once, a number of times, or for as long as it is there. |
| `clip=true` | Cuts what is in the node off at its edges, round corners included where the node sits on a plain colour (elsewhere the cut is square). With an offset inside it, something can slide in from one side and out at the other. |
| `rotate=DEG` | Turns what the node draws that many degrees clockwise about its middle. Only shapes turn: a box with nothing in it, and what an app's surface draws other than text. Nothing else moves. |
| `offset-x=PX`, `offset-y=PX` | Draws the node that far right of, and below, where it is laid out. Nothing else moves. It is what a transition or an animation changes to move something. |

**What can be eased or put in a frame:** `background`, `border-color`, `text-color`, `opacity`, `corner-radius`, `border-width`, `offset-x`, `offset-y`, `rotate`, and `width` and `height` when they are in pixels. The offsets and the turn change the node alone; a width or height moves what is around it, as setting one always does. A node with text or anything else in it cannot be turned, and nothing can be scaled: the browser cannot draw that yet.

![What offset, clip and rotate do to a node](images/offset-clip-rotate.svg)

![A node easing from one look to another](images/transition.svg)

### Animations

```text
animation="DURATION [forever | xN] [alternate]; AT% name=value …; AT% name=value …"
```

- **`DURATION`** is how long one run takes, in milliseconds: at least 50, at most a minute.
- **`forever`** runs for as long as the node is there; **`x3`** runs three times and comes to rest. With neither it runs once.
- **`alternate`** has every second run go backwards, so that the end of one run is the start of the next.
- Each **frame** says how far through a run it is and what the node looks like there. The node goes evenly from each frame to the next. What a frame does not say is as the node's own style has it, and so is the node before the first frame and after the last: `0%` and `100%` need writing only when they differ from that. At most 32 frames.

![How an animation runs: once, a number of times, for ever, and alternating](images/animation-runs.svg)

```text
// Three dots, each a little after the last.
box … animation="900 forever; 0% offset-y=0; 25% offset-y=-8; 50% offset-y=0" { }
box … animation="900 forever; 15% offset-y=0; 40% offset-y=-8; 65% offset-y=0" { }

// A square that turns for ever.
box width=22 height=22 corner-radius=5 background=#3b5fb0
    animation="1400 forever; 100% rotate=360" { }

// A bar that fills, then fades.
box width=0 … animation="4000 forever; 80% width=672; 100% width=672 opacity=0" { }
```

An animation starts when its node first shows, and afresh when another is set on it; a live page's server stops one by setting `animation` to one that has ended, or by replacing the node.

Nothing more is sent to make any of this happen. A server still sends `set status "Done" background=#efe6fb`, an app still sets a style and commits, and a compiled stream holds the same properties among a node's styles; the frames in between are the browser's. No code is called and no request is made while something moves.

What is promised:

- **A change part way through sets off from where the node has got to**, not from where it began.
- **A user who has asked their system for less motion sees none**: every node is drawn as its own style has it.
- **The pressed look (`active:`) is not eased**: a press shows at once.
- **A page that animates for ever is drawn for ever**, sixty times a second, while its tab is the one showing. That is the page's choice and its cost.

`/animations.page` on the example server shows each of these. `examples/live-go/tracker` uses the first two: a new row and a new comment fade in, a status badge eases to its new colours when somebody moves the issue, and buttons ease under the pointer.

## Finding what is wrong

- `browser-doc check page.page` reads a document as the browser would and builds its page. It prints how many nodes the page has, or what is wrong, with the line quoted and a mark under the word; its exit status says which, so a build can run it over every page.
- In the browser, the developer tools' Console (`ctrl-shift-i`, or `cmd-alt-i` on macOS) shows the same fault for a document that cannot be shown.
- For a live page, the Console's *Stream* button lists what passed between the page and its server: each change that came, in the document's words, beside the commit it made, and each event that was posted with the server's answer. If the connection is lost it says so, and when the page is being asked for again.
- When an app takes over a page and builds it differently, the Console lists the nodes that differ.
- In the Tree pane, a node given to an app says which app makes what is inside it.

## Which to use

![The kinds of page, from no code to all code](images/kinds-of-page.svg)

| You want | Use |
| --- | --- |
| A page to read, no behaviour | A document |
| A page that is readable at once and becomes interactive | A document that names an app (`app` line), ideally made with `browser-doc render` |
| A mostly static page with a few live parts | A document with islands (`app=` on boxes) |
| A page whose state lives on the server, shared or kept up to date | A live document (`events`, and changes sent as they happen) |
| A page that is all behaviour | An app |
