<p align="center"><img src="docs/images/logo.svg" width="96" alt="The Cambrian logo: a trilobite drawn in a few lines"></p>

# Cambrian

A browser for the web, and for what the web could be next: pages written in any language that compiles to WebAssembly, on a platform small enough to keep safe and open enough for far larger applications.

## The name

The Cambrian is a period of the Earth's history that began about 540 million years ago. Before it, animal life was a small number of simple, soft-bodied forms. Within a few tens of millions of years, which is quick as these things go, nearly every major kind of animal alive today had appeared, along with many that have not been seen since. It is called the Cambrian explosion.

Nothing about the world's chemistry was rewritten for it to happen. The same building blocks were there before. What changed were the conditions, and a far wider range of things became possible.

That is the idea of this browser. The web is not replaced: Chromium is here, and every page that works today still works. Beside it is a platform where a page can be written in any language that compiles to WebAssembly, and can be far more of an application than a page has been, because the browser gives it a small, safe set of things to build with and stays out of the way.

The logo is a trilobite, the animal the Cambrian is best known for.

The programs are still called `browser`, `browser-app`, `browser-doc` and `browser-chromium`.

## What it is

It has two content engines behind one address bar:

- **The web**: HTML, CSS and JS rendered by Chromium (through the [Chromium Embedded Framework](https://github.com/chromiumembedded/cef)), running in its own processes.
- **New platform**: pages are WebAssembly components that drive a browser-owned UI tree over a typed API, rendered with [GPUI](https://gpui.rs). A page that needs no code is a document: the same tree, written down as data.

The shell (window, toolbar, tabs) is a GPUI app.

To write a page for it, start with [Your first three pages](docs/getting-started.md); everything a page can say is in the [reference](docs/reference.md). To work on the browser itself, see [CONTRIBUTING.md](CONTRIBUTING.md).

How it works is explained, with diagrams, in [`docs/`](docs/README.md): the processes, how a URL ends up in Chromium or in the app platform, and how the app platform works underneath. This file is the reference: building, options and limits.

## Layout

| Path | What |
| --- | --- |
| `crates/shell` | The GPUI app. Binaries: `browser`, and `browser-app`, the process that runs apps. |
| `crates/sandbox` | Confines content processes with the operating system's sandbox (macOS so far). |
| `crates/engine-ipc` | Wire protocol between the shell and engine processes. |
| `crates/surface-share` | Passes GPU surfaces (IOSurfaces) between processes on macOS. |
| `engines/chromium` | The web engine: Chromium, painting off screen for the shell. Binaries: `browser-chromium` and its helper, put together as an app bundle by `bundle.sh`. **Separate Cargo workspace.** |
| `wit/ui.wit` | The app platform's interface: what an app can ask of the browser. |
| `crates/platform-host` | Runs an app's WebAssembly component (Wasmtime), holds its UI tree, and is the body of the app process. |
| `crates/platform-render` | Draws an app's UI tree with GPUI and sends its events back. |
| `crates/design` | The design system: the browser's colours, sizes, icons and the parts its own interface is built from. Described in `DESIGN.md`. |
| `crates/gallery` | `browser-gallery`: a window that shows the design system. |
| `crates/guest-sdk-rust` | `browser-ui`: write apps in Rust in the style of GPUI. |
| `examples/hello-rs` | The smallest app, and the one the tutorial walks through. All the examples are listed in [`examples/README.md`](examples/README.md). |
| `examples/counter-rs`, `examples/counter-go` | The same counter app in Rust (with the SDK) and Go (raw interface). |
| `examples/console-rs` | An app that prints, logs and crashes on request, to try the developer tools on. |
| `examples/sketch-rs` | A drawing pad: an app that draws in a surface. |
| `examples/spinner-rs` | Spinners: still pictures in surfaces, each turned by the browser from one animation style. |
| `examples/docs` | Documents: pages with no code. |

### Pages

The web engine is a separate workspace and process. One `browser-chromium` process serves every tab, because Chromium keeps one profile (cookies, cache, what sites have stored) and allows one process to a profile: a site signed in to in one tab is signed in to in the next, and stays so between runs. The shell starts it with a listening Unix socket as its standard input and opens one connection for each tab's view; input goes out and page state comes back over it. The first connection carries nothing: it is how the engine knows the shell is still there. The profile is kept in `~/Library/Application Support/browser/chromium` (`BROWSER_PROFILE_DIR` names another). A second browser running at the same time cannot share it and gets one of its own that lasts only as long as it runs.

Chromium paints each view off screen. On macOS the engine copies every frame into a surface it hands to the shell as a Mach port right, and the shell puts it on screen; the shell only accepts surfaces from the engine process it started. Without a surface service (other platforms, and the tests' pixel mode) each frame's pixels go over the connection. At a 2200x1420 page, debug build, a full-page animation runs at 60 frames per second either way, which is the rate Chromium is asked to paint at (`cargo test --test probe -- --ignored --nocapture` in `engines/chromium`).

### Apps

A URL whose response is `application/wasm` is an app: a WebAssembly component built against `wit/ui.wit`. Which engine a URL gets is decided by that content type, not by its scheme or file name. For an address typed or opened in a new tab, the shell asks the server (a `HEAD` request) before choosing. For a link followed inside a page, the web engine reports that it landed on an app and the shell takes over, after checking with the server itself.

An app describes a tree of nodes (boxes, text, scroll areas, text inputs, surfaces) with typed styles and accessibility information, and commits changes in batches. The browser owns the tree: layout, drawing, hover and pressed styles, text editing and the accessibility tree all happen in the browser without calling the app. The interface is write-only; the app hears back only through the events it asked for.

Apps are confined by what they are given rather than by rules about what they may do. The UI interface, random numbers, elapsed time and two capabilities tied to the app's origin are all there is: no files, sockets, environment or time of day. Each app also has a memory limit (256 MiB) and a limit on how long one call into it may run.

The two capabilities:

- **Requests to its own origin.** `fetch` asks the browser to make an HTTP request. The browser checks the URL against the origin it recorded when it loaded the app (scheme, host and port) and refuses anything else. Redirects are handed back rather than followed, so they cannot lead elsewhere either. Requests carry none of the user's cookies, and `Set-Cookie` is not passed back.
- **A store for its origin.** `storage` keeps named values, up to 5 MiB per origin, in `~/Library/Application Support/browser/app-storage`. Every app from the origin sees the same store; no other origin does.

```rust
cx.fetch(Request::get("/api/items"), |this: &mut Self, response, cx| {
    this.items = response.ok().and_then(|response| response.text().map(str::to_owned));
    cx.notify();
});
storage::set("count", count.to_string())?;
```

**Surfaces.** An app that needs to draw for itself (a chart, a game board, a drawing pad) uses a `surface` node. It is laid out like any other node, and the app gives it a list of rectangles, filled and stroked paths, and lines of text, which the browser draws and clips to the surface. The app still never touches pixels or the GPU. The browser tells the app the surface's size, since nothing can be read back, and what the pointer does in it.

```rust
surface(Drawing::new()
        .rect(pt(0.0, 0.0), size.width, size.height, rgb(0xffffff))
        .stroke(Path::through(points), 4.0, rgb(0x1f2328))
        .text(pt(24.0, 24.0), "Press and drag to draw", 20.0, rgb(0x8b949e)))
    .label("Drawing pad")
    .on_resize(|this: &mut Self, size, cx| { this.size = Some(size); cx.notify(); })
    .on_pointer(Self::on_pointer)
```

**Links.** Any node can be a link (`set-link`, or `.link("/next")` in the SDK). The browser follows it without calling the app, relative to the URL the app was loaded from, and only to `http` and `https`. What is at the other end decides which engine shows it.

### Documents

A document is the tree an app would build, written down. Nothing in it runs. It is read in the origin's sandboxed app process, not in the browser, and it is read as it arrives: the top of a page is shown while the rest is still downloading. There are two ways to write one down.

**Markup** (`text/vnd.browser.document`) is what people write:

```text
document 1
// A comment runs to the end of its line.
column gap=12 padding=24 max-width=640 {
    "A heading" role=heading text-size=28 text-weight=700
    "A paragraph is just a string. It can run over
     several lines; the line breaks are read as spaces."
    "A link" link=/elsewhere text-color=#2f6fb5 hover:text-color=#3b82d0
    row gap=8 { "Side" "by" "side" }
}
```

A node is a kind (`box`, `row`, `column`, `scroll` or `text`), then what is said about it as `name=value`, then its children between braces. A string is a text node. The names are `role`, `label`, `link` and the styles of `wit/ui.wit`, with `hover:` or `active:` in front for a style that applies while the node is pointed at or pressed. Some of those styles are about time, not looks: `transition=160` eases the node over that many milliseconds whenever its colours, opacity, corners, border, offset or pixel size change; `appear=240` fades it in when it first shows; and `animation="1100 forever alternate; 100% opacity=0.25"` has it pass through frames by itself, once, a number of times or for ever. `offset-x` and `offset-y` draw a node away from where it is laid out, which is how one is moved, and `rotate` turns a box that has nothing in it (see *Easing a change* in [`docs/documents.md`](docs/documents.md), and `/animations.page` on the example server). A name it does not know is an error rather than ignored, and errors give the line. The full description is at the top of `crates/platform-host/src/document/markup.rs`.

**A stream of changes** (`application/vnd.browser.document-stream`) is the same thing in binary: the batches of changes that build the tree, one after another, each shown as it arrives. It is what an app's commits would look like recorded, so the browser applies it through the path apps already use. It can say anything a commit can, so unlike markup it can carry a surface with a drawing. Its layout is at the top of `crates/platform-host/src/document/stream.rs`.

**A document can name an app** that takes the page over once it has arrived, so that a page is there to read before any code is:

```text
document 1
app counter.wasm                  // or: app counter.wasm start=first-use
row gap=8 {
    "0"
    "Add one" role=button listens=click
}
```

The app is a component at the document's own origin. `listens=` (`click`, `text-changed`, `resized`, `pointer`) marks the nodes that are for the app; only a document that names an app, for the page or for part of it, may have them, in either format. `browser-doc show` prints the line.

The document is shown as it arrives, as any document is. The browser fetches the app meanwhile (it is in the Network pane), and it must be served as `application/wasm`. When both the document and the app are whole, the app is started in the origin's process and builds its page out of sight. If that page is the one the document showed, nothing on screen changes; otherwise the page is replaced in one step, and text typed into an input stays with the input of the same number. Clicks and other events on `listens=` nodes from before the app started are kept (up to 256) and given to it afterwards, each only if the node is still there and still listens for it. With `start=first-use` the app is not started until the first such event. If the app cannot be fetched or fails while starting, the document's page stays and the Console pane says why. `examples/docs/counter.page` is an example; `--devtools=console` opens the tools on the console.

A page can also be made from its app: `browser-doc render app.wasm <url> page.pagec` starts the app as if it had been loaded from `<url>`, the address the page will be served at, and writes what it built as a document that names the app (`--app=<address>` and `--start=first-use` set the app line). The page then shows before the app has arrived, and is the page the app is about to build. For it to build the same page again, the document carries a recording of what the app was told while it was rendered: the random numbers, the clock readings, and the answers to the requests it made, which `render` makes for real at the origin of `<url>`. The browser tells the app the same while it starts and gives real answers from then on, so a request answered in the recording is not made twice. The origin's store is not recorded: the app is rendered with none and always reads the real one, and if that changes what it builds, the page is replaced as described above. A recording comes from the page's own origin and only feeds that origin's app, but it does mean the server knows the random numbers the app starts with: an app that makes a secret from them should do so after it starts. `examples/build.sh` renders the two Rust examples (`counter-rs.pagec`, `sketch-rs.pagec`).

**Starting from a snapshot (tried, not built in).** An app that takes a page over runs its start-up to build a page the document already showed. The alternative is to run start-up once ahead of time, save the app's memory, and start from that without calling `init`. This was tried with Wizer, which is now part of Wasmtime: the `wasmtime-wizer` crate, 52.0.1, with its `wasmtime` and `component-model` features, used as a library from a throwaway program that is not in this repository.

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

**Or a document can give parts of its page to apps**, each in a box of its own, and keep the rest:

```text
document 1
"Two counters" role=heading
row gap=24 {
    box app=counter.wasm height=300 { "A counter is on its way." }
    box app=counter.wasm height=300 { "So is another." }
}
```

`app=` goes on a node that has children (`box`, `row`, `column` or `scroll`); in a stream of changes it is a frame of its own that names the node. A document may have up to sixteen such nodes, none inside another, and not together with an `app` line. `browser-doc show` lists them.

The document is shown as it arrives, and the browser fetches each app meanwhile: once for each address, however many nodes name it, and only from the document's own origin. When the document has all arrived and a node's app has too, the app is started in the origin's process. Each node gets an app of its own, even where two name the same component, and each is told the page's address. It is an app like any other and thinks it has a page: its root is the node it was given. The process gives its nodes numbers of the page's before the browser sees them, so the browser has one tree as before, and an app's nodes cannot be mistaken for the document's or another app's.

What the document put in the node is replaced, in one step, by what the app built as it started. An app can change the nodes it made and which of them are in its node. It has no way to name a node it did not make, and a change to the node it was given (its style, its link, removing it) stops that app and nothing else; what it had put on the page stays as it was. An app that cannot be fetched, is not a component, or fails before it has started leaves what the document wrote in its node. Either way the Console pane says which app and why, and the page and its other apps carry on.

Nodes inside such a node may have `listens=`. An event for one from before the app took over is kept (up to 256 for each app) and given to the app afterwards as an event for a node of its own: the document's node numbered *n* after the node the app was given stands for the app's node *n*, and the event is given only if that node listens for it. `examples/docs/islands.page` has a counter and a drawing pad in one document.

`browser-doc` turns one into the other and shows what a document says:

```sh
cargo run -p shell --bin browser-doc -- compile page.page page.pagec
cargo run -p shell --bin browser-doc -- show page.pagec
cargo run -p shell --bin browser-doc -- check page.page
```

The Rust SDK mirrors GPUI's way of writing interfaces. A view re-describes its interface after a change, and the SDK sends only the differences:

```rust
impl Render for Counter {
    fn render(&mut self) -> Element<Self> {
        div()
            .flex_col()
            .gap(12.0)
            .child(text(format!("Count: {}", self.count)))
            .child(
                div()
                    .role(Role::Button)
                    .bg(rgb(0x2f6fb5))
                    .hover(|style| style.bg(rgb(0x3b82d0)))
                    .on_click(|this: &mut Self, cx| {
                        this.count += 1;
                        cx.notify();
                    })
                    .child(text("Add one")),
            )
    }
}
```

### Live pages

A document need not end. A server that keeps the connection open can go on changing the page (`set`, `append`, `replace` and `remove`, on nodes it gave a `name=`), and a document with an `events /address` line has the browser post presses and typing to that address at its own origin. The page is then interactive with no code in it: the server holds the state. If the server goes, the page stays and the browser asks for it again. [`docs/documents.md`](docs/documents.md) has the format and what is promised; `/live/room.page` on the example server (`examples/live.py`) is one to try, best in two tabs. `examples/live-go` is the same server in Go, standard library only: `cd examples/live-go && go run . 8000`. The Go server also has a larger page, `/live/tracker.page`: an issue tracker with no code in its page. The server keeps the issues and what each window is looking at (the list under a filter, one issue, the form for a new one), and sends every window just the changes to what it shows, so two windows stay in step as issues are opened, moved and commented on. It is `examples/live-go/tracker`; the issues are kept in memory and start afresh with the server.

## Processes and sandboxing

```
browser                      the shell: window, tabs, network requests for apps, origins' stores
├─ browser-chromium          one for all tabs: Chromium's network, profile and painting
│  ├─ browser-chromium Helper (Renderer)   scripts and layout, a process to a site   [sandboxed]
│  └─ browser-chromium Helper …            Chromium's GPU, network and storage services
└─ browser-app               one per app origin: every app from that origin   [sandboxed]
```

Code from the web runs only in the two sandboxed kinds of process. On macOS each applies a deny-by-default profile to itself as it starts, before it reads anything from a site, and first closes every file descriptor it inherited:

- **`browser-app`** can compute and talk to the browser over the socket it was started with. It cannot open a file, make a connection, or start a program. Requests and storage are done by the browser on its behalf, which is where the origin checks are. Apps of one origin share a process (and so can be no better isolated from each other than they are by WebAssembly); apps of different origins never do. The process ends when its last app closes.
- **Chromium's renderer processes** are confined by Chromium's own sandbox, which the helper program switches on before any of Chromium's code runs in it. They exit when the engine does.

An app arrives as WebAssembly and is compiled to machine code before it runs, which is most of what starting it takes. There are two compilers, both working on every core. The thorough one (Cranelift) gets through about 2.5 KiB of an app a millisecond in a development build: 70 ms for the tracker's list. The quick one (Winch) is about three times faster, and its code runs two to four times slower. An app of 256 KiB or more that is seen for the first time is compiled by the quick one and starts on that code, while the thorough one compiles it on another thread. A smaller app is compiled by the thorough one alone, which is done with it in about a tenth of a second or less. The app process hands that code to the browser, which keeps it under the origin's name in `app-storage/compiled` and hands it back before the same app, byte for byte, is next started: then starting takes about 5 ms and the app runs on the better code. A process whose apps have all closed is left up to ten seconds to finish compiling, so that a short visit still leaves its code behind. Machine code cannot be checked the way WebAssembly is, so what keeps this safe is that compiled code is only ever handed to a process of the origin whose process made it. Code from another build of the compiler is refused and the app compiled afresh.

The shell treats everything these processes send as untrusted: messages are decoded strictly, tree changes are validated, storage limits are enforced again on the browser's side, and a request's origin is the one the browser recorded, not one the process names.


## Building (macOS)

Needs rustup (the toolchain is pinned in `rust-toolchain.toml`) and full Xcode in `/Applications` (it does not need to be the `xcode-select` default; `.cargo/config.toml` points builds at it).

```sh
engines/chromium/bundle.sh          # first build downloads Chromium (about 350 MB) to ~/.local/share/cef
cargo run -p shell                  # or: cargo run -p shell -- <address>
```

The engine's build also needs `cmake` and `ninja` (`brew install cmake ninja`). Chromium only runs from inside an app bundle, with a helper app for each kind of process it starts; `bundle.sh` builds the engine and lays that out as `engines/chromium/target/<profile>/browser-chromium.app`, where the shell looks for it (`BROWSER_ENGINE_BIN` names another). Run it again after changing the engine. `CEF_PATH` says where Chromium is downloaded to.

The browser shows its logo in the Dock even when run as a bare program, as `cargo run` does. A development build's is orange and says DEBUG, so it can be told from a release build's blue one when both are running.

rustup's `~/.cargo/bin` must come before any other Rust installation on your `PATH`. If Homebrew's `rustc` comes first it is used instead of the pinned toolchain, even when `~/.cargo/bin/cargo` is called by its full path.

To try the example apps (the Go one needs [TinyGo](https://tinygo.org) and `wasm-tools`; it is skipped without them):

```sh
examples/build.sh
examples/serve.py &                 # serves examples/dist on localhost:8000 with the right media types
cargo run -p shell -- localhost:8000/index.page
```

That opens a document that links to the others: the counters (`counter-rs.wasm`, `counter-go.wasm`), the drawing pad (`sketch-rs.wasm`), a page its app takes over, a page with two apps in it, a web page, and a long document in both forms. Adding `?slow` to an address makes the example server send the file a little at a time, which is how the long document's links show it appearing as it arrives.

`examples/tracker` is a larger one: a made-up issue tracker in several parts. Its overview is a document with two boxes given to apps (`stats.wasm`, `activity.wasm`); the list of issues, a single issue and the settings are each an app of their own (`board.wasm`, `issue.wasm?id=4`, `settings.wasm`), reached by links. A visit fetches and compiles only the parts it shows, and each part is compiled once and kept. The parts share a crate that is built into each of them, and no memory: what one changes (an issue's state, a comment, your name) the others find in the origin's store. The issues themselves are a JSON file the parts ask the example server for.

Shortcuts: `cmd-t` new tab, `cmd-n` new window, `cmd-w` close tab, `cmd-shift-t` open the tab closed last, `cmd-1` to `cmd-8` a tab by its place and `cmd-9` the last, `ctrl-tab` / `ctrl-shift-tab` (or `cmd-shift-]` / `cmd-shift-[`) next and previous tab, `cmd-l` address bar, `cmd-r` reload, `cmd-.` (or `escape`) stop loading, `cmd-[` / `cmd-]` back and forward, `cmd-=` / `cmd--` / `cmd-0` zoom in, out and back to the usual size, `cmd-f` find, `cmd-g` / `cmd-shift-g` (or `enter` / `shift-enter` in the find bar) next and previous match, `cmd-d` bookmark the page, `cmd-y` history, `cmd-alt-b` bookmarks, `cmd-,` settings. A link pressed with `cmd` held (or, in a web page, with the middle button) opens in a tab behind.

Started with no address, the browser opens the tabs that were open last time. Started on one, it opens that and leaves last time's tabs written down for another start. What the shell keeps (history, settings and bookmarks, the open tabs) is described in [`docs/around-the-page.md`](docs/around-the-page.md).

### The design system

The browser's own interface is built from the `design` crate: a `Theme` worked out from the colour of the page under the bar, a short list of sizes, a set of icons, and parts such as `IconButton`, `Button`, `Field`, `Tab`, `MenuRow` and `Notice`. `DESIGN.md` says what each is for.

```sh
cargo run -p gallery                                   # every colour, size, icon and part, in every state
cargo run -p gallery -- --story=buttons --page=e8552d  # one story, over one page colour
cargo run -p design --example tokens ffffff            # the colours over a page, as text
```

The gallery lists its stories down the side, and the row along the top chooses the page colour the parts are shown over. `--size=WIDTHxHEIGHT` sets the window's size.

All of the browser's own interface is built from these parts: the bar, its menus and questions, the new tab page, history, bookmarks and settings, the find bar, downloads, and the developer tools.

The bar takes its colour from the page: the colour the page names with `<meta name="theme-color">` if it names one, else the background an app or document gives its outermost node, else what is seen at the page's top edge, else the system's light or dark. *See-through bar* in the menu lets what is behind the window show through the bar; it is off unless chosen.

Sites' pictures are kept, small, in `icons` beside the history (at most 400 sites), and shown wherever a place is listed. A tab's own menu (a secondary press on it) pins it, silences it, closes it, or closes the others. A tab whose page is playing an `<audio>` or `<video>` that can be heard shows a speaker; sound made with the Web Audio API alone is not noticed.

### Developer tools

`cmd-alt-i`, or `--devtools` on the command line, opens a panel under the page (`--devtools=network` opens it on the requests, `--devtools=console` on what the app says, `--devtools=debugger` on the debugger, `--devtools=history` on the commits, `--devtools=performance` on what the app costs, `--devtools=storage` on the origin's store, `--devtools=faults` on what is made to go wrong, `--devtools=accessibility` on the page as it is said, `--devtools=security` on what holds the page in). Tree, Console, Debugger, History, Performance, Storage, Faults, Accessibility and Security are for the app or document the tab shows; Network works for web pages too:

- **Tree**: every node, with its kind, text, role and link, and for a node a document gave to an app, which app makes what is inside it. Selecting one outlines it in the page, with its margin shaded outside the outline and its padding inside, scrolls the list to it, and lists what the browser knows about it: its margin, border and padding, its size as laid out and the room left inside, its style (and those for hovered, pressed and focused) written as a document writes it, its label, what events it listens for, and how many commands a surface's drawing has. *Pick a node* makes the next click in the page select the node under the pointer instead of reaching the app. Under a selected node's details are the commits that changed it, newest first, each with what the app had just been told (`commit 12, after a click on node 7`: `text`), which is the answer to "why did this change"; choosing one shows the page as it was then. A node that listens for clicks has *Click it*, and one that listens for typing a field whose text is sent on enter: the app hears them as if the page had been used.

  The row above the list finds nodes: what is typed is looked for in each node's text, label, link, kind and role, whatever the case (`#12` finds node 12). Those found are marked in the list, enter selects the next and shift-enter the one before.

  A selected node can be changed where it is. Typing a style property and its value under *change it here* (`background #ffcc00`, `padding 8,16`), or `text New words` for a text node, and enter, changes the browser's copy of the page; clicking a line of the node's style puts it in the field to be changed. The app is told nothing, and goes on from what it last set itself: when a later commit sets that node's text or style again, what the app set is what shows, and both the pane and the Console say that the change is gone. Until then the node is marked ✎ in the list, and *Put back* gives it what the app gave it. While a node is changed, only its outline is drawn over it, so that how it looks can be seen.

  A node with a style for being hovered, pressed or focused has *Show it hovered* (and so on) beside that style, which draws it so without the pointer or the keyboard being there, until the button is clicked again or another node is selected.

  *Page area* gives the page the room of a phone (390 × 844), a tablet (820 × 1180) or a laptop (1280 × 800) in place of what the window has; a page larger than the room scrolls in it. The app sees what it would in a window of that size (a surface is told its new size), and nothing that says why.

  A surface's drawing is listed command by command (`rectangle at 10, 20, 100 × 40, filled #2f6fb5`). *One fewer* and *One more* draw the surface only as far as a command, clicking a command draws as far as it, and *All* draws everything again: what a drawing is built up from, and which command covers which.

  On the command line `--inspect=TEXT` selects the first node TEXT finds once the page has one, `--show-as=hovered` (or `pressed`, `focused`) shows it so, `--change="background #ffcc00"` changes it, `--draw-to=N` draws only the first N commands of it, and `--page-size=phone` (or `tablet`, `laptop`, `640x480`) sets the page area. All of them need `--devtools`.
- **Console**: what the app said, among what it and the browser did to each other, oldest first, each line with the time into the page's life. What the app said is every line it printed to standard output or standard error (`println!` in Rust, `fmt.Println` in Go, and a panic's message), and every message it logged through the `console` interface at one of four levels (`browser_ui::console::warn("…")` with the Rust SDK). What happened is each commit, summed up by kind of change, each event the browser sent, and the browser's own remarks. When an app crashes, the stack it was on is listed innermost first, with each function's name and, if the app was built with debug information, its file and line; frames in the app's own code stand out from those in its language's library. Runs of the same line fold into one with a count. *All*, *App* and *Problems* choose which lines are listed, the filter takes words a line must contain, and *Copy* and *Save…* take what is listed as text. The newest 2000 lines are kept. An app that says more than 400 lines in a second has the rest of that second dropped and counted, and a line longer than 4096 bytes is cut. `examples/console-rs` is an app that prints, logs and crashes when asked to (`console-rs.wasm?panic` crashes as it starts).

  For a document the Console also says what is wrong with it and where. A fault in markup is quoted with a mark under the word it is about:

  ```text
  4 |     "There" role=banner text-size=20
    |             ^
  ✕ stopped: This document cannot be shown: line 4: `banner` is not a role.
  ```

  `browser-doc check page.page` says the same on the command line, and its exit status says whether the document can be shown, for use in a build. For a live page (*Stream* lists only these, and `--devtools=stream` opens on them) each change the server sent is a line in the document's own words (`⇣ set count "41"`, `⇣ append log: 2 nodes`), next to the commit it made; each event posted is a line (`⇡ {"node":"add","event":"click",…}`) followed by the server's answer; and when the connection is lost the Console says so, and when and for which time the page is being asked for again. When a page's app takes it over and builds something different, the nodes that differ are listed, which is what the prerendered page got wrong.

- **Network**: every request made for the tab. The browser makes the requests of apps and documents itself, so those are shown in full: the probe that finds out what an address serves, the download of the app or document (its size counting up as a document streams in), and each request an app makes, including the ones the browser refused and why. A web page's requests happen inside Chromium, which reports that they were made (method, address, headers, purpose) but not what came back. Columns sort when clicked; the buttons list requests by who made them or only those that failed; the filter takes words the address must contain, `method:`, `status:` (`status:4` is any 4xx), `type:` and `from:`, and a leading `-` to leave matches out. Selecting a request shows its headers, the body sent and received (JSON laid out, bytes as hex, the first 64 KiB kept), and its timing, with buttons to copy its address or a `curl` command that makes it again. The log starts afresh with each page unless *Preserve log* is on, and keeps the newest 1000 requests.

- **Debugger**: an app held where it is, to be looked into and stepped through. An app can be held only if it was started to be debugged, which the pane's button does for the tab (and `--debug` on the command line for every app): it is fetched again and compiled so that each WebAssembly value can be found and its code can be stopped anywhere, which makes it slower, and that code is never kept for later visits. Such an app is held:

  - at a **breakpoint**. *Hold it at* takes a function, by its name or the end of it (`share` finds `console_rs::share`), or a line of a file by the end of its path (`lib.rs:46`, or `console-rs/src/lib.rs:46` where two files are called `lib.rs`), and lists each with what it turned out to be: the whole name, the next line that has code if that one has none, or that nothing was found. A function is held as it is entered, with its arguments in its first variables. Breakpoints stay for the origin until taken off (×) or the browser is closed, and are in place before the app starts, so its start can be held; `--break=share` on the command line sets one for every app. Lines need the app to be built with debug information (`debug = "line-tables-only"` is enough for Rust);
  - when **paused**: *Pause* holds a running app at the next thing it does, in the middle of whatever it is busy with, or at the start of what it is next called for if it is idle;
  - when it **goes wrong**: it crashes, is refused something by the browser, or stops responding. It is held there instead of being stopped.

  Held, the pane shows:

  - the calls it is in, innermost first, by name and by file and line as in a crash's stack. After a fault it opens on the innermost one in the app's own code;
  - for the chosen call, its variables and the values it was working with. These are WebAssembly's, not the language's: numbered, not named, and numbers only (`local 2  i32 1048384 (0xfff40)`), and an optimised function keeps in them whatever it likes;
  - the module's globals, the first of which is, for Rust, C and Go, the top of the app's own stack in memory;
  - its memory, 256 bytes at a time as hex and text, starting at the top of that stack, with a field for an address (`0x1f40` or `8000`) and buttons to go back and on.

  From a breakpoint or a pause, *Go on* lets it run, *Step over* takes it to the next line of the function it is in (running whatever that line calls), *Step into* to the next line wherever that is, including inside a function the line calls, and *Step out* until the function it is in has returned. Lines are the app's own, so in optimised code a step can land a few lines on, or in a function that was folded into this one; an app with no debug information is stepped an instruction at a time. From a fault there is only *Let it go*, which lets it stop as it would have. Closing or leaving the page lets go of it too. The other apps of the origin run on meanwhile, and the time an app spends held is not counted against the time it is allowed for a call. `console-rs.wasm?panic` with `--debug --break=share --devtools=debugger` shows one held at a breakpoint as it starts.

- **History**: every commit the app or document has made, newest first, with the time, what the app had just been told (the start, a click on a node, the answer to a request; for a live page, what its server sent) and the changes summed up. Choosing one, or stepping with *Earlier* and *Later*, draws the page as it was after it in place of the page as it is now, under a label that says so. The app is not taken back and hears nothing of what is done to the old page; it runs on, and *Now* returns to a page with everything it has done since. The pages of an app that has stopped can still be gone back through, up to the one it stopped on. The newest 2000 commits are kept, fewer if they are large.

  An app is also written down from the other side: everything it has been told since it started, in order, with the random numbers, clock readings and stored values it was given on the way. That is its *session*, and it is all an app knows of the world, so an app told the same again comes to the same place:

  - *Start it again* fetches the app afresh, starts it, and tells it its session, so that it is where it was. If its code has changed in between, this is the new code in the old state. Requests are answered from the session and not made again; those still unanswered are made once it has caught up. `--watch=FILE` on the command line does this for every app showing whenever the file changes, so with the app's own `.wasm` named, a rebuild shows up in the open page without the page being used again from the start.
  - *Save session…* writes the session to a file, and `browser-app replay app.wasm app.session` starts the app and tells it that session with no browser, no window and no network, printing each thing it is told, what it says and commits, and the page it ends with. Its exit status says whether the app got to the end, so a saved session is also a test. The app is confined there as it is in the browser.

  A session file holds everything the app was told, the answers to its requests and what it found stored among it, so it is worth a look before it is sent to anyone. An app that crashes leaves its session as it goes, so what led up to the crash can be saved afterwards. A session holds up to 4 MiB of what the app was told; an app told more has none, and the pane says so. Documents and the apps inside them have a history but no session.

- **Performance**: what an app costs. It needs nothing switched on, and is kept from the moment the app starts:

  - *Starting*: how long the app took to download, how large it is and how its code was made ready (compiled by the thorough compiler, by the quick one, to be debugged, or kept from an earlier visit and only read in) and how long that took, how long its own start-up code ran, how long it took over being told to start, and when its first commit came;
  - *Memory*: how much the app has of the 256 MiB it may have. A WebAssembly app's memory only grows, so this is also the most it has had;
  - *Commits*: how many, how many a second lately, how many changes in all and in the largest, and how many commits changed nothing, which is an app redrawing when it had no need to;
  - *Calls*: each time the app was told something (the start, a click, the answer to a request), newest first, with how long it took and what part that is of the 5 seconds and of the work one call may take before the app is stopped. A call that uses half of either is yellow here and is warned of in the Console, since the next one may be the one that is stopped.

  *Profile* samples the app about every millisecond while its code runs, until *Stop*; it can go on while the page is used. What comes of it is a chart of the app's functions, each under the one that called it and as wide as the time found in it, so that the widest bar with nothing under it is where the time goes. Clicking a function gives its figures (the time in it and what it called, the time in itself, and who called it), *Zoom to it* makes it the whole width, and under the chart are the functions most time was found in themselves, whoever called them. *Save profile…* writes the samples as a file that the [Firefox Profiler](https://profiler.firefox.com) opens. `--profile` on the command line profiles every app from its start until it is stopped in the tools, and `--profile=2` for that many seconds, which is how to see what starting costs. `console-rs.wasm?busy` with `--profile=2 --devtools=performance` shows one, and its *Work hard* button is something to profile by hand.

  A sample is taken where the app's code looks at the clock, which is as it enters a function and each time round a loop, so a long stretch with neither is counted to the function it is in when it next does; and only while its own code runs, so time the app spends waiting for an answer is not in it. Function names need the app to keep its name section, which a release build does unless it is stripped. An app being debugged is not profiled, and its code is slower anyway. Other apps of the origin are looked in on more often while one is profiled, which costs them a little; none of them can tell.

- **Storage**: what the page's origin has in its store, which every app of the origin shares: each key with what its value looks like (text, JSON or bytes), its size and the start of it, and how much of the 5 MiB an origin may keep is used. Typing `key = value` and enter sets a value; clicking a key puts it in the field to be changed; × removes it, and *Remove all* the lot. A change is made to what the browser keeps and to the copy the origin's process reads, so the next thing an app reads is what was set, but an app is not told that the store changed under it, any more than it is when another app of the origin writes. Values are set as text. The pane also says how much compiled code is kept for the origin from earlier visits, and *Remove it* has its apps compiled again next time. The store is read when the pane is opened and again after each commit; *Read again* reads it now.

- **Faults**: things made to go wrong on purpose, for the page's origin in every tab, until they are taken off or the browser closes. A yellow line in the pane says when any are on.

  - *Requests*: a rule is part of an address (or `*` for every request) and what is done to the requests it matches: `fail` (the app is told the request failed, and nothing is sent), a status such as `503` (the app is answered with that status and nothing else, and nothing is sent), or `delay 2000` (it is sent that many milliseconds late, up to a minute). The first rule that matches applies. They cover the requests an origin's apps make and the events its live pages post, and each shows in Network: a failed one as refused, an answered one with an `x-answered-by: the developer tools` header.
  - *Full*: whatever an app writes to the store is refused as it is when the origin has kept all it may. What is set in the Storage pane is still kept.
  - *Compile afresh*: compiled code kept from earlier visits is not used, so that each start is a first visit.
  - *The same every time*: apps are started with random numbers that come from a fixed start, and a clock that reads a millisecond later each time it is looked at, however long that took. Two runs told the same things then do the same things, which is what makes a difference between them findable. Both this and *Compile afresh* apply from the next time an app is started.
  - For a live page, *Drop the connection* has the browser give up on it as if the network had gone (the page then asks for its server again, as it does for a real loss), and *Stall it for 10 s* leaves what the server sends unread for that long.

  `--fault` on the command line sets any of these for every origin from the start: `--fault="api/ 503"`, `--fault="* delay 500"`, `--fault=storage-full`, `--fault=skip-code`, `--fault=repeatable`.
- **Accessibility**: the page as assistive technology is given it. Each thing the browser says is listed in the page's order with what it is (its role, or `text`, `text input`, `link`, `surface`) and what it is called (its label, or the text inside it), set in from what it is inside, and with where the tab key reaches it. Clicking a row selects the node, in the page and in the Tree pane. Under a row is what is wrong with it, of what can be checked without judgement:
  - something that can be pressed, a field or an image with nothing to call it: no label, and for what can be pressed no text inside either;
  - something that listens for clicks and has no role, so that it is not said to be a button;
  - text too close in colour to what is behind it: less than 4.5 to 1, or 3 to 1 for text of 24 pixels or more (or bold of 18.66 or more). The colours are worked out from the styles of the node and what it is inside, with each background's and the text's transparency; what a surface draws behind or as text is not looked at;
  - a surface that hears the pointer and nothing a keyboard does.

  *Only what is wrong* leaves the rest out. *Show the tab order on the page* numbers every node the tab key stops at, in the order it reaches them, over the page (`--tab-order` on the command line).
- **Security**: what holds the page in, in five parts. *Origin* is the one the browser recorded for the page. *Where it runs* names the process and how many of the origin's pages share it, and says whether the operating system is confining it: the browser asks the system about that process each time the pane is drawn, and says so in red if it is not confined. *What it is allowed* is the rules an app, or a document, is under. *What it was refused* lists each request the browser would not make, newest first, with the rule that refused it (another origin, a header only a browser may set, more requests at once than an origin may have, a fault set in Faults), and why the app was stopped if it was. *How near it is to what it may have* sets what the browser has counted against each limit, nearest first, with a bar that turns amber at half and red at nine tenths: memory, the time and the work of the costliest of the last calls, the app's size, the page's nodes, the origin's store, and requests waiting at once.

Four things reach outside the window:

- **An app with no window.** `browser-app run app.wasm --events script.txt` starts an app, tells it what a script says, and prints the page as text after each commit, with no browser, no window and no network. It is for a build or a test: the exit status says whether the run got to its end, and the app's clock and random numbers are the same every run, so what is printed can be compared with what was printed before. A script is lines of words:

  ```text
  # Set up, wherever written:
  answer /api/issues.json 200 issues.json    # what a request whose address has this in it is answered with
  store theme dark                           # what the app's store starts with

  # In order, each once the app has finished with the last:
  click "Add one"                 # a node by what it says or is labelled, or by number: click #9
  type "Your name" "Ada"
  resize #3 640 480
  press #3 10 20                  # the pointer goes down; then `move` and `release`
  expect "Count: 1"               # the run fails unless the page says this
  expect-not "Loading"
  ```

  A node picked by its words is the first that says them, or is around something that says them, and listens for what is sent; an event for a node that does not listen for it ends the run, since the browser would never send it. A request the script has no answer for fails, as with no network. `--last` prints only the page the run ends with, and `--url=ADDRESS` says where the app is to believe it came from. The app is confined as it is in the browser.
- **Requests as a HAR file.** *Save as HAR…* in the Network pane writes every request listed to a file in the HTTP Archive format, which Chromium's and Firefox's tools and most proxies open. A body is in it only as far as the browser kept it (its start), and says so; a request that failed or that the browser refused has status 0 and says why.
- **Chromium's own tools, for a web page.** A web page is Chromium's to take apart. *Inspect with Chromium's tools* in the page's menu opens them on what was pressed, in a window of their own, and so does *Open Chromium's tools* in the browser's tools when the tab shows a web page (`--web-tools` on the command line opens them on the first web page loaded).
- **A debugging port.** `--debug-port=9229` (or `--debug-port=0` for any port that is free) lets another program give the Debugger pane's commands. It is shut unless asked for, listens on this computer only (127.0.0.1), and prints its address and a token on standard error as the browser starts; the first line a program sends has to be `token` and that token, or it is told no and the connection is closed. After that each line is a command for the app in the tab in front, answered with one line of JSON: `status`, `stack`, `pause`, `continue`, `step over` (or `into`, `out`), `break PLACE`, `unbreak PLACE`, `breakpoints`, `memory ADDRESS` then `memory` to read what was fetched, `console LINES`, `tree`, `help`. When the app is held or let go the browser sends a line unasked (`{"event":"paused",…}` with the stack, `{"event":"resumed"}`). As in the pane, the app has to have been started to be debugged (`--debug`).

  ```sh
  browser http://localhost:8765/console-rs.wasm --debug --break=render --debug-port=9229
  nc 127.0.0.1 9229      # then type: token <the token printed>, stack, step, continue
  ```

**Variables by name, in LLDB.** The Debugger pane shows a held app's variables as WebAssembly has them: numbered, and as numbers. To see them as the language has them (`number = 3`, a struct's fields, a string), hand the held app to LLDB, which reads the debug information the app was built with. LLDB does all of that itself; the browser only tells it where the app is and gives it the app's code and memory.

```sh
browser http://localhost:8765/console-rs.wasm --debug --break=console_rs::is_prime --debug-port=9229
# Over the debugging port (after `token …`): bring the app to the breakpoint, then ask for LLDB's port.
#   click "Work hard"      → {"clicked":16,"ok":true}
#   lldb                   → {"ok":true,"port":51650,"lldb":"process connect --plugin wasm connect://127.0.0.1:51650",…}
lldb
(lldb) process connect --plugin wasm connect://127.0.0.1:51650
(lldb) bt
(lldb) frame variable
(unsigned int) number = 3
(unsigned int) divisor = 2
(lldb) breakpoint set --file lib.rs --line 78
(lldb) continue
(lldb) next
(lldb) finish
(lldb) detach
```

- The app has to be held when `lldb` is asked for (a breakpoint, or `pause`), since LLDB attaches to something stopped. The port it gives is on this computer only, takes one connection, and is shut again if nothing connects within two minutes. It is opened only from the debugging port, so only by a program that has the token.
- The app has to carry its debug information: for Rust, `debug = true` in the profile it is built with (`examples/console-rs` is built so), not `line-tables-only`, which gives LLDB lines and no variables. Optimised code keeps fewer of its variables anywhere a debugger can find them; LLDB says `<variable not available>` for those, and a build with `opt-level = 0` or `1` keeps more.
- Source lines, the stack with inlined calls, breakpoints by function and by `file:line`, `continue`, `next`, `step`, `finish`, `thread step-inst`, `frame variable`, `memory read` and `detach` were tried with the LLDB that comes with Xcode (lldb-2103). Two things there do not work: a breakpoint with a condition (`--condition`) makes that LLDB crash when it is reached, because it tries to compile the condition and cannot for WebAssembly, and a watchpoint is refused. That LLDB has no Rust plugin, so Rust values are shown the way C's would be (an enum as its parts, a `&str` as a pointer and a length).
- While LLDB is connected the Debugger pane goes on showing where the app is, and its own buttons still work; LLDB is not told what they did, so use one or the other to move the app. When LLDB detaches or goes away its breakpoints are taken out and the app goes on. An app held where it crashed can be looked at in LLDB and not stepped.
- `click NODE` on the debugging port (`click #16`, `click "Work hard"`) sends a click as the Tree pane does, to bring an app to a breakpoint without the mouse.

The tools read what the browser already holds. The app cannot tell it is being looked at, except that one being debugged runs slower: it is asked nothing, its session is written down by the browser as it is told things, whether the tools are open or not, and events sent from the Tree pane arrive as any event does. What Faults does to it is nothing it could not meet anyway (a request that fails, a full store, a quiet server), and it is not told the tools did it.

Zoom covers both engines and is kept for each site, in any tab and between runs: Chromium is told the page zoom, and apps and documents are drawn larger by the browser without being told. An app's surface keeps its own units and is simply told it has less room, as in a narrower window. Find searches the text of an app or document, ignoring case, marks every match and scrolls to the current one; it is done by the browser over the tree, so it works in every app without the app's help. In a web page Chromium does the searching and reports the count.

## Tests

```sh
cargo test --workspace              # protocol, shell, app host and process, sandbox, renderer, Rust SDK, design system
cargo test -p platform-host -- --ignored   # the Go counter; needs TinyGo and wasm-tools
(cd engines/chromium && ./bundle.sh && cargo test)   # drives the real engine process against local test pages
```

The shell and renderer tests use a simulated GPUI window. The app host tests build and run real components, including one that tries to read files, open a socket, use all memory and loop forever.

The sandbox tests run a probe program under each profile and check what it could still do (`~/.ssh`, files, connections, starting programs). The shell's tests start real `browser-app` processes: that they are confined, shared by origin and no further, keep nothing the browser had open, are refused requests to other origins (with a second local server that must never be contacted), and get their origin's store and nobody else's. The engine's tests check that Chromium's renderer processes are confined and exit with the engine, that views in one engine share what sites keep and close apart, and that the engine ends when the shell does.

## Current limits

- A response the engine cannot display is saved to Downloads without asking where; a download cannot be paused, cancelled or resumed, and the list of them lasts only as long as the window.
- A page that opens a new view (`target="_blank"`, `window.open`) gets a new tab of its own, so the two pages have no script connection to each other (`window.opener` is absent, and `window.open` with no URL opens nothing).
- Permission prompts cover the camera, microphone, location and notifications; anything else a page asks for is shown as "other". Answers are not remembered between requests.
- Loading shows as a dot on the tab; there is no progress bar.
- Background tabs stop painting but keep their renderer and memory.
- The address bar suggests only places already visited (and searches nothing as you type). Pressing the padlock (or what stands in its place) says what it means; it does not show the certificate, which the engine does not report. A page that failed for its certificate cannot be gone on to.
- Who searches is one of four (Settings); another cannot be added.
- History is one line an address, not one a visit: it knows how often and when last, not each time. Its page lists by how long ago, not by date, and shows the newest 300 that match.
- Bookmarks are one flat list, without folders or a bar, and cannot be renamed.
- Only the first window's tabs are written down to open again; a tab opens again at its address, without its own back and forward.
- Tabs are dragged within a window, not between windows or out into a new one, and the tab being looked at (which shows as the address) cannot itself be picked up.
- Text input into pages covers plain keys; no input-method support yet.
- The engine process itself (`browser-chromium`) is not sandboxed: it holds the network, the profile and the GPU, as Chromium's browser process does in any browser built on it.
- Chromium paints in software and each frame is copied once into the surface the shell shows. Painting on the GPU straight into a shared surface is not built.
- Pages cannot print or show their own alerts (`alert`, `confirm`, `prompt`), and a page asking where to save a file is refused. A page's own cursor image is not shown, only the standard shapes. The menu of the other mouse button has no "save image", "save link" or spelling suggestions.
- The engine builds and runs on macOS only so far. App processes are sandboxed on macOS only; on other platforms they say so on standard error and run unconfined.
- GPU surface sharing is macOS only; other platforms would use the slow pixel path and have not been built.

App platform:

- A run with no window lays nothing out and draws nothing: it knows the tree, not where anything is, so a script cannot press on a point of the page, only on a node, and nothing is ever hovered. Documents and live pages are not run this way, only apps.
- The debugging port speaks for the tab in front only, to at most four programs at once, and what it says of a held app is what the Debugger pane shows: numbers as WebAssembly has them. The language's named values are LLDB's to show, not the browser's own tools': the Debugger pane has no named variables, watchpoints or conditional breakpoints of its own (nor does LLDB give them here: see above). Anything on this computer that learns the token can use the port.
- Chromium's tools are a window of the engine's, not a pane of the browser's: they do not dock, and the browser's own Network pane still shows nothing of what came back for a web page's requests.
- An app or document cannot set its tab's title; the tab shows its file name. Images and lists that only build what is visible are not there yet.
- A surface's drawing is replaced whole each time it changes, and is drawn again from its commands every frame it is on screen. There are no images, gradients, dashes, transforms or clipping shapes in a drawing, and text in it is one line at a time, unmeasured: an app cannot ask how wide a line will be. Surfaces hear the main pointer button only: no wheel, keys, touch or hover leaving. Raw GPU surfaces, the second stage, are not built.
- Documents have no images or tables, and text cannot mix styles or links within a paragraph: a link is a node of its own. Markup has no way to name a style once and reuse it, so repeated styles are written out each time. A node is shown when the next one begins, so the last node to have arrived waits for what follows it.
- The stream of changes is encoded as the browser encodes changes between its own processes, so it follows the browser's types and will change when they do; only its version number guards that. It is not always smaller than the markup: for a page that is mostly prose it is slightly larger. `browser-doc` cannot turn a stream back into markup; `show` prints the changes instead.
- A compiled document is cut into batches by size of source, not at sensible places in the page.
- A live page cannot have apps (an `app` line or `app=` on a node), and its server is told of presses and typing only: not of keys such as enter, of the pointer, or of the page being closed (it finds that out when the connection goes). A press is not shown as on its way, and one the server never answers is not tried again. When the browser asks again for a page whose server went, it is a new page: where it was scrolled to and what was typed are lost. `browser-doc` cannot write a live stream; a server writes the markup, or the frames itself.
- A document's server that says nothing for a minute is taken to be gone, whether or not the document is one that goes on.
- An app for part of a page always replaces what the document put in its node, even when it builds the very same thing, and what was typed into a text field there before it arrived is lost. It starts as soon as it can: there is no `start=first-use` for it. A document cannot have such apps and an `app` line both, and one cannot be inside another. An app that stops leaves its nodes on the page, where they no longer answer. The apps of a page share the page's limit on nodes and its origin's on requests.
- A link has no visited state, and links cannot point within a page (`#part`).
- Animation in apps and documents is easing between looks, fading in, and runs of frames. Only shapes can be turned (a box with nothing in it, and what a surface draws other than text), and nothing can be scaled; every step is even, with one curve for transitions and none to choose; an animation cannot be paused or told where to start; a node that is removed goes at once; and the pressed look switches at once. A page that animates for ever is redrawn sixty times a second while it shows. An app built before these were added to `wit/ui.wit` has to be built again (`examples/build.sh` does the examples).
- Find in an app or document does not look inside surfaces or text fields, and matches within one text node only, so a phrase split across nodes is not found.
- Developer tools cover the tree, the console and the requests. The accessibility checks are of names, roles, text colours and pointer-only surfaces and of nothing else (not the order of headings, not what a surface draws, not whether a name is a good one), and the tab order is the order the browser gives, which an app cannot change. The Security pane lists refused requests and why an app was stopped, but not a write the store refused or output the app printed too fast, which the app is told or the Console says. Faults cannot be made for the page's own download or for web pages, a stored value can only be set as text, a profile is of the app's own code only and not of the browser's work on its behalf (laying out and drawing what it commits), a change made to a node in the Tree pane is to the base style or the text only (not to a state's style, a label, a link or a drawing, and nodes cannot be added, moved or removed), a page given a size larger than its room is scrolled and not scaled to fit, and an app's source is not shown beside where it is held (only the file and line), breakpoints cannot have conditions and are forgotten when the browser closes, the app itself cannot be taken back to an earlier moment (only its page can be looked at as it was, and the app started again from its whole session), and its variables are shown as WebAssembly's numbered values, without the names and types its language gave them. A crashed app's stack names files and lines only if the app was built with debug information. For web pages there are no tools beyond the Network pane's list of requests: Chromium's own developer tools are not switched on.
- Text in an app or document is selected node by node in the order drawn: a drag that leaves all text keeps the selection where it was, text in a surface cannot be selected, and a selection is let go of whenever the app changes its tree.
- The keyboard goes through links, fields and what listens for clicks in the order they are drawn; an app cannot choose the order, take a node out of it, or move the focus itself.
- No extensions, and no JS polyfill for running apps in other browsers.
- Requests are whole: no streaming, bodies up to 16 MiB, 30 seconds, at most 32 at once per origin, and methods GET, HEAD, POST, PUT and DELETE. There is no way to ask another origin, with or without that origin's consent, and no permission prompts for anything further yet, because nothing further exists to ask for.
- An origin's store is written out whole on every change, and there is no interface for the user to see or clear it. Two tabs writing the same key: the last one wins.
- An app is compiled whole, after all of it has arrived, the first time it is seen; nothing is compiled while it downloads, because Wasmtime compiles only a whole component. A large app first seen runs on the quick compiler's code until it is next started (a reload, or coming back to it): it is not moved to the better code while it runs. Compiled code is kept for 64 apps an origin and never cleared, and there is no interface for the user to see or clear it. A process that an app broke out of (within its sandbox) could leave compiled code that its origin's later processes would run.
- An app that asks for a file or the environment finds nothing rather than failing to load, because language runtimes (Go's in particular) ask as they start. Sockets and the time of day stop the app.
- The Go example calls the interface directly; there is no Go SDK yet.
- Text inputs are one line, with no undo and no input-method support.
- A tab's history covers pages, apps and documents alike, but an app or document is fetched and started again when you go back or forward to it: it does not come back in the state it was left in.
- Children are matched by position when the Rust SDK compares descriptions; there are no keys, so inserting at the start of a long list re-sends the rest.
- Looking up a typed address costs one extra `HEAD` request, made by the shell outside Chromium's cookies and cache.

## Licence

Copyright 2026 ThatCatDev. Licensed under the Apache License, Version 2.0: see [`LICENSE`](LICENSE). Chromium, which the web engine downloads and embeds, has licences of its own.
