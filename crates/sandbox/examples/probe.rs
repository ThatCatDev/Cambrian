//! Enters a sandbox profile, then tries things a content process must not be
//! able to do and prints how each went, one `name: allowed|denied` per line.
//! Used by the crate's tests; `probe none` shows the same attempts unconfined.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::process::Command;

fn main() {
    let home = std::env::var("HOME").expect("HOME is set");
    let scratch = std::env::var("PROBE_SCRATCH").expect("PROBE_SCRATCH is set");
    let port = std::env::var("PROBE_PORT").expect("PROBE_PORT is set");
    // Opened before confinement, as a content process's link to the browser is.
    let (mut ours, mut theirs) = UnixStream::pair().expect("a socket pair");

    match std::env::args().nth(1).as_deref() {
        Some("app") => sandbox::enter(sandbox::Profile::App).expect("entering the sandbox"),
        Some("page") => {
            let profile = sandbox::Profile::Page {
                engine_service: "org.example.engine.1".into(),
                user_fonts: Some(format!("{scratch}/fonts").into()),
            };
            sandbox::enter(profile).expect("entering the sandbox");
        }
        Some("none") => {}
        other => panic!("unknown profile {other:?}"),
    }

    let report = |name: &str, allowed: bool| {
        println!("{name}: {}", if allowed { "allowed" } else { "denied" });
    };
    report("read-home", std::fs::read_dir(&home).is_ok());
    report(
        "read-ssh",
        std::fs::read_dir(format!("{home}/.ssh")).is_ok(),
    );
    report(
        "read-file",
        std::fs::read(format!("{scratch}/secret")).is_ok(),
    );
    report(
        "write-file",
        std::fs::write(format!("{scratch}/written"), "x").is_ok(),
    );
    let in_tmp = std::env::var("PROBE_TMP_FILE").expect("PROBE_TMP_FILE is set");
    report("write-tmp", std::fs::write(in_tmp, "x").is_ok());
    report(
        "connect",
        TcpStream::connect(format!("127.0.0.1:{port}")).is_ok(),
    );
    report("listen", TcpListener::bind("127.0.0.1:0").is_ok());
    report(
        "run-program",
        Command::new("/usr/bin/true").status().is_ok(),
    );

    report(
        "read-fonts",
        std::fs::read(format!("{scratch}/fonts/a-font")).is_ok(),
    );
    report(
        "read-system-fonts",
        std::fs::read_dir("/System/Library/Fonts").is_ok(),
    );

    // What must keep working.
    let echoed = ours.write_all(b"ping").is_ok() && {
        let mut buffer = [0; 4];
        theirs.read_exact(&mut buffer).is_ok() && &buffer == b"ping"
    };
    report("existing-socket", echoed);
    report("compute", (1..=10u64).product::<u64>() == 3_628_800);
    report(
        "threads",
        std::thread::spawn(|| 7)
            .join()
            .is_ok_and(|value| value == 7),
    );
}
