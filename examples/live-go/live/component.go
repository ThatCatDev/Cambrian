// Package live serves pages that a server keeps up to date: documents that
// never end, changed for as long as they are open, whose browser posts
// back what is pressed and typed.
//
// A page is made of components. This package knows nothing of what any of
// them shows: it keeps the connections, gives every window a session, and
// calls the components, one at a time, when something happens.
package live

import "livepage/markup"

// Component is a part of a page. All it must do is say what it looks like
// for a window that has just opened the page. What else it can do, it says
// by also being an EventHandler, a SessionObserver or a Runner.
type Component interface {
	Render(ctx *Context) markup.Node
}

// EventHandler is a component that does something when a node is pressed
// or typed in. It returns whether the event was its own; one that was
// nobody's is dropped.
type EventHandler interface {
	Handle(ctx *Context, event Event) bool
}

// SessionObserver is a component that wants to know of windows coming and
// going, to keep something for each or to tell the others.
type SessionObserver interface {
	Joined(ctx *Context)
	Left(ctx *Context)
}

// Runner is a component with work of its own to do, a clock say. Run is
// called once, on a goroutine of its own, and uses post to change the page:
// what is posted is run in turn with everything else, so a component never
// has to guard what it keeps.
type Runner interface {
	Run(post func(func(Audience)))
}

// Audience is every window that has the page open.
type Audience interface {
	// Broadcast sends changes to all of them.
	Broadcast(changes ...markup.Change)
	// Size is how many there are.
	Size() int
}

// Context is what a component is given when it is called: the window the
// call is about, and everybody.
type Context struct {
	Session  *Session
	Audience Audience
	hub      *Hub
}

// Later is for what takes time: asking a database, calling another
// service. A component is called in the page's turn, and while it is,
// nothing else on the page moves for anybody, so it must not wait there.
//
// slow runs on a goroutine of its own, outside the page's turn, and so
// must not touch what the components keep. What it returns runs in the
// page's turn once it is done, and is where the page is changed. If the
// window has gone by then, it is not run.
//
// The usual shape is to show something at once and the rest when it is
// there:
//
//	ctx.Session.Send(markup.Replace("list", loading()))
//	ctx.Later(func() func() {
//	    rows := database.Rows()          // slow, outside the page's turn
//	    return func() {                  // back in it
//	        ctx.Session.Send(markup.Replace("list", rows...))
//	    }
//	})
func (c *Context) Later(slow func() func()) {
	hub, id := c.hub, c.Session.ID()
	go func() {
		done := slow()
		hub.do(func() {
			if _, open := hub.sessions[id]; open {
				done()
			}
		})
	}()
}

// Event is what the browser posts when something happens on the page.
type Event struct {
	// Node is the name of the node it happened to.
	Node string `json:"node"`
	// Kind is "click" or "text-changed".
	Kind string `json:"event"`
	// Text is what the node holds now, when it is its text that changed.
	Text string `json:"text"`
	// Fields is what every named input on the page holds, sent with a
	// press.
	Fields map[string]string `json:"fields"`
}
