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
| `engines/servo` | Servo content process. Binary: `browser-servo`. **Separate Cargo workspace.** |

Servo is a separate workspace and process because its exact dependency pins (ICU, freetype, unicode-properties) cannot share a dependency graph with GPUI's. The shell starts `browser-servo` with one end of a Unix socket pair as its standard input; frames and page state come back over it.

## Building (macOS)

Needs rustup (the toolchain is pinned in `rust-toolchain.toml` to the release Servo requires) and full Xcode in `/Applications` (it does not need to be the `xcode-select` default; `.cargo/config.toml` points builds at it).

```sh
(cd engines/servo && cargo build)   # first build compiles Servo: about 4 minutes, 6.5 GB
cargo run -p shell
```

If Homebrew's `cargo` is ahead of rustup's on your `PATH`, call `~/.cargo/bin/cargo` so the pinned toolchain is used.

Shortcuts: `cmd-l` address bar, `cmd-r` reload, `cmd-[` / `cmd-]` back and forward.

## Tests

```sh
cargo test --workspace              # protocol and shell (simulated GPUI window, fake engine)
(cd engines/servo && cargo test)    # drives the real Servo process against local test pages
```

## Current limits

- One page, no tabs.
- Frames are read back on the CPU and copied over the socket, so scrolling is not smooth yet. The replacement is a shared GPU surface.
- Servo renders with a software rasteriser in this mode.
- The address bar is a minimal text field: typing, backspace, paste and select-all-to-clear only.
- Text input into pages covers plain keys; no input-method support yet.
- No sandboxing of the engine process yet beyond it being a separate process.
