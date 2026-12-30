// Package ui is the look of the example's pages: the few shapes they are
// made of, each written once. A page says "a card", "a button"; what one
// looks like is decided here and nowhere else.
package ui

import m "livepage/markup"

const (
	ink     m.Color = "#1f2328"
	muted   m.Color = "#6b7076"
	paper   m.Color = "#f5f5f2"
	surface m.Color = "#ffffff"
	edge    m.Color = "#dcdcd6"
	line    m.Color = "#c9c9c2"
	accent  m.Color = "#3b5fb0"
	link    m.Color = "#2f6fb5"
)

var (
	pressable = m.Style{
		m.Role("button"), m.Listens(m.Click), m.Pointer(),
		m.Padding(8, 14), m.CornerRadius(6), m.Transition(120),
	}
	primary = pressable.And(
		m.Background(accent), m.Hover(m.Background("#4a70c4")), m.Active(m.Background("#2f4d94")),
		m.TextColor(surface),
	)
	secondary = pressable.And(
		m.BorderWidth(1), m.BorderColor(line), m.Hover(m.Background("#e9e9e4")),
	)
	card  = m.Style{m.Background(surface), m.BorderWidth(1), m.BorderColor(edge), m.CornerRadius(10), m.Padding(20), m.Gap(12)}
	field = m.Style{m.Padding(8, 10), m.BorderWidth(1), m.BorderColor(line), m.CornerRadius(6)}
)

// Page is the whole page: a pale ground with one centred column.
func Page(parts ...m.Node) m.Node {
	column := m.Column(parts...).With(m.Gap(18), m.Padding(48, 24), m.Width(m.Percent(100)), m.MaxWidth(m.Px(680)))
	return m.Column(column).With(m.AlignItems(m.Center), m.Background(paper), m.TextColor(ink), m.MinHeight(m.Percent(100)))
}

// Title is the heading of a page.
func Title(text string) *m.Element {
	return m.Text(text).With(m.Role("heading"), m.TextSize(34), m.TextWeight(700))
}

// Card is a titled panel with parts inside it.
func Card(title string, parts ...m.Node) *m.Element {
	heading := m.Text(title).With(m.TextWeight(700))
	return m.Column(append([]m.Node{heading}, parts...)...).With(card...)
}

// Button is the thing to press that a card is for. Its server hears of
// the press by name.
func Button(name, label string) *m.Element {
	return m.Text(label).Named(name).With(primary...)
}

// QuietButton is one that undoes or sets aside.
func QuietButton(name, label string) *m.Element {
	return m.Text(label).Named(name).With(secondary...)
}

// Field is a line to type in. What it holds goes to the server with any
// press, under its name.
func Field(name, label string) *m.Element {
	return m.Input("").Named(name).With(field.And(m.Label(label))...)
}

// Figure is a number shown large.
func Figure(name, value string) *m.Element {
	return m.Text(value).Named(name).With(m.TextSize(40), m.TextWeight(700), m.MinWidth(m.Px(60)))
}

// Strong is text that matters most on its line.
func Strong(text string) *m.Element { return m.Text(text).With(m.TextWeight(700)) }

// Muted is text that explains and can be passed over.
func Muted(text string) *m.Element { return m.Text(text).With(m.TextColor(muted)) }

// Link is text that goes somewhere.
func Link(text, address string) *m.Element {
	return m.Text(text).With(m.Link(address), m.TextColor(link), m.Hover(m.TextColor("#3b82d0")))
}

// Line is things side by side, level with one another.
func Line(parts ...m.Node) *m.Element {
	return m.Row(parts...).With(m.Gap(12), m.AlignItems(m.Center))
}
