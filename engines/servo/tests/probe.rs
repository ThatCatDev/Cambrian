//! Drives the real engine process over its socket against a local test page:
//! it must paint, scroll, follow a clicked link and go back.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use engine_ipc::{FromEngine, LoadStatus, MouseButton, ToEngine, read_message, write_message};

const WIDTH: u32 = 400;
const HEIGHT: u32 = 300;
const TIMEOUT: Duration = Duration::from_secs(30);

/// A red band over a tall blue band, with a full-width link at the very top.
const INDEX: &str = r#"<!doctype html><title>Probe index</title>
<style>body{margin:0} a{display:block;height:100px;background:#f00} div{height:3000px;background:#00f}</style>
<a href="/second">go</a><div></div>"#;
const SECOND: &str = r#"<!doctype html><title>Probe second</title>
<style>body{margin:0;background:#0f0}</style>"#;

/// What the engine has reported so far.
#[derive(Debug, Default)]
struct State {
    ready: bool,
    url: String,
    title: Option<String>,
    load_status: Option<LoadStatus>,
    can_go_back: bool,
    /// Blue, green and red of the latest full-size frame's top-left pixel.
    top_left: Option<[u8; 3]>,
}

struct Engine {
    child: Child,
    socket: UnixStream,
    messages: Receiver<(FromEngine, Vec<u8>)>,
    state: State,
}

impl Engine {
    fn spawn() -> Self {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_browser-servo"))
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .spawn()
            .unwrap();
        let (sender, messages) = mpsc::channel();
        let mut reader = ours.try_clone().unwrap();
        std::thread::spawn(move || {
            while let Ok(message) = read_message::<FromEngine>(&mut reader) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        Self { child, socket: ours, messages, state: State::default() }
    }

    fn send(&mut self, command: ToEngine) {
        write_message(&mut self.socket, &command, &[]).unwrap();
    }

    /// Applies engine messages to `state` until `done` accepts it.
    fn wait_until(&mut self, what: &str, done: impl Fn(&State) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !done(&self.state) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let Ok((message, payload)) = self.messages.recv_timeout(remaining) else {
                panic!("timed out waiting for {what}; last state: {:?}", self.state);
            };
            match message {
                FromEngine::Ready => self.state.ready = true,
                FromEngine::Frame { width: WIDTH, height: HEIGHT } => {
                    self.state.top_left = Some([payload[0], payload[1], payload[2]]);
                },
                FromEngine::Frame { .. } => {},
                FromEngine::UrlChanged { url } => self.state.url = url,
                FromEngine::TitleChanged { title } => self.state.title = title,
                FromEngine::LoadStatus { status } => self.state.load_status = Some(status),
                FromEngine::HistoryChanged { can_go_back, .. } => {
                    self.state.can_go_back = can_go_back;
                },
                FromEngine::Crashed { reason } => panic!("engine reported a crash: {reason}"),
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Serves the two test pages on a local port and returns the base URL.
fn serve_pages() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || respond(stream));
        }
    });
    base
}

fn respond(mut stream: TcpStream) {
    let mut reader = BufReader::new(&stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    // Drain the headers: closing with unread input resets the connection.
    let mut header = String::new();
    while matches!(reader.read_line(&mut header), Ok(length) if length > 2) {
        header.clear();
    }
    let body = match request_line.split_whitespace().nth(1) {
        Some("/") => INDEX,
        Some("/second") => SECOND,
        _ => "",
    };
    let status = if body.is_empty() { "404 Not Found" } else { "200 OK" };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

#[test]
fn paints_scrolls_follows_links_and_goes_back() {
    const RED: [u8; 3] = [0, 0, 255];
    const BLUE: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];

    let base = serve_pages();
    let index = format!("{base}/");
    let second = format!("{base}/second");
    let mut engine = Engine::spawn();
    engine.wait_until("the engine to be ready", |state| state.ready);

    // Navigating immediately after startup must not be dropped.
    engine.send(ToEngine::Resize { width: WIDTH, height: HEIGHT, scale: 1.0 });
    engine.send(ToEngine::Navigate { url: index.clone() });
    engine.wait_until("the index page to load and paint its link", |state| {
        state.url == index
            && state.title.as_deref() == Some("Probe index")
            && state.top_left == Some(RED)
            && !state.can_go_back
    });

    // Scrolling down by more than the link's height brings the blue band to the top.
    engine.send(ToEngine::Wheel { x: 200.0, y: 150.0, dx: 0.0, dy: -500.0 });
    engine.wait_until("the page to scroll", |state| state.top_left == Some(BLUE));
    engine.send(ToEngine::Wheel { x: 200.0, y: 150.0, dx: 0.0, dy: 5000.0 });
    engine.wait_until("the page to scroll back", |state| state.top_left == Some(RED));

    // Clicking the link navigates.
    engine.send(ToEngine::MouseMove { x: 200.0, y: 50.0 });
    engine.send(ToEngine::MouseButton { x: 200.0, y: 50.0, button: MouseButton::Primary, down: true });
    engine.send(ToEngine::MouseButton { x: 200.0, y: 50.0, button: MouseButton::Primary, down: false });
    engine.wait_until("the clicked link to load and paint", |state| {
        state.url == second
            && state.title.as_deref() == Some("Probe second")
            && state.top_left == Some(GREEN)
            && state.can_go_back
    });

    engine.send(ToEngine::GoBack);
    engine.wait_until("the index page after going back", |state| {
        state.url == index && state.top_left == Some(RED) && !state.can_go_back
    });
}
