//! Works with documents outside the browser.
//!
//!     browser-doc compile page.page page.pagec    markup to a stream of changes
//!     browser-doc show page.pagec                 what a document says, change by change
//!
//! `show` reads either kind of document; a name ending `.pagec` is taken to
//! be a stream of changes and anything else markup.

use std::process::ExitCode;

use platform_host::document::{self, Format};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let outcome = match arguments[..] {
        ["compile", from, to] => compile(from, to),
        ["show", path] => show(path),
        _ => {
            Err("usage: browser-doc compile <markup> <stream> | browser-doc show <document>".into())
        }
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("browser-doc: {error}");
            ExitCode::FAILURE
        }
    }
}

fn read(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|error| format!("{path}: {error}"))
}

fn compile(from: &str, to: &str) -> Result<(), String> {
    let compiled = document::compile(&read(from)?).map_err(|error| format!("{from}: {error}"))?;
    std::fs::write(to, compiled).map_err(|error| format!("{to}: {error}"))
}

fn show(path: &str) -> Result<(), String> {
    let format = match path.ends_with(".pagec") {
        true => Format::Stream,
        false => Format::Text,
    };
    let (app, batches) =
        document::read_whole(format, &read(path)?).map_err(|error| format!("{path}: {error}"))?;
    if let Some(app) = app {
        println!("app {} ({:?})", app.url, app.start);
    }
    for (number, batch) in batches.iter().enumerate() {
        println!("batch {}", number + 1);
        for change in batch {
            println!("  {change:?}");
        }
    }
    Ok(())
}
