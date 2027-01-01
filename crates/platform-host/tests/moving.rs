//! Apps moved to better code while they run. In a process of its own,
//! because these apps are small, and what has small ones start on the quick
//! compiler's code holds for every app in the process.

use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use platform_host::code::{self, Compiled};
use platform_host::{
    AppHandle, AppHost, AppUpdate, Event, NodeId, ROOT, Request, Response, Starting, Tree,
};

fn build(directory: &str, artifact: &str) -> Vec<u8> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(directory);
    let status = Command::new(env!("CARGO"))
        .args(["build", "--release", "--target", "wasm32-wasip2"])
        .current_dir(&directory)
        .status()
        .expect("cargo should run");
    assert!(status.success(), "building {} failed", directory.display());
    std::fs::read(
        directory
            .join("target/wasm32-wasip2/release")
            .join(artifact),
    )
    .expect("the app was built")
}

enum Seen {
    Update(AppUpdate),
    Asked(u32),
}

struct Listen(std::sync::mpsc::Sender<Seen>);

impl AppHost for Listen {
    fn update(&self, update: AppUpdate) {
        let _ = self.0.send(Seen::Update(update));
    }
    fn fetch(&self, id: u32, _: Request) {
        let _ = self.0.send(Seen::Asked(id));
    }
}

struct Running {
    app: AppHandle,
    seen: Receiver<Seen>,
    tree: Tree,
    asked: Vec<u32>,
    said: Vec<String>,
    moved: bool,
    /// Why it was not.
    stays: Option<String>,
    compiled: Option<Compiled>,
    profiled: bool,
    stopped: Option<String>,
}

impl Running {
    fn start(bytes: Vec<u8>) -> Self {
        Self::start_at(bytes, "http://localhost/app.wasm")
    }

    fn start_at(bytes: Vec<u8>, url: &str) -> Self {
        Self::start_as(bytes, url, Starting::default())
    }

    fn start_as(bytes: Vec<u8>, url: &str, starting: Starting) -> Self {
        code::start_quickly_from(0);
        let (sender, seen) = channel();
        Self {
            app: platform_host::start_as(bytes, url.into(), Listen(sender), starting),
            seen,
            tree: Tree::new(),
            asked: Vec::new(),
            said: Vec::new(),
            moved: false,
            stays: None,
            compiled: None,
            profiled: false,
            stopped: None,
        }
    }

