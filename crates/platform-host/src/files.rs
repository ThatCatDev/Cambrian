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

/// The most of a file sent in one message, which is well below the largest
/// message there can be.
#[cfg(windows)]
const PART: usize = 64 << 20;

/// Sends a file in messages of at most `part` bytes. Each names the file and
/// whether it is the file's first.
#[cfg(any(windows, test))]
fn send(
    to: &mut impl std::io::Write,
    path: &str,
    bytes: &[u8],
    part: usize,
) -> std::io::Result<()> {
    let (first, rest) = bytes.split_at(part.min(bytes.len()));
    crate::ipc::write_message(to, &(path, true), first)?;
    for bytes in rest.chunks(part) {
        crate::ipc::write_message(to, &(path, false), bytes)?;
    }
    Ok(())
}

/// Every file that is sent before the connection ends, by its path.
#[cfg(any(windows, test))]
fn receive(from: &mut impl std::io::Read) -> std::collections::HashMap<String, Vec<u8>> {
    let mut files = std::collections::HashMap::<String, Vec<u8>>::new();
    while let Ok(((path, first), bytes)) = crate::ipc::read_message::<(String, bool)>(from) {
        if first {
            files.insert(path, bytes);
        } else {
            files.entry(path).or_default().extend(bytes);
        }
    }
    files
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

    if sandbox::is_confined(std::process::id()) == Some(true) {
        // SAFETY: nothing else in the process uses standard input.
        let mut connection = unsafe { local_socket::stream_from_stdin() }.map_err(refuse)?;
        let files = receive(&mut connection);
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
            send(&mut ours, &path, &bytes, PART)?;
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

#[cfg(test)]
mod tests {
    use super::{receive, send};

    #[test]
    fn files_arrive_whole_however_many_messages_they_take() {
        let files: [(&str, &[u8]); 4] = [
            ("empty", b""),
            ("one part", b"abcd"),
            ("more", b"abcdefghij"),
            // Read and sent twice, it is still one file.
            ("more", b"abcdefghij"),
        ];
        let mut sent = Vec::new();
        for (path, bytes) in files {
            send(&mut sent, path, bytes, 4).unwrap();
        }
        let received = receive(&mut sent.as_slice());
        assert_eq!(received.len(), 3);
        for (path, bytes) in files {
            assert_eq!(received[path], bytes, "{path}");
        }
    }
}
