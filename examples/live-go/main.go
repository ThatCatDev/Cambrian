// A page its server keeps up to date, served from Go with nothing but the
// standard library: the same page as examples/live.py.
//
//	cd examples/live-go && go run . [port]      # default 8000
//	cargo run -p shell -- localhost:8000/live/room.page
//
// LISTEN=:8000 serves other computers too, and FILES names the folder of
// built examples if it is not ../dist.
//
// Nothing runs in the page. It is a document that never ends: the server
// sends the page, keeps the connection, and from then on sends changes to
// the nodes it named. The document says where the browser is to post what
// happens on it, and what the server does about a press or a keystroke
// comes back as changes down the same connection.
//
// How it is laid out:
//
//	markup/  builds the browser's markup from values: nodes, styles, changes
//	live/    serves any page made of components: sessions, events, the stream
//	ui/      the look: card, button, field, each written once
//	room/    this page: one component a file, put together in room.go
//	tracker/ a larger page at /live/tracker.page: an issue tracker whose
//	         every window is kept right by the server
//
// Everything else under the address is a file from examples/dist, with the
// media types the browser chooses an engine by.
//
// A browser that is not Cambrian is given a web page that shows the
// document: see forOtherBrowsers.
package main

import (
	"fmt"
	"log"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"

	"livepage/live"
	"livepage/room"
	"livepage/tracker"
)

// slowStore is how long the tracker's store takes to answer. Nothing here
// is slow, so it is made to be: long enough to see the loader the tracker
// shows while it waits, as a page over a real database would.
var slowStore = 600 * time.Millisecond

// server is everything this program answers: the live page, and the files
// of the other examples.
func server(files string) http.Handler {
	mux := http.NewServeMux()
	live.NewHub("/live/room.page", room.New()).Register(mux)
	issues := tracker.Seeded()
	issues.Slow = slowStore
	live.NewHub("/live/tracker.page", tracker.New(issues)).Register(mux)
	mux.Handle("/", typed(compressed(files, http.FileServer(http.Dir(files)))))
	return forOtherBrowsers(mux)
}

// forOtherBrowsers answers a browser that is not Cambrian, on its way to a
// document or an app, with a web page that shows the document itself: the
// page's script (/_cambrian/cambrian.js, built by web/build.sh) asks for
// the same address again and makes HTML of what comes.
//
// Which browser is asking is told from two headers. A browser going to a
// page says so (Sec-Fetch-Dest: document); what Cambrian itself asks with
// does not, and its web engine names Cambrian in its User-Agent. So does
// the page's script, whose request is not a browser going anywhere.
func forOtherBrowsers(pages http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/" {
			http.Redirect(w, r, "/index.page", http.StatusFound)
			return
		}
		w.Header().Add("Vary", "Sec-Fetch-Dest, User-Agent")
		kind := filepath.Ext(r.URL.Path)
		ours := kind == ".page" || kind == ".pagec" || kind == ".wasm"
		going := r.Method == http.MethodGet && r.Header.Get("Sec-Fetch-Dest") == "document"
		if !ours || !going || strings.Contains(r.UserAgent(), "Cambrian") {
			pages.ServeHTTP(w, r)
			return
		}
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.Header().Set("Cache-Control", "no-store")
		fmt.Fprint(w, otherBrowsersPage)
	})
}

// otherBrowsersPage is the same for every address: the script reads the
// address it was opened at.
const otherBrowsersPage = `<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Cambrian</title>
<link rel="stylesheet" href="/_cambrian/cambrian.css">
<div class="cambrian-page" id="page"></div>
<noscript>This page is made for the Cambrian browser. Here it needs JavaScript.</noscript>
<script type="module">
import { show } from "/_cambrian/cambrian.js";
document.title = location.pathname.split("/").pop() + " · shown without Cambrian";
show(location.href, document.getElementById("page"));
</script>
`

// typed gives the examples' files the media types the browser goes by.
func typed(files http.Handler) http.Handler {
	types := map[string]string{
		".page":  "text/vnd.browser.document",
		".pagec": "application/vnd.browser.document-stream",
		".wasm":  "application/wasm",
	}
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if mediaType, known := types[filepath.Ext(r.URL.Path)]; known {
			w.Header().Set("Content-Type", mediaType)
		}
		files.ServeHTTP(w, r)
	})
}

func main() {
	port := "8000"
	if len(os.Args) > 1 {
		port = os.Args[1]
	}
	// On this computer only, unless LISTEN says otherwise (`LISTEN=:8000`
	// to serve other computers, as the hosted examples do). FILES names
	// the folder of built examples.
	listen := "127.0.0.1:" + port
	if given := os.Getenv("LISTEN"); given != "" {
		listen = given
	}
	files := filepath.Join("..", "dist")
	if given := os.Getenv("FILES"); given != "" {
		files = given
	}
	fmt.Printf("http://localhost:%s/live/room.page\nhttp://localhost:%s/live/tracker.page\n", port, port)
	log.Fatal(http.ListenAndServe(listen, server(files)))
}
