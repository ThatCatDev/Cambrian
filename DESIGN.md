---
name: Browser
description: One quiet bar that takes the colour of the page, so the window is the page.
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
  mark: "2px"
  control: "6px"
  panel: "8px"
spacing:
  hair: "2px"
  tight: "4px"
  snug: "6px"
  base: "8px"
  roomy: "10px"
  panel: "12px"
  wide: "16px"
  apart: "24px"
components:
  bar:
    backgroundColor: "{colors.night-bar}"
    textColor: "{colors.night-text}"
    height: "40px"
  icon-button:
    textColor: "{colors.night-text}"
    rounded: "{rounded.control}"
    size: "28px"
  icon-button-hover:
    backgroundColor: "{colors.night-pill}"
  field:
    backgroundColor: "{colors.night-pill}"
    textColor: "{colors.night-text}"
    rounded: "{rounded.control}"
    height: "28px"
    padding: "0 10px"
  tab:
    textColor: "{colors.night-dim}"
    rounded: "{rounded.control}"
    height: "28px"
    padding: "0 8px"
  button-main:
    backgroundColor: "{colors.night-accent}"
    textColor: "{colors.night-on-accent}"
    rounded: "{rounded.control}"
    height: "28px"
    padding: "0 12px"
  button-plain:
    backgroundColor: "{colors.night-pill}"
    textColor: "{colors.night-text}"
    rounded: "{rounded.control}"
    height: "28px"
    padding: "0 12px"
  panel:
    backgroundColor: "{colors.night-sheet}"
    textColor: "{colors.night-text}"
    rounded: "{rounded.panel}"
  menu-row:
    textColor: "{colors.night-text}"
    rounded: "{rounded.control}"
    height: "28px"
    padding: "0 10px"
  notice:
    backgroundColor: "{colors.night-sheet}"
    textColor: "{colors.night-text}"
    padding: "6px 12px"
---

# Design System: Browser

The source of truth is the `design` crate (`crates/design`). This file describes it; where the two differ, the crate is right and this file is out of date. `cargo run -p gallery` opens a window that shows every colour, size, icon and part, in every state, over any page colour.

## Overview

The direction is **Monoline, tinted by the page**. The browser has one row above the page, forty points tall: back, forward and home, the tabs, and the menu. The active tab is the address field, so there is no separate tab strip and toolbar. The row takes a shade of the page under it, so the bar and the page read as one thing and nearly all of the window is the page.

It is an interface for getting somewhere and then getting out of the way. Precision and restraint over expression: familiar controls, the system's own typeface, one accent, and colour kept for things that mean something (a secure page, a warning, the thing to press).

## Colors

There is no fixed light or dark theme. `Theme::of(page)` takes the colour of the top of the page and works every other colour out from it. The frontmatter lists the result at the two ends: `night-*` with no page at all (the browser's own dark, for a new tab and the browser's own pages) and `white-*` over a white page.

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

A fixed-width face (Menlo) is for what is read character by character: code, addresses and numbers in the developer tools. It is not used to make something look technical.

In an address the site is in `text` and the rest in `dim`, so the part that says where you are is the part that is read.

## Layout

A four-point grid with two half steps: 2, 4, 6, 8, 10, 12, 16, 24. Tight inside a group (4 between controls in a row, 8 between the parts of one control) and wide between groups (16, 24).

Heights: the bar is 40. A control on the bar or in a panel is 28, leaving 6 above and below. A button that steps a number is 24, a control inside a field is 20, and the smallest thing that can be pressed is 16.

## Elevation & Depth

Two levels. The bar and what is on it are flat: a one-point `line` under the bar is all that separates it from the page. Panels that drop from the bar (the menu, what is known of a site, suggestions) float over the page on `sheet`, with a one-point `edge` and a soft offset shadow. Nothing else has a shadow.

## Shapes

Corners get rounder as things get bigger: 2 for marks and the smallest buttons, 6 for controls, 8 for panels. Controls are never full pills. The only circles are the loading dot in a tab and the ends of a meter.

Icons are drawn on a sixteen-point square with a 1.5-point line, round caps and joins, and are coloured like the text beside them. They are shown at 16 on the bar and at 12 inside a field or a tab. The files are in `crates/design/icons`.

## Components

Each is in `crates/design/src/parts.rs` and has a story in the gallery.

### Icon buttons
`IconButton`, in four fits. **Bar**: 28, as strong as text, `pill` behind it under the pointer or while what it opens is open. **Step**: 24 with an edge, for stepping a number in a panel. **Field**: 20, `dim` until the pointer comes. **Tab**: 16, closes the tab it is in. One that cannot be used is drawn in `off` and does nothing.

### Buttons
`Button`, in three weights. **Main** is filled with the accent: the answer the browser expects, at most one in a group, and last. **Plain** is `pill` with an edge: any other answer. **Quiet** has no fill until the pointer comes. An icon goes before the words only when it says something they do not.

### Fields
`Field` is `pill` with an `edge`, which takes the accent while typing goes there and a signal's colour when something is wrong with what was typed. The address field starts with a `TrustMark`: a lock in `good` for a page that came over an encrypted connection, an open lock and the words "Not secure" in `warning` for one that did not, and a quiet mark for this machine.

### Tabs
`Tab` is a tab that is not being looked at: the site's picture (or a dot in the accent while it loads), its title in `dim`, and a close button. At most 150 wide; a long title is cut short. The tab being looked at is the address field.

### Panels and menus
`panel()` is the floating surface; `MenuRow` is one thing a menu offers, with the keys that do the same at the end in `dim`; `rule()` divides groups.

### Notices
`Notice` is a band under the bar on `sheet`: one sentence, then the answers as buttons with the expected one last. A warning or a fault is marked with an icon at the start.

### Chips and meters
`Chip` labels a thing in a word or two, in a signal's colour on a wash of it. `Meter` is a three-point line that fills.

## Do's and Don'ts

### Do:
- Take every colour from a `Theme` and every size from `design::scale`. Pass the theme down; never keep one.
- Add a part to the `design` crate, with a story in the gallery, once the same thing has been built three times.
- Show a part in the gallery in every state it has, on the surface it is used on.
- Say a warning in words as well as in colour.

### Don't:
- Write a colour as a number outside `crates/design/src/theme.rs`.
- Add height above the page. If something new needs room on the bar, something else gives it up.
- Use a character as an icon. Draw one, on the sixteen-point square.
- Use the accent, a shadow or the fixed-width face for looks.
