package room

import (
	"fmt"
	"time"

	"livepage/live"
	"livepage/markup"
	"livepage/ui"
)

// Clock shows the time at the server, which the server keeps right.
type Clock struct {
	// Now is where the time comes from, so that a test can say what it is.
	Now func() time.Time
	// Every is how often the page is told.
	Every time.Duration
}

// NewClock is a clock that tells the real time each second.
func NewClock() *Clock { return &Clock{Now: time.Now, Every: time.Second} }

const clockNode = "clock"

func (c *Clock) time() string { return c.Now().Format("15:04:05") }

func (c *Clock) Render(*live.Context) markup.Node {
	return markup.Row(
		markup.Text("The time at the server is"),
		ui.Strong(c.time()).Named(clockNode),
	).With(markup.Gap(8))
}

// Run tells every window the time, for as long as the server runs.
func (c *Clock) Run(post func(func(live.Audience))) {
	for range time.Tick(c.Every) {
		post(func(everyone live.Audience) {
			everyone.Broadcast(markup.SetText(clockNode, c.time()))
		})
	}
}

// Watchers says how many windows have the page open, and says so again
// to all of them whenever one comes or goes.
type Watchers struct{}

const watchersNode = "watching"

func (Watchers) text(everyone live.Audience) string {
	if everyone.Size() == 1 {
		return "1 window has this page open."
	}
	return fmt.Sprintf("%d windows have this page open.", everyone.Size())
}

func (w Watchers) Render(ctx *live.Context) markup.Node {
	return ui.Muted(w.text(ctx.Audience)).Named(watchersNode)
}

func (w Watchers) Joined(ctx *live.Context) { w.tell(ctx.Audience) }
func (w Watchers) Left(ctx *live.Context)   { w.tell(ctx.Audience) }

func (w Watchers) tell(everyone live.Audience) {
	everyone.Broadcast(markup.SetText(watchersNode, w.text(everyone)))
}
