//! Drives the real app process over its socket, as the browser does.

use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use local_socket::Stream;
use platform_host::ipc::{FromApp, InstanceId, ToApp, decode_update, read_message, write_message};
use platform_host::{AppUpdate, Event, Mutation, NodeId, ROOT, Tree, Voice};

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
    child: sandbox::Child,
    socket: Stream,
    /// What apps asked the browser to keep, in order.
    stored: Vec<(String, String)>,
    /// What the process compiled and gave the browser to keep.
    compiled: Vec<(platform_host::code::Key, Vec<u8>)>,
}

impl AppProcess {
    fn spawn() -> Self {
        let (ours, theirs) = Stream::pair().unwrap();
        ours.set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
        let program = Path::new(env!("CARGO_BIN_EXE_browser-app"));
        let child = sandbox::start(program, &[], theirs).unwrap();
        Self {
            child,
            socket: ours,
            stored: Vec::new(),
            compiled: Vec::new(),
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

    /// The next message, keeping on the way what the process compiled.
    fn next_message(&mut self) -> (FromApp, Vec<u8>) {
        loop {
            match read_message::<FromApp>(&mut self.socket).expect("a message from the app process")
            {
                (FromApp::Compiled { key }, code) => self.compiled.push((key, code)),
                other => return other,
            }
        }
    }

    /// Waits for the process to hand over what it compiled, which it does
    /// on its own time, until `count` apps' worth has come.
    fn await_compiled(&mut self, count: usize) {
        while self.compiled.len() < count {
            match read_message::<FromApp>(&mut self.socket).expect("compiled code") {
                (FromApp::Compiled { key }, code) => self.compiled.push((key, code)),
                (other, _) => panic!("expected compiled code, got {other:?}"),
            }
        }
    }

    /// The next update that changes or ends a page: not what an app said
    /// for its developer to read, nor which app makes which part.
    fn next_update(&mut self) -> (InstanceId, AppUpdate) {
        loop {
            match self.next_spoken() {
                (_, AppUpdate::Said(..) | AppUpdate::Owner { .. }) => {}
                other => return other,
            }
        }
    }

    /// The next update other than what an app is called for and its
    /// session, which the tests about those ask for with `next_told`.
    fn next_spoken(&mut self) -> (InstanceId, AppUpdate) {
        loop {
            match self.next_told() {
                (
                    _,
                    AppUpdate::Heard(_)
                    | AppUpdate::Session(_)
                    | AppUpdate::Started(_)
                    | AppUpdate::Called(_)
                    | AppUpdate::Better(_),
                ) => {}
                other => return other,
            }
        }
    }

    /// The next update, noting on the way anything apps asked to store.
    fn next_told(&mut self) -> (InstanceId, AppUpdate) {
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

fn talker() -> Vec<u8> {
    build("examples/console-rs", "console_rs.wasm")
}

/// Everything `instance` says up to its next commit, and that commit.
fn said_until_commit(
    process: &mut AppProcess,
    instance: InstanceId,
) -> (Vec<(Voice, String)>, Vec<Mutation>) {
    let mut said = Vec::new();
    loop {
        match process.next_spoken() {
            (from, AppUpdate::Said(voice, text)) if from == instance => said.push((voice, text)),
            (from, AppUpdate::Commit(batch)) if from == instance => return (said, batch),
            other => panic!("expected {instance} to speak or commit, got {other:?}"),
        }
    }
}

#[test]
fn what_an_app_prints_and_logs_reaches_the_browser_in_order() {
    let mut process = AppProcess::spawn();
    process.start(1, &talker(), "http://localhost/console-rs.wasm");
    let (said, batch) = said_until_commit(&mut process, 1);
    assert_eq!(
        said,
        [
            (
                Voice::Out,
                "started from http://localhost/console-rs.wasm".to_owned()
            ),
            (Voice::Info, "ready".to_owned()),
        ]
    );
    let mut tree = Tree::new();
    tree.apply(batch).unwrap();
    let click = |process: &mut AppProcess, label: &str| {
        let node = node_labelled(&tree, label);
        let event = Event::Click;
        process.send(
            ToApp::Event {
                instance: 1,
                node,
                event,
            },
            &[],
        );
    };

    click(&mut process, "Print");
    let (said, _) = said_until_commit(&mut process, 1);
    assert_eq!(
        said,
        [
            (Voice::Out, "printed to standard output, press 1".to_owned()),
            (Voice::Err, "printed to standard error, press 1".to_owned()),
        ]
    );

    click(&mut process, "Log");
    let (said, _) = said_until_commit(&mut process, 1);
    let voices: Vec<Voice> = said.iter().map(|(voice, _)| *voice).collect();
    assert_eq!(
        voices,
        [Voice::Debug, Voice::Info, Voice::Warn, Voice::Error]
    );
    assert_eq!(said[1].1, "press 2 happened");

    // An app that says a great deal at once has only so much of it kept,
    // and goes on running.
    click(&mut process, "Say a lot");
    let (said, _) = said_until_commit(&mut process, 1);
    assert!(said.len() < 1000, "{} lines were kept", said.len());
    assert_eq!(said[0].1, "line 0 of 2000");
}

#[test]
fn an_app_started_to_be_debugged_is_held_when_it_crashes_and_others_carry_on() {
    use platform_host::DebugCommand;
    use platform_host::ipc::Program;

    let mut process = AppProcess::spawn();
    let debugged = ToApp::Start {
        instance: 1,
        url: "http://localhost/console-rs.wasm".into(),
        program: Program::AppDebugged,
    };
    process.send(debugged, &talker());
    let (_, batch) = said_until_commit(&mut process, 1);
    let mut tree = Tree::new();
    tree.apply(batch).unwrap();
    let node = node_labelled(&tree, "Panic");
    let event = Event::Click;
    process.send(
        ToApp::Event {
            instance: 1,
            node,
            event,
        },
        &[],
    );
    let pause = loop {
        match process.next_spoken() {
            (1, AppUpdate::Said(..)) => {}
            (1, AppUpdate::Paused(pause)) => break pause,
            other => panic!("expected the app to be paused, got {other:?}"),
        }
    };
    assert!(pause.reason.starts_with("It crashed"), "{}", pause.reason);
    assert!(
        pause
            .frames
            .iter()
            .any(|frame| frame.function == "console_rs::share")
    );

    // While it is held, another app in the same process starts and runs.
    process.start(2, &talker(), "http://localhost/console-rs.wasm");
    said_until_commit(&mut process, 2);

    // It answers what it is asked, and is let go.
    let command = DebugCommand::Memory { address: 0x10_0000 };
    process.send(
        ToApp::Debug {
            instance: 1,
            command,
        },
        &[],
    );
    match process.next_spoken() {
        (1, AppUpdate::Memory(part)) => {
            assert_eq!(part.address, 0x10_0000);
            assert_eq!(part.bytes.len(), platform_host::MEMORY_SHOWN);
        }
        other => panic!("expected memory, got {other:?}"),
    }
    let command = DebugCommand::Continue;
    process.send(
        ToApp::Debug {
            instance: 1,
            command,
        },
        &[],
    );
    assert_eq!(process.next_spoken(), (1, AppUpdate::Resumed));
    loop {
        match process.next_spoken() {
            (1, AppUpdate::Said(..)) => {}
            (1, AppUpdate::Stopped(_)) => break,
            other => panic!("expected the app to stop, got {other:?}"),
        }
    }
}

#[test]
fn breakpoints_sent_ahead_of_an_app_hold_its_start() {
    use platform_host::ipc::Program;
    use platform_host::{DebugCommand, StepKind};

    let mut process = AppProcess::spawn();
    let debug = |command| ToApp::Debug {
        instance: 1,
        command,
    };
    process.send(debug(DebugCommand::Break("share".into())), &[]);
    let start = ToApp::Start {
        instance: 1,
        url: "http://localhost/console-rs.wasm?panic".into(),
        program: Program::AppDebugged,
    };
    process.send(start, &talker());
    let next = |process: &mut AppProcess| loop {
        match process.next_spoken() {
            (1, AppUpdate::Said(..)) => {}
            (1, update) => break update,
            other => panic!("expected the first app, got {other:?}"),
        }
    };
    match next(&mut process) {
        AppUpdate::Breakpoints(list) => {
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].at, "console_rs::share");
        }
        other => panic!("expected the breakpoints, got {other:?}"),
    }
    let AppUpdate::Paused(pause) = next(&mut process) else {
        panic!("expected the app to be held");
    };
    assert_eq!(pause.reason, "At the breakpoint on share.");
    assert!(!pause.fault);
    // Stepped, it is held again a line on.
    process.send(debug(DebugCommand::Step(StepKind::Over)), &[]);
    assert_eq!(next(&mut process), AppUpdate::Resumed);
    let AppUpdate::Paused(pause) = next(&mut process) else {
        panic!("expected the app to be held again");
    };
    assert_eq!(pause.reason, "Stepped.");
    assert_eq!(pause.frames[0].function, "console_rs::share");
}

#[test]
fn an_app_is_profiled_from_its_start_and_says_what_each_call_cost() {
    use platform_host::ipc::Program;

    let mut process = AppProcess::spawn();
    // Asked for ahead of the app, it is profiled from the first thing it
    // does.
    let profile = |on| ToApp::Profile { instance: 1, on };
    process.send(profile(true), &[]);
    let start = ToApp::Start {
        instance: 1,
        url: "http://localhost/console-rs.wasm?busy".into(),
        program: Program::App,
    };
    process.send(start, &talker());
    let next = |process: &mut AppProcess| loop {
        match process.next_told() {
            (1, AppUpdate::Said(..) | AppUpdate::Heard(_) | AppUpdate::Session(_)) => {}
            (1, update) => break update,
            other => panic!("expected the first app, got {other:?}"),
        }
    };
    let AppUpdate::Started(startup) = next(&mut process) else {
        panic!("expected what starting took");
    };
    assert!(startup.size > 0 && startup.compile > 0);
    assert_eq!(next(&mut process), AppUpdate::Profiling(true));
    assert!(matches!(next(&mut process), AppUpdate::Commit(_)));
    let AppUpdate::Called(cost) = next(&mut process) else {
        panic!("expected what the start cost");
    };
    assert_eq!(cost.what, "the start");
    assert!(cost.micros > 1_000 && cost.fuel > 1_000_000, "{cost:?}");

    // Stopped, it says where the time went: in the work it did.
    process.send(profile(false), &[]);
    assert_eq!(next(&mut process), AppUpdate::Profiling(false));
    let AppUpdate::Profile(profile) = next(&mut process) else {
        panic!("expected the profile");
    };
    assert!(profile.samples > 0);
    let found = |name: &str| profile.frames.iter().find(|frame| frame.name == name);
    let init = found("init").expect("the start");
    let work = found("console_rs::work_hard").expect("the work");
    assert_eq!(init.parent, None);
    assert!(work.total * 10 >= init.total * 9, "{work:?} of {init:?}");
    assert!(found("console_rs::is_prime").is_some_and(|frame| frame.own > 0));
    assert!(!profile.file.is_empty());
}

#[test]
fn a_page_closed_while_its_app_is_held_lets_go_of_it() {
    use platform_host::ipc::Program;

    let mut process = AppProcess::spawn();
    let debugged = ToApp::Start {
        instance: 1,
        url: "http://localhost/console-rs.wasm?panic".into(),
        program: Program::AppDebugged,
    };
    process.send(debugged, &talker());
    loop {
        match process.next_spoken() {
            (1, AppUpdate::Said(..)) => {}
            (1, AppUpdate::Paused(_)) => break,
            other => panic!("expected the app to be paused, got {other:?}"),
        }
    }
    process.send(ToApp::Close { instance: 1 }, &[]);
    // The process is not stuck behind it: the next app starts.
    process.start(2, &talker(), "http://localhost/console-rs.wasm");
    loop {
        match process.next_spoken() {
            (1, _) | (2, AppUpdate::Said(..)) => {}
            (2, AppUpdate::Commit(_)) => break,
            other => panic!("expected the second app's page, got {other:?}"),
        }
    }
}

#[test]
fn an_app_is_started_again_from_its_session_in_the_browser_and_outside_it() {
    let mut process = AppProcess::spawn();
    let url = "http://localhost/counter-rs.wasm";
    process.start(1, &counter(), url);
    let mut tree = Tree::new();
    tree.apply(process.commit(1)).unwrap();
    let node = node_labelled(&tree, "Add one");
    for _ in 0..2 {
        let event = Event::Click;
        process.send(
            ToApp::Event {
                instance: 1,
                node,
                event,
            },
            &[],
        );
        tree.apply(process.commit(1)).unwrap();
    }
    assert_eq!(texts(&tree)[1], "2");

    // Asked, the app says everything it has been told.
    process.send(ToApp::TellSession { instance: 1 }, &[]);
    let session = loop {
        match process.next_told() {
            (1, AppUpdate::Session(session)) => break *session.expect("a session"),
            (1, _) => {}
            other => panic!("expected the session, got {other:?}"),
        }
    };
    assert_eq!(session.steps.len(), 3);
    process.send(ToApp::Close { instance: 1 }, &[]);

    // A second copy, sent the session before it starts, comes to the
    // same page and carries on from there.
    process.send(ToApp::Session { instance: 2 }, &session.to_file());
    process.start(2, &counter(), url);
    let mut again = Tree::new();
    loop {
        match process.next_spoken() {
            (2, AppUpdate::Commit(batch)) => again.apply(batch).unwrap(),
            (2, AppUpdate::Notice(notice)) => {
                break assert!(notice.contains("told the 3 things"), "{notice}");
            }
            other => panic!("expected the app to catch up, got {other:?}"),
        }
    }
    assert!(again == tree);
    let event = Event::Click;
    process.send(
        ToApp::Event {
            instance: 2,
            node,
            event,
        },
        &[],
    );
    again.apply(process.commit(2)).unwrap();
    assert_eq!(texts(&again)[1], "3");

    // Saved to a file, the session runs with no browser at all.
    let directory = std::env::temp_dir().join(format!("session-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let (app, saved) = (directory.join("app.wasm"), directory.join("app.session"));
    std::fs::write(&app, counter()).unwrap();
    std::fs::write(&saved, session.to_file()).unwrap();
    let run = |session: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_browser-app"))
            .arg("replay")
            .arg(&app)
            .arg(session)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let output = run(&saved);
    let printed = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{printed}");
    assert!(printed.contains("told 3 things"), "{printed}");
    assert!(
        printed.contains(&format!("a click on node {node}")),
        "{printed}"
    );
    assert!(printed.contains("commit 3: "), "{printed}");
    assert!(
        printed.contains("text #") && printed.contains(" \"2\""),
        "{printed}"
    );
    // What is not a session is refused.
    assert!(!run(&app).status.success());
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn an_app_that_crashes_says_why_and_where() {
    let mut process = AppProcess::spawn();
    process.start(1, &talker(), "http://localhost/console-rs.wasm");
    let (_, batch) = said_until_commit(&mut process, 1);
    let mut tree = Tree::new();
    tree.apply(batch).unwrap();
    let node = node_labelled(&tree, "Panic");
    let event = Event::Click;
    process.send(
        ToApp::Event {
            instance: 1,
            node,
            event,
        },
        &[],
    );

    let mut said = Vec::new();
    let reason = loop {
        match process.next_spoken() {
            (1, AppUpdate::Said(voice, text)) => said.push((voice, text)),
            (1, AppUpdate::Stopped(reason)) => break reason,
            other => panic!("expected the app to stop, got {other:?}"),
        }
    };
    // The panic's own message, as the language's runtime printed it.
    let printed: Vec<&str> = said
        .iter()
        .filter(|(voice, _)| *voice == Voice::Err)
        .map(|(_, text)| text.as_str())
        .collect();
    assert!(
        printed
            .iter()
            .any(|line| line.contains("1 cannot be shared between nobody")),
        "{printed:?}"
    );
    // With the slashes of the system the app was built on.
    let in_lib = |line: &&str| line.replace('\\', "/").contains("src/lib.rs");
    assert!(printed.iter().any(in_lib), "{printed:?}");
    // The stack, innermost first, with the app's own function in it by
    // name and by line.
    let frames: Vec<&str> = said
        .iter()
        .filter(|(voice, _)| *voice == Voice::Frame)
        .map(|(_, text)| text.as_str())
        .collect();
    assert!(frames[0].starts_with("0: "), "{frames:?}");
    let share = frames
        .iter()
        .find(|frame| frame.contains("console_rs::share"));
    let share = share.unwrap_or_else(|| panic!("the app's function is not in {frames:#?}"));
    assert!(share.contains("src/lib.rs:"), "{share}");
    // The page is told that it stopped, and not shown the stack.
    assert!(reason.starts_with("The app stopped"), "{reason}");
    assert!(!reason.contains("backtrace"), "{reason}");
    assert!(reason.lines().count() == 1, "{reason}");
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

#[cfg(unix)]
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

    // The program a process runs and the files it has open.
    #[cfg(target_os = "linux")]
    let open_files = |process: u32| {
        let process = std::path::PathBuf::from(format!("/proc/{process}"));
        let open = std::fs::read_dir(process.join("fd")).expect("the process's files are listed");
        open.map(|file| file.unwrap().path())
            .chain([process.join("exe")])
            // One may have been closed since it was listed.
            .filter_map(|link| std::fs::read_link(link).ok())
            .map(|path| format!("{}\n", path.display()))
            .collect::<String>()
    };
    #[cfg(not(target_os = "linux"))]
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
        "the process should be listed:\n{open}"
    );
    assert!(
        !open.contains(name),
        "the app process kept the browser's file open:\n{open}"
    );
}

/// As above. Windows lists no process's open files, but a file opened with
/// no sharing cannot be opened again while any process has it open.
#[cfg(windows)]
#[test]
fn keeps_nothing_the_browser_had_open() {
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};

    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("open-in-the-browser");
    let open = || {
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(0)
            .open(&path)
    };
    let file = open().unwrap();
    // SAFETY: the handle is this test's own and is open.
    let inherited = unsafe {
        SetHandleInformation(
            file.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    };
    assert_ne!(inherited, 0);
    assert!(open().is_err(), "the test should see that the file is open");

    let mut process = AppProcess::spawn();
    process.start(1, &counter(), "http://localhost/counter.wasm");
    process.commit(1);
    drop(file);
    // A compiler that another test started meanwhile may have the file open
    // until it ends.
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    while open().is_err() {
        assert!(
            std::time::Instant::now() < deadline,
            "the app process kept the browser's file open"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(process.child.try_wait().unwrap().is_none());
}

#[test]
fn refuses_to_run_without_the_browser() {
    let output = Command::new(env!("CARGO_BIN_EXE_browser-app"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success());
}

/// Shows the counter as a document made of its own first commit, naming the
/// counter as its app: a page rendered ahead of time. Returns the node of
/// its "Add one" button.
fn show_rendered_counter(
    process: &mut AppProcess,
    instance: InstanceId,
    start: platform_host::document::Start,
) -> (NodeId, Tree) {
    use platform_host::document::{AppLine, Format, stream};
    use platform_host::ipc::Program;

    // What the counter builds when it starts, taken from a run of it.
    let rendering = instance + 100;
    process.start(rendering, &counter(), "http://localhost/counter.pagec");
    let built = process.commit(rendering);
    process.send(
        ToApp::Close {
            instance: rendering,
        },
        &[],
    );
    let mut tree = Tree::new();
    tree.apply(built.clone()).unwrap();

    let app = AppLine {
        url: "counter-rs.wasm".into(),
        start,
    };
    let document = stream::encode(Some(&app), &[built]);
    process.send(
        ToApp::Start {
            instance,
            url: "http://localhost/counter.pagec".into(),
            program: Program::Document(Format::Stream),
        },
        &document,
    );
    let complete = true;
    process.send(ToApp::End { instance, complete }, &[]);
    // The page is shown, and the browser is asked for the app.
    let mut shown = Tree::new();
    shown.apply(process.commit(instance)).unwrap();
    assert_eq!(texts(&shown)[1], "0");
    match process.next_message() {
        (
            FromApp::WantsApp {
                instance: from,
                url,
            },
            _,
        ) => {
            assert_eq!((from, url.as_str()), (instance, "counter-rs.wasm"));
        }
        (other, _) => panic!("expected the document to want its app, got {other:?}"),
    }
    (node_labelled(&tree, "Add one"), shown)
}

fn click(process: &mut AppProcess, instance: InstanceId, node: NodeId) {
    let event = Event::Click;
    process.send(
        ToApp::Event {
            instance,
            node,
            event,
        },
        &[],
    );
}

/// The next update, which must be a note from `instance`.
fn notice(process: &mut AppProcess, instance: InstanceId) -> String {
    match process.next_update() {
        (from, AppUpdate::Notice(text)) if from == instance => text,
        other => panic!("expected a note from {instance}, got {other:?}"),
    }
}

#[test]
fn an_app_takes_over_the_page_its_document_showed_and_hears_what_was_kept_for_it() {
    use platform_host::document::Start;

    let mut process = AppProcess::spawn();
    let (add, mut tree) = show_rendered_counter(&mut process, 1, Start::Load);
    // Clicked before the app has even arrived. A click on something that
    // listens for nothing is not kept.
    click(&mut process, 1, add);
    click(&mut process, 1, ROOT);
    click(&mut process, 1, add);

    process.send(
        ToApp::Attach {
            instance: 1,
            found: true,
        },
        &counter(),
    );
    // The app built the page the document showed, so the page is not
    // touched: the first thing to change it is the first kept click.
    assert_eq!(
        notice(&mut process, 1),
        "The page's app took over. It built the page the document showed."
    );
    // Only the differences are sent from here on, to the page as it stood.
    tree.apply(process.commit(1)).unwrap();
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts(&tree)[1], "2");
    // It is an app like any other from now on.
    click(&mut process, 1, add);
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts(&tree)[1], "3");
}

#[test]
fn an_app_that_builds_something_else_replaces_the_page_in_one_go() {
    use platform_host::document::Format;
    use platform_host::ipc::Program;

    let mut process = AppProcess::spawn();
    let page = "document 1 app counter-rs.wasm \"Loading the counter\" listens=click";
    process.send(
        ToApp::Start {
            instance: 1,
            url: "http://localhost/counter.page".into(),
            program: Program::Document(Format::Text),
        },
        page.as_bytes(),
    );
    let complete = true;
    process.send(
        ToApp::End {
            instance: 1,
            complete,
        },
        &[],
    );
    let mut tree = Tree::new();
    tree.apply(process.commit(1)).unwrap();
    assert!(matches!(
        process.next_message(),
        (FromApp::WantsApp { instance: 1, .. }, _)
    ));
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts(&tree), ["Loading the counter"]);

    process.send(
        ToApp::Attach {
            instance: 1,
            found: true,
        },
        &counter(),
    );
    let rebuilt = match process.next_update() {
        (1, AppUpdate::Takeover(changes)) => changes,
        other => panic!("expected the app to take the page over, got {other:?}"),
    };
    let mut tree = Tree::new();
    tree.apply(rebuilt).unwrap();
    assert_eq!(texts(&tree)[1], "0");
}

#[test]
fn a_page_whose_app_cannot_be_had_stays_as_its_document_showed_it() {
    use platform_host::document::Start;

    let mut process = AppProcess::spawn();
    let (add, _) = show_rendered_counter(&mut process, 1, Start::Load);
    click(&mut process, 1, add);
    process.send(
        ToApp::Attach {
            instance: 1,
            found: false,
        },
        b"the server answered 404",
    );
    assert_eq!(
        notice(&mut process, 1),
        "The page's app could not be loaded: the server answered 404"
    );

    // Something that is not a component fails to start: the page stays too.
    let (add, _) = show_rendered_counter(&mut process, 2, Start::Load);
    click(&mut process, 2, add);
    process.send(
        ToApp::Attach {
            instance: 2,
            found: true,
        },
        b"not a component",
    );
    let note = notice(&mut process, 2);
    assert!(
        note.starts_with("The page's app stopped before it took over: This is not a valid app"),
        "{note}"
    );
    // Neither stopped the process.
    process.start(3, &counter(), "http://localhost/counter.wasm");
    let mut tree = Tree::new();
    tree.apply(process.commit(3)).unwrap();
    assert_eq!(texts(&tree)[1], "0");
}

#[test]
fn an_app_wanted_on_first_use_is_not_started_until_something_is_done() {
    use platform_host::document::Start;

    let mut process = AppProcess::spawn();
    let (add, _) = show_rendered_counter(&mut process, 1, Start::FirstUse);
    process.send(
        ToApp::Attach {
            instance: 1,
            found: true,
        },
        &counter(),
    );
    // The app is made ready, and that is all: the page is only being read.
    process.await_compiled(1);
    process
        .socket
        .set_read_timeout(Some(Duration::from_millis(1500)))
        .unwrap();
    // What the process compiled may still come, on its own time: a slow
    // machine hands it over late. Anything else would be the app starting.
    loop {
        match read_message::<FromApp>(&mut process.socket) {
            Err(_) => break,
            Ok((FromApp::Compiled { key }, code)) => process.compiled.push((key, code)),
            Ok((said, _)) => panic!("the app process spoke before anything was done: {said:?}"),
        }
    }
    process
        .socket
        .set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();

    click(&mut process, 1, add);
    assert!(notice(&mut process, 1).starts_with("The page's app took over."));
    let changed = process.commit(1);
    assert!(
        changed
            .iter()
            .any(|change| matches!(change, Mutation::SetText { text, .. } if text == "1")),
        "{changed:?}"
    );
}

#[test]
fn a_page_rendered_from_its_app_is_taken_over_without_a_change() {
    use platform_host::document::{AppLine, Format, Start, stream};
    use platform_host::ipc::Program;

    let url = "http://localhost/counter-rs.pagec";
    let rendered = platform_host::render(&counter(), url, |_| Err("no network".into())).unwrap();
    // The Rust runtime asks for a random seed as it starts.
    assert!(!rendered.recording.is_empty());
    let app = AppLine {
        url: "counter-rs.wasm".into(),
        start: Start::Load,
    };
    let document =
        stream::encode_rendered(Some(&app), Some(&rendered.recording), &rendered.batches);

    let mut process = AppProcess::spawn();
    process.send(
        ToApp::Start {
            instance: 1,
            url: url.into(),
            program: Program::Document(Format::Stream),
        },
        &document,
    );
    let complete = true;
    process.send(
        ToApp::End {
            instance: 1,
            complete,
        },
        &[],
    );
    let mut tree = Tree::new();
    tree.apply(process.commit(1)).unwrap();
    assert!(matches!(
        process.next_message(),
        (FromApp::WantsApp { instance: 1, .. }, _)
    ));
    process.send(
        ToApp::Attach {
            instance: 1,
            found: true,
        },
        &counter(),
    );
    assert_eq!(
        notice(&mut process, 1),
        "The page's app took over. It built the page the document showed."
    );
    click(&mut process, 1, node_labelled(&tree, "Add one"));
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts(&tree)[1], "1");
}

/// Where the numbers of nodes made by a page's islands begin, and how many
/// each island has.
const ISLAND_IDS: NodeId = 0x8000_0000;
const ISLAND_SPAN: NodeId = 0x0800_0000;

/// Hands the process a whole document, as markup or as a stream.
fn show_document(
    process: &mut AppProcess,
    instance: InstanceId,
    url: &str,
    format: platform_host::document::Format,
    document: &[u8],
) {
    process.send(
        ToApp::Start {
            instance,
            url: url.into(),
            program: platform_host::ipc::Program::Document(format),
        },
        document,
    );
    let complete = true;
    process.send(ToApp::End { instance, complete }, &[]);
}

/// The next message, which must be `instance` asking for an island's app.
fn wants_island(process: &mut AppProcess, instance: InstanceId) -> String {
    match process.next_message() {
        (
            FromApp::WantsIsland {
                instance: from,
                url,
            },
            _,
        ) if from == instance => url,
        (other, _) => panic!("expected {instance} to want an island's app, got {other:?}"),
    }
}

fn attach_island(process: &mut AppProcess, instance: InstanceId, url: &str, component: &[u8]) {
    process.send(
        ToApp::AttachIsland {
            instance,
            url: url.into(),
            found: true,
        },
        component,
    );
}

/// The text of every node in `id`, in the order it is read.
fn texts_under(tree: &Tree, id: NodeId) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![id];
    while let Some(id) = stack.pop() {
        let node = tree.node(id).unwrap();
        if !node.text.is_empty() {
            found.push(node.text.clone());
        }
        stack.extend(node.children.iter().rev());
    }
    found
}

/// The node in `id` with this label.
fn labelled_under(tree: &Tree, id: NodeId, label: &str) -> NodeId {
    let mut stack = vec![id];
    while let Some(id) = stack.pop() {
        let node = tree.node(id).unwrap();
        let semantics = node.semantics.as_ref();
        if semantics.is_some_and(|semantics| semantics.label.as_deref() == Some(label)) {
            return id;
        }
        stack.extend(&node.children);
    }
    panic!("no node labelled {label} in node {id}");
}

/// The next `count` updates from `instance`, which may come from more than
/// one of its islands and so in any order: the commits applied to `tree`,
/// the notes returned.
fn settle(
    process: &mut AppProcess,
    instance: InstanceId,
    tree: &mut Tree,
    count: usize,
) -> Vec<String> {
    let mut notes = Vec::new();
    for _ in 0..count {
        match process.next_update() {
            (from, AppUpdate::Commit(batch)) if from == instance => tree.apply(batch).unwrap(),
            (from, AppUpdate::Notice(note)) if from == instance => notes.push(note),
            other => panic!("expected a commit or a note from {instance}, got {other:?}"),
        }
    }
    notes
}

#[test]
fn islands_each_take_over_their_own_part_of_a_document() {
    use platform_host::document::Format;

    let mut process = AppProcess::spawn();
    // The page is node 1; then the heading is 2, the row 3, the boxes 4
    // and 6 with a line in each, and the last line 8.
    let page = r#"document 1
        "Two counters" role=heading
        row {
            box app=counter-rs.wasm { "The first is on its way" }
            box app=counter-rs.wasm { "The second is on its way" }
        }
        "The end""#;
    let url = "http://localhost/two.page";
    show_document(&mut process, 1, url, Format::Text, page.as_bytes());

    // The document is shown first, and whole. The app is asked for once,
    // though two parts of the page want it.
    let mut tree = Tree::new();
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(wants_island(&mut process, 1), "counter-rs.wasm");
    tree.apply(process.commit(1)).unwrap();
    let waiting = [
        "Two counters",
        "The first is on its way",
        "The second is on its way",
        "The end",
    ];
    assert_eq!(texts(&tree), waiting);

    attach_island(&mut process, 1, "counter-rs.wasm", &counter());
    // Each replaces what the document put in its box, in one step, and
    // touches nothing else. Which is first is up to them.
    let first = process.commit(1);
    let (taken, other) = match first[0] {
        Mutation::Remove { id: 5 } => (4, 6),
        Mutation::Remove { id: 7 } => (6, 4),
        ref other => panic!("expected a line of the document to go first, got {other:?}"),
    };
    tree.apply(first).unwrap();
    assert_eq!(texts_under(&tree, taken)[1], "0");
    assert_eq!(texts_under(&tree, other).len(), 1);
    assert_eq!(tree.node(3).unwrap().children, [4, 6]);
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts_under(&tree, other)[1], "0");
    assert_eq!(texts_under(&tree, 4), texts_under(&tree, 6));
    let all = texts(&tree);
    let each = texts_under(&tree, 4).len();
    assert_eq!((all[0].as_str(), all.len()), ("Two counters", 2 + 2 * each));
    assert_eq!(all.last().unwrap(), "The end");
    // The nodes they made are numbered apart from the document's and from
    // each other's.
    let made_by = |mount| {
        let range = ISLAND_IDS + ISLAND_SPAN * (mount - 4) / 2;
        range..range + ISLAND_SPAN - 1
    };
    for mount in [4, 6] {
        let children = &tree.node(mount).unwrap().children;
        assert!(
            children.iter().all(|id| made_by(mount).contains(id)),
            "{children:?}"
        );
    }

    // A click in one changes that one only. The apps are the same and
    // number their nodes alike; the page tells them apart.
    let add = |tree: &Tree, mount| labelled_under(tree, mount, "Add one");
    click(&mut process, 1, add(&tree, 4));
    let changed = process.commit(1);
    let theirs = |change: &Mutation| match change {
        Mutation::SetText { id, .. } | Mutation::SetSemantics { id, .. } => made_by(4).contains(id),
        _ => false,
    };
    assert!(changed.iter().all(theirs), "{changed:?}");
    tree.apply(changed).unwrap();
    assert_eq!(texts_under(&tree, 4)[1], "1");
    assert_eq!(texts_under(&tree, 6)[1], "0");
    // A click on the document's own nodes is nobody's.
    click(&mut process, 1, 2);
    click(&mut process, 1, 4);
    for _ in 0..2 {
        click(&mut process, 1, add(&tree, 6));
        tree.apply(process.commit(1)).unwrap();
    }
    assert_eq!(texts_under(&tree, 4)[1], "1");
    assert_eq!(texts_under(&tree, 6)[1], "2");
    assert_eq!(texts(&tree)[0], "Two counters");
}

#[test]
fn an_island_hears_what_was_kept_for_the_nodes_it_replaces() {
    use platform_host::EventKind;
    use platform_host::NodeKind;
    use platform_host::document::{Format, Island, stream};

    let mut process = AppProcess::spawn();
    // How the counter numbers its own nodes, from a run of it.
    process.start(100, &counter(), "http://localhost/counter.wasm");
    let mut alone = Tree::new();
    alone.apply(process.commit(100)).unwrap();
    process.send(ToApp::Close { instance: 100 }, &[]);
    let add = node_labelled(&alone, "Add one");
    let quiet = (1..100)
        .find(|id| alone.node(*id).is_some() && !alone.listens(*id, EventKind::Click))
        .unwrap();

    // A page that gives node 10 to the counter, with stand-ins inside it
    // for two of the counter's nodes: node 10 + n stands for its node n.
    let mount = 10;
    let stand_in = |id| {
        let kind = EventKind::Click;
        [
            Mutation::CreateNode {
                id,
                kind: NodeKind::Box,
            },
            Mutation::Listen { id, kind },
            Mutation::AppendChild {
                parent: mount,
                child: id,
            },
        ]
    };
    let mut batch = vec![
        Mutation::CreateNode {
            id: mount,
            kind: NodeKind::Box,
        },
        Mutation::AppendChild {
            parent: ROOT,
            child: mount,
        },
    ];
    batch.extend(stand_in(mount + add));
    batch.extend(stand_in(mount + quiet));
    let island = Island {
        node: mount,
        url: "counter-rs.wasm".into(),
    };
    let document = stream::encode_document(None, &[island], &[batch]);
    let url = "http://localhost/kept.pagec";
    show_document(&mut process, 1, url, Format::Stream, &document);
    let mut tree = Tree::new();
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(wants_island(&mut process, 1), "counter-rs.wasm");

    // Clicked before the app has arrived. The second stand-in is for a
    // node the counter does not listen on, so its click comes to nothing.
    click(&mut process, 1, mount + add);
    click(&mut process, 1, mount + quiet);
    click(&mut process, 1, mount + add);
    attach_island(&mut process, 1, "counter-rs.wasm", &counter());
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts_under(&tree, mount)[1], "0");
    assert!(tree.node(mount + add).is_none());
    tree.apply(process.commit(1)).unwrap();
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts_under(&tree, mount)[1], "2");
    // The stand-ins are gone; from here on it is the island's own nodes.
    click(&mut process, 1, mount + add);
    click(&mut process, 1, labelled_under(&tree, mount, "Add one"));
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts_under(&tree, mount)[1], "3");
}

