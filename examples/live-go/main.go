// A page its server keeps up to date, served from Go: the same page as
// examples/live.py, with nothing but the standard library.
//
//	cd examples/live-go && go run . [port]      # default 8000
//	cargo run -p shell -- localhost:8000/live/room.page
//
// Nothing runs in the page. It is a document that never ends: the server
// sends the page, keeps the connection, and from then on sends changes to
// the nodes it named (set, append, replace, remove). The document says
// where the browser is to post what happens on it (events), and what the
// server does about a press or a keystroke comes back as changes down the
// same connection.
//
// Most of it is shared by whoever has the page open, so two tabs show it
// best: a clock the server ticks, a count anyone can add to, and messages.
// Beside the shared count is one the server keeps for each window alone.
//
// Everything else under the address is a file from examples/dist, with the
// media types the browser chooses an engine by.
package main

import (
	"encoding/json"
	"fmt"
	"log"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"
)

const (
	keptMessages = 30
	link         = "text-color=#2f6fb5 hover:text-color=#3b82d0"
	button       = "role=button listens=click cursor=pointer padding=8,14 corner-radius=6 " +
		"background=#3b5fb0 hover:background=#4a70c4 active:background=#2f4d94 " +
		"text-color=#ffffff"
	quiet = "role=button listens=click cursor=pointer padding=8,14 corner-radius=6 " +
		"border-width=1 border-color=#c9c9c2 hover:background=#e9e9e4"
	card  = "background=#ffffff border-width=1 border-color=#dcdcd6 corner-radius=10 padding=20"
	field = "padding=8,10 border-width=1 border-color=#c9c9c2 corner-radius=6"
)

// quoted is text as a string of the markup.
func quoted(text string) string {
	return `"` + strings.NewReplacer(`\`, `\\`, `"`, `\"`, "\n", `\n`).Replace(text) + `"`
}

// A window that has the page open.
type session struct {
	// Changes waiting to be sent down its document.
	changes chan string
	// What it has counted for itself.
	own int
}

type message struct {
	number    int
	who, text string
}

// What everybody with the page open sees, and who they are.
type room struct {
	sync.Mutex
	sessions map[string]*session
	count    int
	messages []message
	next     int
}

func newRoom() *room {
	r := &room{sessions: map[string]*session{}}
	go func() {
		for range time.Tick(time.Second) {
			r.Lock()
			r.tellAll("set clock " + quoted(time.Now().Format("15:04:05")) + "\n")
			r.Unlock()
		}
	}()
	return r
}

func (r *room) number() int {
	r.next++
	return r.next
}

// tell queues changes for one window. One that has fallen too far behind
// is let go: its browser will ask for the page again.
func (r *room) tell(id string, changes string) {
	s := r.sessions[id]
	if s == nil {
		return
	}
	select {
	case s.changes <- changes:
	default:
		close(s.changes)
		delete(r.sessions, id)
	}
}

func (r *room) tellAll(changes string) {
	for id := range r.sessions {
		r.tell(id, changes)
	}
}

func (r *room) watching() string {
	if len(r.sessions) == 1 {
		return quoted("1 window has this page open.")
	}
	return quoted(fmt.Sprintf("%d windows have this page open.", len(r.sessions)))
}

func (m message) markup() string {
	return fmt.Sprintf("row name=m%d gap=8 { %s text-weight=700 %s }", m.number, quoted(m.who), quoted(m.text))
}

// join adds a window: its name, what it waits on, and the page so far.
func (r *room) join() (string, *session, string) {
	r.Lock()
	defer r.Unlock()
	id := strconv.Itoa(r.number())
	s := &session{changes: make(chan string, 256)}
	r.sessions[id] = s
	r.tellAll("set watching " + r.watching() + "\n")
	said := make([]string, len(r.messages))
	for i, m := range r.messages {
		said[i] = m.markup()
	}
	messages := strings.Join(said, "\n")
	if messages == "" {
		messages = `"Nothing has been said yet." name=nothing text-color=#6b7076`
	}
	page := fmt.Sprintf(`document 1
events /live/events?session=%s
column align-items=center background=#f5f5f2 text-color=#1f2328 min-height=100%% {
    column gap=18 padding=48,24 width=100%% max-width=680 {
        "← Back" link=/index.page %s
        "A page its server keeps up to date" role=heading text-size=34 text-weight=700
        "Nothing runs in this page. It is a document that has not ended: the
         server, which is written in Go, sends changes to it for as long as
         it is open, and the browser tells the server what you press and
         type. Open it in a second tab to see both change together."

        column gap=6 %s {
            row gap=8 {
                "The time at the server is"
                %s name=clock text-weight=700
            }
            %s name=watching text-color=#6b7076
        }

        column gap=12 %s {
            "A count everybody shares" text-weight=700
            row gap=12 align-items=center {
                %s name=count text-size=40 text-weight=700 min-width=60
                "Add one" name=add %s
                "Start again" name=reset %s
            }
        }

        column gap=12 %s {
            "A count of this window's own" text-weight=700
            "The server keeps one for each window that has the page open.
             Another tab has its own, starting from nothing." text-color=#6b7076
            row gap=12 align-items=center {
                "0" name=mine text-size=40 text-weight=700 min-width=60
                "Add one" name=add-mine %s
                "Start again" name=reset-mine %s
            }
        }

        column gap=12 %s {
            "Told as you type" text-weight=700
            row gap=12 align-items=center {
                input name=who listens=text-changed width=220 %s label="Your name"
                "Hello, whoever you are." name=hello
            }
        }

        column gap=12 %s {
            "Messages" text-weight=700
            column name=messages gap=6 {
                %s
            }
            row gap=8 align-items=center {
                input name=message grow=1 %s label="A message"
                "Send" name=send %s
            }
        }
    }
}
`, id, link, card, quoted(time.Now().Format("15:04:05")), r.watching(),
		card, quoted(strconv.Itoa(r.count)), button, quiet,
		card, button, quiet,
		card, field,
		card, messages, field, button)
	return id, s, page
}

