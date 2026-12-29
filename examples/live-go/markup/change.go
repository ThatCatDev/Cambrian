package markup

import "strings"

// Change is something a server sends to a page that is already open, to
// change a node it named.
type Change struct {
	text string
}

func (c Change) String() string { return c.text }

// SetText gives the named text or input other words, and says whatever
// else is given about it.
func SetText(name, text string, attrs ...Attr) Change {
	return set(name, " "+Quote(text), attrs)
}

// Set says more about the named node. Styles said are added to its own.
func Set(name string, attrs ...Attr) Change {
	return set(name, "", attrs)
}

func set(name, text string, attrs []Attr) Change {
	var b strings.Builder
	b.WriteString("set " + name + text)
	for _, attr := range attrs {
		b.WriteString(" " + attr.String())
	}
	b.WriteString("\n")
	return Change{b.String()}
}

// Append adds nodes at the end of those inside the named node.
func Append(name string, nodes ...Node) Change { return inside("append", name, nodes) }

// Replace puts nodes in place of all those inside the named node.
func Replace(name string, nodes ...Node) Change { return inside("replace", name, nodes) }

func inside(word, name string, nodes []Node) Change {
	var b strings.Builder
	b.WriteString(word + " " + name + " {\n")
	for _, node := range nodes {
		node.render(&b, "    ")
	}
	b.WriteString("}\n")
	return Change{b.String()}
}

// Remove takes the named node away, with everything inside it.
func Remove(name string) Change { return Change{"remove " + name + "\n"} }
