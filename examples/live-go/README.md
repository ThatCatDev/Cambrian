# Live pages in Go

A live page is a document that never ends: the server sends the page, keeps the connection open, and goes on sending changes to it. The browser posts back what is pressed and typed. Nothing runs in the page, and the server can keep every window that has it open in step.

This folder is a small library for writing such pages, and three pages written with it. It uses only Go's standard library.

```sh
go run . 8000                  # the room and the tracker, and the files in examples/dist
go run ./hello                 # the smallest page, on localhost:8001
go test ./...                  # opens pages over HTTP and reads what is streamed
```

| Address | Page |
| --- | --- |
| `localhost:8001/hello.page` | One number that everybody shares (`hello/`). |
| `localhost:8000/live/room.page` | A shared counter, one of your own, who is here, and messages (`room/`). |
| `localhost:8000/live/tracker.page` | An issue tracker: filters, an open issue, comments, an activity list (`tracker/`). |

## How it is laid out

| Package | What it is for |
| --- | --- |
| `markup` | Builds the browser's markup from Go values: nodes, styles, and changes to send later. |
| `live` | Serves a page made of components: a session for each window, the open stream, the events posted back. |
| `ui` | The look, written once: a card, a button, a field. |
| `hello`, `room`, `tracker` | The pages. |

## Writing a page

A page is a **component**: anything with a `Render` method that says what it looks like to a window that has just opened it.

```go
type hello struct{ count int }

func (h *hello) Render(*live.Context) markup.Node {
	return markup.Column(
		markup.Text(strconv.Itoa(h.count)).Named("count").With(markup.TextSize(40)),
		markup.Text("Add one").Named("add").With(
			markup.Role("button"), markup.Listens("click"),
		),
	).With(markup.Gap(12), markup.Padding(24))
}
```

A node that will change later, or that can be pressed, is given a name with `Named`. A node that should be told of presses says so with `Listens`.

To do something about a press, the component also has a `Handle` method. It returns whether the event was its own.

```go
func (h *hello) Handle(ctx *live.Context, event live.Event) bool {
	if event.Node != "add" {
		return false
	}
	h.count++
	ctx.Audience.Broadcast(markup.SetText("count", strconv.Itoa(h.count)))
	return true
}
```

A hub serves it at an address:

```go
mux := http.NewServeMux()
live.NewHub("/hello.page", &hello{}).Register(mux)
```

## What a component can be

| It has | It is told |
| --- | --- |
| `Render(ctx) markup.Node` | That a window has opened the page and needs it whole. Every component has this. |
| `Handle(ctx, event) bool` | That a node was pressed or typed in. `event.Node` is its name, `event.Fields` what every named input holds. |
| `Joined(ctx)` and `Left(ctx)` | That a window came or went, to keep something for each or tell the others. |
| `Run(post)` | Nothing: it has work of its own, a clock say. It runs on its own goroutine and calls `post` to change the page. |

`live.Group(layout, parts...)` makes one component out of several, and passes each event to whichever part owns it.

## Who is told of a change

| Call | Reaches |
| --- | --- |
| `ctx.Audience.Broadcast(changes...)` | Every window that has the page open. |
| `ctx.Session.Send(changes...)` | The one window the call is about. |

`room/counter.go` uses both: the same counter is the one everybody shares and the one each window has to itself, and only who is told differs.

## Showing something while the rest is fetched

A page is sent in as many parts as the server likes, so nothing has to wait for the slowest of them. Send what is known at once, with a loader where the rest will be, and replace the loader when the rest is there:

```go
func (p *Page) Handle(ctx *live.Context, event live.Event) bool {
    // At once: the heading, and bars where the rows will be.
    ctx.Session.Send(markup.Replace("main", heading, loadingRows))
    ctx.Later(func() func() {
        rows := database.Rows()      // slow, and outside the page's turn
        return func() {              // back in the page's turn
            ctx.Session.Send(markup.Replace("list", rows...))
        }
    })
    return true
}
```

`ctx.Later` is there because a component is called in the page's turn, and while it is, nothing on the page moves for anybody. What takes time (a database, another service) runs in the function given to `Later`, on a goroutine of its own, where it must not touch what the components keep. What that function returns runs back in the page's turn, and is where the page is changed. If the window has gone by then, it is not run.

Three things the tracker does that a page of your own will want too (`tracker/tracker.go`, `fetch`):

- **The first page has a loader in it.** `Render` returns everything but the list, and `Joined` starts fetching it, so a window sees the page before the database has answered.
- **What is no longer wanted is dropped.** Each window counts what it has asked for. If it asks for something else before an answer comes, that answer is not shown.
- **A window showing a loader is told nothing about what it is waiting for.** Changes to a row would name nodes its page does not have. What it waits for is read when the wait is over, so it is right then.

The loader itself is ordinary nodes with an `animation`, which the browser runs by itself: the server sends it once. The same works in parts of any size. A long list can go out as its first rows, then `markup.Append` for the rest as they are read.

The tracker's store is made slow on purpose (`slowStore` in `main.go`, 600 ms) so that the loader can be seen.

## The changes

| Call | Sends | Does |
| --- | --- | --- |
| `markup.SetText(name, text, attrs...)` | `set NAME "text" …` | Changes a node's text, and styles if given. |
| `markup.Set(name, attrs...)` | `set NAME …` | Changes a node's styles, role, label or link. |
| `markup.Append(name, nodes...)` | `append NAME { … }` | Adds nodes at the end of those inside it. |
| `markup.Replace(name, nodes...)` | `replace NAME { … }` | Puts nodes in place of all those inside it. |
| `markup.Remove(name)` | `remove NAME` | Takes the node away. |

A `set` adds to a node's styles and cannot take one away. To undo a background, set it to a clear colour (`#00000000`).

## Things to know

- **No locks.** A hub calls its components one at a time, and what a `Run` posts takes its turn with everything else. A component never has to guard what it keeps.
- **Send only what is new.** `Appear` on a row fades it in. Put it on rows that were just added, not on a whole list that is sent again, or the list flashes.
- **A page holds at most 50,000 nodes.** A server that appends for ever must also remove.
- **Each window is a session.** `ctx.Session.ID()` tells them apart; `tracker/` keeps what each window is looking at and sends each only the changes to what it shows.
- **The server need not be Go.** What goes over the wire is text. `examples/live.py` is the room page in Python. The format is in [`docs/documents.md`](../../docs/documents.md#live-pages-a-document-that-never-ends) and every style in the [reference](../../docs/reference.md).
