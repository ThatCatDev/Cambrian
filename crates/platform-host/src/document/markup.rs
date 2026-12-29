//! A document as markup: what people write.
//!
//! ```text
//! document 1
//! // A comment runs to the end of its line.
//! column gap=12 padding=24 max-width=640 {
//!     "A heading" role=heading text-size=28 text-weight=700
//!     "A paragraph is just a string. It can run over
//!      several lines; the line breaks are read as spaces."
//!     "A link" link=/elsewhere text-color=#2f6fb5 hover:text-color=#3b82d0
//!     row gap=8 {
//!         "Side" "by" "side"
//!     }
//! }
//! ```
//!
//! After the first line, a document is a list of nodes. A node is a kind
//! (`box`, `row`, `column`, `scroll` or `text`), then what is said about it
//! as `name=value`, then its children between braces. A string is a `text`
//! node, and can be followed by `name=value` like any other.
//!
//! The names are `role`, `label`, `link` and the styles of `wit/ui.wit`. A
//! style that begins `hover:` or `active:` applies while the node is pointed
//! at or pressed. Lengths are a number of pixels, a percentage such as `50%`,
//! or `auto`; colours are `#rgb`, `#rrggbb` or `#rrggbbaa`; padding and
//! margin are one number, `vertical,horizontal` or `top,right,bottom,left`.
//! A value with spaces in it is quoted: `label="Open the page"`. In a
//! string, `\"` is a quotation mark, `\\` a backslash and `\n` a line break.
//! A name this does not know is an error, so that a misspelling is not
//! silently ignored.
//!
//! The nodes are placed, one under another, in a page that scrolls when it
//! is too long. Each is shown as soon as it has been read.
//!
//! Before its nodes a document may name an app that takes the page over
//! once it has arrived (`super::AppLine`):
//!
//! ```text
//! document 1
//! app counter.wasm                  // or: app counter.wasm start=first-use
//! row gap=8 {
//!     "0"
//!     "Add one" role=button listens=click
//! }
//! ```
//!
//! `listens=` says which events a node is for, so that they are kept for
//! the app until it starts: `click`, `text-changed`, `resized` and
//! `pointer`, with commas between several. It needs the `app` line, since
//! without one there is nobody to tell.
//!
//! Or a node can be given to an app, which makes what goes inside it and
//! can touch nothing else on the page (`super::Island`):
//!
//! ```text
//! document 1
//! "Two counters" role=heading
//! row gap=24 {
//!     box app=counter.wasm { "A counter is on its way." }
//!     box app=counter.wasm { "And another." }
//! }
//! ```
//!
//! `app=` goes on a node that has children (`box`, `row`, `column` or
//! `scroll`). What the document puts inside is shown until the app has
//! arrived and started, and is then replaced by what the app builds. There
//! are at most sixteen such nodes, none inside another, and none in a
//! document with an `app` line. Inside one, nodes may have `listens=`.
//! Their events are kept for the app: the node numbered `n` after the one
//! with `app=` stands for the app's own node `n`.

use super::{AppLine, Island, Start};
use crate::tree::{Mutation, NodeId, ROOT};
use crate::{
    Align, Color, Cursor, Direction, Edges, EventKind, InteractionState, Justify, Length, NodeKind,
    Role, Semantics, StyleProp, TextAlign,
};

/// The most nodes in a document.
const MAX_NODES: usize = 50_000;
/// How deep nodes can be inside one another.
const MAX_DEPTH: usize = 64;
/// The only version of the format there is.
const VERSION: &str = "1";

enum Token {
    /// A run of characters with no space in it: a kind, or `name=value`.
    Word(String),
    Text(String),
    Open,
    Close,
}

enum State {
    /// Before `document`.
    Start,
    /// Before the version.
    Version,
    /// After `app`, before where it is.
    App,
    Body,
}

/// A node that has been named and may still have more said about it.
struct Header {
    kind: NodeKind,
    name: &'static str,
    /// `None` for a `text` node whose string has not come yet.
    text: Option<String>,
    /// Whether anything has followed the kind yet.
    bare: bool,
    style: Vec<StyleProp>,
    hover: Vec<StyleProp>,
    active: Vec<StyleProp>,
    role: Option<Role>,
    label: Option<String>,
    link: Option<String>,
    listens: Vec<EventKind>,
    /// The app the node is given to, if it is an island.
    app: Option<String>,
}

