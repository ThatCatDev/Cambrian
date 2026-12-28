//! Documents: a page described as data, with no code behind it.
//!
//! A document is the tree an app would build, written down. Nothing in it
//! runs. There are two ways to write one down, and both are read as they
//! arrive, so that the top of a page is shown while the rest is on its way:
//!
//! - [`Format::Text`], served as [`TEXT_MEDIA_TYPE`]: markup that people
//!   write (see [`markup`]).
//! - [`Format::Stream`], served as [`STREAM_MEDIA_TYPE`]: the changes that
//!   build the tree, in binary, batch by batch (see [`stream`]). It is what
//!   the markup compiles to, and what an app's commits would look like
//!   recorded.
//!
//! Whichever it is, a document is read in the app process, where a flaw in
//! the reading could reach nothing.

pub mod markup;
pub mod stream;

use serde::{Deserialize, Serialize};

use crate::tree::Mutation;

/// The media type of a document written as markup.
pub const TEXT_MEDIA_TYPE: &str = "text/vnd.browser.document";
/// The media type of a document written as a stream of changes.
pub const STREAM_MEDIA_TYPE: &str = "application/vnd.browser.document-stream";
/// The largest document accepted, in bytes.
pub const MAX_SIZE: usize = 4 << 20;

/// How a document is written down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Text,
    Stream,
}

impl Format {
    /// The format a media type names, if it is a document's.
    pub fn of_media_type(media_type: &str) -> Option<Self> {
        if media_type.eq_ignore_ascii_case(TEXT_MEDIA_TYPE) {
            Some(Self::Text)
        } else if media_type.eq_ignore_ascii_case(STREAM_MEDIA_TYPE) {
            Some(Self::Stream)
        } else {
            None
        }
    }
}

/// Reads a document piece by piece, giving the changes that build its tree
/// as soon as they are known. Each batch is one commit.
pub struct Reader {
    format: Inner,
    /// How many bytes have been given so far.
    size: usize,
}

enum Inner {
    Text(Box<markup::Reader>),
    Stream(stream::Reader),
}

impl Reader {
    pub fn new(format: Format) -> Self {
        Self {
            format: match format {
                Format::Text => Inner::Text(Box::new(markup::Reader::new())),
                Format::Stream => Inner::Stream(stream::Reader::new()),
            },
            size: 0,
        }
    }

    /// Takes the next piece of the document, wherever it happens to be cut.
    /// After an error the reader must not be used again.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Vec<Mutation>>, String> {
        self.size += bytes.len();
        if self.size > MAX_SIZE {
            return Err("it is too large".into());
        }
        match &mut self.format {
            Inner::Text(reader) => reader.feed(bytes, false),
            Inner::Stream(reader) => reader.feed(bytes),
        }
    }

    /// Says that the document has ended, and gives what was left to give.
    pub fn finish(mut self) -> Result<Vec<Vec<Mutation>>, String> {
        match &mut self.format {
            Inner::Text(reader) => reader.feed(&[], true),
            Inner::Stream(reader) => reader.finish().map(|()| Vec::new()),
        }
    }
}

/// Reads a whole document at once.
pub fn read(format: Format, bytes: &[u8]) -> Result<Vec<Vec<Mutation>>, String> {
    let mut reader = Reader::new(format);
    let mut batches = reader.feed(bytes)?;
    batches.extend(reader.finish()?);
    Ok(batches)
}

/// How much markup goes into each batch of a compiled document, in bytes.
/// Each batch is shown as it arrives, so this is how finely a page appears.
const COMPILED_PIECE: usize = 2048;

/// Compiles a document written as markup into a stream of changes.
pub fn compile(markup: &[u8]) -> Result<Vec<u8>, String> {
    compile_in_pieces(markup, COMPILED_PIECE)
}

fn compile_in_pieces(markup: &[u8], size: usize) -> Result<Vec<u8>, String> {
    let mut reader = Reader::new(Format::Text);
    let mut batches = Vec::new();
    for piece in markup.chunks(size) {
        batches.extend(reader.feed(piece)?);
    }
    batches.extend(reader.finish()?);
    Ok(stream::encode(&batches))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NodeKind, ROOT, Tree};

    const PAGE: &str = r##"document 1
