//! Runs real app components: the Rust counter example and a hostile test app.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use platform_host::{AppHandle, AppUpdate, Event, NodeId, ROOT, Role, Tree};

/// Builds the app crate in `directory` (relative to the repository) for
/// WebAssembly and returns the component's bytes.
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
    let path: PathBuf = directory
        .join("target/wasm32-wasip2/release")
        .join(artifact);
    std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// A running app and the tree its commits have built.
struct Running {
    app: AppHandle,
    updates: Receiver<AppUpdate>,
    tree: Tree,
}

impl Running {
    fn start(bytes: Vec<u8>, url: &str) -> Self {
        let (sender, updates) = channel();
        let app = platform_host::start(bytes, url.into(), move |update| {
            let _ = sender.send(update);
        });
        Self {
            app,
            updates,
            tree: Tree::new(),
        }
    }

    fn next_update(&mut self) -> AppUpdate {
        loop {
            let update = self
                .updates
                .recv_timeout(Duration::from_secs(60))
                .expect("the app should say something");
            // What it is called for, and its session when it stops, are
            // for the tests about those.
            if !matches!(update, AppUpdate::Heard(_) | AppUpdate::Session(_)) {
                return update;
            }
        }
    }

    /// Waits for the next commit and applies it.
    fn commit(&mut self) {
        match self.next_update() {
            AppUpdate::Commit(batch) => self.tree.apply(batch).expect("a valid batch"),
            AppUpdate::Stopped(reason) => panic!("the app stopped: {reason}"),
            other => panic!("expected a commit, got {other:?}"),
        }
    }

    /// Waits for the app to stop and returns why.
    fn stopped(&mut self) -> String {
        loop {
            if let AppUpdate::Stopped(reason) = self.next_update() {
                return reason;
            }
        }
    }

    /// Every node under the root, depth first.
    fn nodes(&self) -> Vec<NodeId> {
        let mut found = Vec::new();
        let mut stack = vec![ROOT];
        while let Some(id) = stack.pop() {
            found.push(id);
            stack.extend(self.tree.node(id).unwrap().children.iter().rev());
        }
        found
    }

    fn texts(&self) -> Vec<&str> {
        let texts = self
            .nodes()
            .into_iter()
            .map(|id| self.tree.node(id).unwrap().text.as_str());
        texts.filter(|text| !text.is_empty()).collect()
    }

    fn node_labelled(&self, label: &str) -> NodeId {
        let has_label = |id: &NodeId| {
            let semantics = self.tree.node(*id).unwrap().semantics.as_ref();
            semantics.is_some_and(|semantics| semantics.label.as_deref() == Some(label))
        };
        self.nodes()
            .into_iter()
            .find(has_label)
            .unwrap_or_else(|| panic!("no node labelled {label}"))
    }
}

#[test]
fn the_rust_counter_counts() {
    let bytes = build("examples/counter-rs", "counter_rs.wasm");
    let mut counter = Running::start(bytes, "http://localhost/counter-rs.wasm");
    counter.commit();
    assert_eq!(
        counter.texts(),
        ["A counter in Rust", "0", "−", "Reset", "+"]
    );

    // The buttons say what they are and ask for clicks.
    let add = counter.node_labelled("Add one");
    let button = counter.tree.node(add).unwrap();
    assert_eq!(button.semantics.as_ref().unwrap().role, Role::Button);
    assert!(button.listens_click);
    assert!(!button.hover_style.is_empty());

    counter.app.send_event(add, Event::Click);
    counter.commit();
    counter.app.send_event(add, Event::Click);
    counter.commit();
    assert_eq!(counter.texts()[1], "2");

    counter
        .app
        .send_event(counter.node_labelled("Subtract one"), Event::Click);
    counter.commit();
    assert_eq!(counter.texts()[1], "1");
    let nodes_before = counter.tree.len();

    // Typing a name changes the heading; the tree keeps its shape.
    let name = counter.node_labelled("Your name");
    counter
        .app
        .send_event(name, Event::TextChanged("Ada".into()));
    counter.commit();
    assert_eq!(counter.texts()[0], "Ada's counter in Rust");
    assert_eq!(counter.tree.len(), nodes_before);
}

