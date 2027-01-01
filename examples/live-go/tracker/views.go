package tracker

import (
	"fmt"

	m "livepage/markup"
	"livepage/ui"
)

const (
	listNode      = "list"
	nothingNode   = "nothing-here"
	newButton     = "new"
	backButton    = "back"
	statusBadge   = "status"
	statusActions = "moves"
	commentList   = "comments"
	noComments    = "no-comments"
	commentField  = "comment-text"
	commentButton = "comment"
	titleField    = "new-title"
	bodyField     = "new-body"
	createButton  = "create"
	cancelButton  = "cancel"
	formProblem   = "new-problem"
)

func rowNode(id int) string    { return fmt.Sprintf("row-%d", id) }
func rowBadge(id int) string   { return fmt.Sprintf("badge-%d", id) }
func rowSummary(id int) string { return fmt.Sprintf("summary-%d", id) }

// listLoading is a window's list before its issues have been fetched:
// the heading and the button, which need nothing fetched, and a loader
// where the rows will be. The rows replace what is in the card.
func (t *Tracker) listLoading(w *window) []m.Node {
	return []m.Node{
		m.Row(
			heading(w.filter.Label()).With(m.Grow(1)),
			ui.Button(newButton, "New issue"),
		).With(m.AlignItems(m.Center), m.Gap(12)),
		card(loadingRows(3)...).Named(listNode),
	}
}

// issueLoading is an issue whose title is known and nothing else yet.
func issueLoading(title string) []m.Node {
	return []m.Node{
		ui.QuietButton(backButton, "← All issues"),
		heading(title),
		card(loadingRows(2)...),
	}
}

// The grey a loader's bars are drawn in.
const waiting m.Color = "#e4e6e3"

// loadingRows is so many rows with bars where their words will be, which
// fade and return for as long as they are shown. The browser runs the
// animation; the server sends it once.
func loadingRows(count int) []m.Node {
	bar := func(width float64) m.Node {
		pulse := m.Animation(900, m.Forever, m.Alternate).At(100, m.Opacity(0.35)).Attr()
		return m.Box().With(m.Width(m.Percent(width)), m.Height(m.Px(12)), m.CornerRadius(6), m.Background(waiting), pulse)
	}
	rows := make([]m.Node, count)
	for index := range rows {
		rows[index] = m.Column(bar(float64(52-index*9)), bar(28)).
			With(m.Gap(8), m.Padding(14, 16), m.Label("Loading"))
	}
	return rows
}

// nobody is the number of no issue: a list in which none is new.
const nobody = 0

// rows is a list's rows. The one numbered fresh, if it is among them, is
// new to the list and fades in; the rest are simply there, so that a list
// sent again does not flash.
func (t *Tracker) rows(filter Filter, fresh int) []m.Node {
	issues := t.store.In(filter)
	if len(issues) == 0 {
		return []m.Node{nothingHere()}
	}
	rows := make([]m.Node, len(issues))
	for index, issue := range issues {
		rows[index] = row(issue, issue.ID == fresh)
	}
	return rows
}

func nothingHere() m.Node {
	return m.Text("No issues here.").Named(nothingNode).With(m.TextColor(muted), m.Padding(20))
}

// row is an issue in the list. Pressing it anywhere opens the issue.
func row(issue *Issue, fresh bool) m.Node {
	row := m.Row(
		m.Column(
			m.Text(issue.Title).With(m.TextWeight(600)),
			small(issue.Summary()).Named(rowSummary(issue.ID)),
		).With(m.Gap(3), m.Grow(1), m.Width(m.Px(0))),
		badge(rowBadge(issue.ID), issue.Status),
	).Named(rowNode(issue.ID)).With(
		m.Role("button"), m.Label("Open issue: "+issue.Title), m.Listens(m.Click), m.Pointer(),
		m.AlignItems(m.Center), m.Gap(12), m.Padding(12, 16), m.CornerRadius(10),
		m.Hover(m.Background("#f3f5f8")),
		// Under the pointer its ground eases.
		m.Transition(140),
	)
	if fresh {
		row.With(m.Appear(260))
	}
	return row
}

// issueView is one issue: what it says, where it stands, what has been
// said about it, and room to say more.
func (t *Tracker) issueView(issue *Issue) []m.Node {
	comments := m.Column().Named(commentList).With(m.Gap(12))
	if len(issue.Comments) == 0 {
		comments.Add(m.Text("Nobody has said anything yet.").Named(noComments).With(m.TextColor(muted)))
	}
	for _, said := range issue.Comments {
		comments.Add(commentNode(said, false))
	}
	body := issue.Body
	if body == "" {
		body = "Nothing more was written."
	}
	return []m.Node{
		m.Row(ui.QuietButton(backButton, "← Issues")),
		m.Row(
			heading(issue.Title).With(m.Grow(1), m.Width(m.Px(0))),
			badge(statusBadge, issue.Status),
		).With(m.AlignItems(m.Center), m.Gap(12)),
		small(fmt.Sprintf("#%d · opened %s by %s", issue.ID, issue.Day, issue.Author)),
		card(m.Text(body)).With(m.Padding(16)),
		m.Row(moves(issue.Status)...).Named(statusActions).With(m.Gap(8), m.AlignItems(m.Center)),
		m.Text("Comments").With(m.TextWeight(700), m.Padding(8, 0, 0, 0)),
		comments,
		ui.Line(
			ui.Field(commentField, "A comment").With(m.Grow(1), m.Background(surface)),
			ui.Button(commentButton, "Comment"),
		),
	}
}

// moves is a button for each status the issue is not in.
func moves(from Status) []m.Node {
	buttons := []m.Node{small("Move to")}
	for _, status := range Statuses {
		if status != from {
			buttons = append(buttons, ui.QuietButton("to-"+string(status), status.Label()))
		}
	}
	return buttons
}

// commentNode is a comment. One just made fades in.
func commentNode(said Comment, fresh bool) m.Node {
	comment := card(
		m.Row(ui.Strong(said.Author), small(said.Day)).With(m.Gap(8), m.AlignItems(m.Center)),
		m.Text(said.Text),
	).With(m.Padding(12, 16), m.Gap(4))
	if fresh {
		comment.With(m.Appear(260))
	}
	return comment
}

// formView is where a new issue is written.
func formView() []m.Node {
	return []m.Node{
		heading("New issue"),
		card(
			small("Title"),
			ui.Field(titleField, "Title"),
			small("What is it about?"),
			ui.Field(bodyField, "What is it about?"),
			m.Text("").Named(formProblem).With(m.TextColor("#b02018"), m.TextSize(12)),
			ui.Line(ui.Button(createButton, "Open issue"), ui.QuietButton(cancelButton, "Cancel")),
		).With(m.Padding(20), m.Gap(8)),
	}
}
