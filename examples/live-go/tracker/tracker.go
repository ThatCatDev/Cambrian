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
	// asked counts what this window has asked to be shown. Something
	// fetched for it is shown only if nothing was asked for since.
	asked int
}

// What a window shows when it is not an issue.
const (
	theList = 0
	theForm = -1
	// A loader, while what was asked for is fetched. Nothing that
	// changes a list or an issue is sent to a window showing this: what
	// it is waiting for is read when the wait is over, and is right then.
	loading = -2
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
	w := &window{session: ctx.Session, showing: loading}
	t.windows[ctx.Session.ID()] = w
	// The page goes out at once with a loader where the list will be
	// (Render), and the list follows when it has been fetched.
	t.fetch(ctx, w, func() {
		w.showing = theList
		w.session.Send(m.Replace(listNode, t.rows(w.filter, nobody)...))
	})
	ctx.Audience.Broadcast(m.SetText(watchingNode, watching(ctx.Audience.Size())))
}

func (t *Tracker) Left(ctx *live.Context) {
	delete(t.windows, ctx.Session.ID())
	ctx.Audience.Broadcast(m.SetText(watchingNode, watching(ctx.Audience.Size())))
}

// fetch is how anything slow is shown: the store is asked outside the
// page's turn, so that no other window waits for it, and show is run back
// in the page's turn when it has answered. If the window has asked for
// something else by then, what was fetched is dropped.
func (t *Tracker) fetch(ctx *live.Context, w *window, show func()) {
	w.asked++
	asked := w.asked
	ctx.Later(func() func() {
		t.store.Fetch()
		return func() {
			if w.asked == asked {
				show()
			}
		}
	})
}

// Render is the page as one window finds it on opening: everything but
// the list, which has a loader in its place until it is fetched.
func (t *Tracker) Render(ctx *live.Context) m.Node {
	w := t.windows[ctx.Session.ID()]
	main := m.Column(t.listLoading(w)...).Named(mainNode).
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
				t.choose(ctx, w, filter)
			}
		}
	case strings.HasPrefix(node, "row-"):
		id, _ := strconv.Atoi(strings.TrimPrefix(node, "row-"))
		if issue := t.store.Find(id); issue != nil {
			// Its title is already known from the list, so that is shown
			// at once, over a loader for the rest.
			t.show(w, loading, issueLoading(issue.Title))
			t.fetch(ctx, w, func() {
				// It is read now, not when it was asked for: whatever was
				// done to it meanwhile is in it.
				if issue := t.store.Find(id); issue != nil {
					t.show(w, issue.ID, t.issueView(issue))
				}
			})
		}
	case node == backButton || node == cancelButton:
		t.list(ctx, w)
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

// show puts something else in the main part of one window's page. It
// is the last thing the window asked for: anything still being fetched
// for it is no longer wanted.
func (t *Tracker) show(w *window, showing int, view []m.Node) {
	w.asked++
	w.showing = showing
	w.session.Send(m.Replace(mainNode, view...))
}

// list shows a window its list: the heading and a loader at once, and
// the rows when they have been fetched.
func (t *Tracker) list(ctx *live.Context, w *window) {
	t.show(w, loading, t.listLoading(w))
	t.fetch(ctx, w, func() {
		w.showing = theList
		w.session.Send(m.Replace(listNode, t.rows(w.filter, nobody)...))
	})
}

// choose has a window's list show the issues of one filter.
func (t *Tracker) choose(ctx *live.Context, w *window, filter Filter) {
	w.filter = filter
	for _, each := range Filters {
		w.session.Send(m.Set(filterNode(each), m.Background(filterGround(each == filter))))
	}
	t.list(ctx, w)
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
