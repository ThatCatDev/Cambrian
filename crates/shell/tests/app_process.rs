//! Drives the real app process over its socket, as the browser does.

use std::io::Read as _;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use platform_host::ipc::{FromApp, InstanceId, ToApp, decode_update, read_message, write_message};
use platform_host::{AppUpdate, Event, Mutation, NodeId, ROOT, Tree};

/// Builds an app crate (path relative to the repository) for WebAssembly.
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
    .unwrap()
}

fn counter() -> Vec<u8> {
    build("examples/counter-rs", "counter_rs.wasm")
}

fn hostile() -> Vec<u8> {
    build("crates/platform-host/tests/guests/hostile", "hostile.wasm")
}

struct AppProcess {
    child: Child,
    socket: UnixStream,
    /// What apps asked the browser to keep, in order.
    stored: Vec<(String, String)>,
}

impl AppProcess {
    fn spawn() -> Self {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_browser-app"))
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .spawn()
            .expect("the app process should start");
        Self {
            child,
            socket: ours,
            stored: Vec::new(),
        }
    }

    fn send(&mut self, message: ToApp, payload: &[u8]) {
        write_message(&mut self.socket, &message, payload).unwrap();
    }

    fn start(&mut self, instance: InstanceId, bytes: &[u8], url: &str) {
        self.send(
            ToApp::Start {
                instance,
                url: url.into(),
                program: platform_host::ipc::Program::App,
            },
            bytes,
        );
    }

    fn next_message(&mut self) -> (FromApp, Vec<u8>) {
        read_message::<FromApp>(&mut self.socket).expect("a message from the app process")
    }

    /// The next update, noting on the way anything apps asked to store.
    fn next_update(&mut self) -> (InstanceId, AppUpdate) {
        loop {
            match self.next_message() {
                (FromApp::Update { instance }, payload) => {
                    return (
                        instance,
                        decode_update(&payload).expect("a well-formed update"),
                    );
                }
                (FromApp::StorageSet { key }, value) => {
                    self.stored
                        .push((key, String::from_utf8_lossy(&value).into_owned()));
                }
                (other, _) => panic!("expected an update, got {other:?}"),
            }
        }
    }

    /// The next update, which must be a commit from `instance`.
    fn commit(&mut self, instance: InstanceId) -> Vec<Mutation> {
        match self.next_update() {
            (from, AppUpdate::Commit(batch)) if from == instance => batch,
            other => panic!("expected a commit from {instance}, got {other:?}"),
        }
    }
}

impl Drop for AppProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn texts(tree: &Tree) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![ROOT];
    while let Some(id) = stack.pop() {
        let node = tree.node(id).unwrap();
        if !node.text.is_empty() {
            found.push(node.text.clone());
        }
        stack.extend(node.children.iter().rev());
    }
    found
}

fn node_labelled(tree: &Tree, label: &str) -> NodeId {
    (0..1000)
        .find(|id| {
            let semantics = tree.node(*id).and_then(|node| node.semantics.as_ref());
            semantics.is_some_and(|semantics| semantics.label.as_deref() == Some(label))
        })
        .unwrap_or_else(|| panic!("no node labelled {label}"))
}

#[test]
fn runs_apps_apart_from_each_other_in_one_confined_process() {
    let bytes = counter();
    let mut process = AppProcess::spawn();
    process.start(1, &bytes, "http://localhost/counter.wasm");
    let mut first = Tree::new();
    first.apply(process.commit(1)).unwrap();
    assert_eq!(texts(&first)[1], "0");

    // A second app in the same process has its own state.
    process.start(2, &bytes, "http://localhost/counter.wasm");
    let mut second = Tree::new();
    second.apply(process.commit(2)).unwrap();

    let add = node_labelled(&first, "Add one");
    for _ in 0..2 {
        process.send(
            ToApp::Event {
                instance: 1,
                node: add,
                event: Event::Click,
            },
            &[],
        );
        first.apply(process.commit(1)).unwrap();
    }
    process.send(
        ToApp::Event {
            instance: 2,
            node: add,
            event: Event::Click,
        },
        &[],
    );
    second.apply(process.commit(2)).unwrap();
    assert_eq!(texts(&first)[1], "2");
    assert_eq!(texts(&second)[1], "1");

    // A closed app hears nothing more; the other carries on.
    process.send(ToApp::Close { instance: 1 }, &[]);
    process.send(
        ToApp::Event {
            instance: 1,
            node: add,
            event: Event::Click,
        },
        &[],
    );
    process.send(
        ToApp::Event {
            instance: 2,
            node: add,
            event: Event::Click,
        },
        &[],
    );
    second.apply(process.commit(2)).unwrap();
    assert_eq!(texts(&second)[1], "2");

    // The process cannot keep anything itself; it asked the browser to.
    let values: Vec<&str> = process
        .stored
        .iter()
        .map(|(_, value)| value.as_str())
        .collect();
    assert_eq!(values, ["1", "2", "1", "2"]);
    assert!(
        process
            .stored
            .iter()
            .all(|(key, _)| key == "counter-rs/count")
    );
}

