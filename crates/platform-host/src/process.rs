//! The app process: runs apps on behalf of the browser, confined by the
//! operating system's sandbox.
//!
//! The browser starts it with one end of a socket pair as standard input.
//! Apps are confined twice over: WebAssembly gives an app nothing but the
//! interfaces it is handed, and the sandbox means that even code that broke
//! out of WebAssembly would find no files, network or other processes.

use std::collections::HashMap;
use std::io;
use std::os::fd::FromRawFd as _;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use crate::document::Reader;
use crate::ipc::{
    FromApp, InstanceId, Program, ToApp, decode_response, encode_request, encode_update,
    read_message, write_message,
};
use crate::storage::Storage;
use crate::tree::Mutation;
use crate::{AppHandle, AppHost, AppUpdate, Request, start};

/// The body of the app process's `main`.
pub fn run() -> ExitCode {
    // Whatever else the browser had open is none of this process's business.
    sandbox::close_inherited_descriptors();
    // SAFETY: the browser starts this process with a socket as descriptor 0,
    // and nothing else in the process uses standard input.
    let socket = unsafe { UnixStream::from_raw_fd(0) };
    if socket.peer_addr().is_err() {
        eprintln!("browser-app is started by the browser, with a socket as standard input");
        return ExitCode::FAILURE;
    }

    // Before anything from the browser, and so anything from a site, is read.
    match sandbox::enter(sandbox::Profile::App) {
        Ok(()) => {}
        Err(sandbox::Error::Unsupported) => {
            eprintln!(
                "browser-app: no sandbox on this platform; apps are confined by WebAssembly only"
            );
        }
        Err(error) => {
            eprintln!("browser-app: {error}");
            return ExitCode::FAILURE;
        }
    }

    match serve(socket) {
        // The browser closing the socket is how it ends the process.
        Err(error) if error.kind() != io::ErrorKind::UnexpectedEof => {
            eprintln!("browser-app: {error}");
            ExitCode::FAILURE
        }
        _ => ExitCode::SUCCESS,
    }
}

/// What one app in this process is given: its link to the browser and the
/// origin's store, which every app in the process shares.
struct Host {
    instance: InstanceId,
    browser: Arc<Mutex<UnixStream>>,
    storage: Arc<Mutex<Storage>>,
}

impl Host {
    fn tell_browser(&self, message: &FromApp, payload: &[u8]) {
        let mut browser = lock(&self.browser);
        if write_message(&mut *browser, message, payload).is_err() {
            // The browser is gone; so is the reason to run.
            std::process::exit(0);
        }
    }
}

impl AppHost for Host {
    fn update(&self, update: AppUpdate) {
        let instance = self.instance;
        self.tell_browser(&FromApp::Update { instance }, &encode_update(&update));
    }

    fn fetch(&self, id: u32, request: Request) {
        // This process has no network. The browser makes the request, if it
        // is one the app may make.
        let instance = self.instance;
        self.tell_browser(&FromApp::Fetch { instance, id }, &encode_request(&request));
    }

    fn storage_get(&self, key: &str) -> Option<Vec<u8>> {
        lock(&self.storage).get(key).map(<[u8]>::to_vec)
    }

    fn storage_set(&self, key: String, value: Vec<u8>) -> Result<(), String> {
        // This process has no files. Its copy answers reads; the browser
        // keeps what is written.
        lock(&self.storage).set(key.clone(), value.clone())?;
        self.tell_browser(&FromApp::StorageSet { key }, &value);
        Ok(())
    }

    fn storage_remove(&self, key: &str) {
        if lock(&self.storage).remove(key) {
            self.tell_browser(
                &FromApp::StorageRemove {
                    key: key.to_owned(),
                },
                &[],
            );
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn serve(socket: UnixStream) -> io::Result<()> {
    let mut reader = socket.try_clone()?;
    let browser = Arc::new(Mutex::new(socket));
    let storage = Arc::new(Mutex::new(Storage::default()));
    let mut apps: HashMap<InstanceId, AppHandle> = HashMap::new();
    // Documents that are still arriving.
    let mut documents: HashMap<InstanceId, (Reader, Host)> = HashMap::new();
    // Shows what a piece of a document added, or says why it cannot be shown.
    let show = |host: &Host, read: Result<Vec<Vec<Mutation>>, String>| match read {
        Ok(batches) => {
            for batch in batches {
                host.update(AppUpdate::Commit(batch));
            }
            true
        }
        Err(error) => {
            let reason = format!("This document cannot be shown: {error}.");
            host.update(AppUpdate::Stopped(reason));
            false
        }
    };
    loop {
        let (message, payload) = read_message::<ToApp>(&mut reader)?;
        match message {
            ToApp::Storage => {
                if let Some(stored) = Storage::decode(&payload) {
                    *lock(&storage) = stored;
                }
            }
            ToApp::Start {
                instance,
                url,
                program,
            } => {
                let host = Host {
                    instance,
                    browser: browser.clone(),
                    storage: storage.clone(),
                };
                match program {
                    Program::App => {
                        apps.insert(instance, start(payload, url, host));
                    }
                    // Read here, where a flaw in the reading could reach
                    // nothing, and shown piece by piece as it arrives.
                    Program::Document(format) => {
                        let mut reader = Reader::new(format);
                        if show(&host, reader.feed(&payload)) {
                            documents.insert(instance, (reader, host));
                        }
                    }
                }
            }
            ToApp::More { instance } => {
                if let Some((reader, host)) = documents.get_mut(&instance)
                    && !show(host, reader.feed(&payload))
                {
                    documents.remove(&instance);
                }
            }
            ToApp::End { instance, complete } => {
                if let Some((reader, host)) = documents.remove(&instance) {
                    let rest = match complete {
                        true => reader.finish(),
                        false => Err("it stopped arriving before its end".into()),
                    };
                    show(&host, rest);
                }
            }
            ToApp::Event {
                instance,
                node,
                event,
            } => {
                if let Some(app) = apps.get(&instance) {
                    app.send_event(node, event);
                }
            }
            ToApp::Response { instance, id } => {
                if let Some(app) = apps.get(&instance) {
                    let response = decode_response(&payload)
                        .unwrap_or_else(|| Err("the browser's answer could not be read".into()));
                    app.send_response(id, response);
                }
            }
            ToApp::Close { instance } => {
                apps.remove(&instance);
                documents.remove(&instance);
            }
        }
    }
}