// A small page.
column gap=12 padding=8,16 {
    "Title" role=heading text-size=28
    "A paragraph that is
     written over two lines."
    row link=/next hover:opacity=0.5 { "Next" }
}
"##;

    fn tree_of(batches: Vec<Vec<Mutation>>) -> Tree {
        let mut tree = Tree::new();
        for batch in batches {
            tree.apply(batch).unwrap();
        }
        tree
    }

    /// Every node of a tree with what it holds, in document order.
    fn outline(tree: &Tree) -> Vec<String> {
        fn walk(tree: &Tree, id: crate::NodeId, depth: usize, lines: &mut Vec<String>) {
            let node = tree.node(id).unwrap();
            lines.push(format!(
                "{depth} {:?} {:?} {:?} {:?} {:?} {:?}",
                node.kind, node.text, node.style, node.hover_style, node.semantics, node.link
            ));
            for &child in &node.children {
                walk(tree, child, depth + 1, lines);
            }
        }
        let mut lines = Vec::new();
        walk(tree, ROOT, 0, &mut lines);
        lines
    }

    #[test]
    fn both_formats_build_the_same_tree_however_they_are_cut_up() {
        let whole = read(Format::Text, PAGE.as_bytes()).unwrap();
        let expected = outline(&tree_of(whole.clone()));
        assert_eq!(expected.len(), 7, "{expected:#?}");

        // The markup compiled to a stream of changes says the same thing.
        let compiled = compile_in_pieces(PAGE.as_bytes(), 40).unwrap();
        let from_stream = read(Format::Stream, &compiled).unwrap();
        assert!(from_stream.len() > 3, "{} batches", from_stream.len());
        assert_eq!(outline(&tree_of(from_stream)), expected);
        assert_eq!(
            compile(b"document 1 box {").unwrap_err(),
            "line 1: a `{` is never closed"
        );

        // Cut anywhere, including inside a word, a string or a length.
        for (format, bytes) in [
            (Format::Text, PAGE.as_bytes()),
            (Format::Stream, &compiled[..]),
        ] {
            for size in [1, 2, 3, 7, 64] {
                let mut reader = Reader::new(format);
                let mut tree = Tree::new();
                let mut commits = 0;
                for piece in bytes.chunks(size) {
                    for batch in reader.feed(piece).unwrap() {
                        // What has arrived so far is always a tree that
                        // can be shown.
                        tree.apply(batch).unwrap();
                        commits += 1;
                    }
                }
                for batch in reader.finish().unwrap() {
                    tree.apply(batch).unwrap();
                    commits += 1;
                }
                assert_eq!(outline(&tree), expected, "{format:?} in pieces of {size}");
                if size == 1 {
                    assert!(commits > 1, "{format:?} came all at once");
                }
            }
        }
    }

    #[test]
    fn the_top_of_a_page_is_there_before_the_rest_arrives() {
        let mut reader = Reader::new(Format::Text);
        // A node is known to be finished when the next thing begins.
        let cut = PAGE.find("row").unwrap();
        let mut tree = tree_of(reader.feed(&PAGE.as_bytes()[..cut]).unwrap());
        let texts = |tree: &Tree| -> Vec<String> {
            let lines = outline(tree);
            lines
                .into_iter()
                .filter(|line| line.contains("Text"))
                .collect()
        };
        assert_eq!(texts(&tree).len(), 1);
        assert!(texts(&tree)[0].contains("Title"));
        // The page it sits in scrolls.
        let page = tree.node(ROOT).unwrap().children[0];
        assert_eq!(tree.node(page).unwrap().kind, NodeKind::Scroll);

        for batch in reader.feed(&PAGE.as_bytes()[cut..]).unwrap() {
            tree.apply(batch).unwrap();
        }
        assert_eq!(texts(&tree).len(), 3);
    }

    #[test]
    fn documents_are_bounded() {
        let mut reader = Reader::new(Format::Text);
        reader.feed(b"document 1 \"").unwrap();
        let piece = vec![b'x'; 1 << 20];
        let outcome = (0..5).try_for_each(|_| reader.feed(&piece).map(|_| ()));
        assert_eq!(outcome.unwrap_err(), "it is too large");

        assert_eq!(
            Format::of_media_type("Text/Vnd.Browser.Document"),
            Some(Format::Text)
        );
        assert_eq!(
            Format::of_media_type("application/vnd.browser.document-stream"),
            Some(Format::Stream)
        );
        assert_eq!(Format::of_media_type("application/json"), None);
    }
}
