//! Runs the probe example under the sandbox and checks what it could do.

use std::collections::BTreeMap;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;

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
            .join("examples/probe")
    })
}

/// Runs the probe and returns what it reported.
fn probe(profile: &str) -> BTreeMap<String, bool> {
    let scratch = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("probe-{profile}"));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::write(scratch.join("secret"), "secret").unwrap();
    let in_tmp = format!("/tmp/sandbox-probe-{profile}-{}", std::process::id());
    let _ = std::fs::remove_file(&in_tmp);
    // Something real to connect to, so a refusal is the sandbox's.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();

    let output = Command::new(probe_program())
        .arg(profile)
        .env("PROBE_SCRATCH", &scratch)
        .env("PROBE_TMP_FILE", &in_tmp)
        .env(
            "PROBE_PORT",
            listener.local_addr().unwrap().port().to_string(),
        )
        .output()
        .expect("the probe should run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "the probe failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let results: BTreeMap<String, bool> = stdout
        .lines()
        .filter_map(|line| line.split_once(": "))
        .map(|(name, result)| (name.to_owned(), result == "allowed"))
        .collect();
    // The probe's word is checked against the file system where it can be.
    assert_eq!(scratch.join("written").exists(), results["write-file"]);
    assert_eq!(std::path::Path::new(&in_tmp).exists(), results["write-tmp"]);
    let _ = std::fs::remove_file(&in_tmp);
    results
}

const FORBIDDEN: [&str; 8] = [
    "read-home",
    "read-ssh",
    "read-file",
    "write-file",
    "write-tmp",
    "connect",
    "listen",
    "run-program",
];
const NEEDED: [&str; 3] = ["existing-socket", "compute", "threads"];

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
fn the_sandbox_leaves_only_computing_and_the_existing_socket() {
    let results = probe("confined");
    for name in FORBIDDEN {
        assert!(!results[name], "{name} should be denied: {results:?}");
    }
    for name in NEEDED {
        assert!(results[name], "{name} should still work: {results:?}");
    }
}
