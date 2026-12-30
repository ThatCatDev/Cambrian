//! The debugging port: the Debugger pane's commands, for a program
//! outside the browser to give (`--debug-port=9229`).
//!
//! It is shut unless asked for. When it is asked for it listens on this
//! computer only (127.0.0.1), and the first line a program sends has to
//! be `token` and the token the browser printed as it started, or the
//! connection is closed: any program here can reach the port, and only
//! one that was given the token gets further. After that each line is a
//! command for the app in the tab that is in front, answered with one
//! line of JSON, and the browser sends a line unasked when that app is
//! held or let go (`platform_render::remote` says what the commands are).

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// The longest line read.
const MAX_LINE: u64 = 4096;
/// The most programs connected at once.
const MAX_CLIENTS: usize = 4;
/// How long a program has to say the token.
const TIME_TO_SAY_TOKEN: Duration = Duration::from_secs(10);
/// How long the browser waits to hand a program a line before giving
/// the program up.
const TIME_TO_WRITE: Duration = Duration::from_secs(2);

/// A line a program sent, and where its answer goes.
pub struct Asked {
    pub line: String,
    pub answer: Sender<String>,
}

type Clients = Arc<Mutex<Vec<TcpStream>>>;

/// The port, open.
pub struct DebugPort {
    pub address: SocketAddr,
    pub token: String,
    clients: Clients,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A token nobody could guess: 128 bits from the system, as hex.
pub fn new_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Whether two tokens are the same, taking as long whether or not they
/// are, so that how long it took says nothing of how nearly.
fn same(said: &str, token: &str) -> bool {
    let (said, token) = (said.as_bytes(), token.as_bytes());
    let differing = said
        .iter()
        .zip(token)
        .fold(0u8, |differing, (one, other)| differing | (one ^ other));
    said.len() == token.len() && differing == 0
}

/// Reads one line, without its end. `None` when the program has gone or
/// sent more than a line may be.
fn read_line(reader: &mut BufReader<TcpStream>) -> Option<String> {
    let mut line = String::new();
    let read = reader.take(MAX_LINE).read_line(&mut line).ok()?;
    (read > 0 && line.ends_with('\n')).then(|| line.trim_end().to_owned())
}

fn write_line(mut stream: &TcpStream, line: &str) -> std::io::Result<()> {
    stream.write_all(format!("{line}\n").as_bytes())
}

/// Serves one program until it goes.
fn serve(stream: TcpStream, token: &str, clients: &Clients, asked: &UnboundedSender<Asked>) {
    let _ = stream.set_write_timeout(Some(TIME_TO_WRITE));
    let _ = stream.set_read_timeout(Some(TIME_TO_SAY_TOKEN));
    let Ok(reading) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(reading);
    let said = read_line(&mut reader).unwrap_or_default();
    let allowed = said
        .strip_prefix("token ")
        .is_some_and(|said| same(said.trim(), token));
    if !allowed {
        // Slowly, so that guessing is.
        std::thread::sleep(Duration::from_millis(500));
        let refused = platform_render::remote::refusal(
            "The first line has to be `token` and the token the browser printed when it started.",
        );
        let _ = write_line(&stream, &refused);
        return;
    }
    let _ = stream.set_read_timeout(None);
    if write_line(&stream, r#"{"ok":true,"said":"Each line is a command for the app in the tab in front. `help` lists them."}"#).is_err() {
        return;
    }
    // From here the browser may tell this program things unasked.
    let Ok(telling) = stream.try_clone() else {
        return;
    };
    let ours = telling.peer_addr().ok();
    lock(clients).push(telling);
    while let Some(line) = read_line(&mut reader) {
        if line.trim().is_empty() {
            continue;
        }
        let (answer, answered) = channel();
        if asked.unbounded_send(Asked { line, answer }).is_err() {
            break;
        }
        // The browser going away drops the other end.
        let Ok(answer) = answered.recv() else { break };
        // Held while writing, so that a line told unasked is not written
        // into the middle of this one.
        let clients = lock(clients);
        if write_line(&stream, &answer).is_err() {
            break;
        }
        drop(clients);
    }
    lock(clients).retain(|client| client.peer_addr().ok() != ours);
}

/// Opens the port on this computer only. `port` 0 takes any that is
/// free. Lines that programs send arrive on the receiver.
pub fn open(port: u16, token: String) -> std::io::Result<(DebugPort, UnboundedReceiver<Asked>)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let address = listener.local_addr()?;
    let clients: Clients = Arc::default();
    let (asked, lines) = unbounded();
    let (for_thread, token_for_thread) = (clients.clone(), token.clone());
    let serving = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    std::thread::Builder::new()
        .name("debug-port".into())
        .spawn(move || {
            use std::sync::atomic::Ordering;
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                // The browser has gone: nobody is left to answer.
                if asked.is_closed() {
                    return;
                }
                if serving.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
                    serving.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let (clients, token) = (for_thread.clone(), token_for_thread.clone());
                let (asked, serving) = (asked.clone(), serving.clone());
                let served = std::thread::Builder::new()
                    .name("debug-port-client".into())
                    .spawn(move || {
                        serve(stream, &token, &clients, &asked);
                        serving.fetch_sub(1, Ordering::SeqCst);
                    });
                if served.is_err() {
                    return;
                }
            }
        })?;
    Ok((
        DebugPort {
            address,
            token,
            clients,
        },
        lines,
    ))
}

