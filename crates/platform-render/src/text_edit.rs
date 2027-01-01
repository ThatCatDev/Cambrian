//! One line of text being edited: where the caret is, what is selected,
//! and what each key does to them. The address bar and the text inputs of
//! apps and documents are both this.
//!
//! The text is drawn by [`field`], which also notes where it was drawn, so
//! that a press or a drag in it can be turned into a place in the text.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Hsla, IntoElement, Keystroke, Pixels, ShapedLine,
    SharedString, Styled, TextAlign, TextRun, canvas, fill, point, px, size,
};

/// How far a key moves the caret or how much it removes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Character,
    Word,
    Line,
}

/// What a key did to the text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// Not a key for a text field: a shortcut, say.
    Ignored,
    /// The caret or the selection moved.
    Moved,
    /// The text changed.
    Edited,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextEdit {
    text: String,
    /// Where typing goes, as a byte index on a character boundary.
    caret: usize,
    /// The other end of the selection; the caret itself when nothing is selected.
    anchor: usize,
}

impl TextEdit {
    /// The text with the caret at its end.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let end = text.len();
        Self {
            text,
            caret: end,
            anchor: end,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// Replaces the text from outside. The caret stays where it was if it
    /// can, which is what keeps it in place when the text set is the text
    /// just typed.
    pub fn set_text(&mut self, text: &str) {
        if self.text == text {
            return;
        }
        self.text = text.to_owned();
        self.caret = self.boundary(self.caret.min(text.len()));
        self.anchor = self.caret;
    }

    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// Puts the caret at `index`, selecting from where it was with `extend`.
    pub fn move_to(&mut self, index: usize, extend: bool) {
        self.caret = self.boundary(index.min(self.text.len()));
        if !extend {
            self.anchor = self.caret;
        }
    }

    /// Selects the word at `index`, as a double press does.
    pub fn select_word_at(&mut self, index: usize) {
        let index = self.boundary(index.min(self.text.len()));
        self.anchor = self.word_start(index);
        self.caret = self.word_end(index);
        if self.anchor == self.caret {
            // Between words: the character there, so that something is selected.
            self.caret = self.next(index);
        }
    }

    /// Puts `typed` where the caret is, in place of what is selected.
    /// A line break or other control character becomes a space: this is
    /// one line.
    pub fn insert(&mut self, typed: &str) {
        let typed: String = typed
            .chars()
            .map(|character| match character.is_control() {
                true => ' ',
                false => character,
            })
            .collect();
        let selection = self.selection();
        self.text.replace_range(selection.clone(), &typed);
        self.caret = selection.start + typed.len();
        self.anchor = self.caret;
    }

    /// Moves the caret one `unit` back or forward. Without `extend`, a
    /// selection is left at the end the key points to.
    pub fn step(&mut self, forward: bool, unit: Unit, extend: bool) {
        if !extend && self.has_selection() && unit == Unit::Character {
            let selection = self.selection();
            self.caret = match forward {
                true => selection.end,
                false => selection.start,
            };
            self.anchor = self.caret;
            return;
        }
        self.caret = self.target(forward, unit);
        if !extend {
            self.anchor = self.caret;
        }
    }

    /// Removes what is selected, or one `unit` before or after the caret.
    /// Returns whether anything went.
    pub fn remove(&mut self, forward: bool, unit: Unit) -> bool {
        if !self.has_selection() {
            self.anchor = self.target(forward, unit);
        }
        let selection = self.selection();
        self.text.replace_range(selection.clone(), "");
        self.caret = selection.start;
        self.anchor = self.caret;
        !selection.is_empty()
    }

    /// What a key press does. Copying, cutting and pasting go through the
    /// clipboard of `cx`.
    pub fn key(&mut self, keystroke: &Keystroke, cx: &mut App) -> Outcome {
        let modifiers = keystroke.modifiers;
        let (command, extend) = (modifiers.secondary(cx), modifiers.shift);
        // A Mac moves by a word with option held and by the line with
        // command. Elsewhere control moves by a word.
        let unit = match cfg!(target_os = "macos") {
            true if command => Unit::Line,
            true if modifiers.alt => Unit::Word,
            false if command => Unit::Word,
            _ => Unit::Character,
        };
        let before = self.text.len();
        match keystroke.key.as_str() {
            "left" => self.step(false, unit, extend),
            "right" => self.step(true, unit, extend),
            "home" | "up" => self.step(false, Unit::Line, extend),
            "end" | "down" => self.step(true, Unit::Line, extend),
            "backspace" => return edited(self.remove(false, unit)),
            "delete" => return edited(self.remove(true, unit)),
            "a" if command => self.select_all(),
            "c" if command => {
                if self.has_selection() {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.selected_text().into()));
                }
            }
            "x" if command => {
                if self.has_selection() {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.selected_text().into()));
                    self.insert("");
                }
            }
            "v" if command => {
                if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.insert(pasted.trim_matches(['\n', '\r']));
                }
            }
            // Tab and return come with a character of their own, and are
            // not typed into one line: they are for whoever holds the field.
            "tab" | "enter" | "escape" => return Outcome::Ignored,
            _ => match &keystroke.key_char {
                Some(typed) if !command && !modifiers.control => self.insert(typed),
                _ => return Outcome::Ignored,
            },
        }
        match self.text.len() == before && !matches!(keystroke.key.as_str(), "v" | "x") {
            true => Outcome::Moved,
            false => Outcome::Edited,
        }
    }

    fn target(&self, forward: bool, unit: Unit) -> usize {
        match (unit, forward) {
            (Unit::Line, false) => 0,
            (Unit::Line, true) => self.text.len(),
            (Unit::Character, false) => self.previous(self.caret),
            (Unit::Character, true) => self.next(self.caret),
            (Unit::Word, false) => {
                // Over what separates words, then to the start of the word.
                let mut index = self.caret;
                while index > 0 && !self.is_word(self.previous(index)) {
                    index = self.previous(index);
                }
                self.word_start(index)
            }
            (Unit::Word, true) => {
                let mut index = self.caret;
                while index < self.text.len() && !self.is_word(index) {
                    index = self.next(index);
                }
                self.word_end(index)
            }
        }
    }

    /// Whether the character starting at `index` is part of a word.
    fn is_word(&self, index: usize) -> bool {
        self.text[index..]
            .chars()
            .next()
            .is_some_and(|character| character.is_alphanumeric() || character == '_')
    }

    fn word_start(&self, mut index: usize) -> usize {
        while index > 0 && self.is_word(self.previous(index)) {
            index = self.previous(index);
        }
        index
    }

    fn word_end(&self, mut index: usize) -> usize {
        while index < self.text.len() && self.is_word(index) {
            index = self.next(index);
        }
        index
    }

    fn previous(&self, index: usize) -> usize {
        self.text[..index]
            .char_indices()
            .next_back()
            .map_or(0, |(start, _)| start)
    }

    fn next(&self, index: usize) -> usize {
        self.text[index..]
            .chars()
            .next()
            .map_or(self.text.len(), |character| index + character.len_utf8())
    }

    /// The character boundary at or before `index`.
    fn boundary(&self, mut index: usize) -> usize {
        while !self.text.is_char_boundary(index) {
            index -= 1;
        }
        index
    }
}

