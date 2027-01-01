//! Unix sockets on Windows.

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::windows::io::{
    AsRawHandle as _, AsRawSocket as _, BorrowedHandle, FromRawSocket as _, OwnedHandle, RawSocket,
};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};

use socket2::{Domain, SockAddr, Socket, Type};

/// One end of a connection.
#[derive(Debug)]
pub struct Stream(Socket);

/// A socket that other processes connect to by its path.
#[derive(Debug)]
pub struct Listener(Socket);

impl Stream {
    pub fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.connect(&SockAddr::unix(path)?)?;
        Ok(Self(socket))
    }

    /// Two ends of one connection. Windows cannot make these directly, so
    /// one end connects to the other through a file that is then deleted.
    pub fn pair() -> io::Result<(Self, Self)> {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "browser-pair-{}-{}.sock",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&path);
        let listener = Listener::bind(&path)?;
        let ends = Self::connect(&path).and_then(|ours| Ok((ours, listener.accept()?)));
        let _ = std::fs::remove_file(&path);
        ends
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(Self)
    }

    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        self.0.shutdown(how)
    }

    pub fn set_read_timeout(&self, timeout: Option<std::time::Duration>) -> io::Result<()> {
        self.0.set_read_timeout(timeout)
    }

    pub fn peer_addr(&self) -> io::Result<SockAddr> {
        self.0.peer_addr()
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Listener {
    pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.bind(&SockAddr::unix(path)?)?;
        socket.listen(128)?;
        Ok(Self(socket))
    }

    pub fn accept(&self) -> io::Result<Stream> {
        self.0.accept().map(|(socket, _)| Stream(socket))
    }

    pub fn incoming(&self) -> impl Iterator<Item = io::Result<Stream>> {
        std::iter::repeat_with(|| self.accept())
    }

    pub fn local_addr(&self) -> io::Result<SockAddr> {
        self.0.local_addr()
    }
}

/// Either kind of socket.
pub trait IntoSocket {
    fn into_socket(self) -> Socket;
}

impl IntoSocket for Stream {
    fn into_socket(self) -> Socket {
        self.0
    }
}

impl IntoSocket for Listener {
    fn into_socket(self) -> Socket {
        self.0
    }
}

/// The socket as a plain handle. A handle is closed as a handle, and Windows
/// requires a socket to be closed as a socket, so the result is a second
/// handle and the first is closed here as the socket it is.
pub fn handle(socket: impl IntoSocket) -> io::Result<OwnedHandle> {
    let socket = socket.into_socket();
    // SAFETY: a socket is a handle, and `socket` stays open for this call.
    unsafe { BorrowedHandle::borrow_raw(socket.as_raw_socket() as _) }.try_clone_to_owned()
}

pub fn stdio(socket: impl IntoSocket) -> io::Result<Stdio> {
    handle(socket).map(Stdio::from)
}

/// Standard input as a socket.
unsafe fn socket_from_stdin() -> Socket {
    // Sockets work only once the process has started the socket library,
    // which the standard library does when it is first asked for one.
    let _ = std::net::UdpSocket::bind("127.0.0.1:0");
    let handle = io::stdin().as_raw_handle();
    // SAFETY: the caller promises that nothing else uses standard input.
    unsafe { Socket::from_raw_socket(handle as RawSocket) }
}

pub unsafe fn stream_from_stdin() -> Stream {
    // SAFETY: the caller promises what `socket_from_stdin` asks for.
    Stream(unsafe { socket_from_stdin() })
}

pub unsafe fn listener_from_stdin() -> Listener {
    // SAFETY: the caller promises what `socket_from_stdin` asks for.
    Listener(unsafe { socket_from_stdin() })
}