func (r *room) leave(id string) {
	r.Lock()
	defer r.Unlock()
	if _, here := r.sessions[id]; here {
		delete(r.sessions, id)
		r.tellAll("set watching " + r.watching() + "\n")
	}
}

// What the browser posts when something is pressed or typed.
type event struct {
	Node   string            `json:"node"`
	Event  string            `json:"event"`
	Text   string            `json:"text"`
	Fields map[string]string `json:"fields"`
}

func (r *room) happened(id string, e event) {
	r.Lock()
	defer r.Unlock()
	mine := r.sessions[id]
	if mine == nil {
		return
	}
	switch e.Node {
	case "add":
		r.count++
		r.tellAll("set count " + quoted(strconv.Itoa(r.count)) + "\n")
	case "reset":
		r.count = 0
		r.tellAll("set count \"0\"\n")
	case "add-mine", "reset-mine":
		mine.own++
		if e.Node == "reset-mine" {
			mine.own = 0
		}
		// Said to this window and no other.
		r.tell(id, "set mine "+quoted(strconv.Itoa(mine.own))+"\n")
	case "who":
		name := strings.TrimSpace(e.Text)
		if name == "" {
			name = "whoever you are"
		}
		r.tell(id, "set hello "+quoted("Hello, "+name+".")+"\n")
	case "send":
		text := strings.TrimSpace(e.Fields["message"])
		if text == "" {
			return
		}
		who := strings.TrimSpace(e.Fields["who"])
		if who == "" {
			who = "Window " + id
		}
		if len(r.messages) == 0 {
			r.tellAll("remove nothing\n")
		}
		m := message{r.number(), who, text}
		r.messages = append(r.messages, m)
		r.tellAll("append messages { " + m.markup() + " }\n")
		if len(r.messages) > keptMessages {
			r.tellAll(fmt.Sprintf("remove m%d\n", r.messages[0].number))
			r.messages = r.messages[1:]
		}
		// Only the window that sent it has its field emptied.
		r.tell(id, "set message \"\"\n")
	}
}

// page serves the document: all of it so far, then changes for as long as
// the browser stays.
func (r *room) page(w http.ResponseWriter, req *http.Request) {
	w.Header().Set("Content-Type", "text/vnd.browser.document")
	w.Header().Set("Cache-Control", "no-store")
	if req.Method == http.MethodHead {
		// Asked only what is here; nobody has opened the page yet.
		return
	}
	// With no length given the answer goes out in pieces as it is written.
	// A server that is killed leaves it without the piece that says "the
	// end", which is how the browser knows to ask again.
	flusher, ok := w.(http.Flusher)
	if !ok {
		http.Error(w, "cannot send a page that goes on", http.StatusInternalServerError)
		return
	}
	id, s, page := r.join()
	defer r.leave(id)
	fmt.Fprint(w, page)
	flusher.Flush()
	for {
		select {
		case changes, open := <-s.changes:
			if !open {
				return
			}
			fmt.Fprint(w, changes)
		case <-time.After(15 * time.Second):
			// Nothing to say, but still here.
			fmt.Fprint(w, "\n")
		case <-req.Context().Done():
			return
		}
		flusher.Flush()
	}
}

func (r *room) events(w http.ResponseWriter, req *http.Request) {
	if req.Method != http.MethodPost {
		http.Error(w, "events are posted", http.StatusMethodNotAllowed)
		return
	}
	var e event
	if json.NewDecoder(http.MaxBytesReader(w, req.Body, 1<<20)).Decode(&e) == nil {
		r.happened(req.URL.Query().Get("session"), e)
	}
	w.WriteHeader(http.StatusNoContent)
}

// files serves examples/dist with the media types the browser goes by.
func files(directory string) http.Handler {
	served := http.FileServer(http.Dir(directory))
	return http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		switch filepath.Ext(req.URL.Path) {
		case ".page":
			w.Header().Set("Content-Type", "text/vnd.browser.document")
		case ".pagec":
			w.Header().Set("Content-Type", "application/vnd.browser.document-stream")
		case ".wasm":
			w.Header().Set("Content-Type", "application/wasm")
		}
		served.ServeHTTP(w, req)
	})
}

func main() {
	port := "8000"
	if len(os.Args) > 1 {
		port = os.Args[1]
	}
	r := newRoom()
	mux := http.NewServeMux()
	mux.HandleFunc("/live/room.page", r.page)
	mux.HandleFunc("/live/events", r.events)
	mux.Handle("/", files(filepath.Join("..", "dist")))
	fmt.Printf("http://localhost:%s/live/room.page\n", port)
	log.Fatal(http.ListenAndServe("127.0.0.1:"+port, mux))
}
