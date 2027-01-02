---
name: browser-platform
description: How to build pages for this browser's own platform (not HTML) - documents written as markup, live pages a server keeps up to date by streaming changes, and WebAssembly apps written with the Rust SDK or in Go. Use when writing, changing or debugging a .page document, a live page server, an app under examples/, the guest SDK, wit/ui.wit, or anything a page on the platform shows or does (styles, events, animation, requests, storage).
---

# Building for the browser's platform

This browser, Cambrian, shows two kinds of page. Web pages go to Chromium and are not
this skill's business. Everything else is the platform: a **tree of nodes**
the browser lays out and draws itself. A page never draws and never gets
the DOM; it says what the tree is, and the browser does layout, hover,
scrolling, text editing, focus, find, zoom and animation with no code
called.

The docs are the source of truth and are kept current. Read the one that
covers the task before changing anything:

| Read | For |
| --- | --- |
| `docs/reference.md` | Every node kind, style, role, event and limit, in one place |
| `docs/documents.md` | Markup, streams, islands, live pages, easing |
| `docs/app-platform.md` | Apps, the contract, limits, the Rust SDK, surfaces |
| `wit/ui.wit` | The contract itself: every node kind, style, event and call |
| `crates/platform-core/src/document/markup.rs` (top) | The markup's full grammar |
| `docs/other-browsers.md` | How pages and apps are shown in browsers that are not Cambrian (`web/`), and what is shared with the browser |
| `docs/building.md`, `docs/developer-tools.md`, `docs/limits.md` | Commands, developer tools, known limits |

## Pick the kind of page

| The page is | Make |
| --- | --- |
| To be read, no behaviour | A document (`.page`) |
| Readable at once, then interactive | A document with an `app` line |
| Mostly static with a few live parts | A document with islands (`app=` on boxes) |
| State on the server, shared or kept up to date | A live page (`events`, changes streamed) |
| All behaviour | An app (`.wasm`) |

The browser chooses by media type, so a server must send:
`text/vnd.browser.document` for `.page`,
`application/vnd.browser.document-stream` for `.pagec`, `application/wasm`
for `.wasm`. `examples/serve.py` and `examples/live-go` both do.

## Documents

```text
document 1
column gap=12 padding=24 max-width=640 {
    "A heading" role=heading text-size=28 text-weight=700
    "A paragraph is just a string."
    "A link" link=/elsewhere text-color=#2f6fb5 hover:text-color=#3b82d0
    row gap=8 { "Side" "by" "side" }
}
```

- Kinds: `box`, `row`, `column`, `scroll`, `text` (a bare string), `input`.
- After a kind: `name=value` pairs. The names are `role`, `label`, `link`,
  `name`, `listens` and every style in `wit/ui.wit`. `hover:` or `active:`
  in front makes a style hold while pointed at or pressed.
- Lengths: pixels, `50%`, or `auto`. Colours: `#rgb`, `#rrggbb`,
  `#rrggbbaa`. Padding and margin: one number, `v,h`, or `t,r,b,l`.
- An unknown name is an error, not ignored. Check before serving:
  `./target/debug/browser-doc check page.page`.
- `browser-doc compile page.page page.pagec` makes the binary stream;
  `browser-doc show page.pagec` prints it.

## Live pages: the server streams every change

The document never ends. The server sends the page, keeps the connection,
and later sends changes to nodes it gave a `name=`. The browser posts
presses and typing to the `events` address as JSON.

```text
document 1
events /counter/events?session=7f3a
column gap=12 {
    "0" name=count text-size=40
    "Add one" name=add role=button listens=click
    input name=note
    column name=log {}
}
```

```text
set count "1" text-color=#17692e
append log { "Added at 10:42" }
replace log { "Cleared" }
remove add
```

- `set` adds to a node's styles; it cannot take one away. To undo a
  background, set it to a clear colour (`#00000000`).
- A press posts `{"node":"add","event":"click","fields":{"note":"..."}}`.
  `fields` holds every named `input` on the page, so forms need no code.
- Give each open page its own session in the `events` address.
- Send a line break now and then: a minute of silence is taken for a server
  that went, and the browser asks for the page again.
- A page holds at most 50,000 nodes: a server that appends must also remove.

`examples/live-go` is the model to copy. `markup/` builds markup from
values, `live/` serves any page made of components (sessions, events, the
stream, one goroutine so components need no locks), `ui/` is the look,
`room/` is a small page and `tracker/` a larger one that keeps what each
window is looking at and sends each only the changes to what it shows.

```sh
cd examples/live-go && go run . 8000      # serves examples/dist too
go test ./...                             # opens pages over HTTP and reads the stream
```

`examples/serve.py` is the same file server in Python with only the room
page. The two cannot share a port.

## Apps

