//! Drives the real engine process over its socket against local test pages,
//! as the shell does: one process, a connection for each view.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use engine_ipc::{
    FromEngine, LoadStatus, MouseButton, OpenView, ToEngine, read_message, write_message,
};
use local_socket::{Listener, Stream};

const WIDTH: u32 = 400;
const HEIGHT: u32 = 300;
const TIMEOUT: Duration = Duration::from_secs(30);

/// A red band over a tall blue band, with a full-width link at the very top.
const INDEX: &str = r#"<!doctype html><title>Probe index</title>
<style>body{margin:0} a{display:block;height:100px;background:#f00} div{height:3000px;background:#00f}</style>
<a href="/second">go</a><div></div>"#;
const SECOND: &str = r#"<!doctype html><title>Probe second</title>
<style>body{margin:0;background:#0f0}</style>"#;

/// A field that puts what it holds in the page's title.
const EDITS: &str = r#"<!doctype html><title>text:</title>
<body style="background: #00ff00"><textarea autofocus
oninput="document.title = 'text:' + this.value"
onkeydown="this.pressed = event.code"
onblur="document.title = 'pressed:' + this.pressed"></textarea>"#;

/// What the engine has reported so far.
#[derive(Debug, Default)]
struct State {
    ready: bool,
    url: String,
    title: Option<String>,
    load_status: Option<LoadStatus>,
    can_go_back: bool,
    /// Where the engine last said it was in its history: the entry, how
    /// many there are, and the entry's URL.
    history: Option<(u32, u32, String)>,
    /// The requests the page made: method, URL, purpose, and whether for
    /// the page itself.
    requests: Vec<(String, String, String, bool)>,
    /// Blue, green and red of the latest full-size frame's top-left pixel.
    top_left: Option<[u8; 3]>,
    /// Frames received as pixels over the socket.
    frames: usize,
    /// Size and byte count of the latest icon.
    favicon: Option<(u32, u32, usize)>,
    /// Each colour a page has named, oldest first.
    colours: Vec<Option<(u8, u8, u8)>>,
    /// Each time a page began or stopped making a sound, oldest first.
    sounds: Vec<bool>,
    opened_tabs: Vec<String>,
    app_documents: Vec<String>,
    permission_requests: Vec<(u64, engine_ipc::Permission)>,
    /// Blue, green and red of the latest full-size frame's pixel at
    /// [`LIST_AT`], where a select's list opens.
    list_pixel: Option<[u8; 3]>,
    cursor: Option<engine_ipc::Cursor>,
    status: String,
    menus: Vec<(Option<String>, String, bool)>,
    finds: Vec<(u32, u32)>,
    downloads: Vec<(String, u64, engine_ipc::DownloadState)>,
    file_requests: Vec<(u64, bool)>,
    failed: Option<(String, String)>,
}

/// A place under the select of [`BASICS`], which its open list covers.
const LIST_AT: (usize, usize) = (60, 175);

/// A link, a select with a long list, a field, and words to look for.
const BASICS: &str = r#"<!doctype html><title>Probe basics</title>
<style>body{margin:0;background:#0f0} a{display:block;height:100px;background:#f00}
select{display:block;width:400px;height:40px;margin:0} input{display:block;width:400px;height:40px;box-sizing:border-box;margin:60px 0 0}</style>
<a href="/second">go</a>
<select><option>one<option>two<option>three<option>four<option>five<option>six</select>
<input type="file" multiple>
<p>needle and needle and one more needle</p>"#;

/// Something to save, not to show.
const FILE: &str = "saved by the probe";

/// Repaints the whole page on every animation frame.
const ANIMATED: &str = r#"<!doctype html><title>Probe animated</title>
<style>body{margin:0}</style><body>
<script>let n = 0; (function step() { document.body.style.background = n++ % 2 ? 'red' : 'blue'; requestAnimationFrame(step); })();</script>"#;

/// A link that opens in a new view, and an icon.
const EXTRAS: &str = r#"<!doctype html><title>Probe extras</title>
<link rel="icon" href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==">
<style>body{margin:0} a{display:block;height:100px;background:red}</style>
<a target="_blank" href="/second">new view</a>"#;

/// Asks for a permission and shows the answer in the title.
const ASKS: &str = r#"<!doctype html><title>Probe asking</title><body>
<script>Notification.requestPermission().then(answer => { document.title = "answer: " + answer; });</script>"#;

/// Stands in for an app: served as `application/wasm`, which Chromium cannot show.
const APP: &str = "\0asm (not really)";

/// Stand in for documents, in both their forms, which Chromium cannot show
/// either.
const DOCUMENT: &str = "document 1 \"Hello\"";
const COMPILED_DOCUMENT: &str = "\0changes (not really)";

const LINKS_TO_APP: &str = r#"<!doctype html><title>Probe links to app</title>
<style>body{margin:0} a{display:block;height:100px;background:red}</style>
<a href="/app.wasm">an app</a>"#;

/// Keeps a cookie, and says in its title that it has.
const KEEPS: &str = r#"<!doctype html><title>Probe keeps</title>
<script>document.cookie = "kept=yes; path=/"; document.title = "kept";</script>"#;

/// Says in its title what cookies it was given.
const TELLS: &str = r#"<!doctype html><title>Probe tells</title>
<script>document.title = "has " + document.cookie;</script>"#;

/// An engine process with a profile of its own, which goes when it does.
struct Process {
    child: Mutex<Child>,
    socket: PathBuf,
    profile: PathBuf,
    /// The engine ends when this closes.
    lifeline: Mutex<Option<Stream>>,
}

impl Process {
    fn start() -> Arc<Self> {
        static STARTED: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "browser-probe-{}-{}",
            std::process::id(),
            STARTED.fetch_add(1, Ordering::Relaxed)
        );
        let socket = std::env::temp_dir().join(format!("{name}.sock"));
        let profile = std::env::temp_dir().join(name);
        let listener = Listener::bind(&socket).unwrap();
        let child = Command::new(engine_program())
            .arg(format!("--profile={}", profile.display()))
            .arg("--ephemeral")
            .arg(format!("--downloads={}", profile.join("saved").display()))
            .stdin(local_socket::listener_as_stdin(listener).unwrap())
            .spawn()
            .unwrap();
        let lifeline = Stream::connect(&socket).unwrap();
        Arc::new(Self {
            child: Mutex::new(child),
            socket,
            profile,
            lifeline: Mutex::new(Some(lifeline)),
        })
    }

    fn id(&self) -> u32 {
        self.child.lock().unwrap().id()
    }

    fn kill(&self) {
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }

    /// Lets go of the engine as a shell that has ended does, and says
    /// whether the engine then ended by itself.
    fn ends_when_let_go(&self) -> bool {
        self.lifeline.lock().unwrap().take();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut child = self.child.lock().unwrap();
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
        let _ = std::fs::remove_file(&self.socket);
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

/// A view in an engine process.
struct Engine {
    process: Arc<Process>,
    socket: Stream,
    messages: Receiver<(FromEngine, Vec<u8>)>,
    state: State,
}

impl Engine {
    /// A view in an engine process of its own.
    fn spawn(surface_service: Option<&str>) -> Self {
        Self::open(&Process::start(), surface_service)
    }

    /// Another view in a running engine process.
    fn open(process: &Arc<Process>, surface_service: Option<&str>) -> Self {
        let mut ours = Stream::connect(&process.socket).unwrap();
        let open = OpenView {
            surface_service: surface_service.map(str::to_owned),
        };
        write_message(&mut ours, &open, &[]).unwrap();
        let (sender, messages) = mpsc::channel();
        let mut reader = ours.try_clone().unwrap();
        std::thread::spawn(move || {
            while let Ok(message) = read_message::<FromEngine>(&mut reader) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        Self {
            process: Arc::clone(process),
            socket: ours,
            messages,
            state: State::default(),
        }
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
            self.apply(message, &payload);
        }
    }

    /// Applies whatever the engine says for a while.
    fn settle(&mut self, time: Duration) {
        let deadline = Instant::now() + time;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let Ok((message, payload)) = self.messages.recv_timeout(remaining) else {
                return;
            };
            self.apply(message, &payload);
        }
    }

    fn apply(&mut self, message: FromEngine, payload: &[u8]) {
        {
            match message {
                FromEngine::Ready => self.state.ready = true,
                FromEngine::Frame {
                    width: WIDTH,
                    height: HEIGHT,
                } => {
                    self.state.top_left = Some([payload[0], payload[1], payload[2]]);
                    let at = (LIST_AT.1 * WIDTH as usize + LIST_AT.0) * 4;
                    self.state.list_pixel = Some([payload[at], payload[at + 1], payload[at + 2]]);
                    self.state.frames += 1;
                }
                FromEngine::Frame { .. } => self.state.frames += 1,
                FromEngine::UrlChanged { url } => self.state.url = url,
                FromEngine::TitleChanged { title } => self.state.title = title,
                FromEngine::LoadStatus { status } => self.state.load_status = Some(status),
                FromEngine::HistoryChanged {
                    position,
                    length,
                    url,
                } => {
                    self.state.can_go_back = position > 0;
                    self.state.history = Some((position, length, url));
                }
                FromEngine::Request {
                    method,
                    url,
                    purpose,
                    navigation,
                    ..
                } => self.state.requests.push((method, url, purpose, navigation)),
                FromEngine::Favicon { width, height } => {
                    self.state.favicon = Some((width, height, payload.len()));
                }
                FromEngine::PageColour { colour } => self.state.colours.push(colour),
                FromEngine::Sound { playing } => self.state.sounds.push(playing),
                FromEngine::OpenTab { url } => self.state.opened_tabs.push(url),
                FromEngine::AppDocument { url } => self.state.app_documents.push(url),
                FromEngine::PermissionRequest { id, feature } => {
                    self.state.permission_requests.push((id, feature));
                }
                FromEngine::Crashed { reason } => panic!("engine reported a crash: {reason}"),
                FromEngine::Cursor { kind } => self.state.cursor = Some(kind),
                FromEngine::Status { text } => self.state.status = text,
                FromEngine::ContextMenu {
                    link,
                    selection,
                    editable,
                    ..
                } => self.state.menus.push((link, selection, editable)),
                FromEngine::Found { matches, current } => self.state.finds.push((matches, current)),
                FromEngine::Download {
                    path,
                    received,
                    state,
                    ..
                } => self.state.downloads.push((path, received, state)),
                FromEngine::ChooseFiles { id, multiple } => {
                    self.state.file_requests.push((id, multiple));
                }
                FromEngine::Fullscreen { .. } => {}
                FromEngine::LoadFailed { url, reason } => self.state.failed = Some((url, reason)),
            }
        }
    }
}

/// The engine as `bundle.sh` lays it out: Chromium will not start from the
/// bare program Cargo builds.
fn engine_program() -> std::path::PathBuf {
    let built = std::path::Path::new(env!("CARGO_BIN_EXE_browser-chromium"));
    let bundled = built.with_file_name(if cfg!(target_os = "macos") {
        "browser-chromium.app/Contents/MacOS/browser-chromium"
    } else if cfg!(windows) {
        "chromium/browser-chromium.exe"
    } else {
        "chromium/browser-chromium"
    });
    assert!(
        bundled.exists(),
        "run engines/chromium/bundle.sh first: {} is missing",
        bundled.display()
    );
    bundled
}

impl Drop for Engine {
    fn drop(&mut self) {
        // The thread reading the connection holds another end of it.
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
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
        Some("/animated") => ANIMATED,
        Some("/extras") => EXTRAS,
        Some("/coloured") => COLOURED,
        Some("/sounds") => SOUNDS,
        Some("/asks") => ASKS,
        Some("/keeps") => KEEPS,
        Some("/tells") => TELLS,
        Some("/app.wasm") => APP,
        Some("/doc.page") => DOCUMENT,
        Some("/doc.pagec") => COMPILED_DOCUMENT,
        Some("/links-to-app") => LINKS_TO_APP,
        Some("/basics") => BASICS,
        Some("/file.bin") => FILE,
        Some("/edits") => EDITS,
        _ => "",
    };
    let status = if body.is_empty() {
        "404 Not Found"
    } else {
        "200 OK"
    };
    let content_type = match body {
        APP => "application/wasm",
        DOCUMENT => "text/vnd.browser.document",
        COMPILED_DOCUMENT => "Application/Vnd.Browser.Document-Stream",
        FILE => {
            "application/octet-stream\r\nContent-Disposition: attachment; filename=\"probe.bin\""
        }
        _ => "text/html",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
    let mut engine = Engine::spawn(None);
    engine.wait_until("the engine to be ready", |state| state.ready);

    // Navigating immediately after startup must not be dropped.
    engine.send(ToEngine::Resize {
        width: WIDTH,
        height: HEIGHT,
        scale: 1.0,
    });
    engine.send(ToEngine::Navigate { url: index.clone() });
    engine.wait_until("the index page to load and paint its link", |state| {
        state.url == index
            && state.title.as_deref() == Some("Probe index")
            && state.top_left == Some(RED)
            && !state.can_go_back
    });

    // Scrolling down by more than the link's height brings the blue band to the top.
    engine.send(ToEngine::Wheel {
        x: 200.0,
        y: 150.0,
        dx: 0.0,
        dy: -500.0,
    });
    engine.wait_until("the page to scroll", |state| state.top_left == Some(BLUE));
    engine.send(ToEngine::Wheel {
        x: 200.0,
        y: 150.0,
        dx: 0.0,
        dy: 5000.0,
    });
    engine.wait_until("the page to scroll back", |state| {
        state.top_left == Some(RED)
    });

    // Clicking the link navigates. The top row turns red before the page
    // has come to rest, and a click sent sooner lands below the link.
    engine.settle(Duration::from_millis(300));
    engine.send(ToEngine::MouseMove { x: 200.0, y: 50.0 });
    engine.send(ToEngine::MouseButton {
        x: 200.0,
        y: 50.0,
        button: MouseButton::Primary,
        down: true,
    });
    engine.send(ToEngine::MouseButton {
        x: 200.0,
        y: 50.0,
        button: MouseButton::Primary,
        down: false,
    });
    engine.wait_until("the clicked link to load and paint", |state| {
        state.url == second
            && state.title.as_deref() == Some("Probe second")
            && state.top_left == Some(GREEN)
            && state.can_go_back
    });
    // The engine says where it is in its history, and what it asked for.
    let state = &engine.state;
    assert_eq!(state.history, Some((1, 2, second.clone())));
    let page = |url: &str| {
        (
            "GET".to_owned(),
            url.to_owned(),
            "document".to_owned(),
            true,
        )
    };
    assert!(
        state.requests.contains(&page(&index)),
        "{:?}",
        state.requests
    );
    assert!(
        state.requests.contains(&page(&second)),
        "{:?}",
        state.requests
    );

    engine.send(ToEngine::Traverse { delta: -1 });
    engine.wait_until("the index page after going back", |state| {
        state.url == index && state.top_left == Some(RED) && !state.can_go_back
    });
    assert_eq!(engine.state.history, Some((0, 2, index.clone())));
}

/// With a surface service, frames arrive as shared GPU surfaces from the
/// engine's own process instead of as pixels over the socket.
#[cfg(target_os = "macos")]
#[test]
fn shares_gpu_surfaces_with_the_shell() {
    use surface_share::{SharedSurface, SurfaceReceiver};

    // Blue, green, red, alpha: the order of a surface's bytes.
    const RED: [u8; 4] = [0, 0, 255, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];

    /// Reads a pixel by its position on the page. Surfaces hold the bottom
    /// row first, as OpenGL draws them.
    fn page_pixel(surface: &SharedSurface, x: usize, y: usize) -> Option<[u8; 4]> {
        surface.read_pixel(x, surface.height().checked_sub(y + 1)?)
    }

    /// Waits for a full-size surface whose top-left pixel is `colour`.
    fn wait_for_top_left(
        receiver: &mut SurfaceReceiver,
        what: &str,
        colour: [u8; 4],
    ) -> SharedSurface {
        let deadline = Instant::now() + TIMEOUT;
        let mut last = None;
        while Instant::now() < deadline {
            let Some(surface) = receiver.receive(Duration::from_millis(250)).unwrap() else {
                continue;
            };
            if (surface.width(), surface.height()) != (WIDTH as usize, HEIGHT as usize) {
                continue;
            }
            last = page_pixel(&surface, 0, 0);
            if last == Some(colour) {
                return surface;
            }
        }
        panic!("timed out waiting for {what}; last top-left pixel: {last:?}");
    }

    let base = serve_pages();
    let (mut receiver, service) = SurfaceReceiver::new().unwrap();
    let mut engine = Engine::spawn(Some(&service));
    receiver.accept_only(engine.process.id());
    engine.wait_until("the engine to be ready", |state| state.ready);

    engine.send(ToEngine::Resize {
        width: WIDTH,
        height: HEIGHT,
        scale: 1.0,
    });
    engine.send(ToEngine::Navigate {
        url: format!("{base}/"),
    });
    let first = wait_for_top_left(&mut receiver, "the index page's link at the top", RED);
    // The link is 100 pixels tall, so the row below it starts the blue band.
    assert_eq!(page_pixel(&first, 0, 99), Some(RED));
    assert_eq!(page_pixel(&first, 0, 100), Some(BLUE));

    engine.send(ToEngine::Wheel {
        x: 200.0,
        y: 150.0,
        dx: 0.0,
        dy: -500.0,
    });
    let scrolled = wait_for_top_left(&mut receiver, "the scrolled page", BLUE);

    // A frame the shell still holds is never drawn over by a later one.
    assert_ne!(first.id(), scrolled.id());
    assert_eq!(page_pixel(&first, 0, 0), Some(RED));

    // No pixels travel over the socket in this mode.
    engine.wait_until("the page to finish loading", |state| {
        state.load_status == Some(LoadStatus::Complete)
    });
    assert_eq!(engine.state.top_left, None);
}

/// Not a pass/fail test: prints how many frames per second each delivery path
/// manages for a full-page animation at a typical window size.
/// Run with `cargo test --test probe -- --ignored --nocapture`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "benchmark"]
fn measures_frame_rate() {
    const SIZE: (u32, u32) = (2200, 1420);
    const WARM_UP: Duration = Duration::from_secs(2);
    const MEASURE: Duration = Duration::from_secs(4);

    let base = serve_pages();
    let start = |engine: &mut Engine| {
        engine.wait_until("the engine to be ready", |state| state.ready);
        engine.send(ToEngine::Resize {
            width: SIZE.0,
            height: SIZE.1,
            scale: 2.0,
        });
        engine.send(ToEngine::Navigate {
            url: format!("{base}/animated"),
        });
    };

    // Pixels over the socket.
    let mut engine = Engine::spawn(None);
    start(&mut engine);
    let count_for = |engine: &mut Engine, duration: Duration| {
        let before = engine.state.frames;
        let until = Instant::now() + duration;
        while Instant::now() < until {
            // Applies whatever arrives; the timeout just bounds each wait.
            if let Ok((FromEngine::Frame { .. }, _)) =
                engine.messages.recv_timeout(Duration::from_millis(50))
            {
                engine.state.frames += 1;
            }
        }
        engine.state.frames - before
    };
    count_for(&mut engine, WARM_UP);
    let pixel_frames = count_for(&mut engine, MEASURE);
    drop(engine);

    // Shared GPU surfaces.
    let (mut receiver, service) = surface_share::SurfaceReceiver::new().unwrap();
    let mut engine = Engine::spawn(Some(&service));
    receiver.accept_only(engine.process.id());
    start(&mut engine);
    let mut count_surfaces = |duration: Duration| {
        let until = Instant::now() + duration;
        let mut count = 0;
        while Instant::now() < until {
            if receiver
                .receive(Duration::from_millis(50))
                .unwrap()
                .is_some()
            {
                count += 1;
            }
        }
        count
    };
    count_surfaces(WARM_UP);
    let surface_frames = count_surfaces(MEASURE);

    let per_second = |frames: usize| frames as f64 / MEASURE.as_secs_f64();
    println!("frame rate at {}x{}:", SIZE.0, SIZE.1);
    println!(
        "  pixels over the socket: {:.1} fps",
        per_second(pixel_frames)
    );
    println!(
        "  shared GPU surfaces:    {:.1} fps",
        per_second(surface_frames)
    );
}

/// A page that names a colour for the browser, and changes it when asked.
const COLOURED: &str = r##"<!doctype html><meta name="theme-color" content="#e8552d">
<title>Coloured</title><body style="margin:0;height:100vh;background:#0f0" onclick="document.querySelector('meta').content='rebeccapurple'">x"##;

/// A page that plays a tone, made on the spot, while it is pressed on an
/// odd number of times.
const SOUNDS: &str = r#"<!doctype html><title>Sounds</title>
<body style="margin:0;height:100vh;background:#0f0"><script>
const rate = 8000, seconds = 30, count = rate * seconds;
const bytes = new DataView(new ArrayBuffer(44 + count));
const word = (at, text) => [...text].forEach((c, i) => bytes.setUint8(at + i, c.charCodeAt(0)));
word(0, 'RIFF'); bytes.setUint32(4, 36 + count, true); word(8, 'WAVEfmt ');
bytes.setUint32(16, 16, true); bytes.setUint16(20, 1, true); bytes.setUint16(22, 1, true);
bytes.setUint32(24, rate, true); bytes.setUint32(28, rate, true);
bytes.setUint16(32, 1, true); bytes.setUint16(34, 8, true);
word(36, 'data'); bytes.setUint32(40, count, true);
for (let i = 0; i < count; i++) bytes.setUint8(44 + i, 128 + 2 * Math.sin(i / 3));
const tone = new Audio(URL.createObjectURL(new Blob([bytes], { type: 'audio/wav' })));
document.body.onclick = () => tone.paused ? tone.play() : tone.pause();
</script>"#;

#[test]
fn says_when_a_page_makes_a_sound_and_when_it_stops() {
    let base = serve_pages();
    let mut engine = Engine::spawn(None);
    engine.wait_until("the engine to be ready", |state| state.ready);
    engine.send(ToEngine::Resize {
        width: WIDTH,
        height: HEIGHT,
        scale: 1.0,
    });
    // Silenced, so that the test is not heard; the page is still said to
    // be making its sound.
    engine.send(ToEngine::SetMuted { muted: true });
    engine.send(ToEngine::Navigate {
        url: format!("{base}/sounds"),
    });
    engine.wait_until("the page to paint", |state| {
        state.top_left == Some([0, 255, 0])
    });
    assert!(engine.state.sounds.is_empty());

    let press = |engine: &mut Engine| {
        engine.send(ToEngine::MouseMove { x: 100.0, y: 100.0 });
        for down in [true, false] {
            engine.send(ToEngine::MouseButton {
                x: 100.0,
                y: 100.0,
                button: MouseButton::Primary,
                down,
            });
        }
    };
    press(&mut engine);
    engine.wait_until("the sound", |state| !state.sounds.is_empty());
    assert_eq!(engine.state.sounds, [true]);

    press(&mut engine);
    engine.wait_until("the quiet", |state| state.sounds.len() > 1);
    assert_eq!(engine.state.sounds, [true, false]);

    // Left while it plays, the page takes its sound with it.
    press(&mut engine);
    engine.wait_until("the sound again", |state| state.sounds.len() > 2);
    engine.send(ToEngine::Navigate {
        url: format!("{base}/second"),
    });
    engine.wait_until("the quiet of another page", |state| state.sounds.len() > 3);
    assert_eq!(engine.state.sounds, [true, false, true, false]);
}

#[test]
fn reports_the_colour_a_page_names_and_when_it_changes() {
    let base = serve_pages();
    let mut engine = Engine::spawn(None);
    engine.wait_until("the engine to be ready", |state| state.ready);
    engine.send(ToEngine::Resize {
        width: WIDTH,
        height: HEIGHT,
        scale: 1.0,
    });
    engine.send(ToEngine::Navigate {
        url: format!("{base}/coloured"),
    });
    engine.wait_until("the page's colour", |state| !state.colours.is_empty());
    assert_eq!(engine.state.colours, [Some((232, 85, 45))]);

    // The page changes what it names, and the engine says so. A press counts
    // only once the page itself is painted, and not the empty view before it.
    engine.wait_until("the page to paint", |state| {
        state.top_left == Some([0, 255, 0])
    });
    engine.send(ToEngine::MouseMove { x: 100.0, y: 100.0 });
    for down in [true, false] {
        engine.send(ToEngine::MouseButton {
            x: 100.0,
            y: 100.0,
            button: MouseButton::Primary,
            down,
        });
    }
    engine.wait_until("the changed colour", |state| state.colours.len() > 1);
    assert_eq!(engine.state.colours[1], Some((102, 51, 153)));

    // A page that names none says so, so that the last one is forgotten.
    engine.send(ToEngine::Navigate {
        url: format!("{base}/second"),
    });
    engine.wait_until("no colour", |state| state.colours.len() > 2);
    assert_eq!(engine.state.colours[2], None);
}

#[test]
fn reports_the_icon_and_hands_new_views_to_the_shell() {
    let base = serve_pages();
    let mut engine = Engine::spawn(None);
    engine.wait_until("the engine to be ready", |state| state.ready);
    engine.send(ToEngine::Resize {
        width: WIDTH,
        height: HEIGHT,
        scale: 1.0,
    });
    engine.send(ToEngine::Navigate {
        url: format!("{base}/extras"),
    });

    // A new page has no icon until it names one.
    engine.wait_until("the page's icon", |state| {
        state.favicon.is_some_and(|(width, _, _)| width > 0)
    });
    let (width, height, bytes) = engine.state.favicon.unwrap();
    assert!(width > 0 && height > 0);
    assert_eq!(bytes, (width * height * 4) as usize);

    // A link that opens a new view becomes a request for a new tab, and the
    // page that asked stays where it is.
    engine.wait_until("the page to paint", |state| {
        state.top_left == Some([0, 0, 255])
    });
    engine.send(ToEngine::MouseMove { x: 200.0, y: 50.0 });
    engine.send(ToEngine::MouseButton {
        x: 200.0,
        y: 50.0,
        button: MouseButton::Primary,
        down: true,
    });
    engine.send(ToEngine::MouseButton {
        x: 200.0,
        y: 50.0,
        button: MouseButton::Primary,
        down: false,
    });
    engine.wait_until("a new tab request", |state| !state.opened_tabs.is_empty());
    assert_eq!(engine.state.opened_tabs, [format!("{base}/second")]);
    assert_eq!(engine.state.url, format!("{base}/extras"));
}

#[test]
fn does_what_pages_expect_of_a_browser() {
    use engine_ipc::{Cursor, DownloadState};
    let base = serve_pages();
    let mut engine = Engine::spawn(None);
    engine.wait_until("the engine to be ready", |state| state.ready);
    engine.send(ToEngine::Resize {
        width: WIDTH,
        height: HEIGHT,
        scale: 1.0,
    });
    engine.send(ToEngine::Navigate {
        url: format!("{base}/basics"),
    });
    engine.wait_until("the page to paint", |state| {
        state.top_left == Some([0, 0, 255]) && state.list_pixel == Some([0, 255, 0])
    });
    let press = |engine: &mut Engine, x: f32, y: f32, button: MouseButton| {
        engine.send(ToEngine::MouseMove { x, y });
        for down in [true, false] {
            engine.send(ToEngine::MouseButton { x, y, button, down });
        }
    };

    // Over a link the pointer is a hand, and the page says where it goes.
    engine.send(ToEngine::MouseMove { x: 200.0, y: 50.0 });
    engine.wait_until("the pointer to change", |state| {
        state.cursor == Some(Cursor::Pointer)
    });
    let link = format!("{base}/second");
    engine.wait_until("where the link goes", |state| state.status == link);

    // The other button asks the shell for a menu, saying what is there.
    press(&mut engine, 200.0, 50.0, MouseButton::Secondary);
    engine.wait_until("a menu", |state| !state.menus.is_empty());
    assert_eq!(engine.state.menus, [(Some(link), String::new(), false)]);
    assert_eq!(engine.state.url, format!("{base}/basics"));

    // A select's list is painted over the page.
    press(&mut engine, 200.0, 120.0, MouseButton::Primary);
    engine.wait_until("the list to open", |state| {
        state.list_pixel.is_some_and(|pixel| pixel != [0, 255, 0])
    });
    engine.send(ToEngine::Key {
        key: engine_ipc::Key::Named(engine_ipc::NamedKey::Escape),
        modifiers: engine_ipc::Modifiers::default(),
        down: true,
    });
    engine.wait_until("the list to close", |state| {
        state.list_pixel == Some([0, 255, 0])
    });

    // Looking for words says how many there are.
    engine.send(ToEngine::Find {
        query: "needle".into(),
        forward: true,
        next: false,
    });
    engine.wait_until("what was found", |state| {
        state.finds.last() == Some(&(3, 1))
    });
    engine.send(ToEngine::Find {
        query: "needle".into(),
        forward: true,
        next: true,
    });
    engine.wait_until("the next one", |state| state.finds.last() == Some(&(3, 2)));
    engine.send(ToEngine::StopFind);

    // A field for files asks the shell which, and waits.
    press(&mut engine, 60.0, 220.0, MouseButton::Primary);
    engine.wait_until("a request for files", |state| {
        !state.file_requests.is_empty()
    });
    let (id, multiple) = engine.state.file_requests[0];
    assert!(multiple);
    engine.send(ToEngine::FilesChosen {
        id,
        paths: Vec::new(),
    });

    // What cannot be shown is saved, and the page stays.
    engine.send(ToEngine::Navigate {
        url: format!("{base}/file.bin"),
    });
    engine.wait_until("the file to be saved", |state| {
        state
            .downloads
            .iter()
            .any(|(_, _, state)| *state == DownloadState::Complete)
    });
    let (path, received, _) = engine.state.downloads.last().unwrap().clone();
    assert!(
        std::path::Path::new(&path).ends_with("saved/probe.bin"),
        "{path}"
    );
    assert_eq!(received as usize, FILE.len());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
}

#[test]
fn edits_with_the_systems_own_shortcuts() {
    let base = serve_pages();
    let mut engine = Engine::spawn(None);
    engine.wait_until("the engine to be ready", |state| state.ready);
    engine.send(ToEngine::Resize {
        width: WIDTH,
        height: HEIGHT,
        scale: 1.0,
    });
    engine.send(ToEngine::Navigate {
        url: format!("{base}/edits"),
    });
    engine.wait_until("the page to load", |state| {
        // Chromium takes no input for a page it has not painted yet.
        state.top_left == Some([0, 255, 0])
            && state.title.as_deref() == Some("text:")
            && state.load_status == Some(LoadStatus::Complete)
    });
    // Into the field, as somebody about to type would press it.
    for down in [true, false] {
        engine.send(ToEngine::MouseButton {
            x: 30.0,
            y: 20.0,
            button: MouseButton::Primary,
            down,
        });
    }
    let typed = engine_ipc::Modifiers::default();
    let command = engine_ipc::Modifiers {
        meta: cfg!(target_os = "macos"),
        control: !cfg!(target_os = "macos"),
        ..typed
    };
    let press = |engine: &mut Engine, key: &str, modifiers| {
        for down in [true, false] {
            let key = engine_ipc::Key::Character(key.into());
            engine.send(ToEngine::Key {
                key,
                modifiers,
                down,
            });
        }
    };
    let holds = |engine: &mut Engine, text: &str| {
        let title = format!("text:{text}");
        engine.wait_until(&title, |state| state.title.as_deref() == Some(&title));
    };
    press(&mut engine, "h", typed);
    press(&mut engine, "i", typed);
    holds(&mut engine, "hi");
    press(&mut engine, "a", command);
    press(&mut engine, "x", command);
    holds(&mut engine, "");
    press(&mut engine, "v", command);
    press(&mut engine, "v", command);
    holds(&mut engine, "hihi");
    press(&mut engine, "z", command);
    holds(&mut engine, "hi");
    // Letters that no key of a plain keyboard types.
    press(&mut engine, "é", typed);
    press(&mut engine, "日", typed);
    holds(&mut engine, "hié日");

    // The page is told which key it was, by its place on the keyboard.
    press(&mut engine, "k", typed);
    holds(&mut engine, "hié日k");
    for down in [true, false] {
        engine.send(ToEngine::MouseButton {
            x: 300.0,
            y: 200.0,
            button: MouseButton::Primary,
            down,
        });
    }
    engine.wait_until("the key's place", |state| {
        state.title.as_deref() == Some("pressed:KeyK")
    });
}

#[test]
fn says_when_a_page_cannot_be_loaded() {
    let mut engine = Engine::spawn(None);
    engine.wait_until("the engine to be ready", |state| state.ready);
    // A port that was free a moment ago: nothing listens there.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}/");
    engine.send(ToEngine::Navigate { url: url.clone() });
    engine.wait_until("the failure", |state| state.failed.is_some());
    let (failed, reason) = engine.state.failed.clone().unwrap();
    assert_eq!(failed, url);
    assert_eq!(reason, "ERR_CONNECTION_REFUSED");
}

#[test]
fn asks_the_shell_before_granting_a_permission() {
    let base = serve_pages();
    for (allow, answer) in [(true, "answer: granted"), (false, "answer: denied")] {
        // Chromium ships every permission-gated feature switched off.
        let mut engine = Engine::spawn(None);
        engine.wait_until("the engine to be ready", |state| state.ready);
        engine.send(ToEngine::Navigate {
            url: format!("{base}/asks"),
        });

        engine.wait_until("a permission request", |state| {
            !state.permission_requests.is_empty()
        });
        let (id, feature) = engine.state.permission_requests[0];
        assert_eq!(feature, engine_ipc::Permission::Notifications);
        // The page is still waiting. Its title may arrive after its request.
        engine.wait_until("the page's title", |state| state.title.is_some());
        assert_eq!(engine.state.title.as_deref(), Some("Probe asking"));

        engine.send(ToEngine::PermissionResponse { id, allow });
        engine.wait_until("the page to get the answer", |state| {
            state.title.as_deref() == Some(answer)
        });
    }
}

#[test]
fn reports_documents_it_is_sent_to() {
    let base = serve_pages();
    let mut engine = Engine::spawn(None);
    engine.wait_until("the engine to be ready", |state| state.ready);
    // A view that has been sent nowhere has nothing to say: the shell may
    // be showing an app in its place, which talk of a page would displace.
    engine.settle(Duration::from_millis(700));
    assert_eq!(engine.state.url, "");
    assert_eq!(engine.state.history, None);
    assert_eq!(engine.state.requests, []);
    for (count, path) in ["/doc.page", "/doc.pagec"].iter().enumerate() {
        engine.send(ToEngine::Navigate {
            url: format!("{base}{path}"),
        });
        engine.wait_until("the document to be reported", |state| {
            state.app_documents.len() > count
        });
        assert_eq!(engine.state.app_documents[count], format!("{base}{path}"));
    }
}

#[test]
fn reports_a_link_that_leads_to_an_app() {
    let base = serve_pages();
    let mut engine = Engine::spawn(None);
    engine.wait_until("the engine to be ready", |state| state.ready);
    engine.send(ToEngine::Resize {
        width: WIDTH,
        height: HEIGHT,
        scale: 1.0,
    });
    engine.send(ToEngine::Navigate {
        url: format!("{base}/links-to-app"),
    });
    engine.wait_until("the page to load", |state| {
        state.top_left == Some([0, 0, 255]) && state.load_status == Some(LoadStatus::Complete)
    });
    // An ordinary page is not reported as an app.
    assert_eq!(engine.state.app_documents, [] as [&str; 0]);

    engine.send(ToEngine::MouseMove { x: 200.0, y: 50.0 });
    engine.send(ToEngine::MouseButton {
        x: 200.0,
        y: 50.0,
        button: MouseButton::Primary,
        down: true,
    });
    engine.send(ToEngine::MouseButton {
        x: 200.0,
        y: 50.0,
        button: MouseButton::Primary,
        down: false,
    });
    engine.wait_until("the app to be reported", |state| {
        !state.app_documents.is_empty()
    });
    assert_eq!(engine.state.app_documents, [format!("{base}/app.wasm")]);

    // The engine cannot show it, so it stays on the linking page, which is
    // where the shell's own history says it is.
    engine.settle(Duration::from_millis(700));
    let linking = format!("{base}/links-to-app");
    assert_eq!(engine.state.url, linking);
    assert_eq!(engine.state.title.as_deref(), Some("Probe links to app"));
    assert_eq!(engine.state.history, Some((0, 1, linking)));
}

/// A process as the system lists it.
#[derive(Clone)]
struct Listed {
    id: u32,
    parent: u32,
    command_line: String,
}

/// Every process there is.
fn processes() -> Vec<Listed> {
    let output = if cfg!(windows) {
        Command::new("powershell")
            .args(["-NoProfile", "-Command"])
            .arg(
                "Get-CimInstance Win32_Process | ForEach-Object { \
                 \"$($_.ProcessId) $($_.ParentProcessId) $($_.CommandLine)\" }",
            )
            .output()
    } else {
        Command::new("ps")
            .args(["-axww", "-o", "pid=,ppid=,command="])
            .output()
    };
    let output = output.expect("the processes should be listed");
    let listed: Vec<Listed> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (id, rest) = line.trim_start().split_once(' ')?;
            let (parent, command_line) = rest.trim_start().split_once(' ')?;
            Some(Listed {
                id: id.parse().ok()?,
                parent: parent.parse().ok()?,
                command_line: command_line.to_owned(),
            })
        })
        .collect();
    // None at all would look as if every process had ended.
    assert!(
        output.status.success() && !listed.is_empty(),
        "the processes were not listed, {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    listed
}

/// The processes of `all` that `parent` has started, and those they have: on
/// Linux a renderer is started by a helper of Chromium's.
fn children_of(parent: u32, all: &[Listed]) -> Vec<Listed> {
    all.iter()
        .filter(|process| process.parent == parent && process.id != parent)
        .flat_map(|child| [vec![child.clone()], children_of(child.id, all)].concat())
        .collect()
}

#[test]
fn runs_pages_in_a_confined_process_that_ends_with_the_engine() {
    let base = serve_pages();
    let mut engine = Engine::spawn(None);
    engine.wait_until("the engine to be ready", |state| state.ready);
    engine.send(ToEngine::Resize {
        width: WIDTH,
        height: HEIGHT,
        scale: 1.0,
    });
    engine.send(ToEngine::Navigate {
        url: format!("{base}/"),
    });
    engine.wait_until("the page to load", |state| {
        state.top_left.is_some() && state.load_status == Some(LoadStatus::Complete)
    });

    // The page was loaded and painted, so its scripts and layout ran: in a
    // renderer process of Chromium's, which the kernel confines.
    let engine_process = engine.process.id();
    let all = processes();
    let content = children_of(engine_process, &all);
    // On Linux a renderer is a copy of Chromium's helper and keeps its
    // command line: it is what the confined helper has started and has
    // started nothing itself.
    let renderers: Vec<u32> = if cfg!(target_os = "linux") {
        let helper = content
            .iter()
            .find(|process| {
                let line = &process.command_line;
                line.contains("--type=zygote") && !line.contains("--no-zygote-sandbox")
            })
            .expect("the confined helper");
        let started = children_of(helper.id, &all).into_iter();
        started
            .filter(|process| children_of(process.id, &all).is_empty())
            .map(|process| process.id)
            .collect()
    } else {
        let started = content.iter();
        started
            .filter(|process| process.command_line.contains("--type=renderer"))
            .map(|process| process.id)
            .collect()
    };
    assert!(
        !renderers.is_empty(),
        "the page should have a process of its own"
    );
    for process in &renderers {
        assert!(
            sandbox::is_confined(*process) == Some(true),
            "renderer process {process} is not confined"
        );
    }

    // The engine itself holds the network and the screen, and is not.
    assert!(sandbox::is_confined(engine_process) == Some(false));

    // Killed outright, as the shell does when a tab closes, the engine takes
    // its content processes with it.
    engine.process.kill();
    let deadline = Instant::now() + Duration::from_secs(10);
    let lives = |now: &[Listed]| {
        now.iter()
            .any(|process| content.iter().any(|known| known.id == process.id))
    };
    while lives(&processes()) {
        assert!(
            Instant::now() < deadline,
            "content processes outlived the engine"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Every file under a directory, if there is one.
fn files_under(directory: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(listed) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let paths = listed.flatten().map(|entry| entry.path());
    paths
        .flat_map(|path| match path.is_dir() {
            true => files_under(&path),
            false => vec![path],
        })
        .collect()
}

/// Every tab is a view in the one engine process, so what a site keeps in
/// one tab it finds in the next; and a view can go without the others.
#[test]
fn views_share_what_sites_keep_and_close_apart() {
    let base = serve_pages();
    let process = Process::start();
    let mut first = Engine::open(&process, None);
    let mut second = Engine::open(&process, None);
    first.wait_until("the first view", |state| state.ready);
    second.wait_until("the second view", |state| state.ready);

    first.send(ToEngine::Navigate {
        url: format!("{base}/keeps"),
    });
    first.wait_until("the cookie to be kept", |state| {
        state.title.as_deref() == Some("kept")
    });
    second.send(ToEngine::Navigate {
        url: format!("{base}/tells"),
    });
    second.wait_until("the other view to be given the cookie", |state| {
        state.title.as_deref() == Some("has kept=yes")
    });
    // Each view hears only of its own page.
    assert_eq!(first.state.title.as_deref(), Some("kept"));

    // Closing one view leaves the other working.
    drop(first);
    second.send(ToEngine::Navigate {
        url: format!("{base}/second"),
    });
    second.wait_until("the view left open to go on", |state| {
        state.title.as_deref() == Some("Probe second")
    });

    // When the shell goes, so does the engine, and the profile it was told
    // was only for this run.
    assert!(process.ends_when_let_go(), "the engine outlived the shell");
    let left = files_under(&process.profile);
    assert!(
        !process.profile.exists(),
        "the profile was left behind, with {left:?}"
    );
}
