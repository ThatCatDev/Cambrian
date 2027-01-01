//! Apps moved to better code while they run (an experiment:
//! docs/experiments/moving-to-better-code). In a process of its own,
//! because what turns it on holds for every app in the process.

use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use platform_host::{AppHandle, AppHost, AppUpdate, Event, NodeId, ROOT, Request, Response, Tree};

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
    stopped: Option<String>,
}

impl Running {
    fn start(bytes: Vec<u8>) -> Self {
        platform_host::code::start_quickly_from(0);
        platform_host::code::move_running_apps(true);
        let (sender, seen) = channel();
        Self {
            app: platform_host::start(bytes, "http://localhost/app.wasm".into(), Listen(sender)),
            seen,
            tree: Tree::new(),
            asked: Vec::new(),
            said: Vec::new(),
            moved: false,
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
                Ok(Seen::Update(AppUpdate::Notice(notice))) => {
                    self.moved |= notice.contains("moved to faster code")
                }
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
    app.press("Print");
    assert!(app.until(|app| !app.said.is_empty()));
    let moved = app.until(|app| app.moved);
    let before = app.said.len();
    app.press("Print");
    assert!(app.until(|app| app.said.len() > before), "{:?}", app.said);
    assert!(moved, "an app that has printed should still be moved");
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

#[test]
fn what_is_not_an_app_is_refused() {
    assert!(platform_host::movable::movable(b"not an app").is_err());
    assert!(platform_host::movable::movable(b"\0asm\x01\0\0\0").is_err());
}