pub struct Reader {
    /// Bytes that have arrived and are not yet whole tokens.
    buffer: Vec<u8>,
    /// How much of the buffer has been read.
    at: usize,
    line: usize,
    state: State,
    /// The name of a `name=` whose quoted value comes next.
    awaiting_value: Option<String>,
    current: Option<Header>,
    /// The nodes that are open, outermost first. The first is the page.
    open: Vec<NodeId>,
    next: NodeId,
    batch: Vec<Mutation>,
    app: Option<AppLine>,
    /// Whether the app line can still be added to: nothing has followed it.
    app_open: bool,
    islands: Vec<Island>,
    /// How many nodes were open when the island that is open now was
    /// entered, itself included.
    island_open: Option<usize>,
}

impl Reader {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            at: 0,
            line: 1,
            state: State::Start,
            awaiting_value: None,
            current: None,
            open: Vec::new(),
            next: ROOT,
            batch: Vec::new(),
            app: None,
            app_open: false,
            islands: Vec::new(),
            island_open: None,
        }
    }

    /// The app the document names, once its line has been read whole.
    pub fn app(&self) -> Option<&AppLine> {
        self.app.as_ref().filter(|_| !self.app_open)
    }

    /// The islands whose nodes have been read so far.
    pub fn islands(&self) -> &[Island] {
        &self.islands
    }

    /// Reads as far as `bytes` allow. With `ended`, nothing more is coming.
    pub fn feed(&mut self, bytes: &[u8], ended: bool) -> Result<Vec<Vec<Mutation>>, String> {
        self.buffer.extend_from_slice(bytes);
        self.read(ended)
            .map_err(|error| format!("line {}: {error}", self.line))?;
        self.buffer.drain(..self.at);
        self.at = 0;
        let batch = std::mem::take(&mut self.batch);
        Ok(match batch.is_empty() {
            true => Vec::new(),
            false => vec![batch],
        })
    }

    fn read(&mut self, ended: bool) -> Result<(), String> {
        while let Some(token) = self.token(ended)? {
            self.take(token)?;
        }
        if !ended {
            return Ok(());
        }
        if let Some(name) = &self.awaiting_value {
            return Err(format!("`{name}=` has no value"));
        }
        match self.state {
            State::Body => {}
            State::App => return Err("`app` does not say where the app is".into()),
            State::Start | State::Version => return Err(not_a_document()),
        }
        self.app_open = false;
        self.finish_current();
        match self.open.len() {
            1 => Ok(()),
            _ => Err("a `{` is never closed".into()),
        }
    }

    /// The next whole token, or `None` if more bytes are needed to tell.
    fn token(&mut self, ended: bool) -> Result<Option<Token>, String> {
        // Space and comments first.
        loop {
            let rest = &self.buffer[self.at..];
            match rest {
                [b'\n', ..] => {
                    self.line += 1;
                    self.at += 1;
                }
                [byte, ..] if byte.is_ascii_whitespace() => self.at += 1,
                [b'/', b'/', ..] => match rest.iter().position(|&byte| byte == b'\n') {
                    Some(end) => self.at += end,
                    None if ended => self.at = self.buffer.len(),
                    None => return Ok(None),
                },
                // Possibly the start of a comment.
                [b'/'] if !ended => return Ok(None),
                _ => break,
            }
        }
        let rest = &self.buffer[self.at..];
        let Some(&first) = rest.first() else {
            return Ok(None);
        };
        match first {
            b'{' | b'}' => {
                self.at += 1;
                Ok(Some(if first == b'{' {
                    Token::Open
                } else {
                    Token::Close
                }))
            }
            b'"' => {
                let mut end = 1;
                loop {
                    match rest.get(end) {
                        Some(b'"') => break,
                        Some(b'\\') => end += 2,
                        Some(_) => end += 1,
                        None if ended => return Err("a string is never closed".into()),
                        None => return Ok(None),
                    }
                }
                let (text, lines) = unquote(&rest[1..end])?;
                self.at += end + 1;
                self.line += lines;
                Ok(Some(Token::Text(text)))
            }
            _ => {
                let is_end = |byte: &u8| byte.is_ascii_whitespace() || b"{}\"".contains(byte);
                let end = match rest.iter().position(is_end) {
                    // `name="…"`: the name ends at the quotation mark.
                    Some(end) => end,
                    None if ended => rest.len(),
                    None => return Ok(None),
                };
                let word = std::str::from_utf8(&rest[..end]).map_err(|_| not_text())?;
                let word = word.to_owned();
                self.at += end;
                Ok(Some(Token::Word(word)))
            }
        }
    }

    fn take(&mut self, token: Token) -> Result<(), String> {
        if let Some(name) = self.awaiting_value.take() {
            return match token {
                Token::Text(value) => self.say(&name, &value),
                _ => Err(format!("`{name}=` has no value")),
            };
        }
        // What follows `app counter.wasm` on its line, if anything.
        if std::mem::take(&mut self.app_open)
            && let (Token::Word(word), Some(app)) = (&token, &mut self.app)
            && let Some(start) = word.strip_prefix("start=")
        {
            app.start = match start {
                "load" => Start::Load,
                "first-use" => Start::FirstUse,
                _ => return Err(format!("`{word}` is not `start=load` or `start=first-use`")),
            };
            return Ok(());
        }
        match (&self.state, token) {
            (State::App, Token::Word(url) | Token::Text(url)) => {
                let app = AppLine {
                    url,
                    start: Start::default(),
                };
                app.check()?;
                self.app = Some(app);
                self.app_open = true;
                self.state = State::Body;
            }
            (State::App, _) => return Err("`app` does not say where the app is".into()),
            (State::Body, Token::Word(word)) if word == "app" => {
                // The page itself is the one node there is before any other.
                let begun = self.current.is_some() || self.next > ROOT + 1;
                if self.app.is_some() {
                    return Err("a document names one app".into());
                }
                if begun {
                    return Err("`app` comes before the document's nodes".into());
                }
                self.state = State::App;
            }
            (State::Start, Token::Word(word)) if word == "document" => {
                self.state = State::Version;
            }
            (State::Start, _) => return Err(not_a_document()),
            (State::Version, Token::Word(word)) if word == VERSION => {
                self.state = State::Body;
                // The page: fills the window and scrolls.
                let page = self.create(NodeKind::Scroll);
                self.batch.push(Mutation::SetStyle {
                    id: page,
                    style: vec![
                        StyleProp::Direction(Direction::Column),
                        StyleProp::Width(Length::Fraction(1.0)),
                        StyleProp::Height(Length::Fraction(1.0)),
                    ],
                });
                self.batch.push(Mutation::AppendChild {
                    parent: ROOT,
                    child: page,
                });
                self.open.push(page);
            }
            (State::Version, Token::Word(word)) => {
                return Err(format!(
                    "it is version {word}, which this browser cannot read"
                ));
            }
            (State::Version, _) => return Err(not_a_document()),
            (State::Body, Token::Word(word)) => match word.split_once('=') {
                Some((name, "")) => self.awaiting_value = Some(name.to_owned()),
                Some((name, value)) => self.say(name, value)?,
                None => {
                    let (kind, name, direction) = match word.as_str() {
                        "box" => (NodeKind::Box, "box", None),
                        "row" => (NodeKind::Box, "row", Some(Direction::Row)),
                        "column" => (NodeKind::Box, "column", Some(Direction::Column)),
                        "scroll" => (NodeKind::Scroll, "scroll", Some(Direction::Column)),
                        "text" => (NodeKind::Text, "text", None),
                        other => return Err(format!("`{other}` is not a kind of node")),
                    };
                    self.begin(kind, name, None)?;
                    let style = direction.map(StyleProp::Direction);
                    self.current_mut().style.extend(style);
                }
            },
            (State::Body, Token::Text(text)) => match &mut self.current {
                // `text "…"`: the string is the node's own.
                Some(header) if header.bare && header.kind == NodeKind::Text => {
                    header.text = Some(text);
                    header.bare = false;
                }
                _ => self.begin(NodeKind::Text, "text", Some(text))?,
            },
            (State::Body, Token::Open) => {
                let name = match &self.current {
                    Some(header) if header.kind != NodeKind::Text => header.name,
                    Some(_) => return Err("a `text` node cannot have children".into()),
                    None => return Err("a `{` must follow a node".into()),
                };
                if self.open.len() >= MAX_DEPTH {
                    return Err(format!(
                        "nodes are more than {MAX_DEPTH} deep at this `{name}`"
                    ));
                }
                let id = self.finish_current();
                self.open.extend(id);
                if self.islands.last().map(|island| island.node) == id {
                    self.island_open = Some(self.open.len());
                }
            }
            (State::Body, Token::Close) => {
                self.finish_current();
                if self.open.len() == 1 {
                    return Err("a `}` closes nothing".into());
                }
                self.open.pop();
                if self.island_open > Some(self.open.len()) {
                    self.island_open = None;
                }
            }
        }
        Ok(())
    }

    fn create(&mut self, kind: NodeKind) -> NodeId {
        self.next += 1;
        self.batch.push(Mutation::CreateNode {
            id: self.next,
            kind,
        });
        self.next
    }

    /// Starts a node, ending the one before it.
    fn begin(
        &mut self,
        kind: NodeKind,
        name: &'static str,
        text: Option<String>,
    ) -> Result<(), String> {
        self.finish_current();
        if self.next as usize >= MAX_NODES {
            return Err(format!("it has more than {MAX_NODES} nodes"));
        }
        self.current = Some(Header {
            kind,
            name,
            bare: text.is_none(),
            text,
            style: Vec::new(),
            hover: Vec::new(),
            active: Vec::new(),
            role: None,
            label: None,
            link: None,
            listens: Vec::new(),
            app: None,
        });
        Ok(())
    }

    fn current_mut(&mut self) -> &mut Header {
        self.current.as_mut().expect("a node was just begun")
    }

    /// Takes one `name=value` about the current node.
    fn say(&mut self, name: &str, value: &str) -> Result<(), String> {
        let Some(header) = &mut self.current else {
            return Err(format!("`{name}={value}` comes before any node"));
        };
        header.bare = false;
        let not_a_style = || format!("`{name}={value}` is not a style");
        match name {
            "role" => header.role = Some(role(value)?),
            "label" => header.label = Some(value.to_owned()),
            "link" => header.link = Some(value.to_owned()),
            "listens" => {
                if self.app.is_none() && self.island_open.is_none() {
                    return Err(
                        "`listens=` needs an `app` line, or to be inside a node with `app=`: \
                         there is nobody else to tell"
                            .into(),
                    );
                }
                for kind in value.split(',') {
                    let kind = match kind {
                        "click" => EventKind::Click,
                        "text-changed" => EventKind::TextChanged,
                        "resized" => EventKind::Resized,
                        "pointer" => EventKind::Pointer,
                        _ => return Err(format!("`{kind}` is not an event to listen for")),
                    };
                    if !header.listens.contains(&kind) {
                        header.listens.push(kind);
                    }
                }
            }
            "app" => {
                if header.kind == NodeKind::Text {
                    return Err(
                        "`app=` goes on a `box`, `row`, `column` or `scroll`: the app makes \
                         what is inside the node, and a `text` node has no inside"
                            .into(),
                    );
                }
                if self.app.is_some() {
                    return Err(
                        "a document with an `app` line cannot also give part of its page to \
                         an app"
                            .into(),
                    );
                }
                if self.island_open.is_some() {
                    return Err("a node with `app=` cannot be inside another".into());
                }
                if header.app.is_some() {
                    return Err("a node is given to one app".into());
                }
                if self.islands.len() >= super::MAX_ISLANDS {
                    return Err(super::stream::too_many_islands());
                }
                let island = Island {
                    node: ROOT,
                    url: value.to_owned(),
                };
                island.check()?;
                header.app = Some(island.url);
            }
            _ => {
                let (style, name) = match name.split_once(':') {
                    Some(("hover", name)) => (&mut header.hover, name),
                    Some(("active", name)) => (&mut header.active, name),
                    Some(_) => return Err(not_a_style()),
                    None => (&mut header.style, name),
                };
                style.push(style_prop(name, value).ok_or_else(not_a_style)?);
            }
        }
        Ok(())
    }

    /// Writes the current node, if there is one, into its parent: everything
    /// about it has been said. Its children, if any, follow.
    fn finish_current(&mut self) -> Option<NodeId> {
        let header = self.current.take()?;
        let id = self.create(header.kind);
        if header.kind == NodeKind::Text {
            let text = header.text.unwrap_or_default();
            self.batch.push(Mutation::SetText { id, text });
        }
        if !header.style.is_empty() {
            let style = header.style;
            self.batch.push(Mutation::SetStyle { id, style });
        }
        for (state, style) in [
            (InteractionState::Hover, header.hover),
            (InteractionState::Active, header.active),
        ] {
            if !style.is_empty() {
                self.batch
                    .push(Mutation::SetStateStyle { id, state, style });
            }
        }
        if header.role.is_some() || header.label.is_some() {
            let semantics = Semantics {
                role: header.role.unwrap_or(Role::None),
                label: header.label,
            };
            self.batch.push(Mutation::SetSemantics { id, semantics });
        }
        if header.link.is_some() {
            let url = header.link;
            self.batch.push(Mutation::SetLink { id, url });
        }
        for kind in header.listens {
            self.batch.push(Mutation::Listen { id, kind });
        }
        if let Some(url) = header.app {
            self.islands.push(Island { node: id, url });
        }
        let parent = *self.open.last().expect("the page is always open");
        self.batch.push(Mutation::AppendChild { parent, child: id });
        Some(id)
    }
}

