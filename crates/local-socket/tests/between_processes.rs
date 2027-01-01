//! Hands sockets to another process, as the browser does.

use std::io::{Read as _, Write as _};
use std::net::Shutdown;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use local_socket::{Listener, Stream};

fn echo() -> Command {
    // Cargo builds a package's examples along with its tests, one directory
    // above the directory of the test programs.
    let program = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("..")
        .join(if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        })
        .join("examples")
        .join(format!("echo{}", std::env::consts::EXE_SUFFIX));
    Command::new(program)
}

fn ask(stream: &mut Stream) {
    stream.write_all(b"hello").unwrap();
    let mut answer = [0; 5];
    stream.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"HELLO");
}

#[test]
fn a_process_is_started_with_a_connection() {
    let (mut ours, theirs) = Stream::pair().unwrap();
    let mut child = echo()
        .arg("stream")
        .stdin(local_socket::stream_as_stdin(theirs).unwrap())
        .spawn()
        .unwrap();
    ask(&mut ours);
    assert!(child.wait().unwrap().success());
    // The process held the only other end, so the connection is over.
    assert!(matches!(ours.read(&mut [0; 1]), Ok(0) | Err(_)));
}

#[test]
fn a_process_is_started_with_a_listening_socket() {
    let path = std::env::temp_dir().join(format!("local-socket-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = Listener::bind(&path).unwrap();
    let mut child = echo()
        .arg("listener")
        .stdin(local_socket::listener_as_stdin(listener).unwrap())
        .spawn()
        .unwrap();
    ask(&mut Stream::connect(&path).unwrap());
    assert!(child.wait().unwrap().success());
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn anything_else_on_standard_input_is_refused() {
    let mut child = echo()
        .arg("stream")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    assert!(!child.wait().unwrap().success());
}

#[test]
fn shutting_a_connection_down_wakes_a_reader() {
    let (ours, _theirs) = Stream::pair().unwrap();
    let mut reading = ours.try_clone().unwrap();
    let reader = std::thread::spawn(move || reading.read(&mut [0; 1]).unwrap_or(0));
    std::thread::sleep(std::time::Duration::from_millis(50));
    ours.shutdown(Shutdown::Both).unwrap();
    assert_eq!(reader.join().unwrap(), 0);
}

#[test]
fn shutting_a_connection_down_wakes_a_writer() {
    let (ours, _theirs) = Stream::pair().unwrap();
    let mut writing = ours.try_clone().unwrap();
    // Nobody reads at the other end, so this waits once what the system
    // keeps for it is full.
    let writer = std::thread::spawn(move || while writing.write_all(&[0; 65536]).is_ok() {});
    std::thread::sleep(std::time::Duration::from_millis(200));
    ours.shutdown(Shutdown::Both).unwrap();
    writer.join().unwrap();
}