#[test]
fn an_island_that_cannot_be_had_leaves_its_part_and_the_others_alone() {
    use platform_host::document::Format;

    let mut process = AppProcess::spawn();
    // Boxes 2, 4 and 6, with a line in each.
    let page = r#"document 1
        box app=missing.wasm { "A" }
        box app=counter-rs.wasm { "B" }
        box app=broken.wasm { "C" }"#;
    let url = "http://localhost/three.page";
    show_document(&mut process, 1, url, Format::Text, page.as_bytes());
    let mut tree = Tree::new();
    tree.apply(process.commit(1)).unwrap();
    let wanted: Vec<String> = (0..3).map(|_| wants_island(&mut process, 1)).collect();
    assert_eq!(wanted, ["missing.wasm", "counter-rs.wasm", "broken.wasm"]);

    process.send(
        ToApp::AttachIsland {
            instance: 1,
            url: "missing.wasm".into(),
            found: false,
        },
        b"the server answered 404",
    );
    assert_eq!(
        notice(&mut process, 1),
        "The app `missing.wasm` for part of the page could not be loaded: the server answered 404"
    );
    // Something that is not a component fails to start.
    attach_island(&mut process, 1, "broken.wasm", b"not a component");
    let note = notice(&mut process, 1);
    assert!(
        note.starts_with(
            "The app `broken.wasm` for part of the page stopped before it took over: \
             This is not a valid app"
        ),
        "{note}"
    );
    // An answer nobody asked for is ignored.
    attach_island(&mut process, 1, "other.wasm", &counter());

    attach_island(&mut process, 1, "counter-rs.wasm", &counter());
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts_under(&tree, 2), ["A"]);
    assert_eq!(texts_under(&tree, 6), ["C"]);
    assert_eq!(texts_under(&tree, 4)[1], "0");
    click(&mut process, 1, labelled_under(&tree, 4, "Add one"));
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(texts_under(&tree, 4)[1], "1");
    assert_eq!(texts_under(&tree, 2), ["A"]);
    assert_eq!(texts_under(&tree, 6), ["C"]);
}

