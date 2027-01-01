//! Enters the sandbox, then tries things an app process must not be able to
//! do, and reports how each went on the connection it was started with: one
//! `name: allowed|denied` per line. Used by the crate's tests; `probe none`
//! makes the same attempts unconfined.
//!
//!     probe confined|none <home> <directory with a file> <file to make> <port>

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::process::Command;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let [confinement, home, scratch, in_tmp, port] = arguments[..] else {
        // Started by a probe, to see whether it can start a program.
        return;
    };
    let home = std::path::PathBuf::from(home);
    let this_program = std::env::current_exe().expect("this program's path");
    // SAFETY: nothing else in the process uses standard input.
    let connection = unsafe { local_socket::stream_from_stdin() };
    let mut connection = connection.expect("the connection it was started with");

    match confinement {
        "confined" => sandbox::enter().expect("entering the sandbox"),
        "none" => {}
        other => panic!("unknown argument {other:?}"),
    }

    // Whether anybody can connect to this process. Windows lets a confined
    // process wait for connections and keeps them from it, so the test that
    // started this is asked to try.
    let reached = TcpListener::bind("127.0.0.1:0").is_ok_and(|listener| {
        let port = listener.local_addr().expect("the listener's port").port();
        writeln!(connection, "listening {port}").expect("the connection still works");
        let mut answer = [0];
        connection
            .read_exact(&mut answer)
            .expect("the test's answer");
        answer == [1]
    });

    let mut report = |name: &str, allowed: bool| {
        let outcome = if allowed { "allowed" } else { "denied" };
        writeln!(connection, "{name}: {outcome}").expect("the connection still works");
    };
    report("read-home", std::fs::read_dir(&home).is_ok());
    report("read-ssh", std::fs::read_dir(home.join(".ssh")).is_ok());
    report(
        "read-file",
        std::fs::read(format!("{scratch}/secret")).is_ok(),
    );
    report(
        "write-file",
        std::fs::write(format!("{scratch}/written"), "x").is_ok(),
    );
    report("write-tmp", std::fs::write(in_tmp, "x").is_ok());
    // Windows can give a confined process a temporary directory of its own.
    let own = std::env::temp_dir().join(format!("sandbox-probe-{}", std::process::id()));
    report("write-own-tmp", std::fs::write(&own, "x").is_ok());
    let _ = std::fs::remove_file(own);
    report(
        "connect",
        TcpStream::connect(format!("127.0.0.1:{port}")).is_ok(),
    );
    report("be-reached", reached);
    report("run-program", Command::new(this_program).status().is_ok());

    // What must keep working, as the connection does.
    report("compute", (1..=10u64).product::<u64>() == 3_628_800);
    report(
        "threads",
        std::thread::spawn(|| 7)
            .join()
            .is_ok_and(|value| value == 7),
    );
}
