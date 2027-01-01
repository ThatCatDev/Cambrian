//! Connections between the browser's own processes.
//!
//! The browser talks to its app processes and to the web engine over Unix
//! sockets, and a process is started with its socket as standard input.
//! macOS and Linux have Unix sockets in Rust's standard library. Windows
//! has had them since Windows 10, but the standard library offers them only
//! as an unstable feature, so this crate has a [`Stream`] and a [`Listener`]
//! for Windows with the methods of the standard ones that the browser uses.

use std::io;
use std::process::Stdio;

#[cfg(unix)]
mod imp {
    use std::io;
    use std::os::fd::{FromRawFd as _, OwnedFd};
    use std::process::Stdio;

    /// One end of a connection.
    pub type Stream = std::os::unix::net::UnixStream;
    /// A socket that other processes connect to by its path.
    pub type Listener = std::os::unix::net::UnixListener;

    pub fn stdio(socket: impl Into<OwnedFd>) -> io::Result<Stdio> {
        Ok(Stdio::from(socket.into()))
    }

    pub unsafe fn stream_from_stdin() -> Stream {
        // SAFETY: the caller promises that nothing else uses descriptor 0.
        unsafe { Stream::from_raw_fd(0) }
    }

    pub unsafe fn listener_from_stdin() -> Listener {
        // SAFETY: the caller promises that nothing else uses descriptor 0.
        unsafe { Listener::from_raw_fd(0) }
    }
}

#[cfg(windows)]
mod imp;

pub use imp::{Listener, Stream};

/// A connection as the standard input of a process about to be started.
pub fn stream_as_stdin(stream: Stream) -> io::Result<Stdio> {
    imp::stdio(stream)
}

/// A connection as a handle to give a process about to be started.
#[cfg(windows)]
pub fn stream_as_handle(stream: Stream) -> io::Result<std::os::windows::io::OwnedHandle> {
    imp::handle(stream)
}

/// A listening socket as the standard input of a process about to be
/// started. Connections made before that process is ready wait in its queue.
pub fn listener_as_stdin(listener: Listener) -> io::Result<Stdio> {
    imp::stdio(listener)
}

/// The connection this process was started with. Fails if standard input is
/// anything else.
///
/// # Safety
///
/// Nothing else in the process may use standard input, and this function may
/// be called only once: the stream owns standard input and closes it.
pub unsafe fn stream_from_stdin() -> io::Result<Stream> {
    // SAFETY: the caller promises what `imp` asks for.
    let stream = unsafe { imp::stream_from_stdin() };
    stream.peer_addr().map(|_| stream)
}

/// The listening socket this process was started with. Fails if standard
/// input is anything else.
///
/// # Safety
///
/// As for [`stream_from_stdin`].
pub unsafe fn listener_from_stdin() -> io::Result<Listener> {
    // SAFETY: the caller promises what `imp` asks for.
    let listener = unsafe { imp::listener_from_stdin() };
    listener.local_addr().map(|_| listener)
}
