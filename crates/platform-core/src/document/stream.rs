//! A document as a stream of changes: the batches that build its tree, in
//! binary, one after another.
//!
//! ```text
//! "\0changes"            eight bytes that say what this is
//! 2                      one byte: the version
//! then any number of frames, each
//!   length               four bytes, little-endian
//!   frame                `length` bytes: a batch of changes, the
//!                        document's app line, a recording, or an island
//! ```
//!
//! A batch is applied whole, as an app's commit is, so whoever writes the
//! stream decides what appears together. The changes are those of
//! `wit/ui.wit` (create a node, set its text, its style, append it, and so
//! on), encoded as the browser encodes them between its own processes.
//!
//! The app line (`super::AppLine`) comes at most once and before any
//! changes. Without one a document cannot listen for events: there is
//! nobody to tell.
//!
//! A recording (`crate::replay::Recording`) is what the app was told when
//! the page was rendered ahead of time, to be told again when it starts
//! here. It comes at most once, in a document that names an app.
//!
//! An island (`super::Island`) gives one node to an app. There are at most
//! sixteen, each for a different node, and none in a document with an app
//! line. One may come before the changes that make its node; whether the
//! node is one an app can be given is checked when the document is whole
//! (`super::check_islands`). Nodes may listen once an island has been named.
//!
//! A frame can instead say where the document's events are posted
//! (`super::markup` describes them), once and before any changes. Nodes
//! may then listen for `click` and `text-changed`, and the server is told of
//! a node by its number. A stream need never end: each frame is shown as it
//! arrives.
//!
//! Version 1, still read, is the same with every frame a batch of changes.
//!
//! The encoding follows the browser's own types and will change when they
//! do; the version says which it is.

use serde::{Deserialize, Serialize};

use super::{AppLine, Island};
use crate::EventKind;
use crate::replay::Recording;
use crate::tree::Mutation;

const MAGIC: &[u8; 8] = b"\0changes";
/// The version written. Version 1 is read too.
const VERSION: u8 = 2;
const HEADER: usize = MAGIC.len() + 1;

/// One frame of a version 2 stream.
#[derive(Serialize, Deserialize)]
enum Frame {
    Changes(Vec<Mutation>),
    App(AppLine),
    Recording(Recording),
    Island(Island),
    /// Where events are posted: an address at the document's own origin,
    /// written from the root.
    Events(String),
}

pub struct Reader {
    /// Bytes that have arrived and are not yet a whole header or frame.
    buffer: Vec<u8>,
    /// The stream's version, once its header has been read.
    version: Option<u8>,
    app: Option<AppLine>,
    recording: Option<Recording>,
    /// Whether any changes have been read.
    changed: bool,
    islands: Vec<Island>,
    events: Option<String>,
}

