//! A document as a stream of changes: the batches that build its tree, in
//! binary, one after another.
//!
//! ```text
//! "\0changes"            eight bytes that say what this is
//! 1                      one byte: the version
//! then any number of batches, each
//!   length               four bytes, little-endian
//!   changes              `length` bytes: a list of changes
//! ```
//!
//! A batch is applied whole, as an app's commit is, so whoever writes the
//! stream decides what appears together. The changes are those of
//! `wit/ui.wit` (create a node, set its text, its style, append it, and so
//! on), encoded as the browser encodes them between its own processes. A
//! document cannot listen for events: there is nobody to tell.
//!
//! The encoding follows the browser's own types and will change when they
//! do; the version says which it is.

use crate::tree::Mutation;

const MAGIC: &[u8; 8] = b"\0changes";
const VERSION: u8 = 1;
const HEADER: usize = MAGIC.len() + 1;

pub struct Reader {
    /// Bytes that have arrived and are not yet a whole header or batch.
    buffer: Vec<u8>,
    header_read: bool,
}

impl Reader {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            header_read: false,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Vec<Mutation>>, String> {
        self.buffer.extend_from_slice(bytes);
        let mut batches = Vec::new();
        let mut at = 0;
        if !self.header_read {
            // Said as soon as it is known, not once nine bytes are in.
            let seen = self.buffer.len().min(MAGIC.len());
            if self.buffer[..seen] != MAGIC[..seen] {
                return Err("it is not a stream of changes".into());
            }
            let Some(&version) = self.buffer.get(MAGIC.len()) else {
                return Ok(batches);
            };
            if version != VERSION {
                return Err(format!(
                    "it is version {version}, which this browser cannot read"
                ));
            }
            self.header_read = true;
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
            batches.push(decode(batch)?);
            at += 4 + length;
        }
        self.buffer.drain(..at);
        Ok(batches)
    }

    pub fn finish(&mut self) -> Result<(), String> {
        if !self.header_read {
            return Err("it is not a stream of changes".into());
        }
        match self.buffer.is_empty() {
            true => Ok(()),
            false => Err("it ends in the middle of a batch of changes".into()),
        }
    }
}

fn decode(bytes: &[u8]) -> Result<Vec<Mutation>, String> {
    let unreadable = || "it has a batch of changes that cannot be read".to_owned();
    let (batch, rest) =
        postcard::take_from_bytes::<Vec<Mutation>>(bytes).map_err(|_| unreadable())?;
    if !rest.is_empty() {
        return Err(unreadable());
    }
    let listens =
        |change: &Mutation| matches!(change, Mutation::Listen { .. } | Mutation::Unlisten { .. });
    if batch.iter().any(listens) {
        return Err("it listens for events, which a document cannot".into());
    }
    Ok(batch)
}

/// Writes batches of changes down as a stream.
pub fn encode(batches: &[Vec<Mutation>]) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.push(VERSION);
    for batch in batches {
        // Encoding these types to memory has no way to fail.
        let batch = postcard::to_allocvec(batch).unwrap_or_default();
        bytes.extend_from_slice(&(batch.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&batch);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EventKind, NodeKind};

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
        assert_eq!(read(&encode(&batches)).unwrap(), batches);
        assert_eq!(read(&encode(&[])).unwrap(), [] as [Vec<Mutation>; 0]);
    }

    #[test]
    fn says_what_is_wrong_with_a_stream() {
        let good = encode(&[vec![Mutation::Remove { id: 4 }]]);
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
        let mut padded = encode(&[vec![]]);
        padded[HEADER] = 2;
        padded.push(0);
        assert_eq!(read(&padded).unwrap_err(), unreadable);
        // A list that claims far more changes than there are bytes.
        assert_eq!(
            read(b"\0changes\x01\x05\0\0\0\xff\xff\xff\xff\x0f").unwrap_err(),
            unreadable
        );

        let listening = encode(&[vec![Mutation::Listen {
            id: 1,
            kind: EventKind::Click,
        }]]);
        assert_eq!(
            read(&listening).unwrap_err(),
            "it listens for events, which a document cannot"
        );
    }
}
