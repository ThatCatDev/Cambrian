//! The app process. See `platform_host::process`.

fn main() -> std::process::ExitCode {
    platform_host::process::run()
}
