package main

import (
	"bytes"
	"compress/gzip"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestFilesAreSentSmallerToWhoeverCanReadThat(t *testing.T) {
	files := t.TempDir()
	app := bytes.Repeat([]byte("\x00asm and a great deal more of the same. "), 400)
	os.WriteFile(filepath.Join(files, "app.wasm"), app, 0o644)
	os.WriteFile(filepath.Join(files, "photo.png"), app, 0o644)
	site := httptest.NewServer(server(files))
	t.Cleanup(site.Close)

	// Asked by hand, so that what came down the wire is what is read.
	ask := func(name string, headers ...string) (*http.Response, []byte) {
		request, _ := http.NewRequest(http.MethodGet, site.URL+name, nil)
		for at := 0; at < len(headers); at += 2 {
			request.Header.Set(headers[at], headers[at+1])
		}
		transport := &http.Transport{DisableCompression: true}
		answer, err := transport.RoundTrip(request)
		if err != nil {
			t.Fatal(err)
		}
		defer answer.Body.Close()
		body, _ := io.ReadAll(answer.Body)
		return answer, body
	}

	answer, body := ask("/app.wasm", "Accept-Encoding", "gzip, br")
	if answer.Header.Get("Content-Encoding") != "gzip" || answer.Header.Get("Content-Type") != "application/wasm" {
		t.Fatalf("an app was answered with %v", answer.Header)
	}
	if len(body) >= len(app)/4 {
		t.Errorf("%d bytes were sent for an app of %d", len(body), len(app))
	}
	reader, _ := gzip.NewReader(bytes.NewReader(body))
	if whole, _ := io.ReadAll(reader); !bytes.Equal(whole, app) {
		t.Error("what was sent is not the app")
	}

	os.WriteFile(filepath.Join(files, "page.js"), app, 0o644)
	if script, _ := ask("/page.js", "Accept-Encoding", "gzip"); !strings.HasPrefix(script.Header.Get("Content-Type"), "text/javascript") {
		t.Errorf("a script sent compressed was called %q", script.Header.Get("Content-Type"))
	}

	// A browser whose copy is still good is told so, and sent nothing.
	again, _ := ask("/app.wasm", "Accept-Encoding", "gzip", "If-Modified-Since", answer.Header.Get("Last-Modified"))
	if again.StatusCode != http.StatusNotModified {
		t.Errorf("a browser with a good copy was answered %d", again.StatusCode)
	}

	// Whoever cannot read it, asks for a part, or asks for what would not
	// get smaller, is sent the file as it is.
	for _, plain := range [][]string{{"/app.wasm"}, {"/app.wasm", "Accept-Encoding", "gzip", "Range", "bytes=0-9"}, {"/photo.png", "Accept-Encoding", "gzip"}} {
		answer, _ := ask(plain[0], plain[1:]...)
		if answer.Header.Get("Content-Encoding") != "" {
			t.Errorf("%v was sent compressed", plain)
		}
	}

	// A file that changes is compressed again. It repeats itself enough to
	// get smaller with any version of Go: one that does not is sent as it is.
	changed := bytes.Repeat([]byte("another app, and a shorter one. "), 100)
	os.WriteFile(filepath.Join(files, "app.wasm"), changed, 0o644)
	_, body = ask("/app.wasm", "Accept-Encoding", "gzip")
	reader, err := gzip.NewReader(bytes.NewReader(body))
	if err != nil {
		t.Fatalf("a changed file was not sent compressed: %v", err)
	}
	if whole, _ := io.ReadAll(reader); !bytes.Equal(whole, changed) {
		t.Errorf("a changed file was sent as it had been: %q", whole)
	}
}
