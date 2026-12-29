package live

import (
	"crypto/rand"
	"encoding/hex"
	"sync"

	"livepage/markup"
)

// How many changes may wait for a window that is slow to take them.
const waiting = 256

// Session is one window that has the page open.
type Session struct {
	id     string
	number int
	// Changes on their way to the window.
	out chan string
	// Closed when the window has fallen too far behind to be kept.
	behind chan struct{}
	once   sync.Once
}

func newSession(number int) *Session {
	id := make([]byte, 16)
	// Reading random bytes does not fail on any system Go runs on.
	_, _ = rand.Read(id)
	return &Session{
		id:     hex.EncodeToString(id),
		number: number,
		out:    make(chan string, waiting),
		behind: make(chan struct{}),
	}
}

// ID tells the session from every other. It is hard to guess, since
// whoever knows it can post events as that window.
func (s *Session) ID() string { return s.id }

// Number counts the windows in the order they came: something to call
// one that has given no name.
func (s *Session) Number() int { return s.number }

// Send changes this window's page and no other's. It never waits: a
// window that is not keeping up is let go, and its browser asks for the
// page afresh.
func (s *Session) Send(changes ...markup.Change) {
	for _, change := range changes {
		select {
		case <-s.behind:
			return
		case s.out <- change.String():
		default:
			s.once.Do(func() { close(s.behind) })
			return
		}
	}
}