#[test]
fn an_island_cannot_touch_the_page_outside_its_part() {
    use platform_host::document::Format;

    let mut process = AppProcess::spawn();
    // The heading is node 2, the boxes 3 and 5.
    let page = r#"document 1
        "The page's own" role=heading
        box app=hostile.wasm { "Its part" }
        box app=counter-rs.wasm { "The counter's part" }"#;
    let before = |tree: &Tree| {
        let heading = tree.node(2).unwrap();
        (
            heading.text.clone(),
            tree.node(1).unwrap().children.clone(),
            tree.node(3).unwrap().style.clone(),
        )
    };
    // An island is told the page's address, which is how the test app is
    // told what to try.
    for (instance, attempt, refusal) in [
        (
            1,
            "restyle-root",
            "it tried to change node 0, which here is part of the page it was put in",
        ),
        (
            2,
            "remove-root",
            "it tried to change node 0, which here is part of the page it was put in",
        ),
        // Node 2 is the page's heading. To the island there is no node 2.
        (3, "touch-outside", "node 2 does not exist"),
    ] {
        let url = format!("http://localhost/page?{attempt}");
        show_document(&mut process, instance, &url, Format::Text, page.as_bytes());
        let mut tree = Tree::new();
        tree.apply(process.commit(instance)).unwrap();
        for app in ["hostile.wasm", "counter-rs.wasm"] {
            assert_eq!(wants_island(&mut process, instance), app);
        }
        let untouched = before(&tree);
        attach_island(&mut process, instance, "hostile.wasm", &hostile());
        let note = notice(&mut process, instance);
        let stopped = "The app `hostile.wasm` for part of the page stopped before it took over: ";
        assert!(
            note.starts_with(&format!("{stopped}{refusal}")),
            "{attempt}: {note}"
        );
        // Nothing of it reached the page, and the other island is as well
        // as ever.
        attach_island(&mut process, instance, "counter-rs.wasm", &counter());
        tree.apply(process.commit(instance)).unwrap();
        assert_eq!(before(&tree), untouched);
        assert_eq!(texts_under(&tree, 3), ["Its part"]);
        // The count is kept in the origin's store, which the pages share.
        let count = |tree: &Tree| texts_under(tree, 5)[1].parse::<u32>().unwrap();
        let was = count(&tree);
        click(&mut process, instance, labelled_under(&tree, 5, "Add one"));
        tree.apply(process.commit(instance)).unwrap();
        assert_eq!(count(&tree), was + 1);
    }

    // One that fails after it has taken its part over stops alone too: the
    // test app crashes when it is clicked.
    let url = "http://localhost/page";
    show_document(&mut process, 4, url, Format::Text, page.as_bytes());
    let mut tree = Tree::new();
    tree.apply(process.commit(4)).unwrap();
    wants_island(&mut process, 4);
    wants_island(&mut process, 4);
    attach_island(&mut process, 4, "hostile.wasm", &hostile());
    attach_island(&mut process, 4, "counter-rs.wasm", &counter());
    assert!(settle(&mut process, 4, &mut tree, 2).is_empty());
    assert_eq!(texts_under(&tree, 3), ["started"]);
    click(&mut process, 4, tree.node(3).unwrap().children[0]);
    let note = notice(&mut process, 4);
    assert!(
        note.starts_with("The app `hostile.wasm` for part of the page stopped: The app stopped"),
        "{note}"
    );
    click(&mut process, 4, tree.node(3).unwrap().children[0]);
    let was = texts_under(&tree, 5)[1].parse::<u32>().unwrap();
    click(&mut process, 4, labelled_under(&tree, 5, "Add one"));
    tree.apply(process.commit(4)).unwrap();
    assert_eq!(texts_under(&tree, 5)[1], (was + 1).to_string());
    assert_eq!(texts_under(&tree, 3), ["started"]);
    assert_eq!(tree.node(2).unwrap().text, "The page's own");
}

