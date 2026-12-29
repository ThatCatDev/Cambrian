package room

import (
	"fmt"
	"strings"

	"livepage/live"
	"livepage/markup"
	"livepage/ui"
)

// Namer knows what whoever caused an event is called, or says "" if they
// have not said.
type Namer interface {
	NameIn(event live.Event) string
}

// Messages is what has been said, for everybody to see, and a field to
// say more. It keeps the newest few.
type Messages struct {
	// Names says who is speaking.
	Names Namer
	// Keep is how many messages stay on the page.
	Keep int

	said []message
	next int
}

type message struct {
	number    int
	who, text string
}

const (
	messageList  = "messages"
	messageField = "message"
	sendButton   = "send"
	nothingYet   = "nothing-said"
)

func (m message) name() string { return fmt.Sprintf("message-%d", m.number) }

func (m message) node() markup.Node {
	return markup.Row(ui.Strong(m.who), markup.Text(m.text)).Named(m.name()).With(markup.Gap(8))
}

func (m *Messages) Render(*live.Context) markup.Node {
	list := markup.Column().Named(messageList).With(markup.Gap(6))
	if len(m.said) == 0 {
		list.Add(ui.Muted("Nothing has been said yet.").Named(nothingYet))
	}
	for _, said := range m.said {
		list.Add(said.node())
	}
	return ui.Card("Messages", list, ui.Line(
		ui.Field(messageField, "A message").With(markup.Grow(1)),
		ui.Button(sendButton, "Send"),
	))
}

func (m *Messages) Handle(ctx *live.Context, event live.Event) bool {
	if event.Node != sendButton {
		return false
	}
	text := strings.TrimSpace(event.Fields[messageField])
	if text == "" {
		return true
	}
	who := m.Names.NameIn(event)
	if who == "" {
		who = fmt.Sprintf("Window %d", ctx.Session.Number())
	}
	if len(m.said) == 0 {
		ctx.Audience.Broadcast(markup.Remove(nothingYet))
	}
	m.next++
	said := message{m.next, who, text}
	m.said = append(m.said, said)
	ctx.Audience.Broadcast(markup.Append(messageList, said.node()))
	if len(m.said) > m.Keep {
		ctx.Audience.Broadcast(markup.Remove(m.said[0].name()))
		m.said = m.said[1:]
	}
	// Only the window that sent it has its field emptied.
	ctx.Session.Send(markup.SetText(messageField, ""))
	return true
}
