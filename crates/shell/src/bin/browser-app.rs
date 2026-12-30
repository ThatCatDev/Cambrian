//! The app process. See `platform_host::process`.
//!
//! The browser starts it, with a socket as standard input. By hand it does
//! two things, both with no browser and no network:
//!
//!     browser-app replay app.wasm app.session
//!
//! starts an app and tells it everything in a session saved from the
//! developer tools' History pane, and prints what it did and the page it
//! ends with.
//!
//!     browser-app run app.wasm --events script.txt
//!
//! starts an app, tells it what a script of events says, and prints the
//! page after each commit (`platform_host::headless` says how a script is
//! written).

fn main() -> std::process::ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        ["replay", app, session] => platform_host::process::replay(app, session),
        ["run", ref rest @ ..] => platform_host::headless::main(rest),
        [] => platform_host::process::run(),
        _ => {
            eprintln!("usage: browser-app replay <app> <session>");
            eprintln!("       browser-app run <app> [--events <file>] [--url=<address>] [--last]");
            std::process::ExitCode::FAILURE
        }
    }
}