#[test]
fn the_islands_of_a_page_each_get_the_answers_to_their_own_requests() {
    use platform_host::document::Format;
    use platform_host::ipc::{decode_request, encode_response};

    let mut process = AppProcess::spawn();
    // Boxes 2 and 4. The test app asks for what the page's address says,
    // and both call their request number 7.
    let page = "document 1 box app=hostile.wasm { \"A\" } box app=hostile.wasm { \"B\" }";
    let url = "http://localhost/page?fetch=/data";
    show_document(&mut process, 1, url, Format::Text, page.as_bytes());
    let mut tree = Tree::new();
    tree.apply(process.commit(1)).unwrap();
    assert_eq!(wants_island(&mut process, 1), "hostile.wasm");
    attach_island(&mut process, 1, "hostile.wasm", &hostile());

    // Each asks as it starts and then takes its box over, in any order.
    let mut asked = Vec::new();
    while asked.len() < 2 || texts(&tree) != ["started", "started"] {
        match process.next_message() {
            (FromApp::Fetch { instance: 1, id }, payload) => {
                assert_eq!(decode_request(&payload).unwrap().url, "/data");
                asked.push(id);
            }
            (FromApp::Update { instance: 1 }, payload) => match decode_update(&payload) {
                Some(AppUpdate::Commit(batch)) => tree.apply(batch).unwrap(),
                Some(AppUpdate::Owner { .. }) => {}
                other => panic!("expected a commit, got {other:?}"),
            },
            (other, _) => panic!("expected a request or a commit, got {other:?}"),
        }
    }
    // The browser is given a different number for each.
    assert_ne!(asked[0], asked[1]);
    for (id, body) in [(asked[1], "second"), (asked[0], "first")] {
        let response = platform_host::Response {
            status: 200,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        };
        process.send(
            ToApp::Response { instance: 1, id },
            &encode_response(&Ok(response)),
        );
        tree.apply(process.commit(1)).unwrap();
    }
    // Each heard one answer, under the number it chose.
    let mut shown = texts(&tree);
    shown.sort();
    assert_eq!(shown, ["7: 200 first", "7: 200 second"]);
    // An answer to a request nobody made is ignored.
    let nothing: Result<platform_host::Response, String> = Err("nothing".into());
    process.send(
        ToApp::Response {
            instance: 1,
            id: asked[0],
        },
        &encode_response(&nothing),
    );
    process.start(2, &counter(), "http://localhost/counter.wasm");
    process.commit(2);
}

