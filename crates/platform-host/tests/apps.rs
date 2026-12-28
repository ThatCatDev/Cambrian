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
        self.updates
            .recv_timeout(Duration::from_secs(60))
            .expect("the app should say something")
    }

    /// Waits for the next commit and applies it.
    fn commit(&mut self) {
        match self.next_update() {
            AppUpdate::Commit(batch) => self.tree.apply(batch).expect("a valid batch"),
            AppUpdate::Stopped(reason) => panic!("the app stopped: {reason}"),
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

fn hostile(behaviour: &str) -> Running {
    let bytes = build("crates/platform-host/tests/guests/hostile", "hostile.wasm");
    let mut app = Running::start(bytes, &format!("http://localhost/hostile.wasm?{behaviour}"));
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
