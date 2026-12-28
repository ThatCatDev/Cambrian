// A counter, written in Go straight against the browser's UI interface:
// it creates its nodes once and afterwards changes only the count's text.
// The count is kept in the origin's store between visits.
package main

import (
	"strconv"

	"counter-go/gen/browser/ui/app"
	"counter-go/gen/browser/ui/storage"
	"counter-go/gen/browser/ui/tree"
	"counter-go/gen/browser/ui/types"

	"go.bytecodealliance.org/cm"
)

// Node numbers are the app's to choose. 0 is the root the browser provides.
const (
	root types.Node = iota
	page
	heading
	countText
	buttons
	subtract
	reset
	add
	firstFree
)

var (
	count    int
	nextNode = firstFree
)

func rgb(hex uint32) types.Color {
	return types.Color{R: uint8(hex >> 16), G: uint8(hex >> 8), B: uint8(hex), A: 255}
}

func style(id types.Node, props ...types.StyleProp) {
	tree.SetStyle(id, cm.ToList(props))
}

func create(id types.Node, kind types.NodeKind, parent types.Node) {
	tree.CreateNode(id, kind)
	tree.AppendChild(parent, id)
}

func text(id types.Node, parent types.Node, content string) {
	create(id, types.NodeKindText, parent)
	tree.SetText(id, content)
}

// button makes a box that looks and reads as a button and reports clicks.
func button(id types.Node, label string, name string) {
	create(id, types.NodeKindBox, buttons)
	style(id,
		types.StylePropAlignItems(types.AlignCenter),
		types.StylePropJustify(types.JustifyCenter),
		types.StylePropMinWidth(types.LengthPx(44)),
		types.StylePropPadding(types.Edges{Top: 10, Right: 16, Bottom: 10, Left: 16}),
		types.StylePropCornerRadius(8),
		types.StylePropBackground(rgb(0x00796b)),
		types.StylePropTextColor(rgb(0xffffff)),
		types.StylePropTextSize(18),
		types.StylePropCursor(types.CursorPointer),
	)
	// The browser applies these itself while the pointer is over the button
	// or pressing it; the app is not called.
	tree.SetStateStyle(id, types.InteractionStateHover,
		cm.ToList([]types.StyleProp{types.StylePropBackground(rgb(0x00897b))}))
	tree.SetStateStyle(id, types.InteractionStateActive,
		cm.ToList([]types.StyleProp{types.StylePropBackground(rgb(0x00695c))}))
	tree.SetSemantics(id, types.Semantics{Role: types.RoleButton, Label: cm.Some(name)})
	tree.Listen(id, types.EventKindClick)

	labelNode := nextNode
	nextNode++
	text(labelNode, id, label)
}

func showCount() {
	tree.SetText(countText, strconv.Itoa(count))
	tree.SetSemantics(countText, types.Semantics{
		Role:  types.RoleNone,
		Label: cm.Some("Count: " + strconv.Itoa(count)),
	})
}

// The name the count is stored under.
const countKey = "counter-go/count"

func loadCount() {
	stored := storage.Get(countKey)
	if value := stored.Some(); value != nil {
		if parsed, err := strconv.Atoi(string(value.Slice())); err == nil {
			count = parsed
		}
	}
}

func saveCount() {
	// A full store only means the count is not remembered.
	storage.Set(countKey, cm.ToList([]byte(strconv.Itoa(count))))
}

func initApp(url string) {
	loadCount()
	create(page, types.NodeKindBox, root)
	style(page,
		types.StylePropWidth(types.LengthFraction(1)),
		types.StylePropHeight(types.LengthFraction(1)),
		types.StylePropDirection(types.DirectionColumn),
		types.StylePropAlignItems(types.AlignCenter),
		types.StylePropJustify(types.JustifyCenter),
		types.StylePropGap(20),
		types.StylePropBackground(rgb(0xf2f5f4)),
		types.StylePropTextColor(rgb(0x1f2328)),
	)

	text(heading, page, "A counter in Go")
	style(heading, types.StylePropTextSize(22))
	tree.SetSemantics(heading, types.Semantics{Role: types.RoleHeading, Label: cm.None[string]()})

	text(countText, page, "")
	style(countText, types.StylePropTextSize(72), types.StylePropTextWeight(700))
	showCount()

	create(buttons, types.NodeKindBox, page)
	style(buttons, types.StylePropGap(12))
	button(subtract, "−", "Subtract one")
	button(reset, "Reset", "Reset to zero")
	button(add, "+", "Add one")

	tree.Commit()
}

func onEvent(id types.Node, event types.Event) {
	if !event.Click() {
		return
	}
	switch id {
	case subtract:
		count--
	case reset:
		count = 0
	case add:
		count++
	default:
		return
	}
	saveCount()
	showCount()
	tree.Commit()
}

// This app makes no requests, so it has no answers to handle.
func onResponse(id uint32, response cm.Result[app.ResponseShape, app.Response, string]) {}

func init() {
	app.Exports.Init = initApp
	app.Exports.OnEvent = onEvent
	app.Exports.OnResponse = onResponse
}

// A component is called through its exports; main is never run.
func main() {}