fn edited(changed: bool) -> Outcome {
    match changed {
        true => Outcome::Edited,
        false => Outcome::Moved,
    }
}

/// Where a field's text was last drawn, kept by whoever owns the field so
/// that a press in it can be turned into a place in its text.
#[derive(Clone, Default)]
pub struct Drawn(Rc<RefCell<DrawnState>>);

#[derive(Default)]
struct DrawnState {
    /// How far the text is moved left to keep the caret in view.
    scrolled: Pixels,
    /// Where the field is, and its text as laid out.
    laid: Option<(Bounds<Pixels>, ShapedLine)>,
}

impl Drawn {
    /// The place in the text nearest to `x` in the window. The end of the
    /// text if the field has not been drawn.
    pub fn index_at(&self, x: Pixels) -> usize {
        let state = self.0.borrow();
        match &state.laid {
            Some((bounds, line)) => line.closest_index_for_x(x - bounds.left() + state.scrolled),
            None => usize::MAX,
        }
    }
}

/// How a field is coloured.
#[derive(Clone, Copy)]
pub struct Colours {
    pub text: Hsla,
    pub selection: Hsla,
    pub caret: Hsla,
}

/// Draws the text of `edit` on one line, in the font and size of where it
/// is put, with its selection, and its caret if `focused`. Text too long for
/// the room is moved so that the caret stays in view.
pub fn field(edit: &TextEdit, focused: bool, colours: Colours, drawn: &Drawn) -> impl IntoElement {
    draw(
        edit,
        focused,
        Some((colours.text, colours.caret)),
        colours.selection,
        drawn,
    )
}

