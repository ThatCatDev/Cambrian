# browser (working name)

A web browser with two content engines behind one address bar:

- **Legacy web**: HTML, CSS and JS rendered by [Servo](https://servo.org), running in its own process.
- **New platform** (not built yet): pages are WebAssembly components that drive a browser-owned UI tree over a typed API, rendered with [GPUI](https://gpui.rs).

The shell (window, toolbar, tabs) is a GPUI app.

## Layout

| Path | What |
| --- | --- |
| `crates/shell` | The GPUI app. Binary: `browser`. |
| `crates/engine-ipc` | Wire protocol between the shell and engine processes. |
| `crates/surface-share` | Passes GPU surfaces (IOSurfaces) between processes on macOS. |
| `engines/servo` | Servo content process. Binary: `browser-servo`. **Separate Cargo workspace.** |
| `wit/ui.wit` | The app platform's interface: what an app can ask of the browser. |
| `crates/platform-host` | Runs an app's WebAssembly component (Wasmtime) and holds its UI tree. |
| `crates/platform-render` | Draws an app's UI tree with GPUI and sends its events back. |
| `crates/guest-sdk-rust` | `browser-ui`: write apps in Rust in the style of GPUI. |
| `examples/counter-rs`, `examples/counter-go` | The same counter app in Rust (with the SDK) and Go (raw interface). |

### Pages

Servo is a separate workspace and process because its exact dependency pins (ICU, freetype, unicode-properties) cannot share a dependency graph with GPUI's. Each tab has its own `browser-servo` process, started with one end of a Unix socket pair as its standard input; input goes out and page state comes back over it.

On macOS the engine renders on the GPU into surfaces it hands to the shell as Mach port rights, and the shell puts them on screen without copying. The shell only accepts surfaces from the process it started. Without a surface service (other platforms, and the tests' pixel mode) the engine renders in software and sends each frame's pixels over the socket. At a 2200x1420 page, debug build, a full-page animation runs at about 65 frames per second with shared surfaces and 9 with pixels (`cargo test --test probe -- --ignored --nocapture` in `engines/servo`).

### Apps

A URL whose response is `application/wasm` is an app: a WebAssembly component built against `wit/ui.wit`. Which engine a URL gets is decided by that content type, not by its scheme or file name. For an address typed or opened in a new tab, the shell asks the server (a `HEAD` request) before choosing. For a link followed inside a page, Servo reports that it landed on an app and the shell takes over, after checking with the server itself.

An app does not draw. It describes a tree of nodes (boxes, text, scroll areas, text inputs) with typed styles and accessibility information, and commits changes in batches. The browser owns the tree: layout, drawing, hover and pressed styles, text editing and the accessibility tree all happen in the browser without calling the app. The interface is write-only; the app hears back only through the events it asked for.

Apps are confined by what they are given rather than by rules about what they may do. The UI interface, random numbers and elapsed time are all there is: no files, network, environment or time of day. Each app also has a memory limit (256 MiB) and a limit on how long one call into it may run.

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

## Building (macOS)

Needs rustup (the toolchain is pinned in `rust-toolchain.toml`) and full Xcode in `/Applications` (it does not need to be the `xcode-select` default; `.cargo/config.toml` points builds at it).

```sh
(cd engines/servo && cargo build)   # first build compiles Servo: about 4 minutes, 6.5 GB
cargo run -p shell                  # or: cargo run -p shell -- <address>
```

rustup's `~/.cargo/bin` must come before any other Rust installation on your `PATH`. If Homebrew's `rustc` comes first it is used instead of the pinned toolchain, even when `~/.cargo/bin/cargo` is called by its full path.

To try the example apps (the Go one needs [TinyGo](https://tinygo.org) and `wasm-tools`; it is skipped without them):

```sh
examples/build.sh
python3 -m http.server --directory examples/dist 8000 &
cargo run -p shell -- localhost:8000/counter-rs.wasm
```

Shortcuts: `cmd-t` new tab, `cmd-w` close tab, `ctrl-tab` / `ctrl-shift-tab` (or `cmd-shift-]` / `cmd-shift-[`) next and previous tab, `cmd-l` address bar, `cmd-r` reload, `cmd-[` / `cmd-]` back and forward.

## Tests

```sh
cargo test --workspace              # protocol, shell, app host and renderer, Rust SDK
cargo test -p platform-host -- --ignored   # the Go counter; needs TinyGo and wasm-tools
(cd engines/servo && cargo test)    # drives the real Servo process against local test pages
```

The shell and renderer tests use a simulated GPUI window. The app host tests build and run real components, including one that tries to read files, open a socket, use all memory and loop forever.

## Current limits

- No downloads: Servo 0.9 has no hook for them, so a response it cannot display is not saved anywhere.
- A page that opens a new view (`target="_blank"`, `window.open`) gets a new tab with its own engine process, so the two pages have no script connection to each other (`window.opener` is absent, and `window.open` with no URL opens nothing).
- Permission prompts work, but Servo ships the features behind them (notifications, geolocation and so on) switched off, and the shell does not switch any on. Answers are not remembered between requests.
- Loading shows as a dot on the tab; there is no progress bar, because Servo reports load stages rather than progress.
- Background tabs stop painting but keep their process and memory.
- The address bar is a minimal text field: typing at the end, backspace, paste and select-all only.
- Text input into pages covers plain keys; no input-method support yet.
- No sandboxing of the engine process yet beyond it being a separate process.
- GPU surface sharing is macOS only; other platforms would use the slow pixel path and have not been built.

App platform:

- Apps run on a thread inside the browser process. They are confined by Wasmtime and by being given nothing, but they do not have a process of their own yet.
- An app cannot fetch anything, store anything, or set its tab's title; the tab shows the app's file name. Images, lists that only build what is visible, and app-drawn surfaces are not there yet.
- Text inputs edit at the end only, as the address bar does.
- Styles have no transitions or animations yet.
- A tab's history does not include apps properly: Back from an app returns to the page before it, but Forward does not return to an app opened from the address bar.
- Children are matched by position when the Rust SDK compares descriptions; there are no keys, so inserting at the start of a long list re-sends the rest.
- Looking up a typed address costs one extra `HEAD` request, made by the shell outside Servo's cookies and cache.