impl Reader {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            version: None,
            app: None,
            recording: None,
            changed: false,
            islands: Vec::new(),
            events: None,
        }
    }

    pub fn events(&self) -> Option<&str> {
        self.events.as_deref()
    }

    /// The recording the document carries, if it has been read. It is
    /// given once.
    pub fn take_recording(&mut self) -> Option<Recording> {
        self.recording.take()
    }

    pub fn app(&self) -> Option<&AppLine> {
        self.app.as_ref()
    }

    pub fn islands(&self) -> &[Island] {
        &self.islands
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Vec<Mutation>>, String> {
        self.buffer.extend_from_slice(bytes);
        let mut batches = Vec::new();
        let mut at = 0;
        if self.version.is_none() {
            // Said as soon as it is known, not once nine bytes are in.
            let seen = self.buffer.len().min(MAGIC.len());
            if self.buffer[..seen] != MAGIC[..seen] {
                return Err("it is not a stream of changes".into());
            }
            let Some(&version) = self.buffer.get(MAGIC.len()) else {
                return Ok(batches);
            };
            if !(1..=VERSION).contains(&version) {
                return Err(format!(
                    "it is version {version}, which this browser cannot read"
                ));
            }
            self.version = Some(version);
            at = HEADER;
        }
        while let Some(length) = self.buffer.get(at..at + 4) {
            let length = u32::from_le_bytes([length[0], length[1], length[2], length[3]]) as usize;
            if length > super::MAX_SIZE {
                return Err("it is too large".into());
            }
            let Some(batch) = self.buffer.get(at + 4..at + 4 + length) else {
                break;
            };
            let frame = match self.version {
                Some(1) => Frame::Changes(decode(batch)?),
                _ => decode(batch)?,
            };
            match frame {
                Frame::Changes(batch) => {
                    let listens = |change: &Mutation| {
                        matches!(change, Mutation::Listen { .. } | Mutation::Unlisten { .. })
                    };
                    let nobody =
                        self.app.is_none() && self.islands.is_empty() && self.events.is_none();
                    if nobody && batch.iter().any(listens) {
                        return Err(
                            "it listens for events, which a document with no app cannot".into()
                        );
                    }
                    let untold = |change: &Mutation| {
                        matches!(change, Mutation::Listen { kind, .. }
                            if !matches!(kind, EventKind::Click | EventKind::TextChanged))
                    };
                    if self.events.is_some() && batch.iter().any(untold) {
                        return Err(
                            "it listens for more than `click` and `text-changed`, which are all \
                             that a document's server is told of"
                                .into(),
                        );
                    }
                    self.changed = true;
                    batches.push(batch);
                }
                Frame::Events(_) if self.events.is_some() => {
                    return Err("it says more than once where its events go".into());
                }
                Frame::Events(_) if self.changed => {
                    return Err("it says where its events go after its changes have begun".into());
                }
                Frame::Events(_) if self.app.is_some() || !self.islands.is_empty() => {
                    return Err(super::EVENTS_AND_APPS.into());
                }
                Frame::Events(url) => {
                    let from_root = url.starts_with('/') && !url.starts_with("//");
                    if !from_root || url.len() > 2048 || url.chars().any(char::is_whitespace) {
                        return Err("its events go to an address that is not its own".into());
                    }
                    self.events = Some(url);
                }
                Frame::App(_) | Frame::Island(_) if self.events.is_some() => {
                    return Err(super::EVENTS_AND_APPS.into());
                }
                Frame::App(_) if self.app.is_some() => {
                    return Err("it names more than one app".into());
                }
                Frame::App(_) if self.changed => {
                    return Err("it names its app after its changes have begun".into());
                }
                Frame::App(_) if !self.islands.is_empty() => {
                    return Err(super::APP_LINE_AND_ISLANDS.into());
                }
                Frame::App(app) => {
                    app.check()?;
                    self.app = Some(app);
                }
                Frame::Recording(_) if self.app.is_none() => {
                    return Err("it has a recording but names no app".into());
                }
                Frame::Recording(_) if self.recording.is_some() => {
                    return Err("it has more than one recording".into());
                }
                Frame::Recording(recording) => {
                    recording.check()?;
                    self.recording = Some(recording);
                }
                Frame::Island(_) if self.app.is_some() => {
                    return Err(super::APP_LINE_AND_ISLANDS.into());
                }
                Frame::Island(island) => {
                    island.check()?;
                    if self.islands.iter().any(|other| other.node == island.node) {
                        let node = island.node;
                        return Err(format!("it gives node {node} to more than one app"));
                    }
                    if self.islands.len() >= super::MAX_ISLANDS {
                        return Err(too_many_islands());
                    }
                    self.islands.push(island);
                }
            }
            at += 4 + length;
        }
        self.buffer.drain(..at);
        Ok(batches)
    }

    pub fn finish(&mut self) -> Result<(), String> {
        if self.version.is_none() {
            return Err("it is not a stream of changes".into());
        }
        match self.buffer.is_empty() {
            true => Ok(()),
            false => Err("it ends in the middle of a batch of changes".into()),
        }
    }
}

/// Reads one frame's bytes as what that version of the stream holds there.
fn decode<T: for<'a> Deserialize<'a>>(bytes: &[u8]) -> Result<T, String> {
    let unreadable = || "it has a batch of changes that cannot be read".to_owned();
    let (frame, rest) = postcard::take_from_bytes::<T>(bytes).map_err(|_| unreadable())?;
    match rest.is_empty() {
        true => Ok(frame),
        false => Err(unreadable()),
    }
}

pub(super) fn too_many_islands() -> String {
    let most = super::MAX_ISLANDS;
    format!("it has more than {most} apps for parts of its page")
}

/// The start of a stream that says where its events go, for a server that
/// then writes frames for as long as it likes ([`frame`]).
pub fn begin_live(events: &str) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.push(VERSION);
    bytes.extend(framed(&Frame::Events(events.to_owned())));
    bytes
}

/// One batch of changes as a frame of a stream.
pub fn frame(batch: &[Mutation]) -> Vec<u8> {
    framed(&Frame::Changes(batch.to_vec()))
}

