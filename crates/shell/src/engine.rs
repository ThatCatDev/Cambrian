//! The engine process, which shows the web, and the connections the shell
//! talks to it over: one for each tab's view.

use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::Mutex;

use engine_ipc::{FromEngine, OpenView, ToEngine, read_message, write_message};
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use local_socket::{Listener, Stream};

/// Something an engine process sent to the shell.
pub enum EngineEvent {
    /// A protocol message with its raw payload (frame pixels, or empty).
    Message(FromEngine, Vec<u8>),
    /// A painted frame as a shared GPU surface.
    #[cfg(target_os = "macos")]
    Surface(surface_share::SharedSurface),
}

/// Handle to a view (a tab's web page) in the engine process. Dropping it
/// closes the view.
pub struct Engine {
    link: Link,
}

enum Link {
    /// The view's connection to the engine process.
    Connection(Stream),
    /// Records commands instead of running an engine.
    #[cfg(test)]
    Fake(std::sync::mpsc::Sender<ToEngine>),
}

/// The engine process, which every tab's view lives in: Chromium keeps one
/// profile (cookies, cache, what sites have stored) for all of them, and
/// allows one process to a profile.
struct Process {
    child: Child,
    /// Where views connect.
    socket: PathBuf,
    /// The engine ends when this closes, which it does when the shell ends
    /// in any way at all.
    _lifeline: Stream,
    /// Held for as long as this shell uses the profile.
    _profile: Option<File>,
}

static PROCESS: Mutex<Option<Process>> = Mutex::new(None);