/// Compiling an app is most of what starting it takes. The process hands
/// what it compiles to the browser, and uses it when it is handed back.
#[test]
fn compiled_code_is_handed_over_to_be_kept_and_used_when_given_back() {
    let counter = counter();
    let key = platform_host::code::key(&counter);

    let mut first = AppProcess::spawn();
    first.send(ToApp::Storage, &[]);
    first.start(1, &counter, "http://site.example/counter.wasm");
    first.commit(1);
    // The app started on quickly made code; the code worth keeping follows.
    first.await_compiled(1);
    let [(named, code)] = &first.compiled[..] else {
        panic!("expected one app to have been compiled");
    };
    assert_eq!(*named, key);

    // Given back to a new process, the app starts from it: nothing is
    // compiled, so nothing is handed over.
    let mut second = AppProcess::spawn();
    second.send(ToApp::Storage, &[]);
    second.send(ToApp::Code { key }, code);
    second.start(1, &counter, "http://site.example/counter.wasm");
    assert!(texts_of(second.commit(1)).contains(&"A counter in Rust".to_owned()));
    // The same app again, with nothing kept for it now, is compiled.
    assert_eq!(second.compiled, []);
    second.start(2, &counter, "http://site.example/counter.wasm");
    second.commit(2);
    second.await_compiled(1);
    assert_eq!(second.compiled.len(), 1);

    // Something that is not compiled code is passed over, not run.
    let mut third = AppProcess::spawn();
    third.send(ToApp::Storage, &[]);
    third.send(ToApp::Code { key }, b"not compiled code");
    third.start(1, &counter, "http://site.example/counter.wasm");
    assert!(texts_of(third.commit(1)).contains(&"A counter in Rust".to_owned()));
    third.await_compiled(1);
    assert_eq!(third.compiled.len(), 1);
    // What was handed over each time is code, not the word that none is coming.
    assert!(!third.compiled[0].1.is_empty());
}

