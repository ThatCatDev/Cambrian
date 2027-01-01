//! Started by the crate's tests with a socket as standard input. `stream`
//! answers what arrives on it; `listener` does so for one connection.

use std::io::{Read as _, Write as _};

fn main() {
    // SAFETY: nothing else here uses standard input.
    let mut stream = match std::env::args().nth(1).as_deref() {
        Some("stream") => unsafe { local_socket::stream_from_stdin() }.expect("a connection"),
        Some("listener") => {
            let listener = unsafe { local_socket::listener_from_stdin() }.expect("a listener");
            let first = listener.incoming().next().expect("a connection");
            first.expect("a connection")
        }
        other => panic!("unknown socket {other:?}"),
    };
    let mut word = [0; 5];
    stream.read_exact(&mut word).expect("a word");
    word.make_ascii_uppercase();
    stream.write_all(&word).expect("an answer");
}
