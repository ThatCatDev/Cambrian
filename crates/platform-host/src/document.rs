//! Documents: a page described as data, with no code behind it.
//!
//! A document is the same tree an app builds, written down as JSON. The
//! browser reads it once and shows it; nothing in it runs. It is served as
//! [`MEDIA_TYPE`].
//!
//! ```json
//! {
//!   "document": 1,
//!   "body": {
//!     "kind": "column",
//!     "style": { "gap": 12, "padding": 24, "max-width": 640 },
//!     "children": [
//!       { "kind": "text", "text": "A heading", "role": "heading",
//!         "style": { "text-size": 28, "text-weight": 700 } },
//!       "A paragraph is just a string.",
//!       { "kind": "text", "text": "A link", "link": "/elsewhere",
//!         "style": { "text-color": "#2f6fb5" },
//!         "hover": { "text-color": "#3b82d0" } }
//!     ]
//!   }
//! }
//! ```
//!
//! A node is a string (a run of text) or an object with a `kind` of `box`,
//! `row`, `column`, `scroll` or `text`, and optionally `text`, `style`,
//! `hover`, `active`, `role`, `label`, `link` and `children`. Style names and
//! values are those of `wit/ui.wit`: lengths are numbers of pixels, a
//! percentage such as `"50%"`, or `"auto"`; colours are `"#rgb"`,
//! `"#rrggbb"` or `"#rrggbbaa"`; padding and margin are one number, `[vertical,
//! horizontal]` or `[top, right, bottom, left]`. A name this does not know is
//! an error, so that a misspelling is not silently ignored.
//!
//! The body is placed in a page that scrolls when it is too long.

use serde_json::{Map, Value};

use crate::tree::{Mutation, NodeId, ROOT};
use crate::{
    Align, Color, Cursor, Direction, Edges, InteractionState, Justify, Length, NodeKind, Role,
    Semantics, StyleProp, TextAlign,
};

/// The media type a document is served as.
pub const MEDIA_TYPE: &str = "application/vnd.browser.document+json";
/// The largest document accepted, in bytes.
pub const MAX_SIZE: usize = 4 << 20;
/// The most nodes in a document.
const MAX_NODES: usize = 50_000;
/// The only version of the format there is.
const VERSION: u64 = 1;

/// Turns a document into the changes that build its tree, or says what is
/// wrong with it.
pub fn to_mutations(bytes: &[u8]) -> Result<Vec<Mutation>, String> {
    if bytes.len() > MAX_SIZE {
        return Err("it is too large".into());
    }
    // The parser refuses nesting deeper than 128 levels itself.
    let document: Value =
        serde_json::from_slice(bytes).map_err(|error| format!("it is not valid JSON: {error}"))?;
    let document = document.as_object().ok_or("it is not a JSON object")?;
    only_keys(document, &["document", "body"], "the document")?;
    match document.get("document").and_then(Value::as_u64) {
        Some(VERSION) => {}
        Some(other) => {
            return Err(format!(
                "it is version {other}, which this browser cannot read"
            ));
        }
        None => return Err("it does not say `\"document\": 1`".into()),
    }
    let body = document.get("body").ok_or("it has no `body`")?;

    let mut builder = Builder {
        batch: Vec::new(),
        next: ROOT,
    };
    // The page: fills the window and scrolls.
    let page = builder.create(NodeKind::Scroll);
    builder.batch.push(Mutation::SetStyle {
        id: page,
        style: vec![
            StyleProp::Direction(Direction::Column),
            StyleProp::Width(Length::Fraction(1.0)),
            StyleProp::Height(Length::Fraction(1.0)),
        ],
    });
    let body = builder.node(body)?;
    builder.append(page, body);
    builder.append(ROOT, page);
    Ok(builder.batch)
}

struct Builder {
    batch: Vec<Mutation>,
    next: NodeId,
}

impl Builder {
    fn create(&mut self, kind: NodeKind) -> NodeId {
        self.next += 1;
        self.batch.push(Mutation::CreateNode {
            id: self.next,
            kind,
        });
        self.next
    }

