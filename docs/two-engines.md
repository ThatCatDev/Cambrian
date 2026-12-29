# Two engines, one address bar

A tab can show a web page (Chromium) or an app or document (the app platform). The user never chooses. This page explains how the browser chooses, and what the two sides do and do not share.

## What decides

The **media type of the response** decides. Not the scheme, not the file name.

| The server says | It is | Shown by |
| --- | --- | --- |
| `application/wasm` | An app | App platform |
| `text/vnd.browser.document` | A document, as markup (`.page`) | App platform |
| `application/vnd.browser.document-stream` | A document, as a stream of changes (`.pagec`) | App platform |
| Anything else, or no answer | A web page | Chromium |

## Typing an address

The shell asks the server first, then picks.

```mermaid
sequenceDiagram
    participant U as User
    participant S as Shell
    participant Srv as Server
    participant C as Chromium
    participant A as App process

    U->>S: types an address, presses enter
    Note over S: not an address? make it a search URL
    S->>Srv: HEAD url
    Srv-->>S: Content-Type

    alt a web page
        S->>C: Navigate url
        C->>Srv: GET url (with cookies, cache)
        C-->>S: frames, title, history
    else an app
        S->>Srv: GET url
        Srv-->>S: the .wasm bytes
        S->>A: Start (bytes)
        A-->>S: commits (the tree)
    else a document
        S->>Srv: GET url
        S->>A: Start, then More... as bytes arrive
        A-->>S: commits, as each part is read
    end
```

The `HEAD` request is made by the shell, outside Chromium, with no cookies. It costs one extra round trip for web pages.

While the answer is pending the tab keeps showing what it had. When the new page is an app or document of the *same site* as the old one, the old one stays on screen until the new one has drawn (at most half a second), so going from page to page does not flash white.

## Following a link

There are four cases, by where the link is and where it leads.

```mermaid
flowchart TB
    click[A link is clicked] --> where{Where is the link?}

    where -->|in a web page| chrome[Chromium follows it]
    chrome --> type{What comes back?}
    type -->|HTML etc.| stay[Chromium shows it]
    type -->|app or document type| report["Engine tells the shell: AppDocument(url)"]
    report --> shellfetch[Shell fetches it itself and shows it over the engine]

    where -->|in an app or document| shell2[The shell follows it. The app is not asked.]
    shell2 --> head[HEAD url]
    head -->|app or document| show[App platform shows it]
    head -->|web page| nav[Chromium is told to navigate]
```

Two things to notice:

- A link in an app is followed **by the browser**. `set-link` makes a node a link; a click never reaches the app's code. So links work the same everywhere, and an app cannot fake or intercept one.
- When Chromium lands on an app or document, it does not try to display it. It reports the address and the shell does the work. Chromium does keep a history entry for that address, which the shell's history accounts for.

## History across both

Chromium keeps its own back/forward list, but it only knows about its own pages. The shell keeps the real list, `History` in `crates/shell/src/history.rs`, made of *stops*.

```mermaid
flowchart LR
    s1["Stop: Page<br/>wikipedia.org<br/>engine entry 0"] --> s2["Stop: App<br/>tracker/index.page<br/>engine entry 1"] --> s3["Stop: App<br/>tracker/board.wasm<br/>no engine entry"] --> s4["Stop: Page<br/>example.org<br/>engine entry 2"]
```

Each stop is a page or an app, and may be tied to an entry in Chromium's list. Going back or forward works out two things: which stop to show, and how far to move Chromium (`Traverse { delta }`) so that it is on the right entry when a web page is next shown. An app reached from another app has no engine entry at all; Chromium never heard of it.

An app or document is fetched and started again when you go back to it. It does not come back in the state it was left in.

## What the two sides share, and what they do not

| | Chromium | App platform |
| --- | --- | --- |
| Address bar, tabs, history, zoom, find bar | Shared (shell) | Shared (shell) |
| Cookies | Chromium's profile | None. App requests carry no cookies |
| Cache | Chromium's | None yet |
| Storage for sites | Chromium's (localStorage, IndexedDB, ...) | The origin's store, kept by the shell |
| Network stack | Chromium's | The shell's (`ureq`), one request at a time on the app's behalf |
| Process | Renderer per site | `browser-app` per origin |
| Zoom | Told to Chromium | Done by the shell when drawing; the app is not told |
| Find | Not wired up yet | Done by the shell over the tree |
| Developer tools | Network list only | Tree, Log, Network |

The two sides have **no channel to each other**. A web page cannot call into an app, and an app cannot read a web page, even on the same origin. The only thing that crosses is navigation: a link from one to the other.

The same origin has two separate stores: what `https://example.org` keeps in Chromium (cookies, localStorage) is invisible to an app from `https://example.org`, and the other way round.