fn framed(frame: &Frame) -> Vec<u8> {
    // Encoding these types to memory has no way to fail.
    let frame = postcard::to_allocvec(frame).unwrap_or_default();
    let mut bytes = (frame.len() as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(&frame);
    bytes
}

/// Writes a document down as a stream: the app it names, if any, then its
/// batches of changes.
pub fn encode(app: Option<&AppLine>, batches: &[Vec<Mutation>]) -> Vec<u8> {
    encode_all(app, None, &[], batches)
}

/// Writes a document down as [`encode`] does, with what its app was told
/// when the page was rendered.
pub fn encode_rendered(
    app: Option<&AppLine>,
    recording: Option<&Recording>,
    batches: &[Vec<Mutation>],
) -> Vec<u8> {
    encode_all(app, recording, &[], batches)
}

/// Writes a document down as a stream: the app it names or its islands,
/// then its batches of changes. The islands come first so that whoever
/// reads the stream can fetch their apps while the page arrives.
pub fn encode_document(
    app: Option<&AppLine>,
    islands: &[Island],
    batches: &[Vec<Mutation>],
) -> Vec<u8> {
    encode_all(app, None, islands, batches)
}

fn encode_all(
    app: Option<&AppLine>,
    recording: Option<&Recording>,
    islands: &[Island],
    batches: &[Vec<Mutation>],
) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.push(VERSION);
    let mut write = |frame: &Frame| {
        // Encoding these types to memory has no way to fail.
        let frame = postcard::to_allocvec(frame).unwrap_or_default();
        bytes.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&frame);
    };
    if let Some(app) = app {
        write(&Frame::App(app.clone()));
    }
    if let Some(recording) = recording.filter(|recording| !recording.is_empty()) {
        write(&Frame::Recording(recording.clone()));
    }
    for island in islands {
        write(&Frame::Island(island.clone()));
    }
    for batch in batches {
        write(&Frame::Changes(batch.clone()));
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NodeKind;

    fn read(bytes: &[u8]) -> Result<Vec<Vec<Mutation>>, String> {
        let mut reader = Reader::new();
        let batches = reader.feed(bytes)?;
        reader.finish()?;
        Ok(batches)
    }

    #[test]
    fn a_stream_gives_back_the_batches_it_was_written_from() {
        let batches = vec![
            vec![
                Mutation::CreateNode {
                    id: 1,
                    kind: NodeKind::Text,
                },
                Mutation::SetText {
                    id: 1,
                    text: "Hello".into(),
                },
            ],
            vec![],
            vec![Mutation::AppendChild {
                parent: 0,
                child: 1,
            }],
        ];
        assert_eq!(read(&encode(None, &batches)).unwrap(), batches);
        assert_eq!(read(&encode(None, &[])).unwrap(), [] as [Vec<Mutation>; 0]);
    }

    #[test]
    fn says_what_is_wrong_with_a_stream() {
        let good = encode(None, &[vec![Mutation::Remove { id: 4 }]]);
        let not_one = "it is not a stream of changes";
        assert_eq!(read(b"").unwrap_err(), not_one);
        assert_eq!(read(b"\0chan").unwrap_err(), not_one);
        // Known from the first byte that differs.
        assert_eq!(Reader::new().feed(b"<").unwrap_err(), not_one);
        assert_eq!(read(b"\0asm\x01\0\0\0").unwrap_err(), not_one);
        assert_eq!(
            read(b"\0changes\x07").unwrap_err(),
            "it is version 7, which this browser cannot read"
        );
        assert_eq!(
            read(&good[..good.len() - 1]).unwrap_err(),
            "it ends in the middle of a batch of changes"
        );
        assert_eq!(
            read(&[&good[..], &[1, 0]].concat()).unwrap_err(),
            "it ends in the middle of a batch of changes"
        );
        assert_eq!(
            read(b"\0changes\x01\xff\xff\xff\xff").unwrap_err(),
            "it is too large"
        );
        let unreadable = "it has a batch of changes that cannot be read";
        // Not changes at all, and changes with something after them.
        assert_eq!(
            read(b"\0changes\x01\x03\0\0\0\x01\xee\xee").unwrap_err(),
            unreadable
        );
        let mut padded = encode(None, &[vec![]]);
        padded[HEADER] += 1;
        padded.push(0);
        assert_eq!(read(&padded).unwrap_err(), unreadable);
        // A list that claims far more changes than there are bytes.
        assert_eq!(
            read(b"\0changes\x01\x05\0\0\0\xff\xff\xff\xff\x0f").unwrap_err(),
            unreadable
        );

        let listening = encode(
            None,
            &[vec![Mutation::Listen {
                id: 1,
                kind: EventKind::Click,
            }]],
        );
        assert_eq!(
            read(&listening).unwrap_err(),
            "it listens for events, which a document with no app cannot"
        );
    }

    fn app(url: &str) -> AppLine {
        AppLine {
            url: url.into(),
            start: crate::document::Start::FirstUse,
        }
    }

    /// One frame as version 2 writes it.
    fn frame(frame: &Frame) -> Vec<u8> {
        let frame = postcard::to_allocvec(frame).unwrap();
        [&(frame.len() as u32).to_le_bytes()[..], &frame].concat()
    }

    #[test]
    fn a_stream_can_name_an_app_and_then_listen_for_it() {
        let batches = vec![vec![
            Mutation::CreateNode {
                id: 1,
                kind: NodeKind::Box,
            },
            Mutation::Listen {
                id: 1,
                kind: EventKind::Click,
            },
        ]];
        let mut reader = Reader::new();
        let bytes = encode(Some(&app("counter.wasm")), &batches);
        // The app is known before any of the page is.
        assert_eq!(
            reader.feed(&bytes[..HEADER]).unwrap(),
            [] as [Vec<Mutation>; 0]
        );
        assert_eq!(reader.app(), None);
        assert_eq!(reader.feed(&bytes[HEADER..]).unwrap(), batches);
        assert_eq!(reader.app(), Some(&app("counter.wasm")));
        reader.finish().unwrap();
    }

    #[test]
    fn the_app_line_comes_once_and_first() {
        let header = b"\0changes\x02".to_vec();
        let changes = frame(&Frame::Changes(vec![Mutation::Remove { id: 4 }]));
        let named = frame(&Frame::App(app("a.wasm")));
        let stream = |frames: &[&[u8]]| [&header[..], &frames.concat()].concat();
        assert_eq!(
            read(&stream(&[&named, &named])).unwrap_err(),
            "it names more than one app"
        );
        assert_eq!(
            read(&stream(&[&changes, &named])).unwrap_err(),
            "it names its app after its changes have begun"
        );
        assert_eq!(
            read(&stream(&[&frame(&Frame::App(app("")))])).unwrap_err(),
            "its `app` line names no app"
        );
        let long = "a".repeat(3000);
        assert_eq!(
            read(&stream(&[&frame(&Frame::App(app(&long)))])).unwrap_err(),
            "its `app` line is too long"
        );
    }

    #[test]
    fn a_server_is_told_of_presses_and_typing_only() {
        let listening = |kind| {
            let mut reader = Reader::new();
            reader.feed(&begin_live("/events")).unwrap();
            reader
                .feed(&framed(&Frame::Changes(vec![Mutation::Listen {
                    id: 0,
                    kind,
                }])))
                .map(|_| ())
        };
        assert_eq!(listening(EventKind::Click), Ok(()));
        assert_eq!(listening(EventKind::TextChanged), Ok(()));
        for kind in [
            EventKind::Resized,
            EventKind::Pointer,
            EventKind::Wheel,
            EventKind::Keys,
        ] {
            assert_eq!(
                listening(kind).unwrap_err(),
                "it listens for more than `click` and `text-changed`, which are all that a \
                 document's server is told of"
            );
        }
    }

    #[test]
    fn a_stream_can_say_where_its_events_go_and_never_end() {
        let mut reader = Reader::new();
        assert!(
            reader
                .feed(&begin_live("/events?session=7"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(reader.events(), Some("/events?session=7"));
        // With somebody to tell, nodes may listen; each frame is a batch,
        // given as soon as it has arrived.
        let made = vec![
            Mutation::CreateNode {
                id: 1,
                kind: NodeKind::Text,
            },
            Mutation::Listen {
                id: 1,
                kind: EventKind::Click,
            },
        ];
        assert_eq!(reader.feed(&super::frame(&made)).unwrap(), [made]);
        let changed = vec![Mutation::SetText {
            id: 1,
            text: "later".into(),
        }];
        let bytes = super::frame(&changed);
        let (start, rest) = bytes.split_at(3);
        assert!(reader.feed(start).unwrap().is_empty());
        assert_eq!(reader.feed(rest).unwrap(), [changed]);

        let after = |first: Vec<u8>, frame: &Frame| {
            let mut reader = Reader::new();
            reader.feed(&first).unwrap();
            reader.feed(&framed(frame)).unwrap_err()
        };
        let events = || Frame::Events("/events".into());
        assert_eq!(
            after(begin_live("/events"), &events()),
            "it says more than once where its events go"
        );
        assert_eq!(
            after(encode(None, &[vec![]]), &events()),
            "it says where its events go after its changes have begun"
        );
        let app = AppLine {
            url: "a.wasm".into(),
            start: Default::default(),
        };
        assert_eq!(
            after(begin_live("/events"), &Frame::App(app)),
            super::super::EVENTS_AND_APPS
        );
        assert_eq!(
            after(
                encode(None, &[]),
                &Frame::Events("https://other.example/".into())
            ),
            "its events go to an address that is not its own"
        );
    }

    #[test]
    fn version_one_is_still_read() {
        let batch = vec![Mutation::Remove { id: 4 }];
        let encoded = postcard::to_allocvec(&batch).unwrap();
        let stream = [
            &b"\0changes\x01"[..],
            &(encoded.len() as u32).to_le_bytes(),
            &encoded,
        ]
        .concat();
        assert_eq!(read(&stream).unwrap(), [batch]);
    }

    fn island(node: crate::NodeId, url: &str) -> Island {
        let url = url.into();
        Island { node, url }
    }

    #[test]
    fn a_stream_can_give_nodes_to_apps() {
        let batches = vec![vec![
            Mutation::CreateNode {
                id: 1,
                kind: NodeKind::Box,
            },
            Mutation::CreateNode {
                id: 2,
                kind: NodeKind::Box,
            },
            Mutation::Listen {
                id: 2,
                kind: EventKind::Click,
            },
        ]];
        let islands = [island(1, "a.wasm"), island(7, "b.wasm")];
        let bytes = encode_document(None, &islands, &batches);
        let mut reader = Reader::new();
        // They are known before the page, so their apps can be fetched
        // while it arrives; and with one named, nodes may listen.
        let cut = bytes.len() - frame(&Frame::Changes(batches[0].clone())).len();
        assert!(reader.feed(&bytes[..cut]).unwrap().is_empty());
        assert_eq!(reader.islands(), islands);
        assert_eq!(reader.feed(&bytes[cut..]).unwrap(), batches);
        reader.finish().unwrap();
        assert_eq!(reader.app(), None);

        // A stream with none is written as it always was.
        assert_eq!(encode_document(None, &[], &batches), encode(None, &batches));
        let old = encode(Some(&app("a.wasm")), &batches);
        assert_eq!((old[HEADER + 4], old[old.len() - cut_of(&batches)]), (1, 0));
    }

    /// How many bytes the frame for the first of `batches` takes, less its
    /// length.
    fn cut_of(batches: &[Vec<Mutation>]) -> usize {
        frame(&Frame::Changes(batches[0].clone())).len() - 4
    }

    #[test]
    fn says_what_is_wrong_with_a_streams_islands() {
        let header = b"\0changes\x02".to_vec();
        let stream = |frames: &[Frame]| {
            let frames: Vec<u8> = frames.iter().flat_map(frame).collect();
            [&header[..], &frames].concat()
        };
        let one = || Frame::Island(island(1, "a.wasm"));
        let both = "it has an `app` line and an app for part of its page; a document has one \
                    or the other";
        assert_eq!(
            read(&stream(&[Frame::App(app("page.wasm")), one()])).unwrap_err(),
            both
        );
        assert_eq!(
            read(&stream(&[one(), Frame::App(app("page.wasm"))])).unwrap_err(),
            both
        );
        assert_eq!(
            read(&stream(&[one(), Frame::Island(island(1, "b.wasm"))])).unwrap_err(),
            "it gives node 1 to more than one app"
        );
        assert_eq!(
            read(&stream(&[Frame::Island(island(1, ""))])).unwrap_err(),
            "an app for part of its page is not named"
        );
        assert_eq!(
            read(&stream(&[Frame::Island(island(1, &"a".repeat(3000)))])).unwrap_err(),
            "the address of an app for part of its page is too long"
        );
        let many = |count: u32| -> Vec<Frame> {
            let islands = (1..=count).map(|node| Frame::Island(island(node, "a.wasm")));
            islands.collect()
        };
        assert!(read(&stream(&many(16))).is_ok());
        assert_eq!(
            read(&stream(&many(17))).unwrap_err(),
            "it has more than 16 apps for parts of its page"
        );
        // Version 1 has only changes: an island's frame is not one.
        let mut old = stream(&[one()]);
        old[MAGIC.len()] = 1;
        assert_eq!(
            read(&old).unwrap_err(),
            "it has a batch of changes that cannot be read"
        );
    }
}
