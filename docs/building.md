# Building and running

Everything needed to build Cambrian on macOS, run it, try the examples and run the tests. The short version is in the [README](../README.md#try-it).

## Building (macOS)

Needs rustup (the toolchain is pinned in `rust-toolchain.toml`) and full Xcode in `/Applications` (it does not need to be the `xcode-select` default; `.cargo/config.toml` points builds at it).

```sh
engines/chromium/bundle.sh          # first build downloads Chromium (about 350 MB) to ~/.local/share/cef
cargo run -p shell                  # or: cargo run -p shell -- <address>
```

The engine's build also needs `cmake` and `ninja` (`brew install cmake ninja`). Chromium only runs from inside an app bundle, with a helper app for each kind of process it starts; `bundle.sh` builds the engine and lays that out as `engines/chromium/target/<profile>/browser-chromium.app`, where the shell looks for it (`BROWSER_ENGINE_BIN` names another). Run it again after changing the engine. `CEF_PATH` says where Chromium is downloaded to.

The browser shows its logo in the Dock even when run as a bare program, as `cargo run` does. A development build's is orange and says DEBUG, so it can be told from a release build's blue one when both are running.

rustup's `~/.cargo/bin` must come before any other Rust installation on your `PATH`. If Homebrew's `rustc` comes first it is used instead of the pinned toolchain, even when `~/.cargo/bin/cargo` is called by its full path.

## The examples

To try the example apps (the Go one needs [TinyGo](https://tinygo.org) and `wasm-tools`; it is skipped without them):

```sh
examples/build.sh
examples/serve.py &                 # serves examples/dist on localhost:8000 with the right media types
cargo run -p shell -- localhost:8000/index.page
```

That opens a document that links to the others: the counters (`counter-rs.wasm`, `counter-go.wasm`), the drawing pad (`sketch-rs.wasm`), a page its app takes over, a page with two apps in it, a web page, and a long document in both forms. Adding `?slow` to an address makes the example server send the file a little at a time, which is how the long document's links show it appearing as it arrives.

`examples/tracker` is a larger one: a made-up issue tracker in several parts. Its overview is a document with two boxes given to apps (`stats.wasm`, `activity.wasm`); the list of issues, a single issue and the settings are each an app of their own (`board.wasm`, `issue.wasm?id=4`, `settings.wasm`), reached by links. A visit fetches and compiles only the parts it shows, and each part is compiled once and kept. The parts share a crate that is built into each of them, and no memory: what one changes (an issue's state, a comment, your name) the others find in the origin's store. The issues themselves are a JSON file the parts ask the example server for.

## Shortcuts

`cmd-t` new tab, `cmd-n` new window, `cmd-w` close tab, `cmd-shift-t` open the tab closed last, `cmd-1` to `cmd-8` a tab by its place and `cmd-9` the last, `ctrl-tab` / `ctrl-shift-tab` (or `cmd-shift-]` / `cmd-shift-[`) next and previous tab, `cmd-l` address bar, `cmd-r` reload, `cmd-.` (or `escape`) stop loading, `cmd-[` / `cmd-]` back and forward, `cmd-=` / `cmd--` / `cmd-0` zoom in, out and back to the usual size, `cmd-f` find, `cmd-g` / `cmd-shift-g` (or `enter` / `shift-enter` in the find bar) next and previous match, `cmd-d` bookmark the page, `cmd-y` history, `cmd-alt-b` bookmarks, `cmd-,` settings. A link pressed with `cmd` held (or, in a web page, with the middle button) opens in a tab behind.

## Starting

Started with no address, the browser opens the tabs that were open last time. Started on one, it opens that and leaves last time's tabs written down for another start. What the shell keeps (history, settings and bookmarks, the open tabs) is described in [`docs/around-the-page.md`](around-the-page.md).

## The design system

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

## Tests

```sh
cargo test --workspace              # protocol, shell, app host and process, sandbox, renderer, Rust SDK, design system
cargo test -p platform-host -- --ignored   # the Go counter; needs TinyGo and wasm-tools
(cd engines/chromium && ./bundle.sh && cargo test)   # drives the real engine process against local test pages
(cd web && cargo test --workspace)   # what shows documents and live pages in other browsers
```

GitHub runs all of these for every pull request (`.github/workflows/tests.yml` on Linux, `.github/workflows/macos.yml` on macOS).

The shell and renderer tests use a simulated GPUI window. The app host tests build and run real components, including one that tries to read files, open a socket, use all memory and loop forever.

The sandbox tests run a probe program under each profile and check what it could still do (`~/.ssh`, files, connections, starting programs). The shell's tests start real `browser-app` processes: that they are confined, shared by origin and no further, keep nothing the browser had open, are refused requests to other origins (with a second local server that must never be contacted), and get their origin's store and nobody else's. The engine's tests check that Chromium's renderer processes are confined and exit with the engine, that views in one engine share what sites keep and close apart, and that the engine ends when the shell does.
