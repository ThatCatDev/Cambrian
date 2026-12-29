package room

import (
	"strconv"

	"livepage/live"
	"livepage/markup"
	"livepage/ui"
)

// Counter is a number with a button to add to it and one to start again.
// Whose number it is, and who is told when it changes, is not the
// counter's to say: that is its Scope. The same counter is the one
// everybody shares and the one each window has to itself.
type Counter struct {
	// ID tells this counter's nodes from another's on the same page.
	ID    string
	Title string
	// Note, if there is one, explains the counter under its title.
	Note  string
	Scope Scope
}

// Scope decides whose a counter's number is.
type Scope interface {
	// Value is the number as the window in ctx sees it, to read or change.
	Value(ctx *live.Context) *int
	// Tell sends changes to whoever sees the number that changed.
	Tell(ctx *live.Context, changes ...markup.Change)
	// Forget lets go of whatever was kept for a window that has left.
	Forget(ctx *live.Context)
}

// Shared is one number for everybody. A change is told to all.
func Shared() Scope { return &shared{} }

type shared struct{ value int }

func (s *shared) Value(*live.Context) *int { return &s.value }
func (s *shared) Forget(*live.Context)     {}
func (s *shared) Tell(ctx *live.Context, changes ...markup.Change) {
	ctx.Audience.Broadcast(changes...)
}

// PerWindow is a number for each window. A change is told to that window
// alone.
func PerWindow() Scope { return &perWindow{values: map[string]*int{}} }

type perWindow struct{ values map[string]*int }

func (p *perWindow) Value(ctx *live.Context) *int {
	id := ctx.Session.ID()
	if p.values[id] == nil {
		p.values[id] = new(int)
	}
	return p.values[id]
}

func (p *perWindow) Forget(ctx *live.Context) { delete(p.values, ctx.Session.ID()) }
func (p *perWindow) Tell(ctx *live.Context, changes ...markup.Change) {
	ctx.Session.Send(changes...)
}

func (c *Counter) value() string { return c.ID + "-value" }
func (c *Counter) add() string   { return c.ID + "-add" }
func (c *Counter) reset() string { return c.ID + "-reset" }

func (c *Counter) Render(ctx *live.Context) markup.Node {
	card := ui.Card(c.Title)
	if c.Note != "" {
		card.Add(ui.Muted(c.Note))
	}
	return card.Add(ui.Line(
		ui.Figure(c.value(), strconv.Itoa(*c.Scope.Value(ctx))),
		ui.Button(c.add(), "Add one"),
		ui.QuietButton(c.reset(), "Start again"),
	))
}

func (c *Counter) Handle(ctx *live.Context, event live.Event) bool {
	value := c.Scope.Value(ctx)
	switch event.Node {
	case c.add():
		*value++
	case c.reset():
		*value = 0
	default:
		return false
	}
	c.Scope.Tell(ctx, markup.SetText(c.value(), strconv.Itoa(*value)))
	return true
}

func (c *Counter) Joined(*live.Context)   {}
func (c *Counter) Left(ctx *live.Context) { c.Scope.Forget(ctx) }