#[test]
fn the_sketch_pad_draws_what_the_pointer_does() {
    use platform_host::{DrawCommand, Point, Size};

    let bytes = build("examples/sketch-rs", "sketch_rs.wasm");
    let mut sketch = Running::start(bytes, "http://localhost/sketch-rs.wasm");
    sketch.commit();
    let pad = sketch.node_labelled("Drawing pad with 0 strokes");
    let surface = sketch.tree.node(pad).unwrap();
    assert_eq!(surface.kind, platform_host::NodeKind::Surface);
    assert_eq!(surface.semantics.as_ref().unwrap().role, Role::Image);
    assert!(surface.listens_resized && surface.listens_pointer);
    // It does not know its size yet, so it has drawn nothing.
    assert!(surface.drawing.is_empty());

    let size = Size {
        width: 240.0,
        height: 120.0,
    };
    sketch.app.send_event(pad, Event::Resized(size));
    sketch.commit();
    let strokes = |sketch: &Running| {
        let drawing = &sketch.tree.node(pad).unwrap().drawing;
        let stroked = |command: &&DrawCommand| matches!(command, DrawCommand::StrokePath(_));
        drawing.iter().filter(stroked).count()
    };
    let drawing = sketch.tree.node(pad).unwrap().drawing.clone();
    // The paper is drawn to fit, with a hint on it.
    let DrawCommand::Rectangle(paper) = &drawing[0] else {
        panic!("{:?}", drawing[0]);
    };
    assert_eq!(paper.size, size);
    assert!(matches!(drawing.last(), Some(DrawCommand::Text(_))));
    assert_eq!(strokes(&sketch), 0);

    let at = |x, y| Point { x, y };
    // Moving without pressing draws nothing and sends nothing.
    sketch
        .app
        .send_event(pad, Event::PointerMoved(at(5.0, 5.0)));
    for event in [
        Event::PointerDown(at(10.0, 10.0)),
        Event::PointerMoved(at(40.0, 30.0)),
        Event::PointerMoved(at(80.0, 20.0)),
    ] {
        sketch.app.send_event(pad, event);
        sketch.commit();
    }
    sketch.app.send_event(pad, Event::PointerUp(at(80.0, 20.0)));
    sketch
        .app
        .send_event(pad, Event::PointerMoved(at(90.0, 90.0)));
    assert_eq!(strokes(&sketch), 1);
    let drawing = sketch.tree.node(pad).unwrap().drawing.clone();
    let Some(DrawCommand::StrokePath(stroke)) = drawing.last() else {
        panic!("{:?}", drawing.last());
    };
    assert_eq!(stroke.segments.len(), 3);
    assert_eq!(sketch.texts(), ["1 stroke", "Clear"]);

    let clear = sketch
        .nodes()
        .into_iter()
        .find(|id| {
            let node = sketch.tree.node(*id).unwrap();
            node.listens_click
                && node.children.len() == 1
                && node.semantics.is_some()
                && node.semantics.as_ref().unwrap().label.is_none()
        })
        .expect("the Clear button");
    sketch.app.send_event(clear, Event::Click);
    sketch.commit();
    assert_eq!(strokes(&sketch), 0);
    assert_eq!(sketch.texts(), ["0 strokes", "Clear"]);
}

fn hostile_bytes() -> Vec<u8> {
    build("crates/platform-host/tests/guests/hostile", "hostile.wasm")
}

fn hostile(behaviour: &str) -> Running {
    let mut app = Running::start(
        hostile_bytes(),
        &format!("http://localhost/hostile.wasm?{behaviour}"),
    );
    app.commit();
    assert_eq!(app.texts(), ["started"]);
    app
}

#[test]
fn an_app_that_never_returns_is_stopped() {
    assert_eq!(hostile("spin").stopped(), "The app stopped responding.");
}

#[test]
fn an_app_finds_no_files_and_no_environment() {
    for behaviour in [
        "read-file",
        "list-directory",
        "write-file",
        "read-environment",
    ] {
        let mut app = hostile(behaviour);
        app.commit();
        assert_eq!(app.texts(), ["nothing"], "{behaviour}");
    }
    assert!(!Path::new("/tmp/from-an-app").exists());
}

#[test]
fn an_app_that_reaches_for_the_network_or_the_clock_is_stopped() {
    for (behaviour, interface) in [("connect", "wasi:sockets/"), ("read-clock", "wasi:clocks/")] {
        let reason = hostile(behaviour).stopped();
        assert!(
            reason.starts_with("The app stopped:"),
            "{behaviour}: {reason}"
        );
        assert!(reason.contains(interface), "{behaviour}: {reason}");
        assert!(
            reason.contains("which apps are not given"),
            "{behaviour}: {reason}"
        );
    }
}

