//! Wire protocol between the browser shell and a content-engine process.
//!
//! Every message is a length-prefixed postcard header followed by a
//! length-prefixed raw payload (empty for most messages, pixels for frames):
//!
//! ```text
//! u32 header_len | header | u32 payload_len | payload
//! ```
//!
//! The payload is kept out of the serialised header so that frame pixels are
//! written and read as one contiguous block.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Upper bound on a header. Headers are small; anything larger is a corrupt or
/// hostile stream.
const MAX_HEADER_LEN: u32 = 1 << 20;
/// Upper bound on a payload: an 8K frame of 4-byte pixels, with headroom.
const MAX_PAYLOAD_LEN: u32 = 256 << 20;

/// The first message on each connection to the engine: the shell opens one
/// connection for every view (a tab's page) it wants, and the rest of the
/// connection is that view's [`ToEngine`] and [`FromEngine`] messages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenView {
    /// Where the engine can send this view's frames as shared GPU surfaces,
    /// if the shell can take them. Without it, frames come as pixels.
    pub surface_service: Option<String>,
}

/// Messages the shell sends to an engine process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToEngine {
    /// Load a URL in the engine's view.
    Navigate {
        url: String,
    },
    /// The content area changed size. Sizes are in device pixels.
    Resize {
        width: u32,
        height: u32,
        scale: f32,
    },
    /// Pointer moved. Coordinates are device pixels relative to the view.
    MouseMove {
        x: f32,
        y: f32,
    },
    /// Pointer left the view.
    MouseLeft,
    MouseButton {
        x: f32,
        y: f32,
        button: MouseButton,
        down: bool,
    },
    /// Scroll by a pixel delta at a point.
    Wheel {
        x: f32,
        y: f32,
        dx: f64,
        dy: f64,
    },
    Key {
        key: Key,
        down: bool,
        modifiers: Modifiers,
    },
    /// Moves through the view's own history: back for a negative `delta`,
    /// forward for a positive one.
    Traverse {
        delta: i32,
    },
    Reload,
    /// Shows the page this many times its usual size. It stays set as the
    /// view goes from page to page.
    SetZoom {
        factor: f32,
    },
    /// Whether the view is on screen. A hidden view stops painting.
    SetVisible {
        visible: bool,
    },
    /// The user's answer to a [`FromEngine::PermissionRequest`].
    PermissionResponse {
        id: u64,
        allow: bool,
    },
    Shutdown,
    /// Gives up loading the page, leaving what has arrived of it.
    Stop,
}

/// Messages an engine process sends to the shell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FromEngine {
    /// The engine is initialised and accepts commands.
    Ready,
    /// A painted frame. The payload is `width * height * 4` bytes of BGRA,
    /// top row first, premultiplied alpha.
    Frame {
        width: u32,
        height: u32,
    },
    UrlChanged {
        url: String,
    },
    TitleChanged {
        title: Option<String>,
    },
    LoadStatus {
        status: LoadStatus,
    },
    /// Where the view is in its own history: at entry `position`, counted
    /// from zero, of `length`, which is at `url`.
    HistoryChanged {
        position: u32,
        length: u32,
        url: String,
    },
    /// The page's icon. The payload is `width * height * 4` bytes of BGRA,
    /// top row first; an empty payload means the page has no icon.
    Favicon {
        width: u32,
        height: u32,
    },
    /// The page is making a request. What comes back is not reported.
    Request {
        method: String,
        url: String,
        headers: Vec<(String, String)>,
        /// What it is for, as the engine names it: `document`, `image`,
        /// `script` and so on.
        purpose: String,
        /// Whether it is for the page itself rather than something in it.
        navigation: bool,
    },
    /// The page went to a URL that turned out to be an app for the app
    /// platform (`application/wasm`), which this engine cannot show.
    AppDocument {
        url: String,
    },
    /// The page asked to open a URL in a new view, for example through a link
    /// with `target="_blank"` or `window.open`.
    OpenTab {
        url: String,
    },
    /// The page wants to use a feature that needs the user's consent. Until a
    /// [`ToEngine::PermissionResponse`] with the same `id` arrives, it waits.
    PermissionRequest {
        id: u64,
        feature: Permission,
    },
    Crashed {
        reason: String,
    },
}

