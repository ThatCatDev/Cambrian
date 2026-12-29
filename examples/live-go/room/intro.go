// Package room is the example page: each file one part of it, each part a
// live.Component that knows its own nodes and nobody else's.
package room

import (
	"livepage/live"
	"livepage/markup"
	"livepage/ui"
)

// Intro is the top of the page: where it leads back to, and what it is.
// It never changes, so rendering is all it does.
type Intro struct {
	Back  string
	Title string
	About string
}

func (i Intro) Render(*live.Context) markup.Node {
	return markup.Column(
		ui.Link("← Back", i.Back),
		ui.Title(i.Title),
		markup.Text(i.About),
	).With(markup.Gap(18))
}