#[test]
fn starts_apps_with_the_store_the_browser_hands_over() {
    let mut store = platform_host::storage::Storage::default();
    store
        .set("counter-rs/count".into(), b"41".to_vec())
        .unwrap();
    let mut process = AppProcess::spawn();
    process.send(ToApp::Storage, &store.encode());
    process.start(1, &counter(), "http://localhost/counter.wasm");
    let mut tree = Tree::new();
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts(&tree)[1], "41");

    // A store that is not one is ignored, not trusted and not fatal.
    process.send(ToApp::Storage, b"\xff\xff\xff\xff\xff");
    process.start(2, &counter(), "http://localhost/counter.wasm");
    let mut tree = Tree::new();
    tree.apply(process.commit(2)).unwrap();
    assert_eq!(texts(&tree)[1], "41");
}

#[test]
fn an_app_that_misbehaves_stops_without_taking_the_process_down() {
    let mut process = AppProcess::spawn();
    process.start(1, &hostile(), "http://localhost/hostile.wasm?connect");
    process.commit(1);
    match process.next_update() {
        (1, AppUpdate::Stopped(reason)) => assert!(reason.contains("wasi:sockets/"), "{reason}"),
        other => panic!("expected the app to stop, got {other:?}"),
    }

    process.start(2, &counter(), "http://localhost/counter.wasm");
    let mut tree = Tree::new();
    tree.apply(process.commit(2)).unwrap();
    assert_eq!(texts(&tree)[1], "0");
}

#[test]
fn a_document_is_read_in_the_app_process_and_nothing_in_it_runs() {
    use platform_host::document::Format;
    use platform_host::ipc::Program;

    let mut process = AppProcess::spawn();
    let show_as = |process: &mut AppProcess, instance, format, document: &[u8]| {
        let start = ToApp::Start {
            instance,
            url: "http://localhost/page".into(),
            program: Program::Document(format),
        };
        // In two pieces, as from a download.
        let (first, rest) = document.split_at(document.len() / 2);
        process.send(start, first);
        process.send(ToApp::More { instance }, rest);
        let complete = true;
        process.send(ToApp::End { instance, complete }, &[]);
    };
    let show = |process: &mut AppProcess, instance, document: &str| {
        show_as(process, instance, Format::Text, document.as_bytes());
    };

    show(
        &mut process,
        1,
        "document 1 column { \"Hello\" \"Next\" link=next }",
    );
    let mut tree = Tree::new();
    tree.apply(process.commit(1)).unwrap();
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts(&tree), ["Hello", "Next"]);

    // A component served as a document is not run, whichever kind of
    // document it claims to be, and a bad document is said to be one; none
    // of them stops the process showing the next.
    show_as(&mut process, 2, Format::Text, &counter());
    show_as(&mut process, 3, Format::Stream, &counter());
    show(&mut process, 4, "document 1 script { }");
    for instance in [2, 3, 4] {
        match process.next_update() {
            (from, AppUpdate::Stopped(reason)) if from == instance => {
                assert!(
                    reason.starts_with("This document cannot be shown"),
                    "{reason}"
                );
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
    // Nothing else came of them: the next thing said is the next document.
    // Pieces that arrive for a document that has stopped are ignored.
    show(&mut process, 5, "document 1 \"Still here\"");
    let mut tree = Tree::new();
    tree.apply(process.commit(5)).unwrap();
    tree.apply(process.commit(5)).unwrap();
    assert_eq!(texts(&tree), ["Still here"]);
}

#[test]
fn bytes_that_are_not_an_app_are_reported_not_fatal() {
    let mut process = AppProcess::spawn();
    process.start(7, b"<!doctype html>", "http://localhost/page");
    match process.next_update() {
        (7, AppUpdate::Stopped(reason)) => {
            assert!(reason.starts_with("This is not a valid app"), "{reason}")
        }
        other => panic!("expected the app to be refused, got {other:?}"),
    }
}

#[test]
fn exits_when_the_browser_goes_away() {
    let mut process = AppProcess::spawn();
    process.start(1, &counter(), "http://localhost/counter.wasm");
    process.commit(1);

    process.socket.shutdown(std::net::Shutdown::Both).unwrap();
    let mut rest = Vec::new();
    let _ = process.socket.read_to_end(&mut rest);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = process.child.try_wait().unwrap() {
            assert!(status.success(), "{status}");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the app process did not exit"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn keeps_nothing_the_browser_had_open() {
    unsafe extern "C" {
        fn dup(descriptor: i32) -> i32;
    }
    use std::os::fd::AsRawFd as _;
    // A file the browser has open, in a way a started process inherits.
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("open-in-the-browser");
    let file = std::fs::File::create(&path).unwrap();
    // SAFETY: duplicates a descriptor this test owns; the copy is leaked.
    assert!(unsafe { dup(file.as_raw_fd()) } > 2);

    let open_files = |process: u32| {
        let listed = Command::new("/usr/sbin/lsof")
            .args(["-p", &process.to_string(), "-Fn"])
            .output()
            .expect("lsof should run");
        String::from_utf8_lossy(&listed.stdout).into_owned()
    };
    // The check can see such a file: this test process has it open.
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(open_files(std::process::id()).contains(name));

    let mut process = AppProcess::spawn();
    process.start(1, &counter(), "http://localhost/counter.wasm");
    process.commit(1);
    let open = open_files(process.child.id());
    assert!(
        open.contains("browser-app"),
        "lsof should list the process:\n{open}"
    );
    assert!(
        !open.contains(name),
        "the app process kept the browser's file open:\n{open}"
    );
}

#[test]
fn refuses_to_run_without_the_browser() {
    let output = Command::new(env!("CARGO_BIN_EXE_browser-app"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success());
}