/// This example is large enough to be started on quickly made code without
/// being asked to.
#[test]
fn a_large_app_is_moved_to_better_code_and_starts_on_it_the_next_time() {
    use platform_host::code::Compiled;

    let console = build("examples/console-rs", "console_rs.wasm");
    assert!(console.len() > platform_host::code::QUICK_FROM);
    let key = platform_host::code::key(&console);
    let mut first = AppProcess::spawn();
    first.send(ToApp::Storage, &[]);
    first.start(1, &console, "http://site.example/console.wasm");
    let (mut compiled, mut better) = (None, None);
    while better.is_none() {
        match first.next_told().1 {
            AppUpdate::Started(startup) => compiled = Some(startup.compiled),
            AppUpdate::Better(how) => better = Some(how),
            AppUpdate::Stopped(reason) => panic!("the app stopped: {reason}"),
            _ => {}
        }
    }
    assert_eq!(compiled, Some(Compiled::Quickly));
    assert!(matches!(better, Some(Ok(_))), "{better:?}");
    first.await_compiled(1);

    let mut second = AppProcess::spawn();
    second.send(ToApp::Storage, &[]);
    second.send(ToApp::Code { key }, &first.compiled[0].1);
    second.start(1, &console, "http://site.example/console.wasm");
    let startup = loop {
        if let AppUpdate::Started(startup) = second.next_told().1 {
            break startup;
        }
    };
    assert_eq!(startup.compiled, Compiled::Kept);
    second.commit(1);
}

