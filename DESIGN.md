---
name: Cambrian
description: One quiet bar in the system's light or dark, tinted by the page under it.
colors:
  night-bar: "#15171b"
  night-pill: "#282a2d"
  night-sheet: "#212326"
  night-hover: "#2b2d31"
  night-line: "#292b2f"
  night-edge: "#383b3f"
  night-text: "#f2f5fb"
  night-dim: "#9ea1a6"
  night-off: "#575a5e"
  night-accent: "#7aa7ff"
  night-on-accent: "#10141a"
  night-good: "#7fe3cf"
  night-warning: "#f0b45a"
  night-danger: "#ff968c"
  white-bar: "#f2f2f2"
  white-pill: "#fdfdfd"
  white-sheet: "#fafafa"
  white-hover: "#dbdcdc"
  white-line: "#dededf"
  white-edge: "#cececf"
  white-text: "#10141a"
  white-dim: "#66686c"
  white-off: "#aeafb1"
  white-accent: "#1d4fd8"
  white-on-accent: "#ffffff"
  white-good: "#0b6b5f"
  white-warning: "#8a5a00"
  white-danger: "#b02018"
typography:
  title:
    fontFamily: "system-ui"
    fontSize: "20px"
    fontWeight: 600
  body:
    fontFamily: "system-ui"
    fontSize: "14px"
    fontWeight: 400
  small:
    fontFamily: "system-ui"
    fontSize: "12px"
    fontWeight: 400
  mono:
    fontFamily: "Menlo, monospace"
    fontSize: "12px"
    fontWeight: 400
rounded:
  mark: "4px"
  control: "8px"
  panel: "12px"
spacing:
  tight: "4px"
  base: "8px"
  panel: "12px"
  wide: "16px"
  apart: "24px"
  far: "32px"
components:
  bar:
    backgroundColor: "{colors.night-bar}"
    textColor: "{colors.night-text}"
    height: "40px"
  icon-button:
    textColor: "{colors.night-text}"
    rounded: "{rounded.control}"
    size: "32px"
  icon-button-hover:
    backgroundColor: "{colors.night-pill}"
  field:
    backgroundColor: "{colors.night-pill}"
    textColor: "{colors.night-text}"
    rounded: "{rounded.control}"
    height: "32px"
    padding: "0 12px"
  tab:
    textColor: "{colors.night-dim}"
    rounded: "{rounded.control}"
    height: "32px"
    padding: "0 8px"
  button-main:
    backgroundColor: "{colors.night-accent}"
    textColor: "{colors.night-on-accent}"
    rounded: "{rounded.control}"
    height: "32px"
    padding: "0 12px"
  button-plain:
    backgroundColor: "{colors.night-pill}"
    textColor: "{colors.night-text}"
    rounded: "{rounded.control}"
    height: "32px"
    padding: "0 12px"
  panel:
    backgroundColor: "{colors.night-sheet}"
    textColor: "{colors.night-text}"
    rounded: "{rounded.panel}"
  menu-row:
    textColor: "{colors.night-text}"
    rounded: "{rounded.control}"
    height: "32px"
    padding: "0 12px"
  notice:
    backgroundColor: "{colors.night-sheet}"
    textColor: "{colors.night-text}"
    padding: "8px 12px"
---

# Design System: Cambrian

The source of truth is the `design` crate (`crates/design`). This file describes it; where the two differ, the crate is right and this file is out of date. `cargo run -p gallery` opens a window that shows every colour, size, icon and part, in every state, over any page colour.

## The gallery comes first

The gallery (`cargo run -p gallery`) is what the browser's interface is. A change to how anything looks or is laid out is made in the `design` crate and shown in a gallery story first, looked at there, and only then used by the browser. The browser does not draw by hand anything the gallery does not show: the address is `Field::round()`, a tab on the bar is `Tab::even()`, and the widths they keep are `Field::ADDRESS_NARROWEST`, `Field::ADDRESS_WIDEST` and `Tab::WIDEST`.

## Overview

The direction is **Monoline, tinted by the page**. The browser has one row above the page, forty points tall: back, forward and home, the tabs, and the menu. The active tab is the address field, so there is no separate tab strip and toolbar. The row takes a shade of the page under it, so the bar and the page read as one thing and nearly all of the window is the page.

At rest the field is the tab: the site's picture, the page's title, and the site after it, which is never hidden. Under the pointer, or while typing, it is the address, and its star and reload buttons show; they keep their places while hidden, so nothing moves. A new tab opens on a page of the browser's own in the bar's colour, with a way into the address field, the pages kept and the ones lately visited.

It is an interface for getting somewhere and then getting out of the way. Precision and restraint over expression: familiar controls, the system's own typeface, one accent, and colour kept for things that mean something (a secure page, a warning, the thing to press).

## Colors

