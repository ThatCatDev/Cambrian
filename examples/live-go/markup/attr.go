package markup

import "strings"

// Attr is one thing said about a node: a style, its role, what it listens
// for.
type Attr struct {
	key, value string
}

func (a Attr) String() string {
	value := a.value
	if value == "" || strings.ContainsAny(value, " \t\n\"{}") {
		value = Quote(value)
	}
	return a.key + "=" + value
}

// Style is a set of attributes kept to be used again.
type Style []Attr

// And is the style with more said, leaving the style itself as it was.
func (s Style) And(more ...Attr) Style {
	return append(append(Style{}, s...), more...)
}

// Length is a size: so many pixels, a share of what there is, or whatever
// fits.
type Length string

func Px(pixels float64) Length       { return Length(number(pixels)) }
func Percent(percent float64) Length { return Length(number(percent) + "%") }

const Auto Length = "auto"

// Color is a colour as #rgb, #rrggbb or #rrggbbaa.
type Color string

// Event is something a node can listen for.
type Event string

const (
	Click       Event = "click"
	TextChanged Event = "text-changed"
)

// Alignment is where children sit across the way they run.
type Alignment string

const (
	Start   Alignment = "start"
	Center  Alignment = "center"
	End     Alignment = "end"
	Stretch Alignment = "stretch"
)

func Gap(pixels float64) Attr          { return Attr{"gap", number(pixels)} }
func Grow(share float64) Attr          { return Attr{"grow", number(share)} }
func Shrink(share float64) Attr        { return Attr{"shrink", number(share)} }
func Width(length Length) Attr         { return Attr{"width", string(length)} }
func Height(length Length) Attr        { return Attr{"height", string(length)} }
func MinWidth(length Length) Attr      { return Attr{"min-width", string(length)} }
func MaxWidth(length Length) Attr      { return Attr{"max-width", string(length)} }
func MinHeight(length Length) Attr     { return Attr{"min-height", string(length)} }
func AlignItems(where Alignment) Attr  { return Attr{"align-items", string(where)} }
func Background(color Color) Attr      { return Attr{"background", string(color)} }
func BorderWidth(pixels float64) Attr  { return Attr{"border-width", number(pixels)} }
func BorderColor(color Color) Attr     { return Attr{"border-color", string(color)} }
func CornerRadius(pixels float64) Attr { return Attr{"corner-radius", number(pixels)} }
func TextColor(color Color) Attr       { return Attr{"text-color", string(color)} }
func TextSize(pixels float64) Attr     { return Attr{"text-size", number(pixels)} }
func TextWeight(weight int) Attr       { return Attr{"text-weight", number(float64(weight))} }
func Pointer() Attr                    { return Attr{"cursor", "pointer"} }
func Role(role string) Attr            { return Attr{"role", role} }
func Label(label string) Attr          { return Attr{"label", label} }
func Link(address string) Attr         { return Attr{"link", address} }

// Transition eases the node from one look to another, over so many
// milliseconds, whenever its colours, opacity, corner radius or border
// width change: because a change set them, or the pointer came or went.
func Transition(millis int) Attr { return Attr{"transition", number(float64(millis))} }

// Appear fades the node in, over so many milliseconds, when it first
// shows.
func Appear(millis int) Attr { return Attr{"appear", number(float64(millis))} }

// OffsetX draws the node so many pixels to the right of where it is laid
// out, and OffsetY so many below. Nothing else moves.
func OffsetX(pixels float64) Attr { return Attr{"offset-x", number(pixels)} }
func OffsetY(pixels float64) Attr { return Attr{"offset-y", number(pixels)} }

// Clip cuts what is in the node off at its edges.
func Clip() Attr { return Attr{"clip", "true"} }

// Rotate turns what the node draws so many degrees clockwise about its
// middle. Only a box with nothing in it turns.
func Rotate(degrees float64) Attr { return Attr{"rotate", number(degrees)} }

// Animation has the node's look change over time by itself. One run takes
// so many milliseconds; the node passes through the frames in order.
//
//	markup.Animation(1200, markup.Forever, markup.Alternate).
//	    At(100, markup.Opacity(0.3)).Attr()
type Animated struct {
	head   string
	frames []string
}

// How an animation runs, for Animation.
const (
	Forever   = "forever"
	Alternate = "alternate"
)

// Times is an animation that runs so many times and comes to rest.
func Times(runs int) string { return "x" + number(float64(runs)) }

func Animation(millis int, how ...string) *Animated {
	return &Animated{head: strings.Join(append([]string{number(float64(millis))}, how...), " ")}
}

// At says how the node looks so many percent of the way through a run:
// its background, border-color, text-color, opacity, corner-radius,
// border-width, offset-x, offset-y, and width or height in pixels.
func (a *Animated) At(percent float64, look ...Attr) *Animated {
	frame := number(percent) + "%"
	for _, attr := range look {
		frame += " " + attr.key + "=" + attr.value
	}
	a.frames = append(a.frames, frame)
	return a
}

// Attr is the animation as something to say about a node.
func (a *Animated) Attr() Attr {
	return Attr{"animation", strings.Join(append([]string{a.head}, a.frames...), "; ")}
}

func Opacity(opacity float64) Attr { return Attr{"opacity", number(opacity)} }

// Padding is the room inside a node: one number for every side, two for
// top-and-bottom then sides, or four from the top going right.
func Padding(pixels ...float64) Attr { return Attr{"padding", edges(pixels)} }

func edges(pixels []float64) string {
	parts := make([]string, len(pixels))
	for i, value := range pixels {
		parts[i] = number(value)
	}
	return strings.Join(parts, ",")
}

// Listens says which events the node's server is told of. The node needs
// a name.
func Listens(events ...Event) Attr {
	parts := make([]string, len(events))
	for i, event := range events {
		parts[i] = string(event)
	}
	return Attr{"listens", strings.Join(parts, ",")}
}

// Hover is a style that holds while the node is pointed at.
func Hover(style Attr) Attr { return Attr{"hover:" + style.key, style.value} }

// Active is a style that holds while the node is pressed.
func Active(style Attr) Attr { return Attr{"active:" + style.key, style.value} }
