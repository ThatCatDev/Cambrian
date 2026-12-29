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
    opened_tabs: Vec<String>,
    app_documents: Vec<String>,
    permission_requests: Vec<(u64, engine_ipc::Permission)>,
}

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

/// Stands in for an app: served as `application/wasm`, which Servo cannot show.
const APP: &str = "\0asm (not really)";

/// Stand in for documents, in both their forms, which Servo cannot show
/// either.
const DOCUMENT: &str = "document 1 \"Hello\"";
const COMPILED_DOCUMENT: &str = "\0changes (not really)";

const LINKS_TO_APP: &str = r#"<!doctype html><title>Probe links to app</title>
<style>body{margin:0} a{display:block;height:100px;background:red}</style>
<a href="/app.wasm">an app</a>"#;

struct Engine {
    child: Child,
    socket: UnixStream,
    messages: Receiver<(FromEngine, Vec<u8>)>,
    state: State,
}

impl Engine {
    fn spawn(arguments: &[&str]) -> Self {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_browser-servo"))
            .args(arguments)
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
        Self {
            child,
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
            match message {
                FromEngine::Ready => self.state.ready = true,
                FromEngine::Frame {
                    width: WIDTH,
                    height: HEIGHT,
                } => {
                    self.state.top_left = Some([payload[0], payload[1], payload[2]]);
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
                FromEngine::OpenTab { url } => self.state.opened_tabs.push(url),
                FromEngine::AppDocument { url } => self.state.app_documents.push(url),
                FromEngine::PermissionRequest { id, feature } => {
                    self.state.permission_requests.push((id, feature));
                }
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
        Some("/animated") => ANIMATED,
        Some("/extras") => EXTRAS,
        Some("/asks") => ASKS,
        Some("/app.wasm") => APP,
        Some("/doc.page") => DOCUMENT,
        Some("/doc.pagec") => COMPILED_DOCUMENT,
        Some("/links-to-app") => LINKS_TO_APP,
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
    let mut engine = Engine::spawn(&[]);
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

    // Clicking the link navigates.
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
    let mut engine = Engine::spawn(&["--surface-service", &service]);
    receiver.accept_only(engine.child.id());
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
    let mut engine = Engine::spawn(&[]);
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
    let mut engine = Engine::spawn(&["--surface-service", &service]);
    receiver.accept_only(engine.child.id());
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

#[test]
fn reports_the_icon_and_hands_new_views_to_the_shell() {
    let base = serve_pages();
    let mut engine = Engine::spawn(&[]);
    engine.wait_until("the engine to be ready", |state| state.ready);
    engine.send(ToEngine::Resize {
        width: WIDTH,
        height: HEIGHT,
        scale: 1.0,
    });
    engine.send(ToEngine::Navigate {
        url: format!("{base}/extras"),
    });

    engine.wait_until("the page's icon", |state| state.favicon.is_some());
    let (width, height, bytes) = engine.state.favicon.unwrap();
    assert!(width > 0 && height > 0);
    assert_eq!(bytes, (width * height * 4) as usize);

    // A link that opens a new view becomes a request for a new tab, and the
    // page that asked stays where it is.
    engine.wait_until("the page to paint", |state| state.top_left.is_some());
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
fn asks_the_shell_before_granting_a_permission() {
    let base = serve_pages();
    for (allow, answer) in [(true, "answer: granted"), (false, "answer: denied")] {
        // Servo ships every permission-gated feature switched off.
        let mut engine = Engine::spawn(&["--enable-pref", "dom_notification_enabled"]);
        engine.wait_until("the engine to be ready", |state| state.ready);
        engine.send(ToEngine::Navigate {
            url: format!("{base}/asks"),
        });

        engine.wait_until("a permission request", |state| {
            !state.permission_requests.is_empty()
        });
        let (id, feature) = engine.state.permission_requests[0];
        assert_eq!(feature, engine_ipc::Permission::Notifications);
        // The page is still waiting.
        assert_eq!(engine.state.title.as_deref(), Some("Probe asking"));

        engine.send(ToEngine::PermissionResponse { id, allow });
        engine.wait_until("the page to get the answer", |state| {
            state.title.as_deref() == Some(answer)
        });
    }
}

#[test]
fn reports_documents_it_is_sent_to_or_reloads() {
    let base = serve_pages();
    let mut engine = Engine::spawn(&[]);
    engine.wait_until("the engine to be ready", |state| state.ready);
    for (count, path) in ["/doc.page", "/doc.pagec"].iter().enumerate() {
        engine.send(ToEngine::Navigate {
            url: format!("{base}{path}"),
        });
        engine.wait_until("the document to be reported", |state| {
            state.app_documents.len() > count
        });
        assert_eq!(engine.state.app_documents[count], format!("{base}{path}"));
    }
    // Reloading is how a tab left on Servo's "unknown content type" gets out.
    engine.send(ToEngine::Reload);
    engine.wait_until("the reload to be reported", |state| {
        state.app_documents.len() > 2
    });
    assert_eq!(engine.state.app_documents[2], format!("{base}/doc.pagec"));
}

#[test]
fn reports_a_link_that_leads_to_an_app() {
    let base = serve_pages();
    let mut engine = Engine::spawn(&[]);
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
        state.top_left.is_some() && state.load_status == Some(LoadStatus::Complete)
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

    // The shell answers by going back, which returns to the linking page.
    engine.send(ToEngine::Traverse { delta: -1 });
    engine.wait_until("the linking page again", |state| {
        state.url == format!("{base}/links-to-app")
            && state.title.as_deref() == Some("Probe links to app")
    });
}

/// The processes `parent` has started.
fn children_of(parent: u32) -> Vec<u32> {
    let output = Command::new("/usr/bin/pgrep")
        .args(["-P", &parent.to_string()])
        .output()
        .expect("pgrep should run");
    let listed = String::from_utf8_lossy(&output.stdout);
    listed
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

fn is_running(process: u32) -> bool {
    let status = Command::new("/bin/kill")
        .args(["-0", &process.to_string()])
        .output();
    status.is_ok_and(|output| output.status.success())
}

/// Whether the kernel is confining the process.
#[cfg(target_os = "macos")]
fn is_sandboxed(process: u32) -> bool {
    unsafe extern "C" {
        fn sandbox_check(pid: i32, operation: *const std::ffi::c_char, kind: i32, ...) -> i32;
    }
    // SAFETY: with no operation named, the call only reads whether the
    // process has a sandbox.
    unsafe { sandbox_check(process as i32, std::ptr::null(), 0) == 1 }
}

#[test]
#[cfg(target_os = "macos")]
fn runs_pages_in_a_confined_process_that_ends_with_the_engine() {
    let base = serve_pages();
    let mut engine = Engine::spawn(&[]);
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
    // process of their own, which the kernel confines.
    let engine_process = engine.child.id();
    let content = children_of(engine_process);
    assert!(
        !content.is_empty(),
        "the page should have a process of its own"
    );
    for process in &content {
        assert!(
            is_sandboxed(*process),
            "content process {process} is not confined"
        );
    }
    // They keep nothing the engine had open: not its link to the shell (a
    // socket), nor any file outside the system's own.
    let open_files = |process: u32| {
        let listed = Command::new("/usr/sbin/lsof")
            .args(["-p", &process.to_string(), "-Ftn"])
            .output()
            .expect("lsof should run");
        String::from_utf8_lossy(&listed.stdout).into_owned()
    };
    assert!(
        open_files(engine_process).contains("tunix"),
        "the check can see a socket"
    );
    for process in &content {
        let open = open_files(*process);
        assert!(
            open.contains("browser-servo"),
            "lsof should list the process:\n{open}"
        );
        assert!(
            !open.contains("tunix"),
            "content process {process} has a socket:\n{open}"
        );
        let home = std::env::var("HOME").unwrap();
        let own_program = env!("CARGO_BIN_EXE_browser-servo");
        let strays: Vec<&str> = open
            .lines()
            .filter_map(|line| line.strip_prefix('n'))
            .filter(|name| name.starts_with(&home) || name.starts_with("/private/var/folders"))
            .filter(|name| *name != own_program && *name != env!("CARGO_MANIFEST_DIR"))
            .collect();
        assert_eq!(
            strays,
            [] as [&str; 0],
            "content process {process} has files open"
        );
    }

    // The engine itself holds the network and the screen, and is not.
    assert!(!is_sandboxed(engine_process));

    // Killed outright, as the shell does when a tab closes, the engine takes
    // its content processes with it.
    engine.child.kill().unwrap();
    engine.child.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while content.iter().any(|process| is_running(*process)) {
        assert!(
            Instant::now() < deadline,
            "content processes outlived the engine"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
