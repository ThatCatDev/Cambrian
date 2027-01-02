# Around the page

Everything on screen that is not the page is the shell's: the bar, the tabs, the menus, and the screens that stand in the page's place. This page says what the shell does there and what it keeps.

The shell treats both kinds of page alike wherever it can. A web page is pictures from Chromium and an app is a tree the shell draws itself, but the menu of the other mouse button, where a link goes, find, zoom and the keyboard shortcuts are the same over both. Only how the shell learns what is under the pointer differs.

![The three places where the shell draws: the bar, over the page, and in the page's place](images/around-the-page.svg)

What is over the page hears from the page, and speaks to it, in these messages:

| Showing the page | It tells the shell | The shell tells it |
| --- | --- | --- |
| Chromium | `Cursor`, `Status`, `ContextMenu`, `Download`, `Found`, `LoadFailed` | `Edit`, `Find`, `FilesChosen` |
| An app or document view | `LinkHovered`, `MenuAsked`, `LinkOpenedAside` | `edit()`, `find()`, `page_key()` |

## The keyboard in a page

In an app or a document the tab key goes through every text field, every link and everything that listens for a press, in the order the page has them, and shift-tab goes back. Buttons, menus and choices are all nodes that listen for a press, so they are all stops. Space or return presses what the keyboard is on, and a ring shows where that is. From the page's background the first tab goes to the page's first stop; past the last it goes on to the bar. In a web page the keys go to Chromium, which does the same by its own rules.

![Where the tab key goes in a page](images/tab-order.svg)

## The address

The active tab is the address field. Pressing it selects the address; from there it is an ordinary text field, with a caret, selection by keyboard and by dragging, and the clipboard. The same editing code (`platform_render::text_edit`) is behind the fields of apps, so they behave alike.

What is typed is read in this order:

1. `cambrian://flags` opens [the flags](#flags). It is the browser's own, and no page is fetched for it.
2. With a scheme (`https://`, `about:`, `data:`) it is taken as written.
3. If it looks like an address (a host with a dot, `localhost`, a number address) it gets `https://`, or `http://` for this machine.
4. Anything else is searched for, by whoever Settings names.

As you type, places you have been are suggested underneath: every word typed must be in the address or the title; an address that begins with what was typed comes first, then the more often visited. The arrows choose one and enter goes there.

The reload button stops the page while it loads. The star marks the page as a bookmark.

## Tabs

The shortcuts here are those of Linux and Windows; [Building and running](building.md#shortcuts) lists those of macOS beside them.

| What | How |
| --- | --- |
| Choose | A press, `ctrl-1` to `ctrl-8`, `ctrl-9` for the last. |
| Move | Drag a tab onto another's place. |
| Open behind | Press a link with `ctrl` held (in a web page the middle button does it too), or use the link's menu. |
| Bring back | `ctrl-shift-t` opens the tab closed last, up to 25 back. |
| Another window | `ctrl-n`. Windows share history, bookmarks and settings. |

## Screens in the page's place

History (`ctrl-h`), Bookmarks (`ctrl-shift-o`) and Settings (`ctrl-,`) are not pages with addresses. They are the shell's own, drawn where the page would be, and going anywhere puts the page back. Each has a field at its top: it narrows History and Bookmarks, and holds the home page in Settings. The flags are a fourth, and the one with an address.

A web page that could not be loaded is shown the same way: Chromium reports its name for the failure (`ERR_NAME_NOT_RESOLVED`), and the shell says what that means in words, with a button to try again.

## Flags

`cambrian://flags`, typed in the address, lists what is being tried out: things the browser can do that are not yet how it is for everyone. Each has a name, what it does, and a button that says whether it is on and switches it. The field narrows the list, and *Reset all* puts every flag back to how it usually is.

| Flag | What it does | Usually |
| --- | --- | --- |
| `see-through-bar` | The bar lets what is behind the window show through, tinted by the page. *See-through bar* in the menu switches the same thing. | Off |

How they work:

- **Only a choice that differs from the usual is kept.** So when a flag becomes usual, everyone who never touched it gets it. A flag that is taken out of the browser is forgotten the next time the settings are written.
- **For one run**, `--flag=see-through-bar` on the command line switches a flag on, and `--flag=see-through-bar=off` off. That is not kept, and the page shows it as the flag is for the run. Switching the flag by hand ends it.
- **Only typing opens it.** An address that begins `cambrian:` is never fetched and never handed to Chromium, and a link to one in a page goes nowhere, so a page cannot send anyone there.

A new flag is one entry in `crates/shell/src/flags.rs`, and the code it guards asks `Prefs::flag` whether it is on.

## What the shell keeps

All of it is plain text under `~/.local/share/browser/` on Linux (or `$XDG_DATA_HOME/browser/`), `~/Library/Application Support/browser/` on macOS and `%LOCALAPPDATA%\browser\` on Windows, beside the stores of app origins. Each file is written whole, to a file beside it that is then renamed over it, so a crash leaves the old one.

| File | Holds | A line is |
| --- | --- | --- |
| `history` | Each address visited, once. Web addresses only; at most 5000, the longest unvisited dropped first. | count, time of the last visit, address, title |
| `settings` | The home page, who searches, the size of each site not shown at its usual size, the bookmarks, the flags switched otherwise than usual. | `home`, `search`, `zoom`, `bookmark` or `flag`, then its parts |
| `session` | The first window's tabs, to open again. | the place of the tab that was showing, then an address a tab |

Parts of a line are separated by tabs. Anything in these files that does not read as it should is passed over, never trusted: a size outside what zoom allows is dropped, an unknown searcher becomes the first.

A run started on an address does not touch `session`: last time's tabs stay written down for a start without one.

## Start-up flags

For looking at one state of the window without having to click to it, mostly so that it can be captured:

| Flag | Starts with |
| --- | --- |
| `--edit-address` | The address being edited. |
| `--menu` | The menu open. |
| `--site-info` | What is known about the site showing. |
| `--sheet=history`, `=bookmarks`, `=settings`, `=flags` | That screen. |
| `--page-menu` | A page's menu open, and a file listed as saved. |
| `--devtools`, `--devtools=network`, `--dock=right` | The developer tools, on a pane, at a side. |

## Zoom and find

Zoom covers both engines and is kept for each site, in any tab and between runs: Chromium is told the page zoom, and apps and documents are drawn larger by the browser without being told. An app's surface keeps its own units and is simply told it has less room, as in a narrower window. Find searches the text of an app or document, ignoring case, marks every match and scrolls to the current one; it is done by the browser over the tree, so it works in every app without the app's help. In a web page Chromium does the searching and reports the count.
