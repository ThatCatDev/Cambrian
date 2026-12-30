package main

import (
	"net/http/httptest"
	"testing"
)

func TestEveryWindowOfTheTrackerIsToldWhatItShows(t *testing.T) {
	site := httptest.NewServer(server(t.TempDir()))
	t.Cleanup(site.Close)
	const tracker = "/live/tracker.page"

	// Both open on the list of every issue, with the counts as they stand.
	ada := openAt(t, site.URL, tracker)
	ada.until(`"5" name=count-all`)
	emre := openAt(t, site.URL, tracker)
	emre.until(`"2" name=count-open`)
	ada.until(`set watching "2 windows open"`)

	// Ada looks only at what is open. That is her window's affair alone.
	ada.post(`{"node":"filter-open","event":"click","fields":{}}`)
	ada.until("replace main {")
	if emre.hears("replace main") {
		t.Error("one window's filter changed another's page")
	}

	// Emre opens an issue. Every count changes, both lists are given it,
	// and he is taken to it.
	emre.post(`{"node":"create","event":"click","fields":{"who":"Emre","new-title":"","new-body":""}}`)
	emre.until(`set new-problem "An issue needs a title."`)
	emre.post(`{"node":"create","event":"click","fields":{"who":"Emre","new-title":" Tabs jump when one closes ","new-body":"They should stay put."}}`)
	ada.until("replace list {")
	ada.until(`"Tabs jump when one closes"`)
	ada.until(`set count-all "6"`)
	ada.until(`set count-open "3"`)
	ada.until(`"Emre opened #6"`)
	emre.until("replace main {")
	emre.until(`"They should stay put."`)

	// He moves it on. It leaves Ada's list of what is open; his own page
	// says where it now stands.
	emre.post(`{"node":"to-in-progress","event":"click","fields":{"who":"Emre"}}`)
	emre.until(`set status "In progress"`)
	ada.until("remove row-6")
	ada.until(`set count-open "2"`)
	ada.until(`set count-in-progress "3"`)

	// Ada opens the same issue and says something. He sees it arrive; only
	// her field is emptied.
	ada.post(`{"node":"filter-all","event":"click","fields":{}}`)
	ada.post(`{"node":"row-6","event":"click","fields":{}}`)
	ada.until(`"Tabs jump when one closes" role=heading`)
	ada.post(`{"node":"comment","event":"click","fields":{"who":"Ada","comment-text":"On it."}}`)
	emre.until("remove no-comments")
	emre.until("append comments {")
	emre.until(`"On it."`)
	ada.until(`set comment-text ""`)
	if emre.hears("set comment-text") {
		t.Error("a window that did not comment had its field emptied")
	}

	// A window on the list is told of the comment by the row's summary,
	// and one that opens the page later finds everything as it stands.
	emre.post(`{"node":"back","event":"click","fields":{}}`)
	emre.until("replace main {")
	ada.post(`{"node":"comment","event":"click","fields":{"comment-text":"Fixed."}}`)
	emre.until(`set summary-6 "#6 · opened`)
	late := openAt(t, site.URL, tracker)
	late.until(`"6" name=count-all`)
	late.until(`"Tabs jump when one closes"`)
}
