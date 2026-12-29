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

This is the platform's answer to server rendering and hydration on the web. It is simpler because a document already *is* the list of changes an app would make.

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

```mermaid
flowchart TB
    subgraph page [One tree, as the shell sees it]
        root[root]
        root --> h[heading: document's]
        root --> row[row: document's]
        row --> b1["box 12: given to app A"]
        row --> b2["box 20: given to app B"]
        b1 --> a1["A's nodes, renumbered 1000-1052"]
        b2 --> a2["B's nodes, renumbered 2000-2052"]
    end

    subgraph proc [App process]
        ia["App A: thinks its root is node 0,<br/>its nodes are 1, 2, 3 ..."]
        ib["App B: the same"]
        tr["island.rs: translates node numbers<br/>and routes events to the owner"]
        ia --> tr
        ib --> tr
    end

    tr --> page
```

Each island app believes it has a whole page: its root is the box it was given. The app process renumbers its nodes into the page's numbers before the shell sees them (the numbers in the picture are illustrative). So the shell still has one ordinary tree, and an app has no way to name a node it did not create.

An island app that breaks a rule or crashes stops alone. The document and the other islands carry on. Up to sixteen islands per document, none inside another.

The tracker example (`examples/tracker`) uses all of this: its overview is a document with two islands, and its other pages are separate apps reached by links.

## Which to use

| You want | Use |
| --- | --- |
| A page to read, no behaviour | A document |
| A page that is readable at once and becomes interactive | A document that names an app (`app` line), ideally made with `browser-doc render` |
| A mostly static page with a few live parts | A document with islands (`app=` on boxes) |
| A page that is all behaviour | An app |