    fn append(&mut self, parent: NodeId, child: NodeId) {
        self.batch.push(Mutation::AppendChild { parent, child });
    }

    fn text(&mut self, text: &str) -> NodeId {
        let id = self.create(NodeKind::Text);
        self.batch.push(Mutation::SetText {
            id,
            text: text.to_owned(),
        });
        id
    }

    fn node(&mut self, value: &Value) -> Result<NodeId, String> {
        if self.next as usize >= MAX_NODES {
            return Err(format!("it has more than {MAX_NODES} nodes"));
        }
        let node = match value {
            Value::String(text) => return Ok(self.text(text)),
            Value::Object(node) => node,
            _ => return Err("a node must be a string or an object".into()),
        };
        const KEYS: [&str; 9] = [
            "kind", "text", "style", "hover", "active", "role", "label", "link", "children",
        ];
        only_keys(node, &KEYS, "a node")?;

        let kind = string(node, "kind")?.unwrap_or("box");
        let (node_kind, direction) = match kind {
            "box" => (NodeKind::Box, None),
            "row" => (NodeKind::Box, Some(Direction::Row)),
            "column" => (NodeKind::Box, Some(Direction::Column)),
            "scroll" => (NodeKind::Scroll, Some(Direction::Column)),
            "text" => (NodeKind::Text, None),
            other => return Err(format!("`{other}` is not a kind of node")),
        };
        let id = self.create(node_kind);

        let text = string(node, "text")?;
        let children = match node.get("children") {
            None => &[][..],
            Some(Value::Array(children)) => children,
            Some(_) => return Err("`children` must be a list".into()),
        };
        if node_kind == NodeKind::Text {
            if !children.is_empty() {
                return Err("a `text` node cannot have children".into());
            }
            self.batch.push(Mutation::SetText {
                id,
                text: text.unwrap_or("").to_owned(),
            });
        } else if text.is_some() {
            return Err(format!(
                "a `{kind}` node cannot have `text`; put a string in its children"
            ));
        }

        let mut style: Vec<StyleProp> = direction.map(StyleProp::Direction).into_iter().collect();
        style.extend(style_of(node, "style")?);
        if !style.is_empty() {
            self.batch.push(Mutation::SetStyle { id, style });
        }
        for (key, state) in [
            ("hover", InteractionState::Hover),
            ("active", InteractionState::Active),
        ] {
            let style = style_of(node, key)?;
            if !style.is_empty() {
                self.batch
                    .push(Mutation::SetStateStyle { id, state, style });
            }
        }

        let role = string(node, "role")?.map(role).transpose()?;
        let label = string(node, "label")?.map(str::to_owned);
        if role.is_some() || label.is_some() {
            let semantics = Semantics {
                role: role.unwrap_or(Role::None),
                label,
            };
            self.batch.push(Mutation::SetSemantics { id, semantics });
        }
        if let Some(url) = string(node, "link")? {
            self.batch.push(Mutation::SetLink {
                id,
                url: Some(url.to_owned()),
            });
        }

        for child in children {
            let child = self.node(child)?;
            self.append(id, child);
        }
        Ok(id)
    }
}

fn only_keys(object: &Map<String, Value>, known: &[&str], what: &str) -> Result<(), String> {
    match object.keys().find(|key| !known.contains(&key.as_str())) {
        Some(key) => Err(format!("{what} cannot have `{key}`")),
        None => Ok(()),
    }
}

fn string<'a>(object: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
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

fn style_of(node: &Map<String, Value>, key: &str) -> Result<Vec<StyleProp>, String> {
    let style = match node.get(key) {
        None => return Ok(Vec::new()),
        Some(Value::Object(style)) => style,
        Some(_) => return Err(format!("`{key}` must be an object")),
    };
    style
        .iter()
        .map(|(name, value)| {
            style_prop(name, value).ok_or_else(|| format!("`{name}: {value}` is not a style"))
        })
        .collect()
}