impl Process {
    fn start() -> io::Result<Self> {
        let socket =
            std::env::temp_dir().join(format!("browser-engine-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let listener = Listener::bind(&socket)?;
        let mut command = Command::new(engine_binary());
        // The engine receives the listening socket as standard input, which
        // keeps its stdout and stderr free for logs. Connections made before
        // it is ready wait in the socket's queue.
        command.stdin(local_socket::listener_as_stdin(listener)?);

        let (directory, lock) = profile();
        command.arg(format!("--profile={}", directory.display()));
        if lock.is_none() {
            command.arg("--ephemeral");
        }
        let child = command.spawn()?;
        let lifeline = Stream::connect(&socket)?;
        Ok(Self {
            child,
            socket,
            _lifeline: lifeline,
            _profile: lock,
        })
    }

    /// Opens a connection for a new view, starting the engine process if it
    /// is not running. Returns the connection and the process's id.
    fn connect() -> io::Result<(Stream, u32)> {
        let mut process = PROCESS.lock().map_err(|_| io::Error::other("poisoned"))?;
        // An engine that has ended (it crashed, or was killed) is replaced.
        if let Some(running) = process.as_mut()
            && !matches!(running.child.try_wait(), Ok(None))
        {
            *process = None;
        }
        let running = match process.as_mut() {
            Some(running) => running,
            None => process.insert(Self::start()?),
        };
        Ok((Stream::connect(&running.socket)?, running.child.id()))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// Where Chromium keeps its profile, and the lock that says this shell is
/// the one using it. A second browser running at the same time cannot share
/// it, so it gets a profile of its own that lasts only as long as it runs.
fn profile() -> (PathBuf, Option<File>) {
    let kept = std::env::var_os("BROWSER_PROFILE_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(crate::broker::default_storage_directory()?.with_file_name("chromium")));
    if let Some(directory) = kept
        && std::fs::create_dir_all(&directory).is_ok()
        && let Ok(lock) = File::create(directory.join("in-use"))
        && lock.try_lock().is_ok()
    {
        return (directory, Some(lock));
    }
    let own = std::env::temp_dir().join(format!("browser-chromium-{}", std::process::id()));
    (own, None)
}

impl Engine {
    /// Opens a view in the engine process, which shows the web with
    /// Chromium, and returns it with the stream of events it sends back.
    pub fn spawn() -> io::Result<(Self, UnboundedReceiver<EngineEvent>)> {
        let (mut connection, process) = Process::connect()?;
        let (sender, receiver) = unbounded();

        // Offer the engine a way to share GPU surfaces. Without one it falls
        // back to sending pixels over the connection.
        #[cfg(target_os = "macos")]
        let (surfaces, surface_service) = match surface_share::SurfaceReceiver::new() {
            Ok((mut surfaces, service)) => {
                // Only the engine process may put surfaces on screen.
                surfaces.accept_only(process);
                (Some(surfaces), Some(service))
            }
            Err(error) => {
                eprintln!("GPU surface sharing is unavailable, using pixel frames: {error}");
                (None, None)
            }
        };
        #[cfg(not(target_os = "macos"))]
        let (surface_service, _) = (None, process);

        write_message(&mut connection, &OpenView { surface_service }, &[])?;

        #[cfg(target_os = "macos")]
        if let Some(mut surfaces) = surfaces {
            let sender = sender.clone();
            std::thread::Builder::new()
                .name("engine-surfaces".into())
                .spawn(move || {
                    // The timeout is only so the thread notices the shell has
                    // stopped listening; it ends on a receive error too.
                    while !sender.is_closed() {
                        match surfaces.receive(std::time::Duration::from_millis(250)) {
                            Ok(Some(surface)) => {
                                if sender
                                    .unbounded_send(EngineEvent::Surface(surface))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(None) => {}
                            Err(_) => break,
                        }
                    }
                })?;
        }

        let mut reader = connection.try_clone()?;
        std::thread::Builder::new()
            .name("engine-reader".into())
            .spawn(move || {
                // Ends when the engine exits (read error) or the shell stops listening.
                while let Ok((message, payload)) = read_message::<FromEngine>(&mut reader) {
                    if sender
                        .unbounded_send(EngineEvent::Message(message, payload))
                        .is_err()
                    {
                        break;
                    }
                }
            })?;

        Ok((
            Self {
                link: Link::Connection(connection),
            },
            receiver,
        ))
    }

    /// Sends a command. A failure means the engine has gone away, which the
    /// shell learns from its message stream ending, so it is not reported here.
    pub fn send(&mut self, command: ToEngine) {
        match &mut self.link {
            Link::Connection(connection) => {
                let _ = write_message(connection, &command, &[]);
            }
            #[cfg(test)]
            Link::Fake(commands) => {
                let _ = commands.send(command);
            }
        }
    }

    /// An engine that runs nothing and hands back the commands it is sent.
    #[cfg(test)]
    pub fn fake() -> (Self, std::sync::mpsc::Receiver<ToEngine>) {
        let (sender, receiver) = std::sync::mpsc::channel();
        (
            Self {
                link: Link::Fake(sender),
            },
            receiver,
        )
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // The engine closes the view when its connection closes; the
        // reading thread holds another end of it, so that is said outright.
        self.send(ToEngine::Shutdown);
        match &self.link {
            Link::Connection(connection) => {
                let _ = connection.shutdown(std::net::Shutdown::Both);
            }
            #[cfg(test)]
            Link::Fake(_) => {}
        }
    }
}

/// Finds the engine's program: an explicit override, then beside the shell's
/// own executable (an installed layout), then the development build
/// directory. Chromium only runs with its files laid out around it, which
/// `engines/chromium/bundle.sh` does.
fn engine_binary() -> PathBuf {
    const BUNDLED: &str = if cfg!(target_os = "macos") {
        "browser-chromium.app/Contents/MacOS/browser-chromium"
    } else if cfg!(windows) {
        "chromium/browser-chromium.exe"
    } else {
        "chromium/browser-chromium"
    };
    if let Some(path) = std::env::var_os("BROWSER_ENGINE_BIN") {
        return path.into();
    }
    if let Ok(exe) = std::env::current_exe() {
        let beside = exe.with_file_name(BUNDLED);
        if beside.exists() {
            return beside;
        }
    }
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../engines/chromium/target")
        .join(profile)
        .join(BUNDLED)
}
