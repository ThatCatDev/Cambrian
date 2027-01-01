# Your first three pages

This page takes you from nothing to three working pages, one of each main kind: a document with no code, an app written in Rust, and a live page a server keeps up to date. Each takes a few minutes. The code for all three is in the repository, so you can run it before you write your own.

![The kinds of page, from no code to all code](images/kinds-of-page.svg)

## Before you start

Build the browser and the examples once. [Building and running](building.md) has what you need installed.

```sh
engines/chromium/bundle.sh      # the web engine; the first run downloads Chromium
cargo build -p shell            # the browser itself
examples/build.sh               # the example apps and documents, into examples/dist
```

Then start a server for the examples and leave it running. It serves everything in `examples/dist`, so whatever you put in that folder can be opened.

```sh
examples/serve.py               # localhost:8000
```

## 1. A document: a page with no code

A document is a tree of nodes written down. Nothing in it runs. Save this as `examples/dist/hello.page`:

```text
document 1
column gap=12 padding=24 max-width=640 {
    "Hello" role=heading text-size=28 text-weight=700
    "A paragraph is just a string."
    "The examples" link=/index.page text-color=#2f6fb5 hover:text-color=#3b82d0
    row gap=8 {
        box width=24 height=24 corner-radius=12 background=#17692e
            animation="1100 forever alternate; 100% opacity=0.25" { }
        "This dot fades in and out by itself."
    }
}
```

Check it, then open it:

```sh
./target/debug/browser-doc check examples/dist/hello.page
./target/debug/browser localhost:8000/hello.page
```

`check` reads the document as the browser would and prints how many nodes it has, or what is wrong with the line marked. A misspelled name is an error, never silently ignored.

What to notice:

- A node is a kind (`column`, `row`, `box`, `scroll`, `input`, or a bare string for text), then `name=value` pairs, then its children in braces.
- `hover:` in front of a style makes it hold while the pointer is over the node.
- The link, the hover and the animation all work with no code. The browser does them.
- The server has to send the right media type (`text/vnd.browser.document`). The example servers do.

Everything a document can say is in the [reference](reference.md). How documents work underneath is in [Documents](documents.md).

## 2. An app: a page that is a program

An app is a WebAssembly component. With the Rust SDK you describe the whole page from your state, and the SDK sends the browser only what changed. This one is `examples/hello-rs`:

```rust
use browser_ui::prelude::*;

struct Hello {
    count: i64,
}

impl Render for Hello {
    fn render(&mut self) -> Element<Self> {
        div()
            .flex_col()
            .gap(12.0)
            .p(24.0)
            .child(text(format!("Pressed {} times", self.count)).text_size(28.0))
            .child(
                div()
                    .role(Role::Button)
                    .p_xy(16.0, 10.0)
                    .rounded(8.0)
                    .bg(rgb(0x2f6fb5))
                    .text_color(rgb(0xffffff))
                    .hover(|style| style.bg(rgb(0x3b82d0)))
                    .transition(140)
                    .on_click(|this: &mut Self, cx| {
                        this.count += 1;
                        cx.notify();
                    })
                    .child(text("Press me")),
            )
    }
}

browser_ui::app!(Hello, |_url| Hello { count: 0 });
```

`examples/build.sh` already built it. To build it by hand, and to build your own:

```sh
cd examples/hello-rs
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/hello_rs.wasm ../dist/hello-rs.wasm
```

```sh
./target/debug/browser localhost:8000/hello-rs.wasm
```

What to notice:

- `render` describes everything, every time. You never say "change this text": you change `self.count`, call `cx.notify()`, and the SDK works out the difference.
- The hover colour and the 140 ms ease between the two are data. The browser applies them without calling the app.
- The app cannot do anything but build its page, ask its own server for things, and keep a little in its origin's store. There are no files or sockets to reach for.

To start your own, copy the folder: `Cargo.toml` makes it a workspace of its own that depends on the SDK by path. [The app platform](app-platform.md) explains what happens between a click and the screen. `examples/tracker` is several apps sharing a crate, and `examples/counter-go` is an app in Go with no SDK.

## 3. A live page: the server holds the state

A live page is a document that never ends. The server sends the page, keeps the connection open, and sends changes to nodes it gave a name. The browser posts what is pressed and typed back to the server. Nothing runs in the page, and every window that has it open can be kept in step.

This one is `examples/live-go/hello`. It is a number everybody shares:

```go
type hello struct{ count int }

// Render says what the page looks like for a window that has just opened it.
func (h *hello) Render(*live.Context) markup.Node {
	return markup.Column(
		markup.Text(strconv.Itoa(h.count)).Named("count").With(markup.TextSize(40)),
		markup.Text("Add one").Named("add").With(
			markup.Role("button"), markup.Listens("click"),
			markup.Padding(10, 16), markup.CornerRadius(8),
			markup.Background("#2f6fb5"), markup.TextColor("#ffffff"),
		),
	).With(markup.Gap(12), markup.Padding(24))
}

// Handle is called when something on the page is pressed or typed in.
func (h *hello) Handle(ctx *live.Context, event live.Event) bool {
	if event.Node != "add" {
		return false
	}
	h.count++
	ctx.Audience.Broadcast(markup.SetText("count", strconv.Itoa(h.count)))
	return true
}

func main() {
	mux := http.NewServeMux()
	live.NewHub("/hello.page", &hello{}).Register(mux)
	log.Fatal(http.ListenAndServe("localhost:8001", mux))
}
```

```sh
cd examples/live-go && go run ./hello
./target/debug/browser localhost:8001/hello.page
```

Open it in two tabs and press the button in one. Both change.

What goes over the wire is plain text, so any language can serve a live page. The browser is sent this:

```text
document 1
events /hello.page/events?session=0b73…
column gap=12 padding=24 {
    "0" name=count text-size=40
    "Add one" name=add role=button listens=click padding=10,16 …
}
```

A press posts `{"node":"add","event":"click","fields":{}}` to the `events` address, and the server answers down the open document with:

```text
set count "1"
```

The Go library that does the connections and sessions for you is described in [`examples/live-go`](../examples/live-go/README.md). The format and what is promised are in [Documents](documents.md#live-pages-a-document-that-never-ends).

## Looking inside a page

`ctrl-shift-i` (`cmd-alt-i` on macOS) opens the developer tools on any of these pages. The Tree pane shows the nodes and their styles, the Console shows what went wrong, and for a live page the Console's *Stream* button lists every change the server sent beside every event the page posted. The [README](developer-tools.md) lists everything the tools do.

## Where to go next

| You want to | Read |
| --- | --- |
| Look up a style, a role or an event | [Reference](reference.md) |
| Choose between a document, an app and a live page | [Documents: which to use](documents.md#which-to-use) |
| Make something move | [Documents: easing a change](documents.md#easing-a-change) |
| Draw for yourself (a chart, a game) | [The app platform: surfaces](app-platform.md#surfaces) |
| See more examples | [`examples/`](../examples/README.md) |
| Understand how the browser is put together | [Architecture](architecture.md) |
