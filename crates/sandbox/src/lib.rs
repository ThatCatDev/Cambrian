//! Confines an app process with the operating system's sandbox.
//!
//! An app process calls [`enter`] on itself as it starts, before it reads
//! anything from the network or from an app. From then on it can compute,
//! and talk to the browser over the socket it was started with. The system
//! refuses it files, the network and other processes, for the rest of the
//! process's life.

use std::fmt;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod imp;

/// The operating system refused to confine the process, and why.
#[derive(Debug)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "this process could not be confined: {}", self.0)
    }
}

impl std::error::Error for Error {}

/// Closes everything the process was started with open, other than standard
/// input, output and error. A process inherits whatever its parent had open
/// and had not marked to close, and an open file is usable whatever the
/// sandbox says about its path. Call first thing in `main`, before the
/// process opens anything of its own.
#[cfg(unix)]
pub fn close_inherited_descriptors() {
    unsafe extern "C" {
        fn close(descriptor: i32) -> i32;
        fn getdtablesize() -> i32;
    }
    // The directory lists what is open; reading it opens one more, which is
    // closed again before the others are.
    let listed: Option<Vec<i32>> = std::fs::read_dir("/dev/fd").ok().map(|entries| {
        let names = entries.flatten().map(|entry| entry.file_name());
        names
            .filter_map(|name| name.to_str()?.parse().ok())
            .collect()
    });
    let open = listed.unwrap_or_else(|| {
        // SAFETY: takes no arguments and only reports a limit.
        (0..unsafe { getdtablesize() }.clamp(0, 1 << 16)).collect()
    });
    for descriptor in open.into_iter().filter(|descriptor| *descriptor > 2) {
        // SAFETY: nothing in the process has opened a descriptor of its own
        // yet, so none is in use; closing one that is not open does nothing.
        unsafe { close(descriptor) };
    }
}

/// Confines the calling process. This cannot be undone. Call it before the
/// process starts a second thread: on Linux, threads that are already
/// running would keep part of what they could do.
pub fn enter() -> Result<(), Error> {
    imp::enter()
}

/// Whether the system is confining a process, if it can be asked.
pub fn is_confined(process_id: u32) -> Option<bool> {
    imp::is_confined(process_id)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod imp {
    use super::Error;

    pub fn enter() -> Result<(), Error> {
        Err(Error("there is no sandbox for this system yet".into()))
    }

    pub fn is_confined(_: u32) -> Option<bool> {
        None
    }
}
