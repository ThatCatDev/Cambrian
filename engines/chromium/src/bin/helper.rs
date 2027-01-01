//! Chromium's other processes on macOS: its renderers, GPU process and
//! network service each run this program, from an app bundle inside the
//! engine's. On other systems they run the engine's own program again.

use cef::{args::Args, *};

fn main() {
    let args = Args::new();

    // Confines this process before any of Chromium's code runs in it.
    #[cfg(target_os = "macos")]
    let _sandbox = {
        let mut sandbox = cef::sandbox::Sandbox::new();
        sandbox.initialize(args.as_main_args());
        sandbox
    };

    #[cfg(target_os = "macos")]
    let _loader = {
        let Ok(program) = std::env::current_exe() else {
            return;
        };
        let loader = library_loader::LibraryLoader::new(&program, true);
        if !loader.load() {
            eprintln!("browser-chromium-helper: could not load Chromium");
            return;
        }
        loader
    };

    // Says which version of Chromium's interface this program was built for.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    execute_process(
        Some(args.as_main_args()),
        None::<&mut App>,
        std::ptr::null_mut(),
    );
}
