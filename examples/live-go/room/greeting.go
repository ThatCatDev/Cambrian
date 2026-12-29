package room

import (
	"strings"

	"livepage/live"
	"livepage/markup"
	"livepage/ui"
)

// Greeting asks for a name and greets it as it is typed: the server is
// told of every change to the field, and answers the window it came from.
type Greeting struct{}

const (
	nameField    = "who"
	greetingNode = "hello"
)

func (Greeting) Render(*live.Context) markup.Node {
	return ui.Card("Told as you type", ui.Line(
		ui.Field(nameField, "Your name").With(markup.Listens(markup.TextChanged), markup.Width(markup.Px(220))),
		markup.Text(greet("")).Named(greetingNode),
	))
}

func (Greeting) Handle(ctx *live.Context, event live.Event) bool {
	if event.Node != nameField {
		return false
	}
	ctx.Session.Send(markup.SetText(greetingNode, greet(event.Text)))
	return true
}

// NameIn is the name typed into the greeting's field, as it was sent
// along with a press elsewhere on the page. It is how other parts of the
// page learn who is pressing without knowing the field is here.
func (Greeting) NameIn(event live.Event) string {
	return strings.TrimSpace(event.Fields[nameField])
}

func greet(name string) string {
	if name = strings.TrimSpace(name); name == "" {
		name = "whoever you are"
	}
	return "Hello, " + name + "."
}
