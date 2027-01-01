//! The engine as a program, for macOS and Linux. What it does is in the
//! library, which Chromium's own launcher loads on Windows.

fn main() -> std::process::ExitCode {
    let code = engine_chromium::run(std::ptr::null_mut());
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
}
