//! A content-engine child process and the socket the shell talks to it over.

use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use engine_ipc::{FromEngine, ToEngine, read_message, write_message};
use futures::channel::mpsc::{UnboundedReceiver, unbounded};

/// Something an engine process sent to the shell.
pub enum EngineEvent {
    /// A protocol message with its raw payload (frame pixels, or empty).
    Message(FromEngine, Vec<u8>),
    /// A painted frame as a shared GPU surface.
    #[cfg(target_os = "macos")]
    Surface(surface_share::SharedSurface),
}

/// Handle to a running engine process. Dropping it shuts the process down.
pub struct Engine {
    link: Link,
}

enum Link {
    Process {
        child: Child,
        socket: UnixStream,
    },
    /// Records commands instead of running an engine.
    #[cfg(test)]
    Fake(std::sync::mpsc::Sender<ToEngine>),
}

impl Engine {
    /// Starts the engine process, which shows the web with Chromium, and
    /// returns it with the stream of events it sends back.
    pub fn spawn() -> io::Result<(Self, UnboundedReceiver<EngineEvent>)> {
        let (ours, theirs) = UnixStream::pair()?;
        let (sender, receiver) = unbounded();
        let mut command = Command::new(engine_binary());
        // The engine receives its end of the socket as standard input, which
        // keeps its stdout and stderr free for logs and needs no socket file.
        command.stdin(Stdio::from(OwnedFd::from(theirs)));

        // Offer the engine a way to share GPU surfaces. Without one it falls
        // back to sending pixels over the socket.
        #[cfg(target_os = "macos")]
        let surfaces = match surface_share::SurfaceReceiver::new() {
            Ok((surfaces, service)) => {
                command.arg(format!("--surface-service={service}"));
                Some(surfaces)
            }
            Err(error) => {
                eprintln!("GPU surface sharing is unavailable, using pixel frames: {error}");
                None
            }
        };

        let child = command.spawn()?;

        #[cfg(target_os = "macos")]
        if let Some(mut surfaces) = surfaces {
            // Only the process just started may put surfaces on screen.
            surfaces.accept_only(child.id());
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

        let mut reader = ours.try_clone()?;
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
                link: Link::Process {
                    child,
                    socket: ours,
                },
            },
            receiver,
        ))
    }

    /// Sends a command. A failure means the engine has gone away, which the
    /// shell learns from its message stream ending, so it is not reported here.
    pub fn send(&mut self, command: ToEngine) {
        match &mut self.link {
            Link::Process { socket, .. } => {
                let _ = write_message(socket, &command, &[]);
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
        self.send(ToEngine::Shutdown);
        match &mut self.link {
            Link::Process { child, .. } => {
                // The engine also exits when the socket closes; kill covers a hung engine.
                let _ = child.kill();
                let _ = child.wait();
            }
            #[cfg(test)]
            Link::Fake(_) => {}
        }
    }
}

/// Finds the engine's program: an explicit override, then next to the
/// shell's own executable (an installed layout), then the development build
/// directory. Chromium only runs from inside its app bundle, which
/// `engines/chromium/bundle.sh` assembles.
fn engine_binary() -> PathBuf {
    const BUNDLED: &str = "browser-chromium.app/Contents/MacOS/browser-chromium";
    if let Some(path) = std::env::var_os("BROWSER_ENGINE_BIN") {
        return path.into();
    }
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name(BUNDLED);
        if sibling.exists() {
            return sibling;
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
