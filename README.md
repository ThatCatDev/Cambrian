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

Servo is a separate workspace and process because its exact dependency pins (ICU, freetype, unicode-properties) cannot share a dependency graph with GPUI's. Each tab has its own `browser-servo` process, started with one end of a Unix socket pair as its standard input; input goes out and page state comes back over it.

On macOS the engine renders on the GPU into surfaces it hands to the shell as Mach port rights, and the shell puts them on screen without copying. The shell only accepts surfaces from the process it started. Without a surface service (other platforms, and the tests' pixel mode) the engine renders in software and sends each frame's pixels over the socket. At a 2200x1420 page, debug build, a full-page animation runs at about 65 frames per second with shared surfaces and 9 with pixels (`cargo test --test probe -- --ignored --nocapture` in `engines/servo`).

## Building (macOS)

Needs rustup (the toolchain is pinned in `rust-toolchain.toml` to the release Servo requires) and full Xcode in `/Applications` (it does not need to be the `xcode-select` default; `.cargo/config.toml` points builds at it).

```sh
(cd engines/servo && cargo build)   # first build compiles Servo: about 4 minutes, 6.5 GB
cargo run -p shell
```

If Homebrew's `cargo` is ahead of rustup's on your `PATH`, call `~/.cargo/bin/cargo` so the pinned toolchain is used.

Shortcuts: `cmd-t` new tab, `cmd-w` close tab, `ctrl-tab` / `ctrl-shift-tab` (or `cmd-shift-]` / `cmd-shift-[`) next and previous tab, `cmd-l` address bar, `cmd-r` reload, `cmd-[` / `cmd-]` back and forward.

## Tests

```sh
cargo test --workspace              # protocol and shell (simulated GPUI window, fake engine)
(cd engines/servo && cargo test)    # drives the real Servo process against local test pages
```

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
