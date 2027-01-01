package main

import (
	"bufio"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// A window on the page: its document as it arrives, line by line.
type window struct {
	t      *testing.T
	lines  chan string
	events string
}

func open(t *testing.T, base string) *window {
	t.Helper()
	return openAt(t, base, "/live/room.page")
}

// openAt opens one of the server's live pages.
func openAt(t *testing.T, base, page string) *window {
	t.Helper()
	response, err := http.Get(base + page)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { response.Body.Close() })
	w := &window{t: t, lines: make(chan string, 1024)}
	go func() {
		scanner := bufio.NewScanner(response.Body)
		for scanner.Scan() {
			w.lines <- scanner.Text()
		}
	}()
	w.events = base + strings.TrimPrefix(w.until("events "), "events ")
	return w
}

// until reads on to the first line that begins with prefix. The clock's
// lines are passed over like any other.
func (w *window) until(prefix string) string {
	w.t.Helper()
	deadline := time.After(5 * time.Second)
	for {
		select {
		case line := <-w.lines:
			if strings.HasPrefix(strings.TrimSpace(line), prefix) {
				return strings.TrimSpace(line)
			}
		case <-deadline:
			w.t.Fatalf("no line beginning %q arrived", prefix)
		}
	}
}

// hears reports whether a line beginning with prefix arrives soon.
func (w *window) hears(prefix string) bool {
	deadline := time.After(300 * time.Millisecond)
	for {
		select {
		case line := <-w.lines:
			if strings.HasPrefix(line, prefix) {
				return true
			}
		case <-deadline:
			return false
		}
	}
}

func (w *window) post(event string) {
	w.t.Helper()
	response, err := http.Post(w.events, "application/json", strings.NewReader(event))
	if err != nil || response.StatusCode != http.StatusNoContent {
		w.t.Fatalf("posting %s: %v %v", event, response, err)
	}
	response.Body.Close()
}

func TestTwoWindowsShareSomeOfThePageAndNotTheRest(t *testing.T) {
	site := httptest.NewServer(server(t.TempDir()))
	// Registered first, so it runs last: the windows are closed before the
	// server waits for them to be.
	t.Cleanup(site.Close)

	first := open(t, site.URL)
	first.until(`"1 window has this page open."`)
	second := open(t, site.URL)
	// Each has a session of its own, and the first is told of the second.
	if first.events == second.events {
		t.Fatal("two windows were given one session")
	}
	first.until(`set watching "2 windows have this page open."`)

	// The shared count goes to both.
	first.post(`{"node":"shared-add","event":"click","fields":{}}`)
	first.until(`set shared-value "1"`)
	second.until(`set shared-value "1"`)

	// A window's own count goes to it alone.
	first.post(`{"node":"own-add","event":"click","fields":{}}`)
	first.post(`{"node":"own-add","event":"click","fields":{}}`)
	first.until(`set own-value "2"`)
	if second.hears("set own-value") {
		t.Error("one window's own count was told to another")
	}

	// So does its greeting.
	second.post(`{"node":"who","event":"text-changed","text":" Ada "}`)
	second.until(`set hello "Hello, Ada."`)

	// A message is everybody's; only the sender's field is emptied. Its
	// name comes from the field it was sent along with.
	second.post(`{"node":"send","event":"click","fields":{"who":"Ada","message":"hi \"there\""}}`)
	first.until("remove nothing-said")
	first.until("append messages {")
	first.until(`"Ada" text-weight=700`)
	first.until(`"hi \"there\""`)
	second.until(`set message ""`)
	if first.hears("set message") {
		t.Error("a window that did not send had its field emptied")
	}

	// One that opens the page later finds it as it now stands.
	third := open(t, site.URL)
	third.until(`"1" name=shared-value`)
	third.until(`"0" name=own-value`)
	third.until(`"hi \"there\""`)

	// Asking only what is there opens no session.
	head, err := http.Head(site.URL + "/live/room.page")
	if err != nil || head.Header.Get("Content-Type") != "text/vnd.browser.document" {
		t.Fatalf("head: %v %v", head, err)
	}
}

// A browser that is not Cambrian, going to a document, is given a web page
// that shows it; Cambrian, and that page's own script, get the document.
func TestOtherBrowsersAreGivenAPage(t *testing.T) {
	files := t.TempDir()
	if err := os.WriteFile(filepath.Join(files, "a.page"), []byte("document 1\n\"Hello\"\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	site := httptest.NewServer(server(files))
	defer site.Close()

	typeFor := func(headers map[string]string) string {
		request, _ := http.NewRequest(http.MethodGet, site.URL+"/a.page", nil)
		for name, value := range headers {
			request.Header.Set(name, value)
		}
		response, err := http.DefaultClient.Do(request)
		if err != nil {
			t.Fatal(err)
		}
		defer response.Body.Close()
		return response.Header.Get("Content-Type")
	}

	const document = "text/vnd.browser.document"
	if got := typeFor(nil); got != document {
		t.Errorf("Cambrian's own request got %q", got)
	}
	going := map[string]string{"Sec-Fetch-Dest": "document", "User-Agent": "Mozilla/5.0 Chrome/158.0.0.0 Safari/537.36"}
	if got := typeFor(going); !strings.HasPrefix(got, "text/html") {
		t.Errorf("another browser going to the page got %q", got)
	}
	going["User-Agent"] = "Mozilla/5.0 Chrome/158.0.0.0 Cambrian/0.1 Safari/537.36"
	if got := typeFor(going); got != document {
		t.Errorf("Cambrian's web engine got %q", got)
	}
	if got := typeFor(map[string]string{"Sec-Fetch-Dest": "empty"}); got != document {
		t.Errorf("the page's script got %q", got)
	}
}