An app is a WebAssembly component that imports `wit/ui.wit`. With the Rust
SDK (`crates/guest-sdk-rust`, crate `browser-ui`) it is written like a GPUI
view: describe everything from the state, and the SDK sends only what
differs.

```rust
use browser_ui::prelude::*;

struct Counter { count: i64 }

impl Render for Counter {
    fn render(&mut self) -> Element<Self> {
        div().flex_col().gap(12.0)
            .child(text(self.count.to_string()).text_size(40.0))
            .child(
                div().role(Role::Button).p_xy(16.0, 10.0).rounded(8.0)
                    .bg(rgb(0x2f6fb5)).hover(|style| style.bg(rgb(0x3b82d0)))
                    .transition(140)
                    .on_click(|this: &mut Self, cx| { this.count += 1; cx.notify(); })
                    .child(text("Add one")),
            )
    }
}

browser_ui::app!(Counter, |_url| Counter { count: 0 });
```

- Each example is its own workspace, built for `wasm32-wasip2`:
  `cargo build --release --target wasm32-wasip2`. `examples/build.sh`
  builds them all into `examples/dist`.
- Copy `examples/counter-rs` for a new app; `examples/tracker` for several
  apps sharing a crate; `examples/counter-go` for one with no SDK.
- Requests go to the app's own origin only (`http`), and `storage` is a
  small store shared by the origin's apps. There is nothing else to ask for.
- Limits that stop an app: 256 MiB of memory, a few seconds in one call,
  100,000 nodes. A stopped app's page says why. An app over 256 MiB
  unpacked is not loaded, and all the apps one document names share
  those 256 MiB.
- **Changing `wit/ui.wit` changes the contract**: every app must be built
  again (`examples/build.sh`), the markup needs the new name read and
  written (`style_prop` and `style_text` in `markup.rs`, with its test),
  and the SDK needs a method (`crates/guest-sdk-rust/src/element.rs`).

## Animation

Styles, the same in markup, streams, live pages and apps. Set them and the
browser draws the frames; no code runs while something moves.

- `transition=MS` eases a change, by a new style or under the pointer.
- `appear=MS` fades the node in when it first shows. Put it only on what
  is new: a list sent again with `appear` on every row flashes.
- `animation="DURATION [forever|xN] [alternate]; AT% name=value ...; ..."`
  passes through frames by itself. Before the first frame and after the
  last the node is as its own style has it.
- `offset-x`, `offset-y` draw a node away from where it is laid out; they
  are how something is moved.
- `clip=true` cuts a node's contents off at its edges (a track for a
  sliding bar). The cut follows round corners only where the node sits
  on one plain opaque colour.
- `rotate=DEG` turns shapes only, about their middle: a box with nothing
  in it, or what a surface draws other than text.

What can be eased or put in a frame: `background`, `border-color`,
`text-color`, `opacity`, `corner-radius`, `border-width`, `offset-x`,
`offset-y`, `rotate`, and `width`/`height` in pixels. No scaling, and no
turning of anything with text or children. None of
it moves under "Reduce motion". A pressed look and a removed node are
immediate.

```text
box width=12 height=12 corner-radius=6 background=#17692e
    animation="1100 forever alternate; 100% opacity=0.25" { }
```

Rust: `.transition(140)`, `.appear(260)`, `.offset_y(-6.0)`,
`.animate(animation(1100).forever().alternate().frame(100.0, |at| at.opacity(0.25)))`.
Go markup: `Transition`, `Appear`, `OffsetX`, `OffsetY`, `Rotate`,
`Animation(1100, Forever, Alternate).At(100, Opacity(0.25)).Attr()`.

`examples/docs/animations.page` shows every kind. The code is
`crates/platform-render/src/motion.rs`.

## Run it and look

```sh
export PATH="$HOME/.cargo/bin:$PATH"       # needed in this repo
cargo build -p shell
./target/debug/browser localhost:8000/index.page
./target/debug/browser --devtools=console localhost:8000/live/tracker.page
```

The developer tools (`ctrl-shift-i`, or `cmd-alt-i` on macOS) are how a page is debugged: **Tree** for
nodes and their styles, **Console** for faults (its *Stream* button lists
every change a live page was sent and every event it posted), **Network**,
**History** for stepping back through commits.

## House rules

- Verify in a real window, not only with tests. A page that changes over
  time can be checked by posting events with `curl` as a second window.
- New behaviour gets its documentation in the same piece of work: the
  `.wit` comment, `docs/`, `docs/limits.md`. A drawn picture
  (`docs/images/*.svg`) is welcome where it explains better than a diagram.
- This skill is for pages. The browser's own interface is another matter:
  it is built from the `design` crate, gallery first (`DESIGN.md`, and the
  `browser-interface` skill).
