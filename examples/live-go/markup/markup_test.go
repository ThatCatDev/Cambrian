package markup

import "testing"

func TestNodesAreWrittenAsMarkup(t *testing.T) {
	page := Document("/events?session=7",
		Column(
			Text(`He said "hi"`).Named("said").With(TextSize(40), TextWeight(700)),
			Input("").Named("who").With(Label("Your name"), Listens(TextChanged), Width(Px(220))),
			Row().Named("log").With(Padding(8, 14), Hover(Background("#eee"))),
		).With(Gap(12), Width(Percent(100))),
	)
	want := `document 1
events /events?session=7
column gap=12 width=100% {
    "He said \"hi\"" name=said text-size=40 text-weight=700
    input name=who label="Your name" listens=text-changed width=220
    row name=log padding=8,14 hover:background=#eee {
    }
}
`
	if page != want {
		t.Errorf("got:\n%s\nwant:\n%s", page, want)
	}
}

func TestChangesAreWrittenAsMarkup(t *testing.T) {
	for _, c := range []struct {
		change Change
		want   string
	}{
		{SetText("count", "1"), "set count \"1\"\n"},
		{SetText("note", "two\nlines", TextColor("#f00")), "set note \"two\\nlines\" text-color=#f00\n"},
		{Set("bar", Padding(8)), "set bar padding=8\n"},
		{Append("log", Text("x")), "append log {\n    \"x\"\n}\n"},
		{Replace("log"), "replace log {\n}\n"},
		{Remove("add"), "remove add\n"},
	} {
		if got := c.change.String(); got != c.want {
			t.Errorf("got %q, want %q", got, c.want)
		}
	}
}

func TestAStyleIsNotChangedByAddingToIt(t *testing.T) {
	base := Style{Gap(1)}
	more := base.And(Gap(2))
	if len(base) != 1 || len(more) != 2 {
		t.Errorf("base %v, more %v", base, more)
	}
}