#[test]
fn an_app_cannot_take_unlimited_memory() {
    let reason = hostile("use-all-memory").stopped();
    assert!(reason.starts_with("The app stopped:"), "{reason}");
}

/// Large apps start on code from the quick compiler, which has to keep
/// to the same limits. The apps here are small, so they are sent that way
/// by hand. Other tests running meanwhile may go that way too; they hold
/// on either compiler's code.
#[test]
fn the_limits_hold_on_quickly_compiled_code() {
    platform_host::code::start_quickly_from(0);
    assert_eq!(hostile("spin").stopped(), "The app stopped responding.");
    let reason = hostile("use-all-memory").stopped();
    assert!(reason.starts_with("The app stopped:"), "{reason}");
    let mut app = hostile("");
    app.app.send_event(1, Event::Click);
    let reason = app.stopped();
    assert!(reason.starts_with("The app stopped:"), "{reason}");
    platform_host::code::start_quickly_from(platform_host::code::QUICK_FROM);
}

#[test]
fn a_well_behaved_app_keeps_running_and_a_crash_in_a_handler_stops_it() {
    let mut app = hostile("");
    // Nothing more until it is clicked, when its handler panics.
    assert!(
        app.updates
            .recv_timeout(Duration::from_millis(200))
            .is_err()
    );
    app.app.send_event(1, Event::Click);
    let reason = app.stopped();
    assert!(reason.starts_with("The app stopped:"), "{reason}");
}

#[test]
fn changes_are_not_seen_until_committed() {
    let app = hostile("uncommitted");
    assert!(
        app.updates
            .recv_timeout(Duration::from_millis(200))
            .is_err()
    );
    assert_eq!(app.texts(), ["started"]);
}

#[test]
fn a_change_to_a_node_that_does_not_exist_is_refused() {
    let mut app = hostile("unknown-node");
    let AppUpdate::Commit(batch) = app.next_update() else {
        panic!("expected the bad commit");
    };
    assert_eq!(
        app.tree.apply(batch),
        Err(platform_host::TreeError::UnknownNode(42))
    );
}

#[test]
fn drawing_in_a_node_that_is_not_a_surface_is_refused() {
    let mut app = hostile("draw-on-text");
    let AppUpdate::Commit(batch) = app.next_update() else {
        panic!("expected the bad commit");
    };
    assert_eq!(
        app.tree.apply(batch),
        Err(platform_host::TreeError::CannotBeDrawnIn(1))
    );
}

#[test]
fn bytes_that_are_not_a_component_are_refused() {
    let mut app = Running::start(b"<!doctype html>".to_vec(), "http://localhost/page");
    assert!(app.stopped().starts_with("This is not a valid app:"));
}

/// The same counter written in Go against the raw interface.
/// Run with `cargo test -p platform-host -- --ignored`.
#[test]
#[ignore = "needs TinyGo and wasm-tools"]
fn the_go_counter_counts() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/counter-go");
    let component = directory.join("build/counter-go.wasm");
    let status = Command::new(directory.join("build.sh"))
        .arg(&component)
        .status();
    assert!(
        status.expect("build.sh should run").success(),
        "building the Go counter failed"
    );

    let bytes = std::fs::read(&component).unwrap();
    let mut counter = Running::start(bytes, "http://localhost/counter-go.wasm");
    counter.commit();
    assert_eq!(counter.texts(), ["A counter in Go", "0", "−", "Reset", "+"]);

    let add = counter.node_labelled("Add one");
    assert_eq!(
        counter
            .tree
            .node(add)
            .unwrap()
            .semantics
            .as_ref()
            .unwrap()
            .role,
        Role::Button
    );
    for _ in 0..3 {
        counter.app.send_event(add, Event::Click);
        counter.commit();
    }
    assert_eq!(counter.texts()[1], "3");
    counter.node_labelled("Count: 3");

    counter
        .app
        .send_event(counter.node_labelled("Reset to zero"), Event::Click);
    counter.commit();
    assert_eq!(counter.texts()[1], "0");
}

