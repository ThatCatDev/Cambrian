# How Cambrian works

These pages explain Cambrian, called "the browser" from here on, from the outside in: what it is made of, how the web engine (Chromium) and the new app platform are kept apart, and how the app platform works underneath.

The top-level `README.md` is the short introduction. These pages are the rest: the explanation, the reference, and how to build and use it.

| Page | What it covers |
| --- | --- |
| [Your first three pages](getting-started.md) | A tutorial: a document, an app in Rust and a live page, each in a few minutes. |
| [Reference](reference.md) | Every kind of node, style, role and event, and the limits, to look things up in. |
| [Architecture](architecture.md) | The processes, the crates, and who talks to whom. |
| [Two engines, one address bar](two-engines.md) | How a URL ends up in Chromium or in the app platform, and what the two share. |
| [The web engine](web-engine.md) | Chromium inside the browser: one process, many views, frames as shared surfaces. |
| [The app platform](app-platform.md) | Apps as WebAssembly components: the tree, commits, events, requests, storage, start-up. |
| [Starting an app fast](starting-fast.md) | The two compilers, kept code, how it compares with a JIT, and what an author can do. |
| [Documents](documents.md) | Pages with no code, pages an app takes over, pages with apps in parts of them. |
| [Hydration, and why Cambrian needs less of it](hydration.md) | An app taking a document over, beside React's server rendering and hydration: which jobs are gone, and what is still paid. |
| [Security](security.md) | What is sandboxed, what is trusted, and where each check happens. |
| [Developer tools](developer-tools.md) | Every pane, the options that go with them, the debugging port and LLDB. |
| [Building and running](building.md) | What to install, the examples, shortcuts, the design system's gallery, the tests. |
| [Releasing](releasing.md) | How a version is built, tried and published for each system. |
| [Current limits](limits.md) | What is not there yet. |
| [In other browsers](other-browsers.md) | Documents, live pages, apps and the developer tools in a browser that is not Cambrian: the browser's own core as WebAssembly, and what differs. |
| [Around the page](around-the-page.md) | What the shell itself does: the address bar, tabs, history, bookmarks, settings, flags, and what it keeps on disk. |

## The idea in one picture

There is one window and one address bar. Behind them are two ways to show a page.

![One window and one address bar, with two ways to show a page behind them](images/one-window-two-engines.svg)

- **The web engine** is Chromium. It gets a URL, does everything a browser engine does, and hands back pictures of the page. The shell puts the pictures on screen and sends input back.
- **The app platform** is new. A page is either a WebAssembly program (an *app*) or a description with no code in it (a *document*). Neither one draws anything. They describe a tree of nodes (boxes, text, inputs) and the browser lays it out, draws it and handles input itself.

The difference that matters: Chromium hands the shell *pixels*, the app platform hands it *structure*. Everything else follows from that. Because the browser owns the structure, it can do find, zoom, accessibility, link handling and developer tools for every app without the app's help, and an app has nothing to reach but what the browser chose to give it.

![Chromium hands the shell a picture; the app platform hands it a tree](images/pixels-or-structure.svg)

## Words used in these pages

| Word | Meaning |
| --- | --- |
| Shell | The `browser` program: the window, tabs, address bar. A GPUI app. |
| Engine | The `browser-chromium` process that renders web pages. |
| App | A WebAssembly component served as `application/wasm`. |
| Document | A page written down as data (`.page` markup or a `.pagec` stream). Nothing in it runs. |
| Tree | The nodes an app or document describes. The browser holds it. |
| Commit | A batch of changes to the tree that take effect together. |
| Origin | Scheme, host and port: `https://example.org:443`. The unit of isolation. |
| App process | `browser-app`: a sandboxed process that runs every app of one origin. |
| Island | A box in a document that is handed to an app. |
