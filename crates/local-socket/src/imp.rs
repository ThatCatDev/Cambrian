//! Unix sockets on Windows.

use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::windows::io::{
    AsRawHandle as _, AsRawSocket as _, BorrowedHandle, FromRawSocket as _, OwnedHandle, RawHandle,
    RawSocket,
};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;

use socket2::{Domain, SockAddr, Socket, Type};

/// One end of a connection.
#[derive(Debug)]
pub struct Stream {
    socket: Socket,
    /// Shared with every clone of this stream.
    uses: Arc<Uses>,
}

/// What the clones of a stream have to know of each other. On other systems
/// shutting a connection down ends the reads and writes that wait on it. On
/// Windows they wait on, so here whoever shuts it down ends them.
#[derive(Debug, Default)]
struct Uses {
    /// Whether the connection was shut down for both reading and writing.
    shut: AtomicBool,
    /// How many threads are reading or writing.
    threads: AtomicUsize,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    /// Ends what other threads of this process wait for on a handle.
    fn CancelIoEx(handle: RawHandle, which: *const c_void) -> i32;
}

/// A socket that other processes connect to by its path.
#[derive(Debug)]
pub struct Listener(Socket);

impl Stream {
    pub fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.connect(&SockAddr::unix(path)?)?;
        Ok(Self::new(socket))
    }

    fn new(socket: Socket) -> Self {
        Self {
            socket,
            uses: Arc::default(),
        }
    }

    /// Reads or writes, unless the connection was shut down. `None` if it
    /// was, before this or while it waited.
    fn while_open(
        &self,
        act: impl FnOnce(&Socket) -> io::Result<usize>,
    ) -> Option<io::Result<usize>> {
        // Counted before `shut` is read: a thread that misses `shut` here is
        // one that `shutdown` sees and waits for.
        self.uses.threads.fetch_add(1, Ordering::SeqCst);
        let open = || !self.uses.shut.load(Ordering::SeqCst);
        let done = open().then(|| act(&self.socket));
        self.uses.threads.fetch_sub(1, Ordering::SeqCst);
        done.filter(|done| done.is_ok() || open())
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
        Ok(Self {
            socket: self.socket.try_clone()?,
            uses: Arc::clone(&self.uses),
        })
    }

    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        let result = self.socket.shutdown(how);
        if how == Shutdown::Both {
            self.uses.shut.store(true, Ordering::SeqCst);
            // Again and again, because a thread may have been counted and not
            // be waiting yet. It takes one or two rounds; the limit is there
            // so that no fault of the system's can hold the caller.
            for _ in 0..1000 {
                if self.uses.threads.load(Ordering::SeqCst) == 0 {
                    break;
                }
                // SAFETY: the socket is open, and a null pointer stands for
                // everything that waits on it.
                unsafe { CancelIoEx(self.socket.as_raw_socket() as _, std::ptr::null()) };
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        result
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.socket.set_read_timeout(timeout)
    }

    pub fn peer_addr(&self) -> io::Result<SockAddr> {
        self.socket.peer_addr()
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.while_open(|mut socket| socket.read(buffer))
            .unwrap_or(Ok(0))
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.while_open(|mut socket| socket.write(bytes))
            .unwrap_or_else(|| Err(io::ErrorKind::BrokenPipe.into()))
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
        self.0.accept().map(|(socket, _)| Stream::new(socket))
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
        self.socket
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
    Stream::new(unsafe { socket_from_stdin() })
}

pub unsafe fn listener_from_stdin() -> Listener {
    // SAFETY: the caller promises what `socket_from_stdin` asks for.
    Listener(unsafe { socket_from_stdin() })
}