The bar follows the system's light or dark and is tinted by the page: `Theme::tinted(page, dark)`. Dark stays dark and light stays light whatever the page; the page gives its hue, and more of it the more colour it has (a white or black page gives none). Every other colour is worked out from the bar's. `Theme::of(page)`, a bar that is a shade of the page itself, is what the tint replaced and is kept for the swatches below. The frontmatter lists the result at the two ends: `night-*` with no page while the system is dark and `white-*` over a white page.

Where the page's colour comes from, in order: the colour the page names for the browser (`<meta name="theme-color">`, with its light and dark variants, followed as it changes); the background an app or document gives its outermost node; the colour seen at the page's top edge; and with none of those (a new tab, the browser's own pages), `Theme::of_system(dark)`, the system's light or dark. The developer tools are always in the system's. When the page changes, the bar eases from one colour to the next.

A window that is not the one in use is drawn with `Theme::resting()`: the text falls back to `dim` and the accent goes quiet, as the system's own title bars do.

**Glass** is a choice in the menu, off by default: the window lets what is behind it show through, blurred, and the bar is the page's tint laid over that at 78 parts in 100. The text is chosen for the tint at full strength, so the contrast rule below is promised only for the solid bar.

How the colours are made:

- **bar**: the page, shaded. A pale page gives a slightly greyer bar, a black one a slightly lifted one, and a colour a deeper one. A page of a middling colour, which neither dark nor pale text reads on, is deepened until pale text does.
- **text**: whichever of two inks (`#10141a`, `#f2f5fb`) reads better on the bar.
- **pill**, **sheet**: steps from the bar towards white. Fields and hovered bar controls are `pill`; panels and notices are `sheet`.
- **hover**, **line**, **edge**: the bar moved a tenth, a little under a tenth, and a sixth of the way to the text.
- **dim**: the text thinned towards the bar, for what matters less. **off**: thinned much further, for what cannot be used.
- **accent**, **good**, **warning**, **danger**: fixed hues, one set for pale bars and one for dark.

### Named Rules

- **Text always reads.** `text`, `dim` and every signal are held to 4.5 to 1 on the bar, a field and a panel, over any page. A test sweeps the whole range of page colours and fails if one does not.
- **A signal yields to legibility.** Over a strongly coloured page a signal that could not be read is drawn in the text colour instead. The words still say what it is.
- **One accent, one meaning.** The accent marks the thing to act on: focus, the main button, a kept bookmark, a page that is loading. It is not decoration.
- **`off` is not for reading.** It is the only ink not held to a contrast. Nothing that has to be read is drawn in it.

## Typography

The system's own face, so the bar looks like it belongs to the machine it runs on. Three sizes: 20 for the heading of one of the browser's own pages, 14 for everything, 12 for notes, shortcuts and second lines. Weight (regular, medium, semibold) says what matters within a size.

A fixed-width face (`text::MONO_FACE`: Menlo, Consolas or DejaVu Sans Mono by system) is for what is read character by character: code, addresses and numbers in the developer tools. It is not used to make something look technical. The tools' labels, tabs and headings are in the system's face.

Lines are 1.25 times the size where text is a label and 1.45 where it is read. Numbers that change in place or sit in a column (a zoom, a count of matches, sizes and times) use tabular numerals, `text::numerals()`, so they do not shift.

In an address the site is in `text` and the rest in `dim`, so the part that says where you are is the part that is read.

## Layout

An eight-point grid, with the half step of four allowed: 4, 8, 12, 16, 24, 32. Every gap, padding, height, width and corner is on it. Tight inside a group (4 between controls in a row, 8 between the parts of one control) and wide between groups (16, 24, 32).

Three things are not on the grid, on purpose: lines (a rule or an edge is 1, the focus ring and the loading line 2), the sizes of type (20, 14, 12), and what is drawn inside an icon.

Heights: the bar is 40. A control on the bar or in a panel is 32, leaving 4 above and below. A button that steps a number is 24, a control inside a field is 20, and the smallest thing that is drawn to be pressed is 16. Whatever its drawing, nothing that can be pressed takes less than 24 by 24 of the pointer.

The tabs share the row evenly, in the order they were opened, so a tab is where it was left; the new-tab button follows the last. A tab that is not being looked at is at most 240 wide. The one being looked at is the address and never has less than 320, the room an address needs to be read and typed, up to 720. The window's own buttons are centred in the bar's height, twenty from the window's edge (nearer, and the system clips them). Tabs give way to each other, each down to its picture alone (40), before the strip scrolls, so the buttons after it are never pushed off.

## Elevation & Depth

Two levels. The bar and what is on it are flat: a one-point `line` under the bar is all that separates it from the page. Panels that drop from the bar (the menu, what is known of a site, suggestions) float over the page on `sheet`, with a one-point `edge` and the one shadow there is, `Theme::shadow()`. Nothing else has a shadow.

The focus ring is two points of the accent along the edge of whatever the keyboard is on, following its corners. It shows for the keyboard only, not for a press.

## Motion

Three durations, one ease-out (`design::motion`): 160 ms for a panel, 260 ms for the bar's colour going from one page's to the next, 1400 ms for one sweep of the loading line. Motion says that something changed or is under way; nothing moves for its own sake, and when the system asks for less motion the colour is simply taken and the loading line stands still.

## Shapes

Corners get rounder as things get bigger, on the same grid: 4 for marks and the smallest buttons, 8 for controls, 12 for panels. Controls are never full pills, with one exception: the bar's row. Icon buttons on the bar, in the address and in a tab are circles (`radius::ROUND`), to sit with the pills beside them; buttons in panels and pages keep the control radius. Tabs and the address are fully rounded. A tab that is not being looked at has no fill and blends into the bar until the pointer comes; the one being looked at is the address, filled and edged. The only circles are the loading dot in a tab and the ends of a meter.

Icons are drawn on a sixteen-point square with a 1.5-point line, round caps and joins, and are coloured like the text beside them. They are shown at 16 on the bar and at 12 inside a field or a tab. The files are in `crates/design/icons`.

## Components

Each is in `crates/design/src/parts.rs` and has a story in the gallery.

### Icon buttons
`IconButton`, in four fits. **Bar**: 32, as strong as text, `pill` behind it under the pointer or while what it opens is open. **Step**: 24 with an edge, for stepping a number in a panel. **Field**: 20, `dim` until the pointer comes. **Tab**: 16, closes the tab it is in. One that cannot be used is drawn in `off` and does nothing. Each has a name, read by a screen reader and shown with its shortcut in a `Tip` when the pointer rests on it. Every part that can be pressed is reached with Tab and pressed with Return or Space, and a press with the pointer leaves the keyboard where it was.

### Buttons
`Button`, in three weights. **Main** is filled with the accent: the answer the browser expects, at most one in a group, and last. **Plain** is `pill` with an edge: any other answer. **Quiet** has no fill until the pointer comes. A Plain or Quiet button that switches something on and off is `selected` while it is on: filled like a field and written in the accent, so that several can be on at once without competing with the Main one. An icon goes before the words only when it says something they do not.

### Fields
`Field` is `pill` with an `edge`, which takes the accent while typing goes there and a signal's colour when something is wrong with what was typed. The address field starts with a `TrustMark`: a lock in `good` for a page that came over an encrypted connection, an open lock and the words "Not secure" in `warning` for one that did not, and a quiet mark for this machine.

### Tabs
`Tab` is a tab that is not being looked at: the site's picture (or a dot in the accent while it loads), its title in `dim`, and a close button. At most 240 wide; a long title is cut off, and the close button shows only under the pointer, over the end of the title. A site with no picture has a globe; one kept from an earlier visit is shown before the tab loads. A tab can also say: a speaker while its page makes a sound and a crossed one when the tab has been silenced (`Sound`; the tab's own menu, or the speaker in the address field, silences it), a warning in place of the picture when the page has stopped working (`TabMark::Fault`), and pinned, when it is its picture alone at the start of the strip. The tab being looked at is the address field.

