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

*Tests* (`.github/workflows/tests.yml`) runs these checks on Linux for every pull request, with the tests that need TinyGo. Windows and macOS are left out of a pull request, because their machines are slower to come by and to build on: the Windows jobs of *Tests* and the *macOS* workflow (`.github/workflows/macos.yml`, which also tests the web engine and packs the browser there) run once a change is on `master`. So look at their results after a change to code that only one system compiles, or start them by hand on the branch first (*Actions → Tests* or *macOS → Run workflow*). A third, *Packages* (`.github/workflows/package.yml`), packs the browser and starts the packages, on `master` and for a change to how they are made. None of them builds the example apps: another workflow (`.github/workflows/examples-image.yml`) does that on `master`, and only for a change to `examples`, `crates`, `wit` or `web`, so run `examples/build.sh` yourself if a change could break them. One more (`.github/workflows/pr-title.yml`) checks the pull request's title: see [Commits and pull requests](#commits-and-pull-requests).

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

## Commits and pull requests

One piece of work to a branch, and a commit message that says what changed and why in plain words. Keep unrelated changes out of it.

A change reaches `master` as a pull request, squashed into one commit. That commit's first line is the pull request's title, and the title is what decides whether the change is released and under which version, so it starts with the kind of change:

```
feat: Hold a tab to a slower network
fix: Keep the address bar's text when a tab is moved
feat!: Take the size of an image from the document
```

| The title starts with | For | What it does to the version |
| --- | --- | --- |
| `fix:` | A fault put right | Patch: 0.3.1 → 0.3.2 |
| `perf:` | The same thing, done faster or with less | Patch |
| `revert:` | Taking a change back out | Patch |
| `feat:` | Something the browser, a page or an app can now do | Minor: 0.3.1 → 0.4.0 |
| Any kind with `!` before the colon (`feat!:`, `fix!:`) | A change that breaks pages or apps written for the version before, such as an incompatible change to `wit/ui.wit` | Minor while the version is below 1.0, major after (see below) |
| `docs:`, `test:`, `refactor:`, `style:`, `build:`, `ci:`, `chore:` | Documentation, tests, code moved without changing what it does, formatting, the build, the workflows, and the rest | None: no release |

A part of the code may be named in brackets, as in `fix(shell): ...`. It changes nothing about the version. Write the rest of the title as you would a commit message: what changed, in plain words.

The commits inside a pull request need no such start, because they are squashed away. Two things to know when merging:

- Merge with *Squash and merge*, and check that the first line GitHub offers is the pull request's title. For a pull request with a single commit GitHub offers that commit's message instead, unless the repository is set to *Default to pull request title*.
- `BREAKING CHANGE: ...` at the start of a line in the body of the squashed commit counts the same as `!`.

The *Pull request title* workflow (`.github/workflows/pr-title.yml`) fails a pull request whose title does not start with one of these kinds.

## Releases

Nobody picks a version number or writes a tag by hand. When a change reaches `master`, the *Release* workflow (`.github/workflows/release.yml`) runs [semantic-release](https://semantic-release.gitbook.io/), which reads the commits since the last release and takes the largest step any of them calls for. If none calls for one, there is no release. Otherwise it pushes a tag (`v0.4.0`) and creates a GitHub Release whose notes list the features and fixes, each from its commit's first line. `.releaserc.json` holds its configuration.

A release is a number, a tag and notes, and nothing more so far. Nothing is built or uploaded, nothing goes to crates.io or npm, no changelog file is kept (the notes are on the Releases page), and the `version` in each `Cargo.toml` stays as it is.

**Below 1.0.** While Cambrian is young, a breaking change raises the minor number, not the major one: 0.3.1 → 0.4.0. Left to itself, semantic-release would go to 1.0.0 at the first `!`; a rule in `.releaserc.json` (`"breaking": true` → `"minor"`) holds that back. To declare 1.0, push the tag `v1.0.0` by hand on the commit that deserves it, and take that rule out so that the next breaking change becomes 2.0.0.

**The first release.** semantic-release counts from the last tag, and with no tag at all it would call the first release 1.0.0. So the workflow releases nothing until a first tag exists. It is pushed once, by hand, on a commit of `master`:

```sh
git tag v0.0.1 <commit>
git push origin v0.0.1
```

Changes merged after that commit are released from then on: the first `fix:` gives 0.0.2 and the first `feat:` 0.1.0.
