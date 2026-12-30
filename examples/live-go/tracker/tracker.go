// Package tracker is an issue tracker with no code in its page. The
// server keeps every issue, and each window that has the page open is a
// view of them that the server keeps right: whatever anybody does is sent
// to everybody it concerns, as changes down the connections they already
// have.
//
// It is one page, and one address. Going from the list to an issue and
// back is the server putting something else in the main part of that
// window's page, so the server also knows what each window is looking at,
// and tells it only what it shows.
package tracker

import (
	"fmt"
	"strconv"
	"strings"

	"livepage/live"
	m "livepage/markup"
)

// Tracker is the whole page.
type Tracker struct {
	store   *Store
	windows map[string]*window
	// What has lately been done, newest last.
	lately []activity
	acts   int
}

// window is what the server keeps for one open page.
type window struct {
	session *live.Session
	filter  Filter
	// showing is the issue being looked at, the list, or the form.
	showing int
}

// What a window shows when it is not an issue.
const (
	theList = 0
	theForm = -1
)

// New is a tracker over a store.
func New(store *Store) *Tracker {
	return &Tracker{store: store, windows: map[string]*window{}}
}

const (
	mainNode  = "main"
	nameField = "who"
)

func (t *Tracker) Joined(ctx *live.Context) {
	t.windows[ctx.Session.ID()] = &window{session: ctx.Session}
	ctx.Audience.Broadcast(m.SetText(watchingNode, watching(ctx.Audience.Size())))
}

func (t *Tracker) Left(ctx *live.Context) {
	delete(t.windows, ctx.Session.ID())
	ctx.Audience.Broadcast(m.SetText(watchingNode, watching(ctx.Audience.Size())))
}

// Render is the page as one window finds it on opening: the list.
func (t *Tracker) Render(ctx *live.Context) m.Node {
	w := t.windows[ctx.Session.ID()]
	main := m.Column(t.listView(w)...).Named(mainNode).
		With(m.Grow(1), m.Width(m.Px(0)), m.Gap(16), m.Padding(32, 40), m.MaxWidth(m.Px(820)))
	return m.Row(t.sideBar(ctx, w), main).
		With(m.MinHeight(m.Percent(100)), m.Background(paper), m.TextColor(ink))
}

// Handle does what a press asks, and tells every window it changes
// anything for.
func (t *Tracker) Handle(ctx *live.Context, event live.Event) bool {
	w := t.windows[ctx.Session.ID()]
	if w == nil || event.Kind != string(m.Click) {
		return false
	}
	who := strings.TrimSpace(event.Fields[nameField])
	if who == "" {
		who = fmt.Sprintf("Window %d", ctx.Session.Number())
	}
	switch node := event.Node; {
	case strings.HasPrefix(node, "filter-"):
		for _, filter := range Filters {
			if node == filterNode(filter) {
				t.choose(w, filter)
			}
		}
	case strings.HasPrefix(node, "row-"):
		id, _ := strconv.Atoi(strings.TrimPrefix(node, "row-"))
		if issue := t.store.Find(id); issue != nil {
			t.show(w, issue.ID, t.issueView(issue))
		}
	case node == backButton || node == cancelButton:
		t.show(w, theList, t.listView(w))
	case node == newButton:
		t.show(w, theForm, formView())
	case node == createButton:
		t.create(w, who, event.Fields[titleField], event.Fields[bodyField])
	case strings.HasPrefix(node, "to-"):
		t.move(w, who, Status(strings.TrimPrefix(node, "to-")))
	case node == commentButton:
		t.comment(w, who, event.Fields[commentField])
	default:
		return false
	}
	return true
}

// show puts something else in the main part of one window's page.
func (t *Tracker) show(w *window, showing int, view []m.Node) {
	w.showing = showing
	w.session.Send(m.Replace(mainNode, view...))
}

// choose has a window's list show the issues of one filter.
func (t *Tracker) choose(w *window, filter Filter) {
	w.filter = filter
	for _, each := range Filters {
		w.session.Send(m.Set(filterNode(each), m.Background(filterGround(each == filter))))
	}
	t.show(w, theList, t.listView(w))
}

// create opens an issue. Everybody's counts change; a list that would
// show it is given it; whoever opened it is taken to it.
func (t *Tracker) create(w *window, who, title, body string) {
	title, body = strings.TrimSpace(title), strings.TrimSpace(body)
	if title == "" {
		w.session.Send(m.SetText(formProblem, "An issue needs a title."))
		return
	}
	issue := t.store.Add(title, body, who)
	for _, other := range t.windows {
		if other.showing == theList && other.filter.Lets(issue) {
			// The newest is first, which no single change says: the list
			// is sent again.
			other.session.Send(m.Replace(listNode, t.rows(other.filter, issue.ID)...))
		}
	}
	t.count()
	t.did(fmt.Sprintf("%s opened #%d", who, issue.ID), issue.Title)
	t.show(w, issue.ID, t.issueView(issue))
}

// move gives the issue a window is looking at another status.
func (t *Tracker) move(w *window, who string, to Status) {
	issue := t.store.Find(w.showing)
	if issue == nil || issue.Status == to {
		return
	}
	was := *issue
	issue.Status = to
	for _, other := range t.windows {
		switch {
		case other.showing == issue.ID:
			other.session.Send(setBadge(statusBadge, to), m.Replace(statusActions, moves(to)...))
		case other.showing != theList:
		case other.filter.Lets(&was) && other.filter.Lets(issue):
			// Still in this list: only its badge changes.
			other.session.Send(setBadge(rowBadge(issue.ID), to))
		case other.filter.Lets(&was):
			other.session.Send(m.Remove(rowNode(issue.ID)))
			if len(t.store.In(other.filter)) == 0 {
				other.session.Send(m.Append(listNode, nothingHere()))
			}
		case other.filter.Lets(issue):
			other.session.Send(m.Replace(listNode, t.rows(other.filter, issue.ID)...))
		}
	}
	t.count()
	t.did(fmt.Sprintf("%s moved #%d to %s", who, issue.ID, strings.ToLower(to.Label())), issue.Title)
}

// comment says something about the issue a window is looking at.
func (t *Tracker) comment(w *window, who, text string) {
	issue := t.store.Find(w.showing)
	text = strings.TrimSpace(text)
	if issue == nil || text == "" {
		return
	}
	said := Comment{Author: who, Day: t.store.Today(), Text: text}
	issue.Comments = append(issue.Comments, said)
	for _, other := range t.windows {
		switch {
		case other.showing == issue.ID:
			if len(issue.Comments) == 1 {
				other.session.Send(m.Remove(noComments))
			}
			other.session.Send(m.Append(commentList, commentNode(said, true)))
		case other.showing == theList && other.filter.Lets(issue):
			other.session.Send(m.SetText(rowSummary(issue.ID), issue.Summary()))
		}
	}
	// Only the window that said it has its field emptied.
	w.session.Send(m.SetText(commentField, ""))
	t.did(fmt.Sprintf("%s commented on #%d", who, issue.ID), issue.Title)
}

// count tells every window how many issues each filter now has.
func (t *Tracker) count() {
	for _, filter := range Filters {
		changed := m.SetText(countNode(filter), strconv.Itoa(len(t.store.In(filter))))
		for _, w := range t.windows {
			w.session.Send(changed)
		}
	}
}
