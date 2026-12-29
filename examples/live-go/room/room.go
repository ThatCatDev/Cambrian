package room

import (
	"livepage/live"
	"livepage/markup"
	"livepage/ui"
)

// New puts the example page together from its parts. To add to the page,
// write a component and name it here; nothing else has to change.
func New() live.Component {
	greeting := Greeting{}
	return live.Group(ui.Page,
		Intro{
			Back:  "/index.page",
			Title: "A page its server keeps up to date",
			About: "Nothing runs in this page. It is a document that has not ended: the server, " +
				"which is written in Go, sends changes to it for as long as it is open, and the " +
				"browser tells the server what you press and type. Open it in a second tab to " +
				"see both change together.",
		},
		live.Group(presenceCard, NewClock(), Watchers{}),
		&Counter{ID: "shared", Title: "A count everybody shares", Scope: Shared()},
		&Counter{
			ID:    "own",
			Title: "A count of this window's own",
			Note: "The server keeps one for each window that has the page open. Another tab " +
				"has its own, starting from nothing.",
			Scope: PerWindow(),
		},
		greeting,
		&Messages{Names: greeting, Keep: 30},
	)
}

func presenceCard(parts ...markup.Node) markup.Node {
	return ui.Card("Who is here", parts...).With(markup.Gap(6))
}
