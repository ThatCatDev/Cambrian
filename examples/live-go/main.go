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
package main

import (
	"fmt"
	"log"
	"net/http"
	"os"
	"path/filepath"

	"livepage/live"
	"livepage/room"
	"livepage/tracker"
)

// server is everything this program answers: the live page, and the files
// of the other examples.
func server(files string) http.Handler {
	mux := http.NewServeMux()
	live.NewHub("/live/room.page", room.New()).Register(mux)
	live.NewHub("/live/tracker.page", tracker.New(tracker.Seeded())).Register(mux)
	mux.Handle("/", typed(http.FileServer(http.Dir(files))))
	return mux
}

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