/// As [`field`], with the text and caret in the colour of the text around
/// it: for a field in a page, whose colours are the page's to choose.
pub fn field_in_page(
    edit: &TextEdit,
    focused: bool,
    selection: Hsla,
    drawn: &Drawn,
) -> impl IntoElement + use<> {
    draw(edit, focused, None, selection, drawn)
}

fn draw(
    edit: &TextEdit,
    focused: bool,
    colours: Option<(Hsla, Hsla)>,
    selection_colour: Hsla,
    drawn: &Drawn,
) -> impl IntoElement + use<> {
    let text = SharedString::from(edit.text().to_owned());
    let (selection, caret) = (edit.selection(), edit.caret());
    let drawn = drawn.clone();
    canvas(
        move |bounds, window, _| {
            let style = window.text_style();
            let font_size = style.font_size.to_pixels(window.rem_size());
            let run = TextRun {
                len: text.len(),
                font: style.font(),
                color: colours.map_or(style.color, |(text, _)| text),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(text, font_size, &[run], None);
            let mut state = drawn.0.borrow_mut();
            // Keep the caret in view, and leave no empty room after the
            // text while some of it is hidden before.
            let room = (bounds.size.width - px(1.0)).max(px(0.0));
            let caret_at = line.x_for_index(caret);
            let mut scrolled = state.scrolled.min((line.width() - room).max(px(0.0)));
            if !focused {
                scrolled = px(0.0);
            } else if caret_at < scrolled {
                scrolled = caret_at;
            } else if caret_at > scrolled + room {
                scrolled = caret_at - room;
            }
            state.scrolled = scrolled;
            state.laid = Some((bounds, line.clone()));
            (
                line,
                scrolled,
                colours.map_or(style.color, |(_, caret)| caret),
            )
        },
        move |bounds, (line, scrolled, caret_colour), window, cx| {
            let line_height = window.line_height();
            let top = bounds.top() + (bounds.size.height - line_height) / 2.0;
            let left = bounds.left() - scrolled;
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                if !selection.is_empty() {
                    let (from, to) = (
                        line.x_for_index(selection.start),
                        line.x_for_index(selection.end),
                    );
                    window.paint_quad(fill(
                        Bounds::new(point(left + from, top), size(to - from, line_height)),
                        selection_colour,
                    ));
                }
                // Glyphs that fail to draw are left out.
                let _ = line.paint(
                    point(left, top),
                    line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                if focused && selection.is_empty() {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(left + line.x_for_index(caret), top),
                            size(px(1.0), line_height),
                        ),
                        caret_colour,
                    ));
                }
            });
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, caret: usize) -> TextEdit {
        let mut edit = TextEdit::new(text);
        edit.move_to(caret, false);
        edit
    }

    #[test]
    fn typing_goes_where_the_caret_is_and_replaces_what_is_selected() {
        let mut edit = at("exmple", 2);
        edit.insert("a");
        assert_eq!((edit.text(), edit.caret()), ("example", 3));

        edit.select_all();
        edit.insert("new");
        assert_eq!((edit.text(), edit.caret()), ("new", 3));
        assert!(!edit.has_selection());

        // One line: breaks become spaces.
        edit.insert("\ntwo\tthree");
        assert_eq!(edit.text(), "new two three");
    }

    #[test]
    fn the_caret_moves_by_character_word_and_line_and_never_splits_a_character() {
        let mut edit = at("héllo wörld.example", 0);
        edit.step(true, Unit::Character, false);
        edit.step(true, Unit::Character, false);
        // Past the two-byte é.
        assert_eq!(edit.caret(), 3);
        edit.step(true, Unit::Word, false);
        assert_eq!(&edit.text()[..edit.caret()], "héllo");
        edit.step(true, Unit::Word, false);
        assert_eq!(&edit.text()[..edit.caret()], "héllo wörld");
        edit.step(false, Unit::Word, false);
        assert_eq!(&edit.text()[..edit.caret()], "héllo ");
        edit.step(true, Unit::Line, false);
        assert_eq!(edit.caret(), edit.text().len());
        edit.step(true, Unit::Character, false);
        assert_eq!(edit.caret(), edit.text().len());
        edit.step(false, Unit::Line, false);
        assert_eq!(edit.caret(), 0);
        // A place inside a character is taken as the one before it.
        edit.move_to(2, false);
        assert_eq!(edit.caret(), 1);
    }

    #[test]
    fn shift_selects_and_an_arrow_alone_leaves_the_selection_at_its_end() {
        let mut edit = at("one two", 4);
        edit.step(true, Unit::Word, true);
        assert_eq!(edit.selected_text(), "two");
        edit.step(false, Unit::Character, true);
        assert_eq!(edit.selected_text(), "tw");
        edit.step(false, Unit::Character, false);
        assert_eq!((edit.caret(), edit.has_selection()), (4, false));

        edit.select_all();
        edit.step(true, Unit::Character, false);
        assert_eq!((edit.caret(), edit.has_selection()), (7, false));
    }

    #[test]
    fn removing_takes_the_selection_or_a_unit_either_side() {
        let mut edit = at("one two three", 7);
        assert!(edit.remove(false, Unit::Character));
        assert_eq!(edit.text(), "one tw three");
        assert!(edit.remove(true, Unit::Character));
        assert_eq!(edit.text(), "one twthree");
        assert!(edit.remove(false, Unit::Word));
        assert_eq!(edit.text(), "one three");
        assert!(edit.remove(true, Unit::Line));
        assert_eq!(edit.text(), "one ");
        assert!(edit.remove(false, Unit::Line));
        assert_eq!(edit.text(), "");
        assert!(!edit.remove(false, Unit::Character));

        let mut edit = at("one two", 0);
        edit.step(true, Unit::Word, true);
        assert!(edit.remove(false, Unit::Character));
        assert_eq!(edit.text(), " two");
    }

    #[test]
    fn a_double_press_selects_the_word_there() {
        let mut edit = TextEdit::new("https://example.org/path");
        edit.select_word_at(10);
        assert_eq!(edit.selected_text(), "example");
        // Just after a word is still that word.
        edit.select_word_at(5);
        assert_eq!(edit.selected_text(), "https");
        // Among what separates words, the character there.
        edit.select_word_at(6);
        assert_eq!(edit.selected_text(), "/");
    }

    #[test]
    fn text_set_from_outside_keeps_the_caret_where_it_can() {
        let mut edit = at("abcdef", 3);
        edit.set_text("abcdef");
        assert_eq!(edit.caret(), 3);
        edit.set_text("ab");
        assert_eq!(edit.caret(), 2);
    }
}
