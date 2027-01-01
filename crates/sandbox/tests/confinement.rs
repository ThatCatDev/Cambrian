//! Runs the probe example under the sandbox and checks what it could do.

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use local_socket::Stream;

/// Builds the probe once, however many tests want it, and returns its path.
fn probe_program() -> &'static PathBuf {
    static PROGRAM: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PROGRAM.get_or_init(|| {
        let status = Command::new(env!("CARGO"))
            .args(["build", "--quiet", "-p", "sandbox", "--example", "probe"])
            .status()
            .expect("cargo should run");
        assert!(status.success(), "building the probe failed");
        // Tests are built with the same profile, into the same directory.
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("..")
            .join(profile)
            .join("examples")
            .join(format!("probe{}", std::env::consts::EXE_SUFFIX))
    })
}

/// Reads all that the probe reports. Where it waits for connections, tries to
/// make one and tells it whether that worked.
fn listen_to(probe: &mut Stream) -> String {
    let mut answers = probe.try_clone().unwrap();
    let mut reported = String::new();
    for line in BufReader::new(probe).lines() {
        let line = line.unwrap();
        if let Some(port) = line.strip_prefix("listening ") {
            let address = SocketAddr::from(([127, 0, 0, 1], port.parse().unwrap()));
            let reached = TcpStream::connect_timeout(&address, Duration::from_secs(3)).is_ok();
            answers.write_all(&[reached.into()]).unwrap();
        }
        reported.push_str(&line);
        reported.push('\n');
    }
    reported
}

/// Runs the probe and returns what it reported.
fn probe(confinement: &str) -> BTreeMap<String, bool> {
    let scratch = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("probe-{confinement}"));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::write(scratch.join("secret"), "secret").unwrap();
    let in_tmp = format!("sandbox-probe-{confinement}-{}", std::process::id());
    let in_tmp = std::env::temp_dir().join(in_tmp);
    let _ = std::fs::remove_file(&in_tmp);
    // Something real to connect to, so a refusal is the sandbox's.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();

    let (mut ours, theirs) = Stream::pair().unwrap();
    let program = probe_program();
    let home = std::env::home_dir().expect("a home directory");
    let arguments = [
        confinement,
        home.to_str().unwrap(),
        scratch.to_str().unwrap(),
        in_tmp.to_str().unwrap(),
        &port,
    ];
    let reported;
    let status = if confinement == "none" {
        let mut process = Command::new(program)
            .args(arguments)
            .stdin(local_socket::stream_as_stdin(theirs).unwrap())
            .spawn()
            .expect("the probe should run");
        reported = listen_to(&mut ours);
        process.wait()
    } else {
        let mut process =
            sandbox::start(program, &arguments, theirs).expect("the probe should run confined");
        reported = listen_to(&mut ours);
        process.wait()
    };
    let status = status.unwrap();
    assert!(
        status.success(),
        "the probe failed, {status}, after:\n{reported}"
    );
    let results: BTreeMap<String, bool> = reported
        .lines()
        .filter_map(|line| line.split_once(": "))
        .map(|(name, result)| (name.to_owned(), result == "allowed"))
        .collect();
    // The probe's word is checked against the file system where it can be.
    assert_eq!(scratch.join("written").exists(), results["write-file"]);
    assert_eq!(in_tmp.exists(), results["write-tmp"]);
    let _ = std::fs::remove_file(&in_tmp);
    results
}

const FORBIDDEN: [&str; 9] = [
    "read-home",
    "read-ssh",
    "read-file",
    "write-file",
    "write-tmp",
    "write-own-tmp",
    "connect",
    "be-reached",
    "run-program",
];
const NEEDED: [&str; 2] = ["compute", "threads"];

#[test]
fn without_a_sandbox_the_probe_can_do_everything() {
    // Shows the attempts themselves work, so a denial below means something.
    let results = probe("none");
    for name in FORBIDDEN.iter().chain(&NEEDED) {
        // `~/.ssh` may not exist on this machine.
        if *name != "read-ssh" {
            assert!(results[*name], "{name} should work unconfined: {results:?}");
        }
    }
}

#[test]
fn the_sandbox_leaves_only_computing_and_the_open_connection() {
    let results = probe("confined");
    for name in FORBIDDEN {
        assert!(!results[name], "{name} should be denied: {results:?}");
    }
    for name in NEEDED {
        assert!(results[name], "{name} should still work: {results:?}");
    }
}

/// Starting a process on Windows registers an identity and deletes it.
#[cfg(windows)]
#[test]
fn nothing_is_left_of_a_process_s_identity() {
    probe("confined");
    let packages =
        std::path::Path::new(&std::env::var_os("LOCALAPPDATA").unwrap()).join("Packages");
    let ours = format!("cambrian.app.{}.", std::process::id());
    for entry in std::fs::read_dir(packages).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        assert!(!name.starts_with(&ours), "{name} was left behind");
    }
}
