package tracker

import (
	"fmt"
	"time"
)

// Status is how far along an issue is.
type Status string

const (
	Open       Status = "open"
	InProgress Status = "in-progress"
	Done       Status = "done"
)

// Statuses is every status, in the order an issue passes through them.
var Statuses = []Status{Open, InProgress, Done}

// Label is the status as a person reads it.
func (s Status) Label() string {
	switch s {
	case InProgress:
		return "In progress"
	case Done:
		return "Done"
	}
	return "Open"
}

// Comment is something said about an issue.
type Comment struct {
	Author, Day, Text string
}

// Issue is one thing to be done.
type Issue struct {
	ID       int
	Title    string
	Body     string
	Author   string
	Day      string
	Status   Status
	Comments []Comment
}

// Summary is the line under an issue's title in the list.
func (i *Issue) Summary() string {
	said := "no comments"
	switch n := len(i.Comments); {
	case n == 1:
		said = "1 comment"
	case n > 1:
		said = fmt.Sprintf("%d comments", n)
	}
	return fmt.Sprintf("#%d · opened %s by %s · %s", i.ID, i.Day, i.Author, said)
}

// Store is every issue there is. It lives in the server's memory and
// nowhere else: the pages that show it hold none of it.
type Store struct {
	issues []*Issue
	// Today says what day it is, so that a test can.
	Today func() string
	// Slow is how long it takes to answer, as a database would: what the
	// page shows a loader for. Nothing, unless it is set.
	Slow time.Duration
}

// Fetch stands in for asking a database: it takes as long as the store
// is slow, and touches nothing. Whoever calls it reads the store
// afterwards, in the page's turn.
func (s *Store) Fetch() { time.Sleep(s.Slow) }

// Seeded is a store with a few issues in it, to have something to look at.
func Seeded() *Store {
	store := &Store{Today: func() string { return time.Now().Format("2 Jan") }}
	seed := []Issue{
		{Title: "Search box loses focus after each key", Author: "Dalia", Day: "21 Dec", Status: Open,
			Body:     "Typing in the search box moves the keyboard away after every letter, so a word takes as many presses as it has letters.",
			Comments: []Comment{{"Emre", "22 Dec", "A fix is on its way."}}},
		{Title: "Export the board as CSV", Author: "Ada", Day: "14 Dec", Status: Open,
			Body: "People keep copying the list into a spreadsheet by hand. A file they can open there would save them the trouble."},
		{Title: "Dark theme for the side bar", Author: "Ada", Day: "8 Dec", Status: InProgress,
			Body:     "The side bar stays pale when everything else follows the system into dark.",
			Comments: []Comment{{"Dalia", "9 Dec", "Could we do the simple version first?"}, {"Ada", "10 Dec", "Yes: the colours only, no new setting."}}},
		{Title: "Dates show in the server's time zone", Author: "Emre", Day: "2 Dec", Status: InProgress,
			Body: "An issue opened late in the evening is dated the next day for anyone west of the server."},
		{Title: "Welcome page for a new board", Author: "Noor", Day: "28 Nov", Status: Done,
			Body:     "An empty board should say what to do first.",
			Comments: []Comment{{"Noor", "30 Nov", "Shipped."}}},
	}
	for index := range seed {
		issue := seed[index]
		issue.ID = index + 1
		store.issues = append(store.issues, &issue)
	}
	return store
}

// Add opens a new issue.
func (s *Store) Add(title, body, author string) *Issue {
	issue := &Issue{ID: len(s.issues) + 1, Title: title, Body: body, Author: author, Day: s.Today(), Status: Open}
	s.issues = append(s.issues, issue)
	return issue
}

// Find is the issue with that number, or nil.
func (s *Store) Find(id int) *Issue {
	if id < 1 || id > len(s.issues) {
		return nil
	}
	return s.issues[id-1]
}

// In is the issues a filter lets through, newest first.
func (s *Store) In(filter Filter) []*Issue {
	var found []*Issue
	for index := len(s.issues) - 1; index >= 0; index-- {
		if filter.Lets(s.issues[index]) {
			found = append(found, s.issues[index])
		}
	}
	return found
}

// Filter is which issues a window's list shows: those of one status, or
// with "" all of them.
type Filter Status

// All lets every issue through.
const All Filter = ""

// Filters is every filter, in the order the side bar lists them.
var Filters = []Filter{All, Filter(Open), Filter(InProgress), Filter(Done)}

func (f Filter) Lets(issue *Issue) bool { return f == All || Status(f) == issue.Status }

func (f Filter) Label() string {
	if f == All {
		return "All issues"
	}
	return Status(f).Label()
}

// slug is the filter as part of a node's name.
func (f Filter) slug() string {
	if f == All {
		return "all"
	}
	return string(f)
}