    /// Hears the app until `done`, or for as long as it keeps talking.
    fn until(&mut self, done: impl Fn(&Self) -> bool) -> bool {
        while !done(self) {
            match self.seen.recv_timeout(Duration::from_secs(20)) {
                Ok(Seen::Asked(id)) => self.asked.push(id),
                Ok(Seen::Update(AppUpdate::Commit(batch))) => {
                    self.tree.apply(batch).expect("a valid batch")
                }
                Ok(Seen::Update(AppUpdate::Better(Ok(moved)))) => {
                    assert!(!self.moved, "an app is moved once");
                    assert!(moved.bytes > 0);
                    self.moved = true;
                }
                Ok(Seen::Update(AppUpdate::Better(Err(reason)))) => self.stays = Some(reason),
                Ok(Seen::Update(AppUpdate::Started(startup))) => {
                    self.compiled = Some(startup.compiled)
                }
                Ok(Seen::Update(AppUpdate::Profile(_))) => self.profiled = true,
                Ok(Seen::Update(AppUpdate::Said(_, line))) => self.said.push(line),
                Ok(Seen::Update(AppUpdate::Stopped(reason))) => self.stopped = Some(reason),
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        true
    }

    fn nodes(&self) -> Vec<NodeId> {
        let (mut found, mut stack) = (Vec::new(), vec![ROOT]);
        while let Some(id) = stack.pop() {
            found.push(id);
            stack.extend(self.tree.node(id).unwrap().children.iter().rev());
        }
        found
    }

    fn shows(&self, text: &str) -> bool {
        self.nodes()
            .into_iter()
            .any(|id| self.tree.node(id).unwrap().text == text)
    }

    fn press(&self, label: &str) {
        let button = self.nodes().into_iter().find(|id| {
            let semantics = self.tree.node(*id).unwrap().semantics.as_ref();
            semantics.is_some_and(|semantics| semantics.label.as_deref() == Some(label))
        });
        let button = button.unwrap_or_else(|| panic!("no node labelled {label}"));
        self.app.send_event(button, Event::Click);
    }
}

#[test]
fn a_moved_app_carries_on_from_where_it_was() {
    let mut counter = Running::start(build("examples/counter-rs", "counter_rs.wasm"));
    assert!(counter.until(|app| app.tree.len() > 1));
    counter.press("Add one");
    counter.press("Add one");
    assert!(counter.until(|app| app.moved && app.shows("2")));
    let nodes = counter.tree.len();
    counter.press("Add one");
    assert!(counter.until(|app| app.shows("3")));
    assert_eq!(counter.tree.len(), nodes);
}

#[test]
fn an_answer_reaches_an_app_that_was_moved_since_it_asked() {
    let mut board = Running::start(build("examples/tracker", "tracker_board.wasm"));
    assert!(board.until(|app| app.moved && !app.asked.is_empty()));
    let issues = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/tracker/data");
    let response = Response {
        status: 200,
        headers: Vec::new(),
        body: std::fs::read(issues.join("issues.json")).unwrap(),
    };
    board.app.send_response(board.asked[0], Ok(response));
    assert!(board.until(|app| app.shows("#1")));
}

#[test]
fn a_moved_app_that_crashes_is_stopped() {
    let mut app = Running::start(build(
        "crates/platform-host/tests/guests/hostile",
        "hostile.wasm",
    ));
    assert!(app.until(|app| app.moved));
    app.app.send_event(1, Event::Click);
    assert!(app.until(|app| app.stopped.is_some()));
    let reason = app.stopped.unwrap();
    assert!(reason.starts_with("The app stopped:"), "{reason}");
}

#[test]
fn an_app_that_prints_still_prints_once_moved() {
    let mut app = Running::start(build("examples/console-rs", "console_rs.wasm"));
    assert!(app.until(|app| app.tree.len() > 1));
    let printed = |press: u32| {
        move |app: &Running| {
            ["output", "error"].iter().all(|stream| {
                let line = format!("printed to standard {stream}, press {press}");
                app.said.contains(&line)
            })
        }
    };
    app.press("Print");
    assert!(app.until(printed(1)), "{:?}", app.said);
    assert!(app.until(|app| app.moved));
    app.press("Print");
    assert!(app.until(printed(2)), "{:?}", app.said);
}

/// Run with `--ignored`; needs TinyGo and wasm-tools.
#[test]
#[ignore = "needs TinyGo and wasm-tools"]
fn a_go_app_is_moved() {
    let app = std::env::temp_dir().join(format!("moving-go-{}.wasm", std::process::id()));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/counter-go/build.sh");
    assert!(
        Command::new(script)
            .arg(&app)
            .status()
            .expect("it runs")
            .success()
    );
    let mut counter = Running::start(std::fs::read(&app).unwrap());
    let _ = std::fs::remove_file(app);
    assert!(counter.until(|app| app.moved && app.tree.len() > 1));
    counter.press("Add one");
    assert!(counter.until(|app| app.shows("1")));
}

/// What an app holds outside its memory, other than its output, is not
/// carried over: such an app goes on where it is.
#[test]
fn an_app_that_holds_its_input_open_stays_and_goes_on() {
    let hostile = build("crates/platform-host/tests/guests/hostile", "hostile.wasm");
    let mut app = Running::start_at(hostile, "http://localhost/hostile.wasm?hold-input");
    assert!(app.until(|app| app.stays.is_some()));
    assert!(!app.moved && app.shows("started"));
    app.app.send_event(1, Event::Click);
    assert!(app.until(|app| app.stopped.is_some()));
}

/// The code kept for the next visit is that of the app with its state
/// opened up, and is found by the app as it came.
#[test]
fn the_next_start_is_on_the_code_the_app_was_moved_to() {
    let (sender, kept) = channel();
    let sender = std::sync::Mutex::new(sender);
    code::on_compiled(move |key, code| drop(sender.lock().unwrap().send((key, code))));
    let sketch = build("examples/sketch-rs", "sketch_rs.wasm");
    let mut first = Running::start(sketch.clone());
    assert!(first.until(|app| app.moved));
    let code = loop {
        // Other tests' apps are compiled meanwhile.
        let (key, code) = kept.recv_timeout(Duration::from_secs(60)).unwrap();
        if key == code::key(&sketch) {
            break code;
        }
    };
    code::offer(code::key(&sketch), code);
    let mut second = Running::start(sketch);
    assert!(second.until(|app| app.compiled.is_some() && app.tree.len() > 1));
    assert_eq!(second.compiled, Some(Compiled::Kept));
    assert_eq!(second.tree.len(), first.tree.len());
}

#[test]
fn a_profiled_app_is_moved_once_the_profile_is_done() {
    let counter = build("examples/counter-rs", "counter_rs.wasm");
    // From its start, so that it cannot be moved before.
    let starting = Starting {
        profile: true,
        ..Starting::default()
    };
    let mut counter = Running::start_as(counter, "http://localhost/app.wasm", starting);
    assert!(counter.until(|app| app.tree.len() > 1));
    counter.press("Add one");
    assert!(counter.until(|app| app.shows("1")));
    // Long enough for the better code to have come.
    std::thread::sleep(Duration::from_secs(1));
    counter.press("Add one");
    assert!(counter.until(|app| app.shows("2")));
    assert!(!counter.moved);
    counter.app.profile(false);
    assert!(counter.until(|app| app.profiled && app.moved));
    counter.press("Add one");
    assert!(counter.until(|app| app.shows("3")));
}

/// Its thread, and the memory with it, does not wait for the compiler.
#[test]
fn an_app_closed_before_its_better_code_comes_is_let_go_at_once() {
    let bytes = build("examples/console-rs", "console_rs.wasm");
    let Running { app, seen, .. } = Running::start(bytes);
    // Before even the quick compiler is done, so the word that it is
    // closed is in the app's queue ahead of any better code.
    drop(app);
    // Its host goes when the app's thread does.
    let ended = loop {
        match seen.recv_timeout(Duration::from_secs(20)) {
            Ok(Seen::Update(AppUpdate::Better(_))) => break false,
            Ok(_) => {}
            Err(error) => break error == std::sync::mpsc::RecvTimeoutError::Disconnected,
        }
    };
    assert!(ended);
}
