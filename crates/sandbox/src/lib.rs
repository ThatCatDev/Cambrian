//! Confines a content process with the operating system's sandbox.
//!
//! A content process calls [`enter`] on itself as it starts, before it reads
//! anything from the network or from a page. From then on the kernel refuses
//! whatever the profile does not allow, for the rest of the process's life
//! and for any process it starts.
//!
//! Only macOS is supported so far. Elsewhere [`enter`] fails, and the caller
//! decides whether to run unconfined.

use std::fmt;

/// What a kind of content process is left able to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Profile {
    /// A process that runs apps: computes, and talks to the browser over the
    /// socket it was started with. No files, no network, no other processes.
    App,
    /// A process that runs a site's scripts and lays its pages out. It may
    /// connect once to the engine process that started it, which fetches and
    /// draws on its behalf, and read the system's fonts. No other files, no
    /// network, no other processes.
    Page {
        /// The name the engine process is waiting on for this process.
        engine_service: String,
        /// The user's own fonts, if there is such a directory.
        user_fonts: Option<std::path::PathBuf>,
    },
}

#[derive(Debug)]
pub enum Error {
    /// The operating system refused the profile.
    Refused(String),
    /// A name or path to go into the profile is not one that can be allowed
    /// safely.
    BadName(String),
    /// There is no sandbox for this platform yet.
    Unsupported,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(reason) => write!(f, "the sandbox profile was refused: {reason}"),
            Self::BadName(name) => write!(f, "`{name}` cannot be named in a sandbox profile"),
            Self::Unsupported => write!(f, "there is no sandbox for this platform yet"),
        }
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

/// Confines the calling process. This cannot be undone.
pub fn enter(profile: Profile) -> Result<(), Error> {
    imp::enter(profile)
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{CStr, CString, c_char, c_int};

    use super::{Error, Profile};

    unsafe extern "C" {
        /// With no flags, `profile` is the text of a profile.
        fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
        fn sandbox_free_error(error: *mut c_char);
    }

    /// Everything is refused unless allowed below.
    const APP: &str = r#"
(version 1)
(deny default)

; Machine code generated from the app's WebAssembly.
(allow dynamic-code-generation)

; What the system libraries already loaded into the process need in order to
; keep working: reading themselves, and facts about the machine.
(allow file-read*
    (subpath "/usr/lib")
    (subpath "/System/Volumes/Preboot/Cryptexes")
    (subpath "/private/var/db/dyld"))
(allow file-read-metadata (literal "/"))
(allow file-read* (literal "/dev/urandom") (literal "/dev/random") (literal "/dev/null"))
(allow file-write-data (literal "/dev/null"))
(allow sysctl-read)

; The process may stop itself.
(allow signal (target self))
"#;

    /// What every content process needs: to run the system libraries already
    /// loaded into it, and nothing else.
    const PAGE: &str = r#"
(version 1)
(deny default)

; Machine code generated from the page's JavaScript.
(allow dynamic-code-generation)

(allow file-read*
    (subpath "/usr/lib")
    (subpath "/usr/share/icu")
    (subpath "/System/Library")
    (subpath "/System/Volumes/Preboot/Cryptexes")
    (subpath "/private/var/db/dyld")
    (subpath "/private/var/db/timezone")
    (subpath "/Library/Apple")
    (subpath "/Library/Fonts"))
(allow file-read-metadata
    (literal "/")
    (literal "/Library")
    (literal "/System")
    (literal "/etc")
    (literal "/private/etc")
    (literal "/private/var"))
(allow file-read* (literal "/dev/urandom") (literal "/dev/random") (literal "/dev/null"))
(allow file-write-data (literal "/dev/null"))
(allow sysctl-read)

; Fonts are looked up through the system's font service.
(allow mach-lookup
    (global-name "com.apple.FontServer")
    (global-name "com.apple.fonts")
    (global-name "com.apple.FontObjectsServer"))

(allow signal (target self))
"#;

    /// Whether `text` can stand inside a quoted string in a profile.
    fn is_plain(text: &str) -> bool {
        let allowed = |c: char| c.is_ascii_alphanumeric() || " ._-/".contains(c);
        !text.is_empty() && text.chars().all(allowed)
    }

    fn text_of(profile: Profile) -> Result<String, Error> {
        match profile {
            Profile::App => Ok(APP.to_owned()),
            Profile::Page {
                engine_service,
                user_fonts,
            } => {
                if !is_plain(&engine_service) || engine_service.contains(['/', ' ']) {
                    return Err(Error::BadName(engine_service));
                }
                let mut text = PAGE.to_owned();
                text.push_str(&format!(
                    "(allow mach-lookup (global-name \"{engine_service}\"))\n"
                ));
                if let Some(fonts) = user_fonts {
                    let fonts = fonts.to_string_lossy().into_owned();
                    if !is_plain(&fonts) || !fonts.starts_with('/') || fonts.contains("..") {
                        return Err(Error::BadName(fonts));
                    }
                    text.push_str(&format!("(allow file-read* (subpath \"{fonts}\"))\n"));
                }
                Ok(text)
            }
        }
    }

    pub fn enter(profile: Profile) -> Result<(), Error> {
        let text = text_of(profile)?;
        let text = CString::new(text).expect("profiles contain no NUL bytes");
        let mut error = std::ptr::null_mut();
        // SAFETY: `text` is a NUL-terminated string that outlives the call,
        // and `error` is a valid place for the function to store a pointer.
        let status = unsafe { sandbox_init(text.as_ptr(), 0, &mut error) };
        if status == 0 {
            return Ok(());
        }
        let reason = if error.is_null() {
            "no reason given".to_owned()
        } else {
            // SAFETY: on failure `error` points to a NUL-terminated string
            // that we own until it is freed here.
            unsafe {
                let reason = CStr::from_ptr(error).to_string_lossy().into_owned();
                sandbox_free_error(error);
                reason
            }
        };
        Err(Error::Refused(reason))
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{Error, Profile};

    pub fn enter(_: Profile) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}
