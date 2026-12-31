// The smallest live page: a number everybody who has the page open shares.
//
//	cd examples/live-go && go run ./hello      # then open localhost:8001/hello.page
package main

import (
	"log"
	"net/http"
	"strconv"

	"livepage/live"
	"livepage/markup"
)

// hello is the page: what it shows, and what it does about a press.
type hello struct{ count int }

// Render says what the page looks like for a window that has just opened it.
func (h *hello) Render(*live.Context) markup.Node {
	return markup.Column(
		markup.Text(strconv.Itoa(h.count)).Named("count").With(markup.TextSize(40)),
		markup.Text("Add one").Named("add").With(
			markup.Role("button"), markup.Listens("click"),
			markup.Padding(10, 16), markup.CornerRadius(8),
			markup.Background("#2f6fb5"), markup.TextColor("#ffffff"),
		),
	).With(markup.Gap(12), markup.Padding(24))
}

// Handle is called when something on the page is pressed or typed in.
func (h *hello) Handle(ctx *live.Context, event live.Event) bool {
	if event.Node != "add" {
		return false
	}
	h.count++
	ctx.Audience.Broadcast(markup.SetText("count", strconv.Itoa(h.count)))
	return true
}

func main() {
	mux := http.NewServeMux()
	live.NewHub("/hello.page", &hello{}).Register(mux)
	log.Fatal(http.ListenAndServe("localhost:8001", mux))
}
