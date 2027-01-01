//! Takes an app apart into what a web browser can load.
//!
//! An app is a WebAssembly component. A web browser's engine loads
//! WebAssembly modules, which a component is made of, but not a component
//! itself. This is the standard tool for the step between
//! (`js-component-bindgen`, which `jco` is built on), compiled to
//! WebAssembly so that the step is made in the page, on the very file the
//! Cambrian browser loads. Nobody builds an app a second time for the web.
//!
//! It is its own module (`cambrian-apps.wasm`) because it is large and
//! only a page that meets an app needs it.

use std::cell::RefCell;

use js_component_bindgen::{InstantiationMode, TranspileOpts, transpile};

thread_local! {
    static ANSWER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Room for the script to write `length` bytes into.
#[unsafe(no_mangle)]
pub extern "C" fn unwrap_alloc(length: usize) -> *mut u8 {
    let mut room = Vec::<u8>::with_capacity(length.max(1));
    let pointer = room.as_mut_ptr();
    std::mem::forget(room);
    pointer
}

#[unsafe(no_mangle)]
pub extern "C" fn unwrap_answer() -> *const u8 {
    ANSWER.with(|answer| answer.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn unwrap_answer_length() -> usize {
    ANSWER.with(|answer| answer.borrow().len())
}

/// Takes apart the app written at `pointer`. Returns how many files came
/// of it, which are the answer one after another: the length of a name in
/// four bytes, the name, the length of the file in four bytes, the file.
/// The first is the script (`app.js`), the rest the modules it asks for by
/// name. Returns -1 if the app cannot be taken apart, and why is the
/// answer, in words.
///
/// # Safety
/// `pointer` must be what `unwrap_alloc(length)` gave, written in full.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unwrap_app(pointer: *mut u8, length: usize) -> i32 {
    let component = unsafe { Vec::from_raw_parts(pointer, length, length.max(1)) };
    let options = TranspileOpts::builder()
        .name("app".to_owned())
        .no_typescript(true)
        .instantiation_mode(InstantiationMode::Async)
        .no_namespaced_exports(true)
        .nodejs_compat_disabled(true)
        .build();
    let (count, answer) = match transpile(&component, options) {
        Ok(transpiled) => {
            let mut files = transpiled.files;
            // The script first, whatever order they were made in.
            files.sort_by_key(|(name, _)| !name.ends_with(".js"));
            let mut answer = Vec::new();
            for (name, bytes) in &files {
                answer.extend((name.len() as u32).to_le_bytes());
                answer.extend(name.as_bytes());
                answer.extend((bytes.len() as u32).to_le_bytes());
                answer.extend(bytes);
            }
            (files.len() as i32, answer)
        }
        Err(error) => (-1, format!("{error:#}").into_bytes()),
    };
    ANSWER.with(|slot| *slot.borrow_mut() = answer);
    count
}
