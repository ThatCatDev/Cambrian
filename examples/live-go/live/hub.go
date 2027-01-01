package live

import (
	"encoding/json"
	"fmt"
	"net/http"
	"time"

	"livepage/markup"
)

// How often a window with nothing new to show is sent a line break, so
// that its browser knows the server is still there.
const stillHere = 15 * time.Second

// Hub serves one page to every window that opens it. It is an
// http.Handler for two addresses: the page, and where the page's events
// are posted.
//
// Everything that touches the page or its windows happens on one
// goroutine, in the order it was asked for. That is what lets components
// keep what they keep without locks.
type Hub struct {
	page     Component
	path     string
	events   string
	sessions map[string]*Session
	numbers  int
	ops      chan func()
}

// NewHub serves page at path, and takes its events at path + "/events".
func NewHub(path string, page Component) *Hub {
	hub := &Hub{
		page:     page,
		path:     path,
		events:   path + "/events",
		sessions: map[string]*Session{},
		ops:      make(chan func()),
	}
	go func() {
		for op := range hub.ops {
			op()
		}
	}()
	if runner, ok := page.(Runner); ok {
		go runner.Run(func(change func(Audience)) {
			hub.do(func() { change(hub) })
		})
	}
	return hub
}

// Register adds the hub's two addresses to mux.
func (h *Hub) Register(mux *http.ServeMux) {
	mux.HandleFunc(h.path, h.servePage)
	mux.HandleFunc(h.events, h.serveEvents)
}

// do runs op in its turn and waits for it.
func (h *Hub) do(op func()) {
	done := make(chan struct{})
	h.ops <- func() {
		defer close(done)
		op()
	}
	<-done
}

// Broadcast sends changes to every window. Components reach it as their
// Audience; it is only ever called in the hub's turn.
func (h *Hub) Broadcast(changes ...markup.Change) {
	for _, session := range h.sessions {
		session.Send(changes...)
	}
}

// Size is how many windows have the page open.
func (h *Hub) Size() int { return len(h.sessions) }

func (h *Hub) context(session *Session) *Context {
	return &Context{Session: session, Audience: h, hub: h}
}

// join takes in a new window and gives the page as it stands for it.
func (h *Hub) join() (session *Session, document string) {
	h.do(func() {
		h.numbers++
		session = newSession(h.numbers)
		h.sessions[session.id] = session
		ctx := h.context(session)
		if observer, ok := h.page.(SessionObserver); ok {
			observer.Joined(ctx)
		}
		events := h.events + "?session=" + session.id
		document = markup.Document(events, h.page.Render(ctx))
	})
	return
}

func (h *Hub) leave(session *Session) {
	h.do(func() {
		delete(h.sessions, session.id)
		if observer, ok := h.page.(SessionObserver); ok {
			observer.Left(h.context(session))
		}
	})
}

// servePage sends the document: all of it so far, then changes for as
// long as the browser stays.
func (h *Hub) servePage(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Content-Type", "text/vnd.browser.document")
	w.Header().Set("Cache-Control", "no-store")
	if r.Method == http.MethodHead {
		// Asked only what is here; nobody has opened the page yet.
		return
	}
	// With no length given the answer goes out in pieces as it is written.
	flusher, ok := w.(http.Flusher)
	if !ok {
		http.Error(w, "cannot send a page that goes on", http.StatusInternalServerError)
		return
	}
	session, document := h.join()
	defer h.leave(session)
	fmt.Fprint(w, document)
	flusher.Flush()
	for {
		select {
		case changes := <-session.out:
			fmt.Fprint(w, changes)
		case <-time.After(stillHere):
			fmt.Fprint(w, "\n")
		case <-session.behind:
			// Broken off, not ended: the browser takes a document that
			// stops without its end as a server that went, and asks again.
			panic(http.ErrAbortHandler)
		case <-r.Context().Done():
			return
		}
		flusher.Flush()
	}
}

// serveEvents takes what the browser posts and hands it to the page.
func (h *Hub) serveEvents(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "events are posted", http.StatusMethodNotAllowed)
		return
	}
	var event Event
	if json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&event) != nil {
		http.Error(w, "not an event", http.StatusBadRequest)
		return
	}
	id := r.URL.Query().Get("session")
	h.do(func() {
		session, open := h.sessions[id]
		handler, handles := h.page.(EventHandler)
		if open && handles {
			handler.Handle(h.context(session), event)
		}
	})
	w.WriteHeader(http.StatusNoContent)
}