/// A feature a page needs the user's permission for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Permission {
    Location,
    Notifications,
    Camera,
    Microphone,
    /// Anything without its own wording in the shell yet.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseButton {
    Primary,
    Auxiliary,
    Secondary,
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoadStatus {
    Started,
    HeadParsed,
    Complete,
    Stopped,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

/// A key press, reduced to what both sides can agree on without sharing a
/// keyboard library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Key {
    /// A key that produces text, with the text it produces.
    Character(String),
    Named(NamedKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NamedKey {
    Enter,
    Tab,
    Backspace,
    Delete,
    Escape,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    PageUp,
    PageDown,
}

/// Writes one message with its payload and flushes.
pub fn write_message<T: Serialize>(
    writer: &mut impl Write,
    message: &T,
    payload: &[u8],
) -> io::Result<()> {
    let header = postcard::to_allocvec(message).map_err(invalid)?;
    let header_len = u32::try_from(header.len()).map_err(invalid)?;
    let payload_len = u32::try_from(payload.len()).map_err(invalid)?;
    if header_len > MAX_HEADER_LEN || payload_len > MAX_PAYLOAD_LEN {
        return Err(invalid("message too large"));
    }
    writer.write_all(&header_len.to_le_bytes())?;
    writer.write_all(&header)?;
    writer.write_all(&payload_len.to_le_bytes())?;
    writer.write_all(payload)?;
    writer.flush()
}

/// Reads one message and its payload. Returns `UnexpectedEof` when the peer
/// has closed the connection.
pub fn read_message<T: DeserializeOwned>(reader: &mut impl Read) -> io::Result<(T, Vec<u8>)> {
    let header_len = read_len(reader, MAX_HEADER_LEN)?;
    let mut header = vec![0; header_len];
    reader.read_exact(&mut header)?;
    let message = postcard::from_bytes(&header).map_err(invalid)?;

    let payload_len = read_len(reader, MAX_PAYLOAD_LEN)?;
    let mut payload = vec![0; payload_len];
    reader.read_exact(&mut payload)?;
    Ok((message, payload))
}

fn read_len(reader: &mut impl Read, max: u32) -> io::Result<usize> {
    let mut bytes = [0; 4];
    reader.read_exact(&mut bytes)?;
    let len = u32::from_le_bytes(bytes);
    if len > max {
        return Err(invalid("message length exceeds limit"));
    }
    Ok(len as usize)
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_messages_with_and_without_payload() {
        let mut buffer = Vec::new();
        let navigate = ToEngine::Navigate {
            url: "https://example.org/".into(),
        };
        let frame = FromEngine::Frame {
            width: 2,
            height: 1,
        };
        let pixels = [1, 2, 3, 4, 5, 6, 7, 8];
        write_message(&mut buffer, &navigate, &[]).unwrap();
        write_message(&mut buffer, &frame, &pixels).unwrap();

        let mut reader = buffer.as_slice();
        let (message, payload): (ToEngine, _) = read_message(&mut reader).unwrap();
        assert_eq!(message, navigate);
        assert!(payload.is_empty());
        let (message, payload): (FromEngine, _) = read_message(&mut reader).unwrap();
        assert_eq!(message, frame);
        assert_eq!(payload, pixels);
    }

    #[test]
    fn rejects_oversized_lengths() {
        let mut bytes = (MAX_HEADER_LEN + 1).to_le_bytes().to_vec();
        bytes.extend_from_slice(&[0; 8]);
        let error = read_message::<ToEngine>(&mut bytes.as_slice()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn reports_eof_when_peer_closes() {
        let error = read_message::<ToEngine>(&mut [].as_slice()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }
}