/// The text a batch of changes sets.
fn texts_of(batch: Vec<Mutation>) -> Vec<String> {
    batch
        .into_iter()
        .filter_map(|change| match change {
            Mutation::SetText { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

/// A command that runs the app process where it cannot be confined: under a
/// filter that keeps the kernel's own from being set.
#[cfg(target_os = "linux")]
fn unconfinable() -> Command {
    use std::os::unix::process::CommandExt as _;

    use seccompiler::{
        BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
        SeccompRule,
    };

    let sets_filter = SeccompCondition::new(
        0,
        SeccompCmpArgLen::Dword,
        SeccompCmpOp::Eq,
        libc::PR_SET_SECCOMP as u64,
    )
    .unwrap();
    let filter = SeccompFilter::new(
        [
            (libc::SYS_seccomp, vec![]),
            (
                libc::SYS_prctl,
                vec![SeccompRule::new(vec![sets_filter]).unwrap()],
            ),
        ]
        .into(),
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EPERM as u32),
        std::env::consts::ARCH.try_into().unwrap(),
    );
    let filter: BpfProgram = filter.unwrap().try_into().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_browser-app"));
    // SAFETY: setting the filter makes system calls and nothing else.
    unsafe {
        command.pre_exec(move || {
            seccompiler::apply_filter(&filter).map_err(|_| std::io::Error::last_os_error())
        })
    };
    command
}

/// As above: a process that has a sandbox already cannot enter another.
#[cfg(target_os = "macos")]
fn unconfinable() -> Command {
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command
        .args(["-p", "(version 1)(allow default)"])
        .arg(env!("CARGO_BIN_EXE_browser-app"));
    command
}

/// As above: Windows confines a process only as it is created, and this is
/// not how the browser creates one.
#[cfg(windows)]
fn unconfinable() -> Command {
    Command::new(env!("CARGO_BIN_EXE_browser-app"))
}

#[test]
fn refuses_to_run_unconfined() {
    let (mut ours, theirs) = Stream::pair().unwrap();
    let output = unconfinable()
        .stdin(local_socket::stream_as_stdin(theirs).unwrap())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("could not be confined"), "{said}");
    // It said nothing to the browser either.
    let mut answer = Vec::new();
    let _ = std::io::Read::read_to_end(&mut ours, &mut answer);
    assert_eq!(answer, b"");
}
