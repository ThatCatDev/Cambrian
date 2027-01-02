---
name: browser-interface
description: How to change the browser's own interface (not pages) - the bar, tabs, menus, panels, notices, the screens shown in a page's place (history, bookmarks, settings, flags), and the developer tools. Use when adding or changing anything the shell draws in crates/shell, a part in crates/design, or a story in crates/gallery, and when opening a pull request for such a change. Covers reusing parts, the gallery coming first, checking in a real window, and putting screenshots in the pull request.
---

# Changing the browser's own interface

Cambrian's interface is built from a design system: the `design` crate
(`crates/design`) holds every colour, size, icon and part, and the gallery
(`cargo run -p gallery`) shows each of them in every state. The browser
(`crates/shell`) only puts those parts together. `DESIGN.md` describes the
system and is the thing to read first.

Pages are another matter: see the `browser-platform` skill.

## The order of work

1. **Look for a part that already does it.** Read `DESIGN.md` ("Components")
   and `crates/design/src/parts.rs`. Most things are a `Button`, `IconButton`,
   `Field`, `MenuRow`, `Notice`, `Chip`, `Tab` or a `panel()`. A state is
   usually already there too: a button that is on is `.selected(true)`, one
   that opens a list `.chooses()`.
2. **If none fits, the part goes in the `design` crate.** Never draw it by
   hand in the shell, not even once, and not "for now". A row, a card, a
   badge, a switch: if the gallery does not show it, it is a new part, or a
   new option on an existing one.
3. **Give it a story in the gallery** (`crates/gallery/src/stories.rs`): every
   state it has, on the surface it is used on. Run the gallery and look at it
   there, dark and light, before the browser uses it:
   `./target/debug/browser-gallery --story=<slug> --mode=light`.
4. **Then use it in the browser**, through the part. The browser must look
   like the gallery; if it does not, one of them is wrong and is fixed in the
   same piece of work.
5. **Describe it**: the part in `DESIGN.md`, what the user sees in the page of
   `docs/` that covers it (`docs/around-the-page.md` for the shell).

## Rules the system keeps

- Every colour comes from a `Theme` and every size from `design::scale`
  (`space`, `size`, `radius`, `text`, `motion`). No numbers for either in the
  shell. Sizes are multiples of 8, with 4 allowed.
- A choice among more than two things is a list (`Button::chooses()` opening
  a `panel()` of `MenuRow`s), never a button that steps through them.
- Anything that can be pressed is reached with Tab, has a name, and gets a
  `debug_selector` so a test can find it.
- Something not ready for everyone goes behind a flag
  (`crates/shell/src/flags.rs`, shown at `cambrian://flags`) where that file
  exists.

## Check it

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo fmt --all
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test -p shell -p design -p gallery
```

Behaviour is tested on the simulated window (`#[gpui::test]` in
`crates/shell/src/main.rs`, with `Harness`): type, click by `debug_bounds`,
and assert what the browser holds.

Then look at it in a real window. Tests do not show that it looks right.
Start a copy of the browser that does not touch anyone's profile, and on the
state in question ([start-up flags](../../../docs/around-the-page.md#start-up-flags):
`--sheet=…`, `--menu`, `--edit-address`, `--devtools=…`):

```sh
BROWSER_PROFILE_DIR=/tmp/cambrian-look BROWSER_MOCK_KEYCHAIN=1 \
  ./target/debug/browser --sheet=settings &
```

On macOS one window is captured without the rest of the screen by its id
(`window-id.swift`, beside this file, prints it for a process):

```sh
screencapture -x -o -l "$(swift .claude/skills/browser-interface/window-id.swift $! | head -1)" look.png
```

Stop only the copy you started, by its process id.

## Screenshots go in the pull request

A pull request that changes what anyone sees shows it in its description,
under a heading such as "How it looks":

- the gallery story of each part added or changed;
- the browser, in a real window, in each state that changed;
- before and after, side by side, when something that existed looks
  different; light as well as dark when the two differ in more than colour.

Say beside them what was only tested and not looked at (a hover, another
system).

Pictures are not committed to the branch of the change. They go on the
`pr-images` branch, which holds nothing else, in a folder named for the pull
request's number, at most 1600 points wide, and are linked by the commit they
were pushed in so the link keeps working:

```sh
git worktree add --detach /tmp/pr-images origin/pr-images
cd /tmp/pr-images && git checkout -B pr-images origin/pr-images
mkdir -p 123 && sips -Z 1600 ~/look.png --out 123/settings.png
git add 123 && git commit -m "docs: pictures for #123" && git push origin pr-images
git rev-parse HEAD        # the <commit> in the address below
```

```markdown
![The settings screen](https://raw.githubusercontent.com/ThatCatDev/Cambrian/<commit>/123/settings.png)
```

From a fork, where that branch cannot be pushed to, drag the pictures into
the description on GitHub instead. A picture must show nothing private: use
the throwaway profile above, not your own tabs.
