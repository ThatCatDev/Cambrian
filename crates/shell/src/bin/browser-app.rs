//! The app process. See `platform_host::process`.
//!
//! The browser starts it, with a socket as standard input. By hand it does
//! one thing:
//!
//!     browser-app replay app.wasm app.session
//!
//! which starts an app and tells it everything in a session saved from the
//! developer tools' History pane, with no browser and no network, and
//! prints what it did and the page it ends with.

fn main() -> std::process::ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        ["replay", app, session] => platform_host::process::replay(app, session),
        [] => platform_host::process::run(),
        _ => {
            eprintln!("usage: browser-app replay <app> <session>");
            std::process::ExitCode::FAILURE
        }
    }
}