#[test]
fn an_app_given_nothing_has_no_storage() {
    let mut app = hostile("store=x");
    app.commit();
    assert_eq!(app.texts(), [r#"Err("this app has no storage")"#]);
}

/// A host that records what the app asks for and keeps a store in memory.
struct Recording {
    updates: std::sync::mpsc::Sender<AppUpdate>,
    requests: std::sync::mpsc::Sender<(u32, platform_host::Request)>,
    storage: std::sync::Mutex<platform_host::storage::Storage>,
}

impl platform_host::AppHost for Recording {
    fn update(&self, update: AppUpdate) {
        let _ = self.updates.send(update);
    }

    fn fetch(&self, id: u32, request: platform_host::Request) {
        let _ = self.requests.send((id, request));
    }

    fn storage_get(&self, key: &str) -> Option<Vec<u8>> {
        self.storage.lock().unwrap().get(key).map(<[u8]>::to_vec)
    }

    fn storage_set(&self, key: String, value: Vec<u8>) -> Result<(), String> {
        self.storage.lock().unwrap().set(key, value)
    }

    fn storage_remove(&self, key: &str) {
        self.storage.lock().unwrap().remove(key);
    }
}

#[test]
fn requests_go_to_the_host_and_answers_come_back() {
    let (updates, received) = channel();
    let (requests, asked) = channel();
    let host = Recording {
        updates,
        requests,
        storage: Default::default(),
    };
    let url = "http://localhost/hostile.wasm?fetch=/api/items";
    let app = platform_host::start(hostile_bytes(), url.into(), host);
    let mut running = Running {
        app,
        updates: received,
        tree: Tree::new(),
    };
    running.commit();

    // The app is handed nothing that could make the request itself: all it
    // can do is ask.
    let (id, request) = asked.recv_timeout(Duration::from_secs(60)).unwrap();
    assert_eq!((id, request.url.as_str()), (7, "/api/items"));
    assert_eq!(request.method, platform_host::Method::Get);

    let response = platform_host::Response {
        status: 200,
        headers: Vec::new(),
        body: b"hello".to_vec(),
    };
    running.app.send_response(id, Ok(response));
    running.commit();
    assert_eq!(running.texts(), ["7: 200 hello"]);

    running.app.send_response(id, Err("no".into()));
    running.commit();
    assert_eq!(running.texts(), ["7: refused: no"]);
}

#[test]
fn an_app_that_floods_the_host_with_requests_is_stopped() {
    let mut app = hostile("fetch-flood");
    assert!(app.stopped().contains("too many requests at once"));
}

#[test]
fn storage_goes_through_the_host() {
    let start = |query: &str, storage: platform_host::storage::Storage| {
        let (updates, received) = channel();
        let (requests, _) = channel();
        let host = Recording {
            updates,
            requests,
            storage: storage.into(),
        };
        let url = format!("http://localhost/hostile.wasm?{query}");
        let app = platform_host::start(hostile_bytes(), url, host);
        let mut running = Running {
            app,
            updates: received,
            tree: Tree::new(),
        };
        running.commit();
        running.commit();
        running.texts()[0].to_owned()
    };
    let mut kept = platform_host::storage::Storage::default();
    kept.set("kept".into(), b"before".to_vec()).unwrap();
    assert_eq!(start("stored", kept.clone()), r#"Some("before")"#);
    assert_eq!(start("forget", kept), "None");
    assert_eq!(start("store=after", Default::default()), "Ok(())");
}

#[test]
fn an_app_rendered_ahead_of_time_builds_the_same_page_from_what_it_was_told() {
    use platform_host::document::{AppLine, Format, Reader, Start, stream};

    let url = "http://localhost/hostile.wasm?fetch=/api/items";
    let mut asked = Vec::new();
    let rendered = platform_host::render(&hostile_bytes(), url, |request| {
        asked.push(request.url.clone());
        Ok(platform_host::Response {
            status: 200,
            headers: Vec::new(),
            body: b"hello".to_vec(),
        })
    })
    .unwrap();
    assert_eq!(asked, ["/api/items"]);
    assert_eq!(rendered.recording.answers.len(), 1);
    let mut page = Tree::new();
    for batch in rendered.batches.clone() {
        page.apply(batch).unwrap();
    }
    assert_eq!(page.node(1).unwrap().text, "7: 200 hello");

    // The recording travels in the page's document.
    let app = AppLine {
        url: "hostile.wasm".into(),
        start: Start::Load,
    };
    let document =
        stream::encode_rendered(Some(&app), Some(&rendered.recording), &rendered.batches);
    let mut reader = Reader::new(Format::Stream);
    reader.feed(&document).unwrap();
    let recording = reader.take_recording().expect("the recording");
    assert_eq!(recording, rendered.recording);
    // A document with no app has nobody to replay one to.
    let orphan = stream::encode_rendered(None, Some(&rendered.recording), &[]);
    assert_eq!(
        Reader::new(Format::Stream).feed(&orphan).unwrap_err(),
        "it has a recording but names no app"
    );

    // Started from the recording, the app asks the host for nothing and
    // ends up with the page that was rendered.
    let (updates, received) = channel();
    let (requests, made) = channel();
    let host = Recording {
        updates,
        requests,
        storage: Default::default(),
    };
    let _app = platform_host::start_replaying(hostile_bytes(), url.into(), host, Some(recording));
    let mut built = Tree::new();
    loop {
        match received.recv_timeout(Duration::from_secs(60)).unwrap() {
            AppUpdate::Heard(_) => {}
            AppUpdate::Commit(batch) => built.apply(batch).unwrap(),
            AppUpdate::Notice(text) => {
                assert_eq!(
                    text,
                    "The page's app started with 1 of its requests answered from the page."
                );
                break;
            }
            other => panic!("expected the app to start, got {other:?}"),
        }
    }
    assert!(built == page);
    assert!(made.try_recv().is_err());
}

#[test]
fn an_app_being_debugged_is_held_where_it_crashed_and_can_be_looked_into() {
    use platform_host::DebugCommand;

    let bytes = build("examples/console-rs", "console_rs.wasm");
    let (sender, updates) = channel();
    let url = "http://localhost/console-rs.wasm?panic".to_owned();
    let app = platform_host::start_debugging(bytes, url, move |update| {
        let _ = sender.send(update);
    });
    let next = || {
        updates
            .recv_timeout(Duration::from_secs(120))
            .expect("the app should say something")
    };
    // It says what it says, and then it is held, not stopped.
    let pause = loop {
        match next() {
            AppUpdate::Said(..) | AppUpdate::Heard(_) | AppUpdate::Session(_) => {}
            AppUpdate::Paused(pause) => break pause,
            other => panic!("expected the app to be paused, got {other:?}"),
        }
    };
    assert!(pause.reason.starts_with("It crashed"), "{}", pause.reason);
    // The calls it was in, innermost first, by name and by line, each with
    // its variables as WebAssembly has them.
    let functions: Vec<&str> = pause
        .frames
        .iter()
        .map(|frame| frame.function.as_str())
        .collect();
    let share = pause
        .frames
        .iter()
        .find(|frame| frame.function == "console_rs::share")
        .unwrap_or_else(|| panic!("the app's function is not among {functions:#?}"));
    assert!(
        share
            .place
            .as_deref()
            .is_some_and(|place| place.contains("src/lib.rs:"))
    );
    // Its two parameters and whatever else the compiler gave it. An
    // optimised function uses its variables for whatever it likes, so
    // what they hold is not checked.
    assert!(share.locals.len() >= 2, "{:?}", share.locals);
    assert!(share.locals.iter().all(|local| local.starts_with("i32 ")));
    assert_eq!(functions.last(), Some(&"init"));
    // Its globals, and the memory at the top of its own stack.
    assert!(!pause.globals.is_empty());
    assert!(pause.memory_size >= 65536);
    let stack = pause.memory.as_ref().expect("the top of its stack");
    assert_eq!(stack.bytes.len(), 256);

    // Any other part of its memory can be asked for while it is held.
    app.send_debug(DebugCommand::Memory { address: 1024 });
    match next() {
        AppUpdate::Memory(part) => {
            assert_eq!(part.address, 1024);
            assert_eq!(part.bytes.len(), 256);
        }
        other => panic!("expected memory, got {other:?}"),
    }
    app.send_debug(DebugCommand::Memory { address: u64::MAX });
    match next() {
        AppUpdate::Memory(part) => assert!(part.bytes.is_empty()),
        other => panic!("expected no memory, got {other:?}"),
    }
    // Nothing more comes until it is let go; then it stops as it would have.
    assert!(updates.recv_timeout(Duration::from_millis(300)).is_err());
    app.send_debug(DebugCommand::Continue);
    assert_eq!(next(), AppUpdate::Resumed);
    loop {
        match next() {
            AppUpdate::Said(..) | AppUpdate::Heard(_) | AppUpdate::Session(_) => {}
            AppUpdate::Stopped(reason) => break assert!(reason.starts_with("The app stopped")),
            other => panic!("expected the app to stop, got {other:?}"),
        }
    }
}

#[test]
fn an_app_being_debugged_that_never_returns_is_held_where_it_was() {
    use platform_host::DebugCommand;

    let bytes = build("examples/console-rs", "console_rs.wasm");
    let (sender, updates) = channel();
    let url = "http://localhost/console-rs.wasm".to_owned();
    let app = platform_host::start_debugging(bytes, url, move |update| {
        let _ = sender.send(update);
    });
    let next = || {
        updates
            .recv_timeout(Duration::from_secs(120))
            .expect("the app should say something")
    };
    let mut tree = Tree::new();
    loop {
        match next() {
            AppUpdate::Said(..) | AppUpdate::Heard(_) | AppUpdate::Session(_) => {}
            AppUpdate::Commit(batch) => break tree.apply(batch).expect("a valid batch"),
            other => panic!("expected a commit, got {other:?}"),
        }
    }
    // The button that never returns is a listening node around its words.
    let mut stack = vec![ROOT];
    let mut button = None;
    while let Some(id) = stack.pop() {
        let node = tree.node(id).unwrap();
        for child in &node.children {
            if tree.node(*child).unwrap().text == "Never return" {
                button = Some(id);
            }
            stack.push(*child);
        }
    }
    app.send_event(button.expect("the button"), Event::Click);
    let pause = loop {
        match next() {
            AppUpdate::Said(..) | AppUpdate::Heard(_) | AppUpdate::Session(_) => {}
            AppUpdate::Paused(pause) => break pause,
            other => panic!("expected the app to be paused, got {other:?}"),
        }
    };
    assert!(
        pause.reason.starts_with("It stopped responding"),
        "{}",
        pause.reason
    );
    assert!(!pause.frames.is_empty());
    assert_eq!(pause.frames.last().unwrap().function, "on-event");
    app.send_debug(DebugCommand::Continue);
    assert_eq!(next(), AppUpdate::Resumed);
    loop {
        match next() {
            AppUpdate::Said(..) | AppUpdate::Heard(_) | AppUpdate::Session(_) => {}
            AppUpdate::Stopped(reason) => break assert!(reason.contains("stopped responding")),
            other => panic!("expected the app to stop, got {other:?}"),
        }
    }
}

#[test]
fn an_app_told_again_what_it_was_told_comes_to_where_it_was() {
    let bytes = build("examples/counter-rs", "counter_rs.wasm");
    let mut counter = Running::start(bytes.clone(), "http://localhost/counter-rs.wasm");
    counter.commit();
    let add = counter.node_labelled("Add one");
    for _ in 0..3 {
        counter.app.send_event(add, Event::Click);
        counter.commit();
    }
    assert_eq!(counter.texts()[1], "3");

    // Asked, it says everything it was told: its start and three clicks.
    counter.app.ask_session();
    let session = loop {
        match counter.updates.recv_timeout(Duration::from_secs(60)) {
            Ok(AppUpdate::Session(session)) => break *session.expect("a session"),
            Ok(_) => {}
            Err(_) => panic!("the app should say its session"),
        }
    };
    assert_eq!(session.url, "http://localhost/counter-rs.wasm");
    let heard: Vec<String> = session
        .steps
        .iter()
        .map(|step| step.heard.summary())
        .collect();
    let click = format!("a click on node {add}");
    assert_eq!(heard, ["the start", &click, &click, &click]);
    // It survives being saved, and what is not a session is refused.
    let saved = session.to_file();
    assert_eq!(
        platform_host::replay::Session::from_file(&saved),
        Ok(session.clone())
    );
    assert!(platform_host::replay::Session::from_file(&saved[3..]).is_err());

    // A fresh copy of the app, told the same, builds the same page.
    let (sender, updates) = channel();
    let url = "http://localhost/counter-rs.wasm".to_owned();
    let host = move |update| {
        let _ = sender.send(update);
    };
    let app = platform_host::start_from_session(bytes, url, host, session, false);
    let mut again = Running {
        app,
        updates,
        tree: Tree::new(),
    };
    let mut heard = Vec::new();
    loop {
        match again.updates.recv_timeout(Duration::from_secs(60)).unwrap() {
            AppUpdate::Heard(what) => heard.push(what),
            AppUpdate::Commit(batch) => again.tree.apply(batch).unwrap(),
            AppUpdate::Notice(notice) => {
                break assert_eq!(
                    notice,
                    "The app was started again and told the 4 things it had been told."
                );
            }
            other => panic!("expected the replay, got {other:?}"),
        }
    }
    assert_eq!(heard.len(), 4);
    assert_eq!(again.texts(), counter.texts());
    // And carries on from there.
    again.app.send_event(add, Event::Click);
    again.commit();
    assert_eq!(again.texts()[1], "4");
}
