# Contributing

How to work on Cambrian itself. To write pages *for* it, see [Your first three pages](docs/getting-started.md) instead.

## Set up

[Building and running](docs/building.md) has the full list. In short: rustup (the toolchain is pinned), `cmake` and `ninja` for the web engine, and your system's own tools: full Xcode on macOS, Visual Studio's C++ tools on Windows, a few libraries on Linux.

```sh
engines/chromium/bundle.sh      # the web engine; the first run downloads Chromium
cargo run -p shell              # the browser
cargo run -p gallery            # the design system's gallery
examples/build.sh               # the example apps and documents
```

rustup's `~/.cargo/bin` must come first on your `PATH`. If another Rust comes first, the pinned toolchain is not used and the build fails in ways that do not say why.

## Before you send a change

```sh
cargo fmt
cargo clippy --workspace --all-targets      # no warnings
cargo test --workspace
```

If you changed the web engine (`engines/chromium`, a workspace of its own):

```sh
(cd engines/chromium && cargo fmt && ./bundle.sh && cargo test)
```

If you changed what shows pages in other browsers (`web`, also a workspace of its own):

```sh
(cd web && cargo fmt --all && cargo test --workspace && ./build.sh)
```

If you changed the Go examples:

```sh
(cd examples/live-go && go vet ./... && go test ./...)
```

*Tests* (`.github/workflows/tests.yml`) runs these checks on Linux for every pull request, with the tests that need TinyGo. Windows and macOS are left out of a pull request, because their machines are slower to come by and to build on: the Windows jobs of *Tests* and the *macOS* workflow (`.github/workflows/macos.yml`, which also tests the web engine and packs the browser there) run once a change is on `master`. So look at their results after a change to code that only one system compiles, or start them by hand on the branch first (*Actions → Tests* or *macOS → Run workflow*). A third, *Packages* (`.github/workflows/package.yml`), packs the browser and starts the packages, on `master` and for a change to how they are made. None of them builds the example apps: another workflow (`.github/workflows/examples-image.yml`) does that on `master`, and only for a change to `examples`, `crates`, `wit` or `web`, so run `examples/build.sh` yourself if a change could break them.

The browser runs on Linux, macOS and Windows, so a change has to work on all three. What differs between them is kept in few places: `crates/sandbox` (confining a process), `crates/local-socket` (connections between processes), `design::frame` and `design::keys` (window buttons and shortcuts), and `engines/chromium/bundle.sh`. Use those rather than asking for the system anew.

Tests on a simulated window cannot see everything. Look at what you changed in a real window too, and say in the change what you looked at and what you could not.

## Where things are

[Architecture](docs/architecture.md) has a picture of the crates and what each is for. The short version:

| You are changing | Look in |
| --- | --- |
| The window, tabs, address bar, the browser's own screens | `crates/shell` |
| How the browser's own interface looks | `crates/design`, then `crates/gallery` |
| How a page's tree is drawn, or the developer tools | `crates/platform-render` |
| Reading documents, the tree itself, what the tools know | `crates/platform-core` |
| Running apps | `crates/platform-host` (Wasmtime); the rules for answering their calls are in `crates/platform-core/src/app.rs` |
| Pages and apps in browsers that are not Cambrian | `web/` |
| What an app or document can say | `wit/ui.wit` |
| The Rust library apps are written with | `crates/guest-sdk-rust` |
| Chromium and how its frames reach the window | `engines/chromium` |

## Rules of the house

**The gallery comes first.** A change to how the browser's own interface looks or is laid out is made in the `design` crate and shown in a gallery story, looked at there, and only then used by the browser. The browser draws nothing by hand that the gallery does not show. [`DESIGN.md`](DESIGN.md) describes the system: every colour comes from a `Theme` and every size from the scale.

**Documentation is part of the change.** Something new is described in the same piece of work: the comment in `wit/ui.wit`, the page in `docs/` that covers it, the [reference](docs/reference.md), and [Current limits](docs/limits.md) if it has one. A drawn picture in `docs/images/` is welcome where it explains better than words.

**Nothing from a page is trusted.** Whatever an app process or the web engine sends the shell is decoded strictly and checked before it is used. A new message or a new kind of tree change needs its check, and a test with a hostile sender. [Security](docs/security.md) says where each check is made.

**An app is given things, not forbidden them.** A new ability for apps is a new import in `wit/ui.wit`, tied to the app's origin where it touches anything outside the page. If it cannot be described there, it is not for apps.

## Changing the contract

`wit/ui.wit` is what every app is built against, so a change to it reaches further than most. When you add a style, an event or a call:

1. Describe it in `wit/ui.wit`, with a comment that says what is promised.
2. Have the tree accept and check it (`crates/platform-core`), the host take it from an app (`crates/platform-host`), and the renderer draw it (`crates/platform-render`). The page shown in other browsers draws it in `web/cambrian.js`.
3. Teach the markup to read and write it (`style_prop` and `style_text` in `crates/platform-core/src/document/markup.rs`), and extend its round-trip test.
4. Give the Rust SDK a method (`crates/guest-sdk-rust/src/element.rs`) and the Go markup a helper (`examples/live-go/markup/attr.go`).
5. Build every example again (`examples/build.sh`): an app built against the old contract no longer matches.
6. Document it: `docs/`, the [reference](docs/reference.md), and an example page that shows it.

## Commits

One piece of work to a branch, and a commit message that says what changed and why in plain words. Keep unrelated changes out of it.