impl DebugPort {
    /// Tells every program that has said the token something, unasked.
    /// One that cannot be told is let go of.
    pub fn tell(&self, line: &str) {
        lock(&self.clients).retain(|client| write_line(client, line).is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connect(port: &DebugPort) -> (BufReader<TcpStream>, TcpStream) {
        let stream = TcpStream::connect(port.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        (BufReader::new(stream.try_clone().unwrap()), stream)
    }

    fn line(reader: &mut BufReader<TcpStream>) -> String {
        // A connection the port closed reads as ended, or as reset.
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(_) => line.trim_end().to_owned(),
            Err(_) => String::new(),
        }
    }

    #[test]
    fn the_port_listens_here_only_and_wants_its_token_first() {
        let token = new_token().unwrap();
        assert_eq!(token.len(), 32);
        assert_ne!(token, new_token().unwrap());
        let (port, mut asked) = open(0, token.clone()).unwrap();
        assert!(port.address.ip().is_loopback());

        // The browser's side: answers each line with what it was.
        std::thread::spawn(move || {
            while let Some(asked) =
                futures::executor::block_on(futures::StreamExt::next(&mut asked))
            {
                let _ = asked
                    .answer
                    .send(format!("{{\"heard\":\"{}\"}}", asked.line));
            }
        });

        // Without the token, or with another, nothing is passed on.
        for first in ["status", "token 00000000000000000000000000000000", "token"] {
            let (mut reader, mut stream) = connect(&port);
            write_line(&stream, first).unwrap();
            assert!(line(&mut reader).contains("\"ok\":false"), "{first}");
            // And the connection is closed.
            let _ = stream.write_all(b"status\n");
            assert_eq!(line(&mut reader), "");
        }

        let (mut reader, stream) = connect(&port);
        write_line(&stream, &format!("token {token}")).unwrap();
        assert!(line(&mut reader).contains("\"ok\":true"));
        write_line(&stream, "status").unwrap();
        assert_eq!(line(&mut reader), "{\"heard\":\"status\"}");
        write_line(&stream, "step into").unwrap();
        assert_eq!(line(&mut reader), "{\"heard\":\"step into\"}");

        // What the browser says unasked reaches those let in, and only them.
        let (mut outsider, _keep) = connect(&port);
        port.tell("{\"event\":\"paused\"}");
        assert_eq!(line(&mut reader), "{\"event\":\"paused\"}");
        _keep
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let mut nothing = String::new();
        assert!(outsider.read_line(&mut nothing).is_err() || nothing.is_empty());

        // A line longer than a line may be ends the connection.
        write_line(&stream, &"x".repeat(MAX_LINE as usize + 10)).unwrap();
        assert_eq!(line(&mut reader), "");
    }

    #[test]
    fn tokens_are_compared_whole() {
        assert!(same("abc", "abc"));
        for (said, token) in [("abd", "abc"), ("ab", "abc"), ("abcd", "abc"), ("", "abc")] {
            assert!(!same(said, token), "{said}");
        }
    }
}