fn style_prop(name: &str, value: &Value) -> Option<StyleProp> {
    let word = || value.as_str();
    Some(match name {
        "direction" => StyleProp::Direction(match word()? {
            "row" => Direction::Row,
            "column" => Direction::Column,
            _ => return None,
        }),
        "wrap" => StyleProp::Wrap(value.as_bool()?),
        "justify" => StyleProp::Justify(match word()? {
            "start" => Justify::Start,
            "center" => Justify::Center,
            "end" => Justify::End,
            "space-between" => Justify::SpaceBetween,
            "space-around" => Justify::SpaceAround,
            _ => return None,
        }),
        "align-items" => StyleProp::AlignItems(match word()? {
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
        "cursor" => StyleProp::Cursor(match word()? {
            "default" => Cursor::Default,
            "pointer" => Cursor::Pointer,
            "text" => Cursor::Text,
            _ => return None,
        }),
        "text-color" => StyleProp::TextColor(color(value)?),
        "text-size" => StyleProp::TextSize(number(value)?),
        "text-weight" => StyleProp::TextWeight(u16::try_from(value.as_u64()?).ok()?),
        "text-align" => StyleProp::TextAlign(match word()? {
            "start" => TextAlign::Start,
            "center" => TextAlign::Center,
            "end" => TextAlign::End,
            _ => return None,
        }),
        _ => return None,
    })
}

fn number(value: &Value) -> Option<f32> {
    value.as_f64().map(|number| number as f32)
}

fn length(value: &Value) -> Option<Length> {
    if let Some(pixels) = number(value) {
        return Some(Length::Px(pixels));
    }
    match value.as_str()? {
        "auto" => Some(Length::Auto),
        percentage => {
            let percent: f32 = percentage.strip_suffix('%')?.trim().parse().ok()?;
            Some(Length::Fraction(percent / 100.0))
        }
    }
}

fn edges(value: &Value) -> Option<Edges> {
    let sides = |top, right, bottom, left| Edges {
        top,
        right,
        bottom,
        left,
    };
    if let Some(all) = number(value) {
        return Some(sides(all, all, all, all));
    }
    let numbers: Vec<f32> = value
        .as_array()?
        .iter()
        .map(number)
        .collect::<Option<_>>()?;
    match numbers[..] {
        [vertical, horizontal] => Some(sides(vertical, horizontal, vertical, horizontal)),
        [top, right, bottom, left] => Some(sides(top, right, bottom, left)),
        _ => None,
    }
}

fn color(value: &Value) -> Option<Color> {
    let hex = value.as_str()?.strip_prefix('#')?;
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

    fn tree_of(document: &str) -> Tree {
        let mut tree = Tree::new();
        tree.apply(to_mutations(document.as_bytes()).unwrap())
            .unwrap();
        tree
    }

    fn error_of(document: &str) -> String {
        to_mutations(document.as_bytes()).unwrap_err()
    }

    /// The body of a document's tree: the page's only child.
    fn body(tree: &Tree) -> NodeId {
        let page = tree.node(ROOT).unwrap().children[0];
        assert_eq!(tree.node(page).unwrap().kind, NodeKind::Scroll);
        tree.node(page).unwrap().children[0]
    }

    #[test]
    fn a_document_becomes_the_tree_it_describes() {
        let tree = tree_of(
            r##"{
              "document": 1,
              "body": {
                "kind": "column",
                "style": { "gap": 12, "padding": [8, 16], "max-width": "50%",
                           "background": "#fff", "text-color": "#11223380" },
                "children": [
                  { "kind": "text", "text": "Title", "role": "heading", "label": "The title" },
                  "A paragraph.",
                  { "kind": "row", "link": "/next", "hover": { "opacity": 0.5 },
                    "children": ["Next"] }
                ]
              }
            }"##,
        );
        let body = tree.node(body(&tree)).unwrap();
        assert_eq!(body.kind, NodeKind::Box);
        assert_eq!(
            body.style,
            [
                StyleProp::Direction(Direction::Column),
                // In the order the document gives them.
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
        let [title, paragraph, next] = body.children[..] else {
            panic!("{:?}", body.children);
        };
        let title = tree.node(title).unwrap();
        assert_eq!(title.text, "Title");
        let semantics = title.semantics.as_ref().unwrap();
        assert_eq!(semantics.role, Role::Heading);
        assert_eq!(semantics.label.as_deref(), Some("The title"));
        assert_eq!(tree.node(paragraph).unwrap().text, "A paragraph.");
        let next = tree.node(next).unwrap();
        assert_eq!(next.link.as_deref(), Some("/next"));
        assert_eq!(next.hover_style, [StyleProp::Opacity(0.5)]);
        assert_eq!(next.style, [StyleProp::Direction(Direction::Row)]);
        // Nothing in a document listens: there is nobody to tell.
        assert!(!next.listens_click);
    }

    #[test]
    fn says_what_is_wrong_with_a_document() {
        let with_body = |body: &str| error_of(&format!(r#"{{"document": 1, "body": {body}}}"#));

        assert!(error_of("<html>").starts_with("it is not valid JSON"));
        assert_eq!(error_of("[]"), "it is not a JSON object");
        assert_eq!(
            error_of(r#"{"body": ""}"#),
            "it does not say `\"document\": 1`"
        );
        assert_eq!(
            error_of(r#"{"document": 2, "body": ""}"#),
            "it is version 2, which this browser cannot read"
        );
        assert_eq!(error_of(r#"{"document": 1}"#), "it has no `body`");
        assert_eq!(
            error_of(r#"{"document": 1, "body": "", "script": "x"}"#),
            "the document cannot have `script`"
        );
        assert_eq!(with_body("7"), "a node must be a string or an object");
        assert_eq!(
            with_body(r#"{"kind": "iframe"}"#),
            "`iframe` is not a kind of node"
        );
        assert_eq!(
            with_body(r#"{"onclick": "x"}"#),
            "a node cannot have `onclick`"
        );
        assert_eq!(
            with_body(r#"{"kind": "text", "children": ["x"]}"#),
            "a `text` node cannot have children"
        );
        assert_eq!(
            with_body(r#"{"text": "x"}"#),
            "a `box` node cannot have `text`; put a string in its children"
        );
        assert_eq!(with_body(r#"{"role": "banner"}"#), "`banner` is not a role");
        assert_eq!(
            with_body(r##"{"style": {"colour": "#fff"}}"##),
            "`colour: \"#fff\"` is not a style"
        );
        for bad in [
            r##"{"background": "#ggg"}"##,
            r##"{"background": "#ffff"}"##,
            r##"{"background": "#ééé"}"##,
            r#"{"background": "red"}"#,
            r#"{"width": "wide"}"#,
            r#"{"padding": [1, 2, 3]}"#,
            r#"{"text-weight": 70000}"#,
            r#"{"direction": "diagonal"}"#,
            r#"{"gap": "12"}"#,
        ] {
            let error = with_body(&format!(r#"{{"style": {bad}}}"#));
            assert!(error.ends_with("is not a style"), "{bad}: {error}");
        }
    }

    #[test]
    fn documents_are_bounded() {
        let deep = format!(
            r#"{{"document": 1, "body": {}""{}}}"#,
            r#"{"children": ["#.repeat(200),
            "]}".repeat(200)
        );
        assert!(
            error_of(&deep).starts_with("it is not valid JSON"),
            "{}",
            error_of(&deep)
        );

        let wide = format!(
            r#"{{"document": 1, "body": {{"children": [{}""]}}}}"#,
            r#""","#.repeat(MAX_NODES)
        );
        assert_eq!(error_of(&wide), "it has more than 50000 nodes");

        let large = format!(r#"{{"document": 1, "body": "{}"}}"#, "x".repeat(MAX_SIZE));
        assert_eq!(error_of(&large), "it is too large");
    }
}
