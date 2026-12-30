package tracker

import (
	"fmt"
	"strconv"

	"livepage/live"
	m "livepage/markup"
	"livepage/ui"
)

const (
	watchingNode = "watching"
	activityList = "activity"
	nothingDone  = "nothing-done"
	// How many things lately done stay on the page.
	keepLately = 6
)

func filterNode(filter Filter) string { return "filter-" + filter.slug() }
func countNode(filter Filter) string  { return "count-" + filter.slug() }

func filterGround(isChosen bool) m.Color {
	if isChosen {
		return chosen
	}
	return clear
}

func watching(windows int) string {
	if windows == 1 {
		return "1 window open"
	}
	return fmt.Sprintf("%d windows open", windows)
}

// activity is one thing somebody did, as the side bar says it.
type activity struct {
	number      int
	what, about string
}

// node is the thing done as the side bar shows it. One just done fades in.
func (a activity) node(fresh bool) m.Node {
	done := m.Column(
		m.Text(a.what).With(m.TextSize(12), m.TextWeight(600)),
		small(a.about),
	).Named(fmt.Sprintf("did-%d", a.number)).With(m.Gap(1))
	if fresh {
		done.With(m.Appear(300))
	}
	return done
}

// sideBar is the filters with their counts, who is speaking, and what
// has lately been done.
func (t *Tracker) sideBar(ctx *live.Context, w *window) m.Node {
	bar := m.Column(
		m.Text("Tracker").With(m.Role("heading"), m.TextSize(18), m.TextWeight(700), m.Padding(10, 12)),
	).With(m.Gap(4), m.Width(m.Px(232)), m.Shrink(0), m.Padding(16), m.Background(side))
	for _, filter := range Filters {
		bar.Add(m.Row(
			m.Text(filter.Label()).With(m.Grow(1)),
			small(strconv.Itoa(len(t.store.In(filter)))).Named(countNode(filter)),
		).Named(filterNode(filter)).With(
			m.Role("button"), m.Listens(m.Click), m.Pointer(), m.AlignItems(m.Center),
			m.Padding(8, 12), m.CornerRadius(6),
			m.Background(filterGround(filter == w.filter)), m.Hover(m.Background(chosen)), m.Transition(140),
		))
	}
	lately := m.Column().Named(activityList).With(m.Gap(10), m.Padding(0, 12))
	if len(t.lately) == 0 {
		lately.Add(small("Nothing yet. Open this page in a second window and change something.").Named(nothingDone))
	}
	for _, done := range t.lately {
		lately.Add(done.node(false))
	}
	return bar.Add(
		m.Column(
			small("Your name"),
			ui.Field(nameField, "Your name").With(m.Background(surface)),
		).With(m.Gap(4), m.Padding(16, 12, 8, 12)),
		m.Text("Lately").With(m.TextSize(12), m.TextWeight(700), m.Padding(8, 12, 4, 12)),
		lately,
		m.Column().With(m.Grow(1)),
		small(watching(ctx.Audience.Size())).Named(watchingNode).With(m.Padding(4, 12)),
		m.Text("← All examples").With(m.Link("/index.page"), m.TextSize(12), m.TextColor("#2f6fb5"), m.Padding(4, 12)),
	)
}

// did puts something at the end of what has lately been done, on every
// window, and lets the oldest go.
func (t *Tracker) did(what, about string) {
	t.acts++
	done := activity{t.acts, what, about}
	var changes []m.Change
	if len(t.lately) == 0 {
		changes = append(changes, m.Remove(nothingDone))
	}
	t.lately = append(t.lately, done)
	changes = append(changes, m.Append(activityList, done.node(true)))
	if len(t.lately) > keepLately {
		changes = append(changes, m.Remove(fmt.Sprintf("did-%d", t.lately[0].number)))
		t.lately = t.lately[1:]
	}
	for _, w := range t.windows {
		w.session.Send(changes...)
	}
}
