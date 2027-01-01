//! The sandbox of macOS, which is given a profile in a language of its own.

use std::ffi::{CStr, CString, c_char, c_int};

use super::Error;

unsafe extern "C" {
    /// With no flags, `profile` is the text of a profile.
    fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
    fn sandbox_free_error(error: *mut c_char);
    fn sandbox_check(pid: i32, operation: *const c_char, kind: c_int, ...) -> c_int;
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

pub fn enter() -> Result<(), Error> {
    let text = CString::new(APP).expect("the profile contains no NUL bytes");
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
    Err(Error(reason))
}

pub fn is_confined(process_id: u32) -> Option<bool> {
    // SAFETY: with no operation named, the call only reads whether the
    // process has a sandbox.
    Some(unsafe { sandbox_check(process_id as i32, std::ptr::null(), 0) == 1 })
}
