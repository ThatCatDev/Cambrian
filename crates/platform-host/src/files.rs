//! Files for an app that is run by hand: read first, and only then is the
//! process confined, for good.

use std::process::ExitCode;

/// Reads a file whole. An error names the file.
pub type Read<'a> = &'a dyn Fn(&str) -> Result<Vec<u8>, String>;

fn refuse(why: impl std::fmt::Display) -> ExitCode {
    eprintln!("browser-app: {why}");
    ExitCode::FAILURE
}

fn from_disk(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|error| format!("{path}: {error}"))
}

/// What `gather` makes of the files it reads, in a process that can read no
/// more. Otherwise the code to exit with, and what went wrong is printed.
#[cfg(unix)]
pub fn then_confined<T>(gather: impl Fn(Read) -> Result<T, String>) -> Result<T, ExitCode> {
    let gathered = gather(&from_disk).map_err(refuse)?;
    sandbox::enter().map_err(refuse)?;
    Ok(gathered)
}

/// As above. Windows confines a process only as it is created, so this one
/// reads the files and starts another like it, which is sent them.
#[cfg(windows)]
pub fn then_confined<T>(gather: impl Fn(Read) -> Result<T, String>) -> Result<T, ExitCode> {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use crate::ipc::{read_message, write_message};

    if sandbox::is_confined(std::process::id()) == Some(true) {
        // SAFETY: nothing else in the process uses standard input.
        let mut connection = unsafe { local_socket::stream_from_stdin() }.map_err(refuse)?;
        let mut files = HashMap::new();
        while let Ok((path, bytes)) = read_message::<String>(&mut connection) {
            files.insert(path, bytes);
        }
        let sent = |path: &str| {
            let file = files.get(path).cloned();
            file.ok_or_else(|| format!("{path}: was not sent"))
        };
        return gather(&sent).map_err(refuse);
    }

    let read = RefCell::new(Vec::new());
    let and_keep = |path: &str| {
        let bytes = from_disk(path)?;
        read.borrow_mut().push((path.to_owned(), bytes.clone()));
        Ok(bytes)
    };
    gather(&and_keep).map_err(refuse)?;
    let run = || {
        let (mut ours, theirs) = local_socket::Stream::pair()?;
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        let mut confined = sandbox::start(&std::env::current_exe()?, &arguments, theirs)?;
        for (path, bytes) in read.take() {
            write_message(&mut ours, &path, &bytes)?;
        }
        // That is all of them.
        drop(ours);
        confined.wait()
    };
    match run() {
        Ok(status) if status.success() => Err(ExitCode::SUCCESS),
        Ok(_) => Err(ExitCode::FAILURE),
        Err(error) => Err(refuse(error)),
    }
}