fn not_a_document() -> String {
    format!("it does not begin with `document {VERSION}`")
}

fn not_text() -> String {
    "it is not text (UTF-8)".into()
}

/// The text between a string's quotation marks, and how many lines it ran
/// over.
fn unquote(bytes: &[u8]) -> Result<(String, usize), String> {
    let raw = std::str::from_utf8(bytes).map_err(|_| not_text())?;
    let lines = raw.matches('\n').count();
    let mut text = String::with_capacity(raw.len());
    let mut characters = raw.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\\' => match characters.next() {
                Some('"') => text.push('"'),
                Some('\\') => text.push('\\'),
                Some('n') => text.push('\n'),
                Some(other) => return Err(format!("`\\{other}` means nothing in a string")),
                None => return Err("a string is never closed".into()),
            },
            // A line break as written, with the indentation around it, is
            // one space: paragraphs can be wrapped in the source.
            '\n' | '\r' => {
                while text.ends_with([' ', '\t']) {
                    text.pop();
                }
                while characters
                    .next_if(|next| next.is_ascii_whitespace())
                    .is_some()
                {}
                text.push(' ');
            }
            other => text.push(other),
        }
    }
    Ok((text, lines))
}

fn role(name: &str) -> Result<Role, String> {
    Ok(match name {
        "none" => Role::None,
        "button" => Role::Button,
        "heading" => Role::Heading,
        "label" => Role::Label,
        "link" => Role::Link,
        "list" => Role::List,
        "list-item" => Role::ListItem,
        "group" => Role::Group,
        "image" => Role::Image,
        other => return Err(format!("`{other}` is not a role")),
    })
}