While the page on screen loads, a two-point line in the accent runs along the bottom of the bar.

### Panels and menus
`panel()` is the floating surface; `MenuRow` is one thing a menu offers, with the keys that do the same at the end in `dim`; `rule()` divides groups. One of more than two choices is chosen from a list: a `Button` with `.chooses()` names the one chosen and carries a chevron, and opens a `panel()` of `MenuRow`s with `.chosen(…)`, the chosen one ticked.

### Notices
`Notice` is a band under the bar on `sheet`: one sentence, then the answers as buttons with the expected one last. A warning or a fault is marked with an icon at the start.

### Chips and meters
`Chip` labels a thing in a word or two, in a signal's colour on a wash of it. `Meter` is a four-point line that fills.

### Settings
`Setting` is one thing that can be set, in a list of them: what it is called, what it does in `dim` under that, the name it is written down by in the fixed-width face where it has one, and at the end of the row the control that sets it. The control is a `Button`: `selected` while it is on and saying "On" or "Off" for what has two states, and one that `.chooses()` for more. The flags at `cambrian://flags` are a list of these.

## Do's and Don'ts

### Do:
- Take every colour from a `Theme` and every size from `design::scale`. Pass the theme down; never keep one.
- Build from the parts there are. When none fits, add a part to the `design` crate, with a story in the gallery, before the browser uses it: nothing is drawn by hand in the browser, not even once.
- Show a part in the gallery in every state it has, on the surface it is used on.
- Say a warning in words as well as in colour.

### Don't:
- Write a colour as a number outside `crates/design/src/theme.rs`.
- Add height above the page. If something new needs room on the bar, something else gives it up.
- Use a character as an icon. Draw one, on the sixteen-point square.
- Use the accent, a shadow or the fixed-width face for looks.
- Make a button that goes to the next of several choices on each press. Two states may be switched by one button; more than two are chosen from a list.
