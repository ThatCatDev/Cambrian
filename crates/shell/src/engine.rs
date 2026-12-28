//! A content-engine child process and the socket the shell talks to it over.

use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use engine_ipc::{FromEngine, ToEngine, read_message, write_message};
use futures::channel::mpsc::{UnboundedReceiver, unbounded};

/// A message from the engine with its raw payload (frame pixels, or empty).
pub type EngineMessage = (FromEngine, Vec<u8>);

/// Handle to a running engine process. Dropping it shuts the process down.
pub struct Engine {
    link: Link,
}

enum Link {
    Process { child: Child, socket: UnixStream },
    /// Records commands instead of running an engine.
    #[cfg(test)]
    Fake(std::sync::mpsc::Sender<ToEngine>),
}

impl Engine {
    /// Starts the Servo engine process and returns it with the stream of
    /// messages it sends back.
    pub fn spawn_servo() -> io::Result<(Self, UnboundedReceiver<EngineMessage>)> {
        let (ours, theirs) = UnixStream::pair()?;
        // The engine receives its end of the socket as standard input, which
        // keeps its stdout and stderr free for logs and needs no socket file.
        let child = Command::new(servo_binary())
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .spawn()?;

        let (sender, receiver) = unbounded();
        let mut reader = ours.try_clone()?;
        std::thread::Builder::new()
            .name("engine-reader".into())
            .spawn(move || {
                // Ends when the engine exits (read error) or the shell stops listening.
                while let Ok(message) = read_message::<FromEngine>(&mut reader) {
                    if sender.unbounded_send(message).is_err() {
                        break;
                    }
                }
            })?;

        Ok((Self { link: Link::Process { child, socket: ours } }, receiver))
    }

    /// Sends a command. A failure means the engine has gone away, which the
    /// shell learns from its message stream ending, so it is not reported here.
    pub fn send(&mut self, command: ToEngine) {
        match &mut self.link {
            Link::Process { socket, .. } => {
                let _ = write_message(socket, &command, &[]);
            },
            #[cfg(test)]
            Link::Fake(commands) => {
                let _ = commands.send(command);
            },
        }
    }

    /// An engine that runs nothing and hands back the commands it is sent.
    #[cfg(test)]
    pub fn fake() -> (Self, std::sync::mpsc::Receiver<ToEngine>) {
        let (sender, receiver) = std::sync::mpsc::channel();
        (Self { link: Link::Fake(sender) }, receiver)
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
            },
            #[cfg(test)]
            Link::Fake(_) => {},
        }
    }
}

/// Finds the engine binary: an explicit override, then next to the shell's own
/// executable (an installed layout), then the development build directory.
fn servo_binary() -> PathBuf {
    const NAME: &str = "browser-servo";
    if let Some(path) = std::env::var_os("BROWSER_SERVO_BIN") {
        return path.into();
    }
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name(NAME);
        if sibling.exists() {
            return sibling;
        }
    }
    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../engines/servo/target")
        .join(profile)
        .join(NAME)
}
