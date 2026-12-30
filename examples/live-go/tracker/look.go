package tracker

import (
	m "livepage/markup"
)

const (
	ink     m.Color = "#1f2328"
	muted   m.Color = "#6b7076"
	paper   m.Color = "#f5f5f2"
	side    m.Color = "#eceeeb"
	surface m.Color = "#ffffff"
	edge    m.Color = "#dcdcd6"
	chosen  m.Color = "#dfe5ec"
	clear   m.Color = "#00000000"
)

// The colours a status is said in: its words, and what they stand on.
func (s Status) colours() (text, ground m.Color) {
	switch s {
	case InProgress:
		return "#7a5200", "#fdf0c4"
	case Done:
		return "#6b3fc4", "#efe6fb"
	}
	return "#17692e", "#dcf5e2"
}

// badge is a status in a small pill.
func badge(name string, status Status) *m.Element {
	return m.Text(status.Label()).Named(name).With(append(badgeColours(status),
		m.Padding(2, 9), m.CornerRadius(999), m.TextSize(12), m.TextWeight(600), m.Shrink(0),
		// A status that changes is seen to: its colours ease to the new ones.
		m.Transition(400))...)
}

func badgeColours(status Status) []m.Attr {
	text, ground := status.colours()
	return []m.Attr{m.TextColor(text), m.Background(ground)}
}

// setBadge makes a badge that is already on a page say another status.
func setBadge(name string, status Status) m.Change {
	return m.SetText(name, status.Label(), badgeColours(status)...)
}

// heading is the title of whatever fills the main part of the page.
func heading(text string) *m.Element {
	return m.Text(text).With(m.Role("heading"), m.TextSize(26), m.TextWeight(700))
}

// small is text that can be passed over.
func small(text string) *m.Element {
	return m.Text(text).With(m.TextSize(12), m.TextColor(muted))
}

// card is a white panel.
func card(parts ...m.Node) *m.Element {
	return m.Column(parts...).With(m.Background(surface), m.BorderWidth(1), m.BorderColor(edge), m.CornerRadius(10))
}