fn style_prop(name: &str, value: &str) -> Option<StyleProp> {
    Some(match name {
        "direction" => StyleProp::Direction(match value {
            "row" => Direction::Row,
            "column" => Direction::Column,
            _ => return None,
        }),
        "wrap" => StyleProp::Wrap(match value {
            "true" => true,
            "false" => false,
            _ => return None,
        }),
        "justify" => StyleProp::Justify(match value {
            "start" => Justify::Start,
            "center" => Justify::Center,
            "end" => Justify::End,
            "space-between" => Justify::SpaceBetween,
            "space-around" => Justify::SpaceAround,
            _ => return None,
        }),
        "align-items" => StyleProp::AlignItems(match value {
            "start" => Align::Start,
            "center" => Align::Center,
            "end" => Align::End,
            "stretch" => Align::Stretch,
            _ => return None,
        }),
        "gap" => StyleProp::Gap(number(value)?),
        "grow" => StyleProp::Grow(number(value)?),
        "shrink" => StyleProp::Shrink(number(value)?),
        "width" => StyleProp::Width(length(value)?),
        "height" => StyleProp::Height(length(value)?),
        "min-width" => StyleProp::MinWidth(length(value)?),
        "min-height" => StyleProp::MinHeight(length(value)?),
        "max-width" => StyleProp::MaxWidth(length(value)?),
        "max-height" => StyleProp::MaxHeight(length(value)?),
        "padding" => StyleProp::Padding(edges(value)?),
        "margin" => StyleProp::Margin(edges(value)?),
        "background" => StyleProp::Background(color(value)?),
        "border-width" => StyleProp::BorderWidth(number(value)?),
        "border-color" => StyleProp::BorderColor(color(value)?),
        "corner-radius" => StyleProp::CornerRadius(number(value)?),
        "opacity" => StyleProp::Opacity(number(value)?),
        "cursor" => StyleProp::Cursor(match value {
            "default" => Cursor::Default,
            "pointer" => Cursor::Pointer,
            "text" => Cursor::Text,
            _ => return None,
        }),
        "text-color" => StyleProp::TextColor(color(value)?),
        "text-size" => StyleProp::TextSize(number(value)?),
        "text-weight" => StyleProp::TextWeight(value.parse().ok()?),
        "text-align" => StyleProp::TextAlign(match value {
            "start" => TextAlign::Start,
            "center" => TextAlign::Center,
            "end" => TextAlign::End,
            _ => return None,
        }),
        _ => return None,
    })
}

