<p align="center"><img src="docs/images/logo.svg" width="96" alt="The Cambrian logo: a trilobite drawn in a few lines"></p>

# Cambrian

A browser for the web, and for what the web could be next: pages written in any language that compiles to WebAssembly, on a platform small enough to keep safe and open enough for far larger applications.

## What it is

There is one window and one address bar, and two engines behind them:

- **The web.** HTML, CSS and JS, rendered by Chromium (through the [Chromium Embedded Framework](https://github.com/chromiumembedded/cef)) in its own processes.
- **The app platform.** A page is a WebAssembly component that describes a tree of boxes, text and inputs over a small typed interface (`wit/ui.wit`). The browser lays the tree out, draws it with [GPUI](https://gpui.rs) and handles input itself.

Which engine shows an address is decided by what the server says it is serving, not by its name.

![One window and one address bar, with two ways to show a page behind them](docs/images/one-window-two-engines.svg)

A page on the app platform is one of three kinds:

| Kind | What it is | Served as |
| --- | --- | --- |
| **App** | A WebAssembly component, written in any language that compiles to one. It has no files, sockets or time of day: only the interface, requests to its own origin, and a store for its origin. | `application/wasm` |
| **Document** | The same tree written down as data, with no code. It is shown as it arrives. It can hand the page, or boxes in it, to apps. | `text/vnd.browser.document` |
| **Live page** | A document that does not end. The server keeps the connection open and goes on changing the page, and the browser posts presses and typing back. | the same |

A document looks like this:

```text
document 1
column gap=12 padding=24 max-width=640 {
    "A heading" role=heading text-size=28 text-weight=700
    "A paragraph is just a string."
    "A link" link=/elsewhere text-color=#2f6fb5 hover:text-color=#3b82d0
}
```

And an app, with the Rust SDK, which is written the way GPUI interfaces are:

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
                    .on_click(|this: &mut Self, cx| {
                        this.count += 1;
                        cx.notify();
                    })
                    .child(text("Add one")),
            )
    }
}
```

Code from the web runs only in sandboxed processes: Chromium's renderers, and one `browser-app` process for each origin's apps, which can compute and talk to the browser and nothing else.

## Try it

Cambrian runs on Linux and Windows (x86-64) and on macOS (Apple silicon). The [releases](../../releases) have a package for each: a `.deb` or an archive for Linux, and a zip file for Windows and for macOS. The packages are not signed by a known developer, so Windows and macOS ask before they start one: choose *More info*, then *Run anyway* on Windows; on macOS, allow it under *Privacy & Security* in System Settings.

To build it, install rustup (the toolchain is pinned), `cmake`, `ninja` and [what your system needs besides](docs/building.md#building). On Windows, run the scripts in Git Bash.

```sh
engines/chromium/bundle.sh          # first build downloads Chromium (about 350 MB)
examples/build.sh                   # the example apps and documents
examples/serve.py &                 # serves them on localhost:8000
cargo run -p shell -- localhost:8000/index.page
```

That opens a document that links to the examples. `ctrl-shift-i` (`cmd-alt-i` on macOS) opens the developer tools on any of them. [Building and running](docs/building.md) has the details, the shortcuts and the tests.

## Where to read more

| To | Read |
| --- | --- |
| Write your first pages | [Your first three pages](docs/getting-started.md): a document, an app in Rust and a live page |
| Look something up | [Reference](docs/reference.md): every node, style, role, event and limit |
| See examples | [`examples/`](examples/README.md) |
| Understand how it works | [How Cambrian works](docs/README.md): the processes, the two engines, the app platform, security |
| Compare a document and its app with server rendering and hydration on the web | [Hydration, and why Cambrian needs less of it](docs/hydration.md) |
| Use the developer tools | [Developer tools](docs/developer-tools.md) |
| Open a page or run an app in another browser | [In other browsers](docs/other-browsers.md) |
| Know what is missing | [Current limits](docs/limits.md) |
| Build, run and test it | [Building and running](docs/building.md) |
| Work on the browser itself | [CONTRIBUTING.md](CONTRIBUTING.md) |

## The name

The Cambrian is a period of the Earth's history that began about 540 million years ago. Before it, animal life was a small number of simple, soft-bodied forms. Within a few tens of millions of years, which is quick as these things go, nearly every major kind of animal alive today had appeared, along with many that have not been seen since. It is called the Cambrian explosion.

Nothing about the world's chemistry was rewritten for it to happen. The same building blocks were there before. What changed were the conditions, and a far wider range of things became possible.

That is the idea of this browser. The web is not replaced: Chromium is here, and every page that works today still works. Beside it is a platform where a page can be written in any language that compiles to WebAssembly, and can be far more of an application than a page has been, because the browser gives it a small, safe set of things to build with and stays out of the way.

The logo is a trilobite, the animal the Cambrian is best known for.

The programs are still called `browser`, `browser-app`, `browser-doc` and `browser-chromium`.

## Licence

Copyright 2026 ThatCatDev. Licensed under the Apache License, Version 2.0: see [`LICENSE`](LICENSE). Chromium, which the web engine downloads and embeds, has licences of its own.
