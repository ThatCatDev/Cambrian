package live

import "livepage/markup"

// Layout arranges what a group's parts look like into one node.
type Layout func(parts ...markup.Node) markup.Node

// Group makes one component of several: a page of its cards, or a card of
// what is in it. Whatever its parts can do, it does by passing it on, so
// a group can stand wherever a single component can, another group
// included.
func Group(layout Layout, parts ...Component) Component {
	return &group{layout: layout, parts: parts}
}

type group struct {
	layout Layout
	parts  []Component
}

func (g *group) Render(ctx *Context) markup.Node {
	nodes := make([]markup.Node, len(g.parts))
	for i, part := range g.parts {
		nodes[i] = part.Render(ctx)
	}
	return g.layout(nodes...)
}

// Handle offers the event to each part in turn until one takes it.
func (g *group) Handle(ctx *Context, event Event) bool {
	for _, part := range g.parts {
		if handler, ok := part.(EventHandler); ok && handler.Handle(ctx, event) {
			return true
		}
	}
	return false
}

func (g *group) Joined(ctx *Context) {
	for _, part := range g.parts {
		if observer, ok := part.(SessionObserver); ok {
			observer.Joined(ctx)
		}
	}
}

func (g *group) Left(ctx *Context) {
	for _, part := range g.parts {
		if observer, ok := part.(SessionObserver); ok {
			observer.Left(ctx)
		}
	}
}

func (g *group) Run(post func(func(Audience))) {
	for _, part := range g.parts {
		if runner, ok := part.(Runner); ok {
			go runner.Run(post)
		}
	}
}
