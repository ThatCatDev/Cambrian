// Package markup builds the browser's document markup from values rather
// than strings: nodes, what is said about them, and the changes a server
// sends to a page that is already open.
//
// Nothing here knows about any particular page. A node is built, given a
// name if it is to be changed or listened to later, and rendered:
//
//	markup.Row(
//	    markup.Text("0").Named("count").With(markup.TextSize(40)),
//	    markup.Text("Add one").Named("add").With(markup.Role("button"), markup.Listens(markup.Click)),
//	).With(markup.Gap(12))
package markup

import (
	"strconv"
	"strings"
)

// Node is anything that can stand on a page.
type Node interface {
	render(b *strings.Builder, indent string)
}

// Element is a node of the markup: a box of some kind, a text or an input.
// Its methods return it, so that one can be described in a single
// expression.
type Element struct {
	kind     string
	text     *string
	name     string
	attrs    []Attr
	children []Node
	holds    bool
}

// Text is a run of text.
func Text(text string) *Element { return &Element{kind: "text", text: &text} }

// Input is a line of text to type in, starting with value.
func Input(value string) *Element {
	element := &Element{kind: "input"}
	if value != "" {
		element.text = &value
	}
	return element
}

// Row lays its children side by side.
func Row(children ...Node) *Element { return container("row", children) }

// Column lays its children one under another.
func Column(children ...Node) *Element { return container("column", children) }

// Box holds its children without saying which way they run.
func Box(children ...Node) *Element { return container("box", children) }

func container(kind string, children []Node) *Element {
	return &Element{kind: kind, children: children, holds: true}
}

// Named gives the node the name its server changes it by and hears of it
// by. Letters, digits, '-', '_' and '.'.
func (e *Element) Named(name string) *Element {
	e.name = name
	return e
}

// With says more about the node. Later attributes are added to earlier.
func (e *Element) With(attrs ...Attr) *Element {
	e.attrs = append(e.attrs, attrs...)
	return e
}

// Add puts more nodes inside a row, column or box.
func (e *Element) Add(children ...Node) *Element {
	e.children = append(e.children, children...)
	return e
}

func (e *Element) render(b *strings.Builder, indent string) {
	b.WriteString(indent)
	switch {
	case e.kind == "text":
		b.WriteString(Quote(*e.text))
	case e.text != nil:
		b.WriteString(e.kind + " " + Quote(*e.text))
	default:
		b.WriteString(e.kind)
	}
	if e.name != "" {
		b.WriteString(" name=" + e.name)
	}
	for _, attr := range e.attrs {
		b.WriteString(" " + attr.String())
	}
	if e.holds {
		b.WriteString(" {\n")
		for _, child := range e.children {
			child.render(b, indent+"    ")
		}
		b.WriteString(indent + "}")
	}
	b.WriteString("\n")
}

// Render writes nodes down as markup.
func Render(nodes ...Node) string {
	var b strings.Builder
	for _, node := range nodes {
		node.render(&b, "")
	}
	return b.String()
}

// Document is a whole page as it is first sent: where its events are to
// be posted, an address at its own origin written from the root, and what
// is on it.
func Document(events string, body ...Node) string {
	return "document 1\nevents " + events + "\n" + Render(body...)
}

// Quote writes text as a string of the markup.
func Quote(text string) string {
	return `"` + strings.NewReplacer(`\`, `\\`, `"`, `\"`, "\n", `\n`).Replace(text) + `"`
}

func number(value float64) string {
	return strconv.FormatFloat(value, 'f', -1, 64)
}