fn number(value: &str) -> Option<f32> {
    // Digits only: not `inf`, `nan` or `1e9`.
    let plain = |byte: u8| byte.is_ascii_digit() || byte == b'.' || byte == b'-';
    if value.is_empty() || !value.bytes().all(plain) {
        return None;
    }
    value.parse().ok().filter(|number: &f32| number.is_finite())
}

fn length(value: &str) -> Option<Length> {
    if value == "auto" {
        return Some(Length::Auto);
    }
    match value.strip_suffix('%') {
        Some(percent) => Some(Length::Fraction(number(percent)? / 100.0)),
        None => Some(Length::Px(number(value)?)),
    }
}

fn edges(value: &str) -> Option<Edges> {
    let sides = |top, right, bottom, left| Edges {
        top,
        right,
        bottom,
        left,
    };
    let numbers: Vec<f32> = value.split(',').map(number).collect::<Option<_>>()?;
    match numbers[..] {
        [all] => Some(sides(all, all, all, all)),
        [vertical, horizontal] => Some(sides(vertical, horizontal, vertical, horizontal)),
        [top, right, bottom, left] => Some(sides(top, right, bottom, left)),
        _ => None,
    }
}

fn color(value: &str) -> Option<Color> {
    let hex = value.strip_prefix('#')?;
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let digit = |index: usize| u8::from_str_radix(&hex[index..=index], 16).ok();
    let pair = |index: usize| u8::from_str_radix(&hex[index..index + 2], 16).ok();
    Some(match hex.len() {
        3 => Color {
            r: digit(0)? * 17,
            g: digit(1)? * 17,
            b: digit(2)? * 17,
            a: 255,
        },
        6 | 8 => Color {
            r: pair(0)?,
            g: pair(2)?,
            b: pair(4)?,
            a: if hex.len() == 8 { pair(6)? } else { 255 },
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tree;

    fn read(document: &str) -> Result<Vec<Vec<Mutation>>, String> {
        Reader::new().feed(document.as_bytes(), true)
    }

    fn tree_of(document: &str) -> Tree {
        let mut tree = Tree::new();
        for batch in read(document).unwrap() {
            tree.apply(batch).unwrap();
        }
        tree
    }

    fn error_of(document: &str) -> String {
        read(document).unwrap_err()
    }

    /// The nodes of a document's tree: the page's children.
    fn body(tree: &Tree) -> Vec<NodeId> {
        let page = tree.node(ROOT).unwrap().children[0];
        assert_eq!(tree.node(page).unwrap().kind, NodeKind::Scroll);
        tree.node(page).unwrap().children.clone()
    }

    #[test]
    fn a_document_becomes_the_tree_it_describes() {
        let tree = tree_of(
            r##"document 1
            column gap=12 padding=8,16 max-width=50% // styles, in this order
                   background=#fff text-color=#11223380 {
                text "Title" role=heading label="The title"
                "A paragraph,
                 wrapped.\nAnd a \"second\" line."
                row link=/next?a=b hover:opacity=0.5 active:opacity=.25 { "Next" }
                text
            }
            "After""##,
        );
        let [column, after] = body(&tree)[..] else {
            panic!("{:?}", body(&tree));
        };
        assert_eq!(tree.node(after).unwrap().text, "After");
        let column = tree.node(column).unwrap();
        assert_eq!(column.kind, NodeKind::Box);
        assert_eq!(
            column.style,
            [
                StyleProp::Direction(Direction::Column),
                StyleProp::Gap(12.0),
                StyleProp::Padding(Edges {
                    top: 8.0,
                    right: 16.0,
                    bottom: 8.0,
                    left: 16.0
                }),
                StyleProp::MaxWidth(Length::Fraction(0.5)),
                StyleProp::Background(Color {
                    r: 255,
                    g: 255,
                    b: 255,
                    a: 255
                }),
                StyleProp::TextColor(Color {
                    r: 0x11,
                    g: 0x22,
                    b: 0x33,
                    a: 0x80
                }),
            ]
        );
        let [title, paragraph, next, empty] = column.children[..] else {
            panic!("{:?}", column.children);
        };
        let title = tree.node(title).unwrap();
        assert_eq!(title.text, "Title");
        let semantics = title.semantics.as_ref().unwrap();
        assert_eq!(semantics.role, Role::Heading);
        assert_eq!(semantics.label.as_deref(), Some("The title"));
        assert_eq!(
            tree.node(paragraph).unwrap().text,
            "A paragraph, wrapped.\nAnd a \"second\" line."
        );
        let next = tree.node(next).unwrap();
        assert_eq!(next.link.as_deref(), Some("/next?a=b"));
        assert_eq!(next.hover_style, [StyleProp::Opacity(0.5)]);
        assert_eq!(next.active_style, [StyleProp::Opacity(0.25)]);
        assert_eq!(next.style, [StyleProp::Direction(Direction::Row)]);
        assert_eq!(tree.node(next.children[0]).unwrap().text, "Next");
        // Nothing in a document listens: there is nobody to tell.
        assert!(!next.listens_click);
        assert_eq!(tree.node(empty).unwrap().text, "");

        // An empty document is an empty page.
        assert!(body(&tree_of("document 1")).is_empty());
    }

    #[test]
    fn says_what_is_wrong_with_a_document_and_where() {
        let in_body = |body: &str| error_of(&format!("document 1\n{body}"));
        let not_one = "line 1: it does not begin with `document 1`";

        assert_eq!(error_of(""), not_one);
        assert_eq!(error_of("<html>"), not_one);
        assert_eq!(error_of("{\"document\": 1}"), not_one);
        assert_eq!(error_of("document"), not_one);
        assert_eq!(
            error_of("document 2"),
            "line 1: it is version 2, which this browser cannot read"
        );
        assert_eq!(
            in_body("\n\niframe"),
            "line 4: `iframe` is not a kind of node"
        );
        assert_eq!(
            in_body("\"a\nb\"\nbox onclick=x"),
            "line 4: `onclick=x` is not a style"
        );
        assert_eq!(in_body("gap=3"), "line 2: `gap=3` comes before any node");
        assert_eq!(
            in_body("text \"x\" { }"),
            "line 2: a `text` node cannot have children"
        );
        assert_eq!(in_body("{ }"), "line 2: a `{` must follow a node");
        assert_eq!(in_body("box { } }"), "line 2: a `}` closes nothing");
        assert_eq!(in_body("box {\n"), "line 3: a `{` is never closed");
        assert_eq!(in_body("\"abc"), "line 2: a string is never closed");
        assert_eq!(in_body("\"abc\\"), "line 2: a string is never closed");
        assert_eq!(
            in_body("\"a\\tb\""),
            "line 2: `\\t` means nothing in a string"
        );
        assert_eq!(in_body("box role=banner"), "line 2: `banner` is not a role");
        assert_eq!(in_body("box label= box"), "line 2: `label=` has no value");
        assert_eq!(in_body("box label="), "line 2: `label=` has no value");
        assert_eq!(
            in_body("\"\u{0}\" \u{ff}"),
            "line 2: `\u{ff}` is not a kind of node"
        );
        assert_eq!(
            Reader::new()
                .feed(b"document 1 \"\xff\"", true)
                .unwrap_err(),
            "line 1: it is not text (UTF-8)"
        );
        for bad in [
            "background=#ggg",
            "background=#ffff",
            "background=#ééé",
            "background=red",
            "width=wide",
            "width=inf",
            "gap=nan",
            "gap=1e9",
            "gap=",
            "padding=1,2,3",
            "padding=1,,2",
            "text-weight=70000",
            "direction=diagonal",
            "wrap=yes",
            "focus:opacity=1",
            "hover:role=button",
        ] {
            let error = in_body(&format!("box {bad}"));
            // `gap=` waits for a quoted value that never comes.
            let expected = bad != "gap=";
            assert_eq!(
                error.ends_with("is not a style"),
                expected,
                "{bad}: {error}"
            );
        }
    }

    #[test]
    fn documents_are_bounded() {
        let deep = format!("document 1 {}", "box { ".repeat(200));
        assert_eq!(
            error_of(&deep),
            "line 1: nodes are more than 64 deep at this `box`"
        );
        let wide = format!("document 1 {}", "\"\" ".repeat(MAX_NODES));
        assert_eq!(error_of(&wide), "line 1: it has more than 50000 nodes");
    }

    #[test]
    fn a_document_names_its_app_before_its_nodes() {
        let app_of = |document: &str| {
            let mut reader = Reader::new();
            reader
                .feed(document.as_bytes(), true)
                .map(|_| reader.app().cloned())
        };
        let named = |url: &str, start| {
            Ok(Some(AppLine {
                url: url.into(),
                start,
            }))
        };
        assert_eq!(app_of("document 1"), Ok(None));
        assert_eq!(
            app_of("document 1 app a.wasm"),
            named("a.wasm", Start::Load)
        );
        assert_eq!(
            app_of("document 1\napp \"apps/a b.wasm\" start=first-use\n\"Hi\""),
            named("apps/a b.wasm", Start::FirstUse)
        );
        assert_eq!(
            app_of("document 1 app a.wasm start=load box"),
            named("a.wasm", Start::Load)
        );
        // Until what follows it is seen, the line may not be whole.
        let mut reader = Reader::new();
        reader.feed(b"document 1 app a.wasm ", false).unwrap();
        assert_eq!(reader.app(), None);
        reader.feed(b"box ", false).unwrap();
        assert!(reader.app().is_some());

        let error = |document: &str| app_of(document).unwrap_err();
        assert_eq!(
            error("document 1 app"),
            "line 1: `app` does not say where the app is"
        );
        assert_eq!(
            error("document 1 app {"),
            "line 1: `app` does not say where the app is"
        );
        assert_eq!(
            error("document 1 app a.wasm app b.wasm"),
            "line 1: a document names one app"
        );
        assert_eq!(
            error("document 1\nbox\napp a.wasm"),
            "line 3: `app` comes before the document's nodes"
        );
        assert_eq!(
            error("document 1 app a.wasm start=later"),
            "line 1: `start=later` is not `start=load` or `start=first-use`"
        );
    }

    #[test]
    fn nodes_listen_only_when_there_is_an_app_to_tell() {
        let tree = tree_of("document 1 app a.wasm box listens=click,resized,click");
        let node = tree.node(2).unwrap();
        assert!(node.listens_click && node.listens_resized && !node.listens_pointer);
        assert_eq!(
            error_of("document 1 box listens=click"),
            "line 1: `listens=` needs an `app` line, or to be inside a node with `app=`: \
             there is nobody else to tell"
        );
        assert_eq!(
            error_of("document 1 app a.wasm box listens=hover"),
            "line 1: `hover` is not an event to listen for"
        );
    }

    fn islands_of(document: &str) -> Result<Vec<(NodeId, String)>, String> {
        let mut reader = Reader::new();
        reader.feed(document.as_bytes(), true)?;
        let islands = reader.islands().iter();
        Ok(islands
            .map(|island| (island.node, island.url.clone()))
            .collect())
    }

    #[test]
    fn nodes_can_be_given_to_apps() {
        let page = r#"document 1
            "Two counters"
            row {
                box app=a.wasm { "On its way" listens=click }
                scroll app="b c.wasm"
            }
            column app=a.wasm"#;
        // The page is node 1, and nodes are numbered as they are written.
        let named = |node, url: &str| (node, url.to_owned());
        assert_eq!(
            islands_of(page).unwrap(),
            [named(4, "a.wasm"), named(6, "b c.wasm"), named(7, "a.wasm")]
        );
        let tree = tree_of(page);
        assert_eq!(tree.node(4).unwrap().children, [5]);
        assert!(tree.listens(5, EventKind::Click));
        assert_eq!(tree.node(6).unwrap().kind, NodeKind::Scroll);

        // An island is known when its node is, not before.
        let mut reader = Reader::new();
        reader.feed(b"document 1 box app=a.wasm ", false).unwrap();
        assert!(reader.islands().is_empty());
        reader.feed(b"{ ", false).unwrap();
        assert_eq!(reader.islands().len(), 1);
    }

    #[test]
    fn says_what_is_wrong_with_an_app_for_part_of_a_page() {
        let error = |body: &str| islands_of(&format!("document 1 {body}")).unwrap_err();
        let no_inside = "line 1: `app=` goes on a `box`, `row`, `column` or `scroll`: the app \
                         makes what is inside the node, and a `text` node has no inside";
        assert_eq!(error("\"A string\" app=a.wasm"), no_inside);
        assert_eq!(error("text app=a.wasm"), no_inside);
        assert_eq!(
            error("app page.wasm box app=a.wasm"),
            "line 1: a document with an `app` line cannot also give part of its page to an app"
        );
        let nested = "line 1: a node with `app=` cannot be inside another";
        assert_eq!(error("box app=a.wasm { box app=b.wasm }"), nested);
        assert_eq!(
            error("box app=a.wasm { row { \"x\" column { scroll app=b.wasm } } }"),
            nested
        );
        // One after another is not one inside another.
        assert_eq!(
            islands_of("document 1 box app=a.wasm { box { } } box { box app=b.wasm }")
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            error("box app=a.wasm app=b.wasm"),
            "line 1: a node is given to one app"
        );
        assert_eq!(
            error("box app=\"\""),
            "line 1: an app for part of its page is not named"
        );
        assert_eq!(
            error(&format!("box app={}", "a".repeat(3000))),
            "line 1: the address of an app for part of its page is too long"
        );
        let many = |count: usize| format!("document 1 {}", "box app=a.wasm ".repeat(count));
        assert_eq!(islands_of(&many(16)).unwrap().len(), 16);
        assert_eq!(
            islands_of(&many(17)).unwrap_err(),
            "line 1: it has more than 16 apps for parts of its page"
        );

        // Only what is inside such a node has an app to tell.
        let nobody = "line 1: `listens=` needs an `app` line, or to be inside a node with \
                      `app=`: there is nobody else to tell";
        assert_eq!(error("box app=a.wasm { } \"x\" listens=click"), nobody);
        assert_eq!(error("box app=a.wasm listens=click"), nobody);
        assert_eq!(error("box listens=click app=a.wasm"), nobody);
    }
}
