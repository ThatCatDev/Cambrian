//! The engine process: shows the web with Chromium.
//!
//! One of these serves every tab. The shell starts it with a listening
//! socket as its standard input and `--profile=<directory>`. The first
//! connection the shell makes is its lifeline: nothing is sent on it, and
//! when it closes the shell has gone and the engine ends. Each connection
//! after it is a view (a tab's page): it starts with an [`OpenView`]
//! message, then commands arrive as [`ToEngine`] messages and page state
//! goes back as [`FromEngine`] messages. Standard output and error stay free
//! for logging.
//!
//! `--ephemeral` says the profile is only for this run, and is deleted at
//! the end of it.
//!
//! All views share one profile, so a site signed in to in one tab is signed
//! in to in the next, and stays so between runs. Chromium allows one process
//! to a profile, which is why there is one engine and not one a tab.
//!
//! Chromium paints off screen. A view opened with a surface service (macOS)
//! has each frame copied into a surface shared with the shell; otherwise its
//! pixels go over the connection.
//!
//! Chromium is itself several processes. This one is its browser process;
//! the rest run the same program again, or on macOS the helper program
//! beside it. `bundle.sh` lays the programs out as each system needs.
//!
//! Chromium calls back on its own threads. What belongs to a view (its
//! browser, its size, its surfaces) lives on the UI thread, in [`VIEWS`];
//! each connection is read on a thread of its own, which posts what it reads
//! to the UI thread. The writing ends can be used from any thread.

mod input;
#[cfg(target_os = "macos")]
mod mac;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Read as _;
use std::sync::{LazyLock, Mutex};

use cef::{args::Args, *};
use engine_ipc::{
    DownloadState, Edit, FromEngine, LoadStatus, OpenView, Permission, ToEngine, read_message,
    write_message,
};
use local_socket::Stream;

/// Media types the app platform shows and this engine cannot.
const PLATFORM_MEDIA_TYPES: [&str; 3] = [
    "application/wasm",
    "text/vnd.browser.document",
    "application/vnd.browser.document-stream",
];

/// Names a view for as long as the engine runs.
type ViewId = u64;

/// Each view's connection to the shell, for writing.
static SHELL: LazyLock<Mutex<HashMap<ViewId, Stream>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Sends a message to the shell about a view. A failure means the view's
/// connection has gone, which the thread reading it notices and closes the
/// view for.
fn send(view: ViewId, message: FromEngine, payload: &[u8]) {
    if let Ok(mut shell) = SHELL.lock()
        && let Some(connection) = shell.get_mut(&view)
    {
        let _ = write_message(connection, &message, payload);
    }
}

/// What the UI thread holds about a view.
struct View {
    browser: Option<Browser>,
    /// The page area in device pixels, and device pixels per point.
    width: u32,
    height: u32,
    scale: f32,
    /// A page the shell asked for before the browser existed.
    wanted_url: Option<String>,
    /// The shell has let go of the view; its browser is on its way out.
    closing: bool,
    pointer: input::Pointer,
    #[cfg(target_os = "macos")]
    surfaces: Option<mac::Surfaces>,
    /// Permission requests waiting for the user's answer, by the id sent to
    /// the shell.
    permissions: HashMap<u64, Asked>,
    next_permission: u64,
    /// A list the page has opened over itself (a select's choices): where
    /// it is, in points, and what Chromium last painted for it.
    popup_at: Option<Rect>,
    popup: Option<Popup>,
    /// File choosers waiting for the user's answer, by the id sent to the shell.
    choosers: HashMap<u64, FileDialogCallback>,
    next_chooser: u64,
    /// The shape of pointer last told to the shell.
    cursor: engine_ipc::Cursor,
}

/// What Chromium painted for a list a page opened over itself.
struct Popup {
    pixels: Vec<u8>,
    width: usize,
    height: usize,
}

/// Draws `popup` over a frame of `width` by `height` pixels, its top left
/// corner at `left`, `top`, leaving out what falls outside the frame.
fn lay_over(
    frame: &mut [u8],
    (width, height): (usize, usize),
    popup: &Popup,
    (left, top): (i64, i64),
) {
    for row in 0..popup.height {
        let y = top + row as i64;
        if y < 0 || y >= height as i64 {
            continue;
        }
        let from = (-left).clamp(0, popup.width as i64) as usize;
        let to = (width as i64 - left).clamp(0, popup.width as i64) as usize;
        if from >= to {
            continue;
        }
        let source = &popup.pixels[(row * popup.width + from) * 4..(row * popup.width + to) * 4];
        let start = (y as usize * width + (left + from as i64) as usize) * 4;
        frame[start..start + source.len()].copy_from_slice(source);
    }
}

/// A permission request Chromium is waiting on.
enum Asked {
    Prompt(PermissionPromptCallback),
    /// Camera or microphone, with what was asked for.
    Media(MediaAccessCallback, u32),
}

thread_local! {
    static VIEWS: RefCell<HashMap<ViewId, View>> = RefCell::new(HashMap::new());
    /// The shell has gone: the engine ends once its views have closed.
    static ENDING: Cell<bool> = const { Cell::new(false) };
}

/// Looks at or changes a view, if it is still there. Never call Chromium
/// from inside: it may call straight back into a handler here.
fn with_view<R>(view: ViewId, look: impl FnOnce(&mut View) -> R) -> Option<R> {
    VIEWS.with_borrow_mut(|views| views.get_mut(&view).map(look))
}

/// A view's browser, for calling into Chromium.
fn browser(view: ViewId) -> Option<Browser> {
    with_view(view, |view| view.browser.clone())?
}

fn host(view: ViewId) -> Option<BrowserHost> {
    browser(view)?.host()
}

/// What the colour script's lines to the console begin with: made up when
/// the engine starts, so that no page can write such a line itself.
static COLOUR_MARK: LazyLock<String> = LazyLock::new(|| {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let here = std::ptr::from_ref(&SHELL) as usize as u128;
    format!(
        "browser-colour-{:x}:",
        now ^ (here << 64) ^ u128::from(std::process::id())
    )
});

/// A script that says, now and whenever it changes, the colour the page
/// names with `<meta name="theme-color">`: the first one whose `media`
/// holds, as the page itself would compute it. It says nothing where the
/// page names none.
fn colour_script() -> String {
    format!(
        r#"(() => {{
  const say = () => {{
    let named = '';
    for (const meta of document.querySelectorAll('meta[name="theme-color" i]')) {{
      if (!meta.media || matchMedia(meta.media).matches) {{ named = meta.content; break; }}
    }}
    let colour = '';
    if (named && CSS.supports('color', named)) {{
      const probe = document.createElement('div');
      probe.style.color = named;
      document.documentElement.appendChild(probe);
      colour = getComputedStyle(probe).color;
      probe.remove();
    }}
    if (colour !== say.last) {{ say.last = colour; console.debug('{mark}' + colour); }}
  }};
  say();
  if (document.head) {{
    new MutationObserver(say).observe(document.head, {{ subtree: true, childList: true, attributes: true }});
  }}
  matchMedia('(prefers-color-scheme: dark)').addEventListener('change', say);
}})();"#,
        mark = COLOUR_MARK.as_str()
    )
}

/// The frames of each view that are making a sound, by the names their
/// scripts gave themselves.
static SOUNDING: LazyLock<Mutex<HashMap<ViewId, std::collections::HashSet<String>>>> =
    LazyLock::new(Mutex::default);

/// A frame of a view began or stopped making a sound. The shell is told
/// when that changes whether the view as a whole makes one.
fn frame_sounds(view: ViewId, frame: &str, on: bool) {
    let playing = {
        let mut sounding = SOUNDING.lock().unwrap();
        let frames = sounding.entry(view).or_default();
        let was = !frames.is_empty();
        match on {
            true => frames.insert(frame.to_owned()),
            false => frames.remove(frame),
        };
        let playing = !frames.is_empty();
        if frames.is_empty() {
            sounding.remove(&view);
        }
        (was != playing).then_some(playing)
    };
    if let Some(playing) = playing {
        send(view, FromEngine::Sound { playing }, &[]);
    }
}

/// The view has gone to another page, and whatever was playing went with
/// the last one.
fn page_is_silent(view: ViewId) {
    if SOUNDING.lock().unwrap().remove(&view).is_some() {
        send(view, FromEngine::Sound { playing: false }, &[]);
    }
}

/// A script that says, whenever it changes, whether anything in its frame
/// is playing and can be heard: an `<audio>` or `<video>` in the page or
/// made by a script, not paused, not muted, not turned all the way down,
/// and with sound in it. Run again in the same frame it only looks again.
///
/// Sound made without such an element (the Web Audio API alone) is not
/// heard by this.
fn sound_script() -> String {
    format!(
        r#"(() => {{
  const key = '{mark}';
  if (window[key]) {{ window[key](); return; }}
  const frame = Math.random().toString(36).slice(2);
  const watched = new WeakSet();
  const live = new Set();
  let last = false;
  const heard = (m) => !m.paused && !m.ended && !m.muted && m.volume > 0 && m.readyState > 2 &&
    (m.webkitAudioDecodedByteCount === undefined || m.webkitAudioDecodedByteCount > 0);
  const tell = () => {{
    for (const m of live) if (!heard(m)) live.delete(m);
    const on = live.size > 0;
    if (on !== last) {{ last = on; console.debug(key + 'sound:' + frame + ':' + (on ? 1 : 0)); }}
  }};
  const look = (m) => {{ if (heard(m)) live.add(m); else live.delete(m); tell(); }};
  const watch = (m) => {{
    if (watched.has(m)) return;
    watched.add(m);
    for (const kind of ['playing', 'pause', 'ended', 'volumechange', 'emptied', 'timeupdate']) {{
      m.addEventListener(kind, () => look(m));
    }}
  }};
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function () {{ watch(this); return play.apply(this, arguments); }};
  document.addEventListener('playing', (event) => {{
    if (event.target instanceof HTMLMediaElement) {{ watch(event.target); look(event.target); }}
  }}, true);
  addEventListener('pagehide', () => {{ live.clear(); tell(); }});
  const again = () => {{
    for (const m of document.querySelectorAll('audio, video')) {{ watch(m); look(m); }}
  }};
  window[key] = again;
  again();
}})();"#,
        mark = COLOUR_MARK.as_str()
    )
}

/// A colour as a page computes it, `rgb(r, g, b)` or `rgba(r, g, b, a)`.
/// One that is see-through is no colour for a bar.
fn css_colour(text: &str) -> Option<(u8, u8, u8)> {
    let inside = text
        .trim()
        .strip_prefix("rgba(")
        .or_else(|| text.trim().strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let mut parts = inside.split(',').map(str::trim);
    let mut channel = || {
        parts
            .next()?
            .parse::<f32>()
            .ok()
            .map(|value| value.round().clamp(0.0, 255.0) as u8)
    };
    let colour = (channel()?, channel()?, channel()?);
    match parts.next().map(str::parse::<f32>) {
        Some(Ok(alpha)) if alpha < 0.999 => None,
        Some(Err(_)) => None,
        _ => Some(colour),
    }
}

fn text(value: Option<&CefString>) -> String {
    value.map(CefString::to_string).unwrap_or_default()
}

// ---------------------------------------------------------------- app

wrap_app! {
    struct EngineApp {
        _nothing: (),
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let Some(command_line) = command_line else {
                return;
            };
            // Cookies and what else Chromium keeps secret are locked with
            // a key that the system keeps, as in any browser. A profile
            // that ends with this run has nothing worth a key, and a test
            // must not ask whoever is at the machine for one: those use
            // Chromium's stand-in, which anyone who reads the profile has.
            // Windows never asks, and Chromium has no stand-in there.
            if mock_keychain() {
                #[cfg(target_os = "macos")]
                command_line.append_switch(Some(&"use-mock-keychain".into()));
                #[cfg(target_os = "linux")]
                command_line.append_switch_with_value(
                    Some(&"password-store".into()),
                    Some(&"basic".into()),
                );
            }
            // The shell passes on the scrolling the user did, already as
            // smooth as their hand; easing it again makes it lag.
            command_line.append_switch(Some(&"disable-smooth-scrolling".into()));
        }
    }
}

// ------------------------------------------------------------- client

wrap_client! {
    struct EngineClient {
        view: ViewId,
    }

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(Painter::new(self.view))
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(Display::new(self.view))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(Loads::new(self.view))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(LifeSpan::new(self.view))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(Requests::new(self.view))
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(Permissions::new(self.view))
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(Menus::new(self.view))
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(Downloads::new(self.view))
        }

        fn find_handler(&self) -> Option<FindHandler> {
            Some(Finds::new(self.view))
        }

        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(Dialogs::new(self.view))
        }
    }
}

wrap_context_menu_handler! {
    struct Menus {
        view: ViewId,
    }

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            // Chromium's own menu needs a window of its own, which there
            // is none of here. With nothing in it, it is not shown; the
            // shell is told what was pressed on and shows one itself.
            if let Some(model) = model {
                model.clear();
            }
            let Some(params) = params else {
                return;
            };
            let said = |text: CefStringUserfree| {
                Some(CefString::from(&text).to_string()).filter(|text| !text.is_empty())
            };
            let image = (params.media_type() == ContextMenuMediaType::IMAGE)
                .then(|| said(params.source_url()))
                .flatten();
            let menu = FromEngine::ContextMenu {
                x: params.xcoord() as f32,
                y: params.ycoord() as f32,
                link: said(params.link_url()),
                image,
                selection: said(params.selection_text()).unwrap_or_default(),
                editable: params.is_editable() != 0,
            };
            send(self.view, menu, &[]);
        }
    }
}

/// Where a download called `name` is saved: the folder `--downloads` names,
/// or else the user's Downloads folder, under a name nothing there has yet.
fn download_path(name: &str) -> Option<std::path::PathBuf> {
    let folder = match argument("downloads") {
        Some(folder) => std::path::PathBuf::from(folder),
        None => dirs::download_dir().or_else(|| Some(dirs::home_dir()?.join("Downloads")))?,
    };
    std::fs::create_dir_all(&folder).ok()?;
    // The name comes from the site: only its last part is used.
    let name = std::path::Path::new(name)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.starts_with('.'))
        .unwrap_or("download");
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    (0..1000)
        .map(|copy| match copy {
            0 => folder.join(name),
            copy => folder.join(format!("{stem} ({copy}){extension}")),
        })
        .find(|path| !path.exists())
}

wrap_download_handler! {
    struct Downloads {
        view: ViewId,
    }

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> ::std::os::raw::c_int {
            1
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            _download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> ::std::os::raw::c_int {
            let path = download_path(&text(suggested_name));
            if let (Some(path), Some(callback)) = (path, callback) {
                let path = path.to_string_lossy();
                callback.cont(Some(&path.as_ref().into()), 0);
            }
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            _callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = download_item else {
                return;
            };
            let path = CefString::from(&item.full_path()).to_string();
            // Before it has somewhere to go there is nothing to show.
            if path.is_empty() {
                return;
            }
            let state = if item.is_complete() != 0 {
                DownloadState::Complete
            } else if item.is_canceled() != 0 || item.is_interrupted() != 0 {
                DownloadState::Failed
            } else {
                DownloadState::Arriving
            };
            let download = FromEngine::Download {
                id: item.id(),
                path,
                received: item.received_bytes().max(0) as u64,
                total: Some(item.total_bytes()).filter(|total| *total > 0).map(|total| total as u64),
                state,
            };
            send(self.view, download, &[]);
        }
    }
}

wrap_find_handler! {
    struct Finds {
        view: ViewId,
    }

    impl FindHandler {
        fn on_find_result(
            &self,
            _browser: Option<&mut Browser>,
            _identifier: ::std::os::raw::c_int,
            count: ::std::os::raw::c_int,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: ::std::os::raw::c_int,
            _final_update: ::std::os::raw::c_int,
        ) {
            // Chromium says how many before it says which one is current,
            // and not always in its last word: each is passed on.
            let found = FromEngine::Found {
                matches: count.max(0) as u32,
                current: active_match_ordinal.max(0) as u32,
            };
            send(self.view, found, &[]);
        }
    }
}

wrap_dialog_handler! {
    struct Dialogs {
        view: ViewId,
    }

    impl DialogHandler {
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            mode: FileDialogMode,
            _title: Option<&CefString>,
            _default_file_path: Option<&CefString>,
            _accept_filters: Option<&mut CefStringList>,
            _accept_extensions: Option<&mut CefStringList>,
            _accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(callback) = callback else {
                return 0;
            };
            // Only choosing files to hand to the page; a page asking where
            // to save is refused.
            let multiple = mode == FileDialogMode::OPEN_MULTIPLE;
            if !multiple && mode != FileDialogMode::OPEN {
                callback.cancel();
                return 1;
            }
            let id = with_view(self.view, |view| {
                let id = view.next_chooser;
                view.next_chooser += 1;
                view.choosers.insert(id, callback.clone());
                id
            });
            match id {
                Some(id) => send(self.view, FromEngine::ChooseFiles { id, multiple }, &[]),
                None => callback.cancel(),
            }
            1
        }
    }
}

wrap_render_handler! {
    struct Painter {
        view: ViewId,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            let Some(rect) = rect else {
                return;
            };
            // Chromium lays out in points and must never be given no room.
            let (width, height, scale) =
                with_view(self.view, |view| (view.width, view.height, view.scale))
                    .unwrap_or((1024, 768, 1.0));
            rect.x = 0;
            rect.y = 0;
            rect.width = ((width as f32 / scale).round() as i32).max(1);
            rect.height = ((height as f32 / scale).round() as i32).max(1);
        }

        fn screen_info(
            &self,
            _browser: Option<&mut Browser>,
            screen_info: Option<&mut ScreenInfo>,
        ) -> ::std::os::raw::c_int {
            let Some(screen_info) = screen_info else {
                return 0;
            };
            screen_info.device_scale_factor =
                with_view(self.view, |view| view.scale).unwrap_or(1.0);
            1
        }

        fn on_popup_show(&self, _browser: Option<&mut Browser>, show: ::std::os::raw::c_int) {
            if show == 0 {
                with_view(self.view, |view| {
                    view.popup_at = None;
                    view.popup = None;
                });
                // The page as it is without the list.
                if let Some(host) = host(self.view) {
                    host.invalidate(PaintElementType::VIEW);
                }
            }
        }

        fn on_popup_size(&self, _browser: Option<&mut Browser>, rect: Option<&Rect>) {
            if let Some(rect) = rect {
                with_view(self.view, |view| view.popup_at = Some(rect.clone()));
            }
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: ::std::os::raw::c_int,
            height: ::std::os::raw::c_int,
        ) {
            if buffer.is_null() || width <= 0 || height <= 0 {
                return;
            }
            let (width, height) = (width as usize, height as usize);
            // SAFETY: Chromium hands over `width * height` four-byte pixels
            // that stay valid for this call.
            let pixels = unsafe { std::slice::from_raw_parts(buffer, width * height * 4) };
            // A list the page opened over itself is painted apart. It is
            // kept, and the page asked for again to be shown with it.
            if type_ != PaintElementType::VIEW {
                let popup = Popup {
                    pixels: pixels.to_vec(),
                    width,
                    height,
                };
                with_view(self.view, |view| view.popup = Some(popup));
                if let Some(host) = host(self.view) {
                    host.invalidate(PaintElementType::VIEW);
                }
                return;
            }
            // The page with its list laid over it, if it has one open.
            let with_popup = with_view(self.view, |view| {
                let (at, popup) = (view.popup_at.as_ref()?, view.popup.as_ref()?);
                let mut frame = pixels.to_vec();
                let corner = (
                    (at.x as f32 * view.scale).round() as i64,
                    (at.y as f32 * view.scale).round() as i64,
                );
                lay_over(&mut frame, (width, height), popup, corner);
                Some(frame)
            })
            .flatten();
            let pixels = with_popup.as_deref().unwrap_or(pixels);

            #[cfg(target_os = "macos")]
            {
                let shared = with_view(self.view, |view| {
                    view.surfaces
                        .as_mut()
                        .map(|surfaces| surfaces.show(pixels, width, height))
                });
                if shared == Some(Some(true)) {
                    return;
                }
            }
            send(
                self.view,
                FromEngine::Frame {
                    width: width as u32,
                    height: height as u32,
                },
                pixels,
            );
        }
    }
}

/// What a cursor is to the system. The bindings name it everywhere but here.
#[cfg(target_os = "macos")]
type CursorHandle = *mut u8;

wrap_display_handler! {
    struct Display {
        view: ViewId,
    }

    impl DisplayHandler {
        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if frame.is_some_and(|frame| frame.is_main() != 0) {
                send(self.view, FromEngine::UrlChanged { url: text(url) }, &[]);
                // Until the new page names an icon it has none.
                let no_icon = FromEngine::Favicon {
                    width: 0,
                    height: 0,
                };
                send(self.view, no_icon, &[]);
                report_history(self.view);
            }
        }

        fn on_cursor_change(
            &self,
            _browser: Option<&mut Browser>,
            _cursor: CursorHandle,
            type_: CursorType,
            _custom_cursor_info: Option<&CursorInfo>,
        ) -> ::std::os::raw::c_int {
            use engine_ipc::Cursor;
            let kind = match type_ {
                CursorType::HAND => Cursor::Pointer,
                CursorType::IBEAM => Cursor::Text,
                CursorType::CROSS => Cursor::Crosshair,
                CursorType::GRAB => Cursor::Grab,
                CursorType::GRABBING => Cursor::Grabbing,
                CursorType::NOTALLOWED => Cursor::NotAllowed,
                CursorType::COLUMNRESIZE => Cursor::ResizeColumn,
                CursorType::ROWRESIZE => Cursor::ResizeRow,
                CursorType::EASTWESTRESIZE => Cursor::ResizeLeftRight,
                CursorType::NORTHSOUTHRESIZE => Cursor::ResizeUpDown,
                _ => Cursor::Default,
            };
            let changed = with_view(self.view, |view| {
                std::mem::replace(&mut view.cursor, kind) != kind
            });
            if changed == Some(true) {
                send(self.view, FromEngine::Cursor { kind }, &[]);
            }
            1
        }

        fn on_status_message(&self, _browser: Option<&mut Browser>, value: Option<&CefString>) {
            send(self.view, FromEngine::Status { text: text(value) }, &[]);
        }

        fn on_fullscreen_mode_change(
            &self,
            _browser: Option<&mut Browser>,
            fullscreen: ::std::os::raw::c_int,
        ) {
            let on = fullscreen != 0;
            send(self.view, FromEngine::Fullscreen { on }, &[]);
        }

        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            _level: LogSeverity,
            message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            // The colour script speaks through the console, marked with a
            // word no page can know. Its lines are for the shell and are
            // kept out of the console; everything else passes.
            let message = text(message);
            let marked = message.strip_prefix(COLOUR_MARK.as_str());
            if let Some((frame, on)) = marked
                .and_then(|said| said.strip_prefix("sound:"))
                .and_then(|said| said.split_once(':'))
            {
                frame_sounds(self.view, frame, on == "1");
                return 1;
            }
            match marked {
                Some(colour) => {
                    let colour = css_colour(colour);
                    send(self.view, FromEngine::PageColour { colour }, &[]);
                    1
                }
                None => 0,
            }
        }

        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = Some(text(title)).filter(|title| !title.is_empty());
            send(self.view, FromEngine::TitleChanged { title }, &[]);
        }

        fn on_favicon_urlchange(
            &self,
            _browser: Option<&mut Browser>,
            icon_urls: Option<&mut CefStringList>,
        ) {
            let first = icon_urls.and_then(first_of);
            if let (Some(url), Some(host)) = (first, host(self.view)) {
                let mut arrived = IconArrived::new(self.view);
                host.download_image(Some(&url.as_str().into()), 1, 64, 0, Some(&mut arrived));
            }
        }
    }
}

/// The first string of one of Chromium's lists.
fn first_of(list: &mut CefStringList) -> Option<String> {
    let list: *mut sys::_cef_string_list_t = list.into();
    // SAFETY: The list is live for this call, and `value` is filled in with
    // a string Chromium allocates, which is freed once it has been copied.
    unsafe {
        if list.is_null() || sys::cef_string_list_size(list) == 0 {
            return None;
        }
        let mut value = std::mem::zeroed();
        if sys::cef_string_list_value(list, 0, &mut value) == 0 {
            return None;
        }
        let first = CefString::from(std::ptr::from_ref(&value)).to_string();
        sys::cef_string_utf16_clear(&mut value);
        Some(first)
    }
}

wrap_download_image_callback! {
    struct IconArrived {
        view: ViewId,
    }

    impl DownloadImageCallback {
        fn on_download_image_finished(
            &self,
            _image_url: Option<&CefString>,
            _http_status_code: ::std::os::raw::c_int,
            image: Option<&mut Image>,
        ) {

            let icon = image.and_then(|image| {
                let (mut width, mut height) = (0, 0);
                let pixels = image.as_bitmap(
                    1.0,
                    ColorType::BGRA_8888,
                    AlphaType::PREMULTIPLIED,
                    Some(&mut width),
                    Some(&mut height),
                )?;
                // SAFETY: The value holds `size` bytes at `raw_data` for as
                // long as it lives, which is past this copy.
                let bytes = unsafe {
                    let data = pixels.raw_data().cast::<u8>();
                    if data.is_null() {
                        return None;
                    }
                    std::slice::from_raw_parts(data, pixels.size()).to_vec()
                };
                (width > 0 && height > 0 && bytes.len() == (width * height * 4) as usize)
                    .then_some((width as u32, height as u32, bytes))
            });
            let (message, pixels) = match icon {
                Some((width, height, pixels)) => (FromEngine::Favicon { width, height }, pixels),
                None => {
                    let none = FromEngine::Favicon {
                        width: 0,
                        height: 0,
                    };
                    (none, Vec::new())
                }
            };
            send(self.view, message, &pixels);
        }
    }
}

wrap_load_handler! {
    struct Loads {
        view: ViewId,
    }

    impl LoadHandler {
        fn on_load_start(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition_type: TransitionType,
        ) {
            let Some(frame) = frame else {
                return;
            };
            // A new page in the view is silent until it says otherwise.
            if frame.is_main() != 0 {
                page_is_silent(self.view);
            }
            // Listening from the start, to hear what plays as it loads.
            let script = CefString::from(sound_script().as_str());
            frame.execute_java_script(Some(&script), None, 0);
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: ::std::os::raw::c_int,
        ) {
            // Again once it has loaded: what the page holds by now is
            // looked over, and a frame that was missed at the start is
            // listened to.
            if let Some(frame) = frame {
                let script = CefString::from(sound_script().as_str());
                frame.execute_java_script(Some(&script), None, 0);
            }
        }

        fn on_loading_state_change(
            &self,
            _browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            _can_go_back: ::std::os::raw::c_int,
            _can_go_forward: ::std::os::raw::c_int,
        ) {
            let status = if is_loading != 0 {
                LoadStatus::Started
            } else {
                LoadStatus::Complete
            };
            send(self.view, FromEngine::LoadStatus { status }, &[]);
            report_history(self.view);
            // A loaded page is asked what colour it names for the browser.
            if is_loading == 0
                && let Some(frame) = _browser.and_then(|browser| browser.main_frame())
            {
                let script = CefString::from(colour_script().as_str());
                frame.execute_java_script(Some(&script), None, 0);
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            // Only the page itself, and not a load that was given up: one
            // stopped, or one that turned into a download.
            let page = frame.is_some_and(|frame| frame.is_main() != 0);
            if !page || error_code == Errorcode::ABORTED {
                return;
            }
            let failed = FromEngine::LoadFailed {
                url: text(failed_url),
                reason: text(error_text),
            };
            send(self.view, failed, &[]);
        }
    }
}

wrap_life_span_handler! {
    struct LifeSpan {
        view: ViewId,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let Some(browser) = browser.cloned() else {
                return;
            };
            let kept = with_view(self.view, |view| {
                view.browser = Some(browser.clone());
                (!view.closing).then(|| view.wanted_url.take())
            });
            let Some(host) = browser.host() else {
                return;
            };
            match kept {
                Some(Some(wanted)) => {
                    host.set_focus(1);
                    host.was_resized();
                    if let (Some(url), Some(frame)) = (wanted, browser.main_frame()) {
                        frame.load_url(Some(&url.as_str().into()));
                    }
                    send(self.view, FromEngine::Ready, &[]);
                }
                // The shell let go of the view while its browser was being made.
                _ => host.close_browser(1),
            }
        }

        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            // The shell opens it as a tab of its own; nothing opens here.
            let url = text(target_url);
            if !url.is_empty() && url != "about:blank" {
                send(self.view, FromEngine::OpenTab { url }, &[]);
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            forget(self.view);
        }
    }
}

wrap_request_handler! {
    struct Requests {
        view: ViewId,
    }

    impl RequestHandler {
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: ::std::os::raw::c_int,
            _is_download: ::std::os::raw::c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut ::std::os::raw::c_int>,
        ) -> Option<ResourceRequestHandler> {
            Some(Resources::new(self.view))
        }

        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            status: TerminationStatus,
            error_code: ::std::os::raw::c_int,
            error_string: Option<&CefString>,
        ) {
            let reason = crash_reason(status, error_code, &text(error_string));
            send(self.view, FromEngine::Crashed { reason }, &[]);
        }
    }
}

/// Why a page's process ended, in words, followed by what Chromium gave for
/// it: the code it ended with, which for a process stopped by a signal is the
/// signal's number, and its own description where that says more.
fn crash_reason(status: TerminationStatus, code: i32, described: &str) -> String {
    let why = match status {
        TerminationStatus::PROCESS_OOM => "it ran out of memory",
        TerminationStatus::EVICTED_FOR_MEMORY => "it was closed to free memory",
        TerminationStatus::PROCESS_WAS_KILLED => "its process was stopped",
        TerminationStatus::LAUNCH_FAILED => "its process could not be started",
        TerminationStatus::INTEGRITY_FAILURE => "the system refused to run its process",
        // Chromium stops itself this way when a check of its own fails, and
        // on some systems when memory runs out.
        _ => "its process stopped unexpectedly",
    };
    let code = code.to_string();
    if described.is_empty() || described == code {
        format!("{why} (code {code})")
    } else {
        format!("{why} (code {code}: {described})")
    }
}

/// What a request is for, in the words the shell's tools use.
fn purpose(kind: ResourceType) -> &'static str {
    match kind {
        ResourceType::MAIN_FRAME => "document",
        ResourceType::SUB_FRAME => "iframe",
        ResourceType::STYLESHEET => "style",
        ResourceType::SCRIPT => "script",
        ResourceType::IMAGE | ResourceType::FAVICON => "image",
        ResourceType::FONT_RESOURCE => "font",
        ResourceType::MEDIA => "media",
        ResourceType::WORKER | ResourceType::SHARED_WORKER | ResourceType::SERVICE_WORKER => {
            "worker"
        }
        ResourceType::XHR => "fetch",
        ResourceType::PING => "ping",
        _ => "other",
    }
}

// Runs on Chromium's network thread: only the socket is touched.
wrap_resource_request_handler! {
    struct Resources {
        view: ViewId,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            if let Some(request) = request {
                let mut headers = CefStringMultimap::new();
                request.header_map(Some(&mut headers));
                let purpose = purpose(request.resource_type());
                send(
                    self.view,
                    FromEngine::Request {
                        method: CefString::from(&request.method()).to_string(),
                        url: CefString::from(&request.url()).to_string(),
                        headers: headers
                            .into_iter()
                            .flat_map(|(name, values)| {
                                values.into_iter().map(move |value| (name.clone(), value))
                            })
                            .collect(),
                        purpose: purpose.into(),
                        navigation: purpose == "document",
                    },
                    &[],
                );
            }
            ReturnValue::CONTINUE
        }

        fn on_resource_response(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            response: Option<&mut Response>,
        ) -> ::std::os::raw::c_int {
            // The page went to something only the app platform can show.
            if let (Some(request), Some(response)) = (request, response)
                && request.resource_type() == ResourceType::MAIN_FRAME
            {
                let media_type = CefString::from(&response.mime_type()).to_string();
                if PLATFORM_MEDIA_TYPES
                    .iter()
                    .any(|known| media_type.eq_ignore_ascii_case(known))
                {
                    let url = CefString::from(&request.url()).to_string();
                    send(self.view, FromEngine::AppDocument { url }, &[]);
                }
            }
            0
        }
    }
}

wrap_permission_handler! {
    struct Permissions {
        view: ViewId,
    }

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(callback) = callback.cloned() else {
                return 0;
            };
            const VIDEO: u32 = 2 | 8;
            let feature = if requested_permissions & VIDEO != 0 {
                Permission::Camera
            } else {
                Permission::Microphone
            };
            ask(self.view, feature, Asked::Media(callback, requested_permissions));
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            _requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(callback) = callback.cloned() else {
                return 0;
            };
            const GEOLOCATION: u32 = 1 << 8;
            const NOTIFICATIONS: u32 = 1 << 15;
            let feature = match requested_permissions {
                asked if asked & GEOLOCATION != 0 => Permission::Location,
                asked if asked & NOTIFICATIONS != 0 => Permission::Notifications,
                _ => Permission::Other,
            };
            ask(self.view, feature, Asked::Prompt(callback));
            1
        }
    }
}

/// Passes a permission request on to the shell and keeps it until answered.
fn ask(view: ViewId, feature: Permission, asked: Asked) {
    let id = with_view(view, |view| {
        let id = view.next_permission;
        view.next_permission += 1;
        view.permissions.insert(id, asked);
        id
    });
    if let Some(id) = id {
        send(view, FromEngine::PermissionRequest { id, feature }, &[]);
    }
}

// ------------------------------------------------------------ history

wrap_navigation_entry_visitor! {
    struct History {
        view: ViewId,
    }

    impl NavigationEntryVisitor {
        fn visit(
            &self,
            entry: Option<&mut NavigationEntry>,
            current: ::std::os::raw::c_int,
            index: ::std::os::raw::c_int,
            total: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            if current == 0 {
                // Keep looking for the entry the view is at.
                return 1;
            }
            if let Some(entry) = entry {
                send(
                    self.view,
                    FromEngine::HistoryChanged {
                        position: index.max(0) as u32,
                        length: total.max(0) as u32,
                        url: CefString::from(&entry.url()).to_string(),
                    },
                    &[],
                );
            }
            0
        }
    }
}

/// Tells the shell where the view is in its own history.
fn report_history(view: ViewId) {
    if let Some(host) = host(view) {
        let mut visitor = History::new(view);
        host.navigation_entries(Some(&mut visitor), 0);
    }
}

// -------------------------------------------------------------- views

wrap_task! {
    struct Open {
        view: ViewId,
        surface_service: Option<String>,
    }

    impl Task {
        fn execute(&self) {
            #[cfg(target_os = "macos")]
            let surfaces = self.surface_service.as_deref().and_then(|service| {
                mac::Surfaces::connect(service)
                    .inspect_err(|error| {
                        eprintln!("browser-chromium: no surface sharing, sending pixels: {error}");
                    })
                    .ok()
            });
            VIEWS.with_borrow_mut(|views| {
                views.insert(
                    self.view,
                    View {
                        browser: None,
                        width: 1024,
                        height: 768,
                        scale: 1.0,
                        wanted_url: None,
                        closing: false,
                        pointer: input::Pointer::default(),
                        #[cfg(target_os = "macos")]
                        surfaces,
                        permissions: HashMap::new(),
                        next_permission: 1,
                        popup_at: None,
                        popup: None,
                        choosers: HashMap::new(),
                        next_chooser: 1,
                        cursor: engine_ipc::Cursor::Default,
                    },
                );
            });
            let window = WindowInfo {
                windowless_rendering_enabled: 1,
                ..Default::default()
            };
            let settings = BrowserSettings {
                windowless_frame_rate: 60,
                ..Default::default()
            };
            let mut client = EngineClient::new(self.view);
            // Its handlers hear of the browser once it exists. It is given
            // nowhere to go: the shell has nothing to hear about until it
            // sends the view somewhere.
            browser_host_create_browser(
                Some(&window),
                Some(&mut client),
                None,
                Some(&settings),
                None,
                None,
            );
        }
    }
}

/// The shell has let go of a view: closes its browser, after which the view
/// is forgotten.
fn close(view: ViewId) {
    let browser = with_view(view, |view| {
        view.closing = true;
        view.browser.clone()
    });
    // With no browser yet, the view closes as soon as it has one.
    if let Some(host) = browser.flatten().and_then(|browser| browser.host()) {
        host.close_browser(1);
    }
}

/// A view's browser has gone.
fn forget(view: ViewId) {
    let none_left = VIEWS.with_borrow_mut(|views| {
        views.remove(&view);
        views.is_empty()
    });
    if let Ok(mut shell) = SHELL.lock() {
        shell.remove(&view);
    }
    if none_left && ENDING.get() {
        quit_message_loop();
    }
}

wrap_task! {
    struct Close {
        view: ViewId,
    }

    impl Task {
        fn execute(&self) {
            close(self.view);
        }
    }
}

wrap_task! {
    struct End {
        _nothing: (),
    }

    impl Task {
        fn execute(&self) {
            ENDING.set(true);
            let views: Vec<ViewId> = VIEWS.with_borrow(|views| views.keys().copied().collect());
            if views.is_empty() {
                quit_message_loop();
            }
            for view in views {
                close(view);
            }
        }
    }
}

// ----------------------------------------------------------- commands

wrap_task! {
    struct Command {
        view: ViewId,
        command: ToEngine,
    }

    impl Task {
        fn execute(&self) {
            obey(self.view, self.command.clone());
        }
    }
}

/// Carries out a command from the shell for a view, on the UI thread.
fn obey(view: ViewId, command: ToEngine) {
    match command {
        ToEngine::Navigate { url } => {
            match browser(view).and_then(|browser| browser.main_frame()) {
                Some(frame) => frame.load_url(Some(&url.as_str().into())),
                None => {
                    with_view(view, |view| view.wanted_url = Some(url));
                }
            }
        }
        ToEngine::Resize {
            width,
            height,
            scale,
        } => {
            let scale_changed = with_view(view, |view| {
                let changed = (view.scale - scale).abs() > f32::EPSILON;
                (view.width, view.height, view.scale) = (width.max(1), height.max(1), scale);
                changed
            });
            if let Some(host) = host(view) {
                if scale_changed == Some(true) {
                    host.notify_screen_info_changed();
                }
                host.was_resized();
            }
        }
        ToEngine::MouseMove { x, y } => {
            let event = with_view(view, |view| view.pointer.moved(x, y, view.scale));
            if let (Some(event), Some(host)) = (event, host(view)) {
                host.send_mouse_move_event(Some(&event), 0);
            }
        }
        ToEngine::MouseLeft => {
            let event = with_view(view, |view| view.pointer.event());
            if let (Some(event), Some(host)) = (event, host(view)) {
                host.send_mouse_move_event(Some(&event), 1);
            }
        }
        ToEngine::MouseButton { x, y, button, down } => {
            let pressed = with_view(view, |view| {
                view.pointer.pressed(x, y, view.scale, button, down)
            });
            let (Some(pressed), Some(host)) = (pressed, host(view)) else {
                return;
            };
            match pressed {
                input::Pressed::Click(event, kind, clicks) => {
                    if down {
                        host.set_focus(1);
                    }
                    host.send_mouse_click_event(Some(&event), kind, (!down).into(), clicks);
                }
                // The mouse's own back and forward buttons.
                input::Pressed::Travel(delta) => {
                    if !down {
                        obey(view, ToEngine::Traverse { delta });
                    }
                }
            }
        }
        ToEngine::Wheel { x, y, dx, dy } => {
            let moved = with_view(view, |view| {
                (view.pointer.moved(x, y, view.scale), f64::from(view.scale))
            });
            if let (Some((event, scale)), Some(host)) = (moved, host(view)) {
                host.send_mouse_wheel_event(
                    Some(&event),
                    (dx / scale).round() as i32,
                    (dy / scale).round() as i32,
                );
            }
        }
        ToEngine::Key {
            key,
            down,
            modifiers,
        } => {
            let Some(browser) = browser(view) else {
                return;
            };
            // Cut, copy, paste and the like are commands on a Mac, not keys.
            if let Some(edit) = input::edit_command(&key, modifiers) {
                if down && let Some(frame) = browser.focused_frame() {
                    match edit {
                        input::Edit::Copy => frame.copy(),
                        input::Edit::Cut => frame.cut(),
                        input::Edit::Paste => frame.paste(),
                        input::Edit::SelectAll => frame.select_all(),
                        input::Edit::Undo => frame.undo(),
                        input::Edit::Redo => frame.redo(),
                    }
                }
                return;
            }
            if let Some(host) = browser.host() {
                for event in input::key_events(&key, down, modifiers) {
                    host.send_key_event(Some(&event));
                }
            }
        }
        ToEngine::Traverse { delta } => {
            let Some(browser) = browser(view) else {
                return;
            };
            for _ in 0..delta.unsigned_abs() {
                if delta < 0 {
                    browser.go_back();
                } else {
                    browser.go_forward();
                }
            }
        }
        ToEngine::Reload => {
            if let Some(browser) = browser(view) {
                browser.reload();
            }
        }
        ToEngine::Stop => {
            if let Some(browser) = browser(view) {
                browser.stop_load();
            }
        }
        ToEngine::Edit { action } => {
            if let Some(frame) = browser(view).and_then(|browser| browser.focused_frame()) {
                match action {
                    Edit::Undo => frame.undo(),
                    Edit::Redo => frame.redo(),
                    Edit::Cut => frame.cut(),
                    Edit::Copy => frame.copy(),
                    Edit::Paste => frame.paste(),
                    Edit::SelectAll => frame.select_all(),
                }
            }
        }
        ToEngine::Find {
            query,
            forward,
            next,
        } => {
            if let Some(host) = host(view) {
                let query = query.as_str().into();
                host.find(Some(&query), forward.into(), 0, next.into());
                // A new search marks the matches and settles on none of
                // them; a step from there is the first.
                if !next {
                    host.find(Some(&query), forward.into(), 0, 1);
                }
            }
        }
        ToEngine::StopFind => {
            if let Some(host) = host(view) {
                host.stop_finding(1);
            }
        }
        ToEngine::FilesChosen { id, paths } => {
            let waiting = with_view(view, |view| view.choosers.remove(&id)).flatten();
            if let Some(callback) = waiting {
                if paths.is_empty() {
                    callback.cancel();
                } else {
                    let mut chosen = CefStringList::new();
                    for path in &paths {
                        chosen.append(path);
                    }
                    callback.cont(Some(&mut chosen));
                }
            }
        }
        ToEngine::ExitFullscreen => {
            if let Some(host) = host(view) {
                host.exit_fullscreen(1);
            }
        }
        ToEngine::ShowDevTools { at } => {
            if let Some(host) = host(view) {
                // A window of the engine's own: the page is drawn for the
                // shell, but its tools are Chromium's to draw and to run.
                let window = WindowInfo::default();
                let at = at.map(|(x, y)| Point {
                    x: x as i32,
                    y: y as i32,
                });
                host.show_dev_tools(
                    Some(&window),
                    None,
                    Some(&BrowserSettings::default()),
                    at.as_ref(),
                );
            }
        }
        ToEngine::SetMuted { muted } => {
            if let Some(host) = host(view) {
                host.set_audio_muted(muted.into());
            }
        }
        ToEngine::SetZoom { factor } => {
            if let Some(host) = host(view) {
                // Chromium counts zoom in steps of a fifth: level n shows
                // the page 1.2ⁿ times its usual size.
                host.set_zoom_level(f64::from(factor.max(0.1)).ln() / 1.2_f64.ln());
            }
        }
        ToEngine::SetVisible { visible } => {
            if let Some(host) = host(view) {
                host.was_hidden((!visible).into());
                if visible {
                    host.invalidate(PaintElementType::VIEW);
                }
            }
        }
        ToEngine::PermissionResponse { id, allow } => {
            let asked = with_view(view, |view| view.permissions.remove(&id)).flatten();
            match asked {
                Some(Asked::Prompt(callback)) => callback.cont(if allow {
                    PermissionRequestResult::ACCEPT
                } else {
                    PermissionRequestResult::DENY
                }),
                Some(Asked::Media(callback, wanted)) if allow => callback.cont(wanted),
                Some(Asked::Media(callback, _)) => callback.cancel(),
                None => {}
            }
        }
        ToEngine::Shutdown => close(view),
    }
}

/// Serves one connection from the shell: a view, from its opening message
/// until the shell lets go of it.
fn serve(mut connection: Stream, view: ViewId) {
    let Ok((OpenView { surface_service }, _)) = read_message::<OpenView>(&mut connection) else {
        return;
    };
    let Ok(writer) = connection.try_clone() else {
        return;
    };
    if let Ok(mut shell) = SHELL.lock() {
        shell.insert(view, writer);
    }
    let mut open = Open::new(view, surface_service);
    post_task(ThreadId::UI, Some(&mut open));
    while let Ok((command, _)) = read_message::<ToEngine>(&mut connection) {
        let mut task = Command::new(view, command);
        post_task(ThreadId::UI, Some(&mut task));
    }
    // The shell closed the connection.
    let mut close = Close::new(view);
    post_task(ThreadId::UI, Some(&mut close));
}

/// The value of `--<name>=<value>` on the command line.
fn argument(name: &str) -> Option<String> {
    let prefix = format!("--{name}=");
    std::env::args().find_map(|argument| argument.strip_prefix(&prefix).map(str::to_owned))
}

fn fail(why: &str) -> i32 {
    eprintln!("browser-chromium: {why}");
    1
}

/// What the engine calls itself in its User-Agent, in place of Chromium's
/// `Chrome/…` alone.
const USER_AGENT_PRODUCT: &str = "Chrome/158.0.0.0 Cambrian/0.1";

/// Where Chromium's own launcher starts the engine on Windows. Chromium's
/// sandbox has to be set up by the program a process starts as, and only
/// that launcher can, so there the engine is a library beside it.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "C" fn RunWinMain(
    _instance: *mut std::ffi::c_void,
    _command_line: *mut u16,
    _show: i32,
    sandbox: *mut std::ffi::c_void,
    _version: *mut std::ffi::c_void,
) -> i32 {
    run(sandbox.cast())
}

/// Tells Chromium where its files are. It would look in the outermost app
/// bundle of its path, which is the browser's own once the browser is
/// packaged, and the engine's bundle lies within that.
#[cfg(target_os = "macos")]
fn in_own_bundle(settings: Settings) -> Option<Settings> {
    // <bundle>/Contents/MacOS/<program>
    let program = std::env::current_exe().ok()?;
    let bundle = program.ancestors().nth(3)?;
    let frameworks = bundle.join("Contents/Frameworks");
    let path = |path: &std::path::Path| path.to_str().map(CefString::from);
    Some(Settings {
        main_bundle_path: path(bundle)?,
        framework_dir_path: path(&frameworks.join("Chromium Embedded Framework.framework"))?,
        browser_subprocess_path: path(
            &frameworks.join("browser-chromium Helper.app/Contents/MacOS/browser-chromium Helper"),
        )?,
        ..settings
    })
}

/// The body of the program. `sandbox` is what Chromium's launcher hands
/// over on Windows, and null elsewhere. Returns the code to exit with.
pub fn run(sandbox: *mut u8) -> i32 {
    // Chromium's log lies in the profile and is open until this process ends,
    // and Windows would not delete it before then. It goes nowhere instead,
    // by a whole path, as Chromium passes over any other.
    #[cfg(windows)]
    if is_ephemeral() {
        // SAFETY: always safe on Windows.
        unsafe { std::env::set_var("CHROME_LOG_FILE", r"\\.\NUL") };
    }
    if cfg!(windows) && sandbox.is_null() {
        return fail("started without Chromium's launcher, which sets up its sandbox");
    }
    let args = Args::new();

    #[cfg(target_os = "macos")]
    let _loader = {
        let Ok(program) = std::env::current_exe() else {
            return fail("cannot tell where this program is");
        };
        let loader = library_loader::LibraryLoader::new(&program, false);
        if !loader.load() {
            return fail("could not load Chromium");
        }
        loader
    };

    // Says which version of Chromium's interface this program was built for.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    #[cfg(target_os = "macos")]
    mac::become_application();

    let mut app = EngineApp::new(());
    // Returns at once in the browser process, with a number below zero. In
    // the others it returns when they are done.
    let done = execute_process(Some(args.as_main_args()), Some(&mut app), sandbox);
    if done >= 0 {
        return done;
    }

    let Some(profile) = argument("profile") else {
        return fail("started without --profile=<directory>");
    };
    // SAFETY: nothing else in this process uses standard input.
    let Ok(listener) = (unsafe { local_socket::listener_from_stdin() }) else {
        return fail("standard input is not the shell's listening socket");
    };

    let settings = Settings {
        windowless_rendering_enabled: 1,
        root_cache_path: profile.as_str().into(),
        // Chromium's own name and version stay, for the sites that go by
        // them, and Cambrian's follows: a server with pages for the app
        // platform can tell this browser from one that needs them shown
        // as web pages.
        user_agent_product: USER_AGENT_PRODUCT.into(),
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    let settings = match in_own_bundle(settings) {
        Some(settings) => settings,
        None => return fail("the engine is not in its app bundle"),
    };
    if initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        sandbox,
    ) != 1
    {
        return fail("Chromium would not start; is another browser using this profile?");
    }

    let listening = std::thread::Builder::new()
        .name("shell-listener".into())
        .spawn(move || {
            let mut connections = listener.incoming().flatten();
            if let Some(lifeline) = connections.next() {
                let _ = std::thread::Builder::new()
                    .name("shell-lifeline".into())
                    .spawn(move || outlive(lifeline));
            }
            for (view, connection) in (1..).zip(connections) {
                let _ = std::thread::Builder::new()
                    .name(format!("view-{view}"))
                    .spawn(move || serve(connection, view));
            }
        });
    if listening.is_err() {
        shutdown();
        return fail("could not start the thread that listens to the shell");
    }

    run_message_loop();
    shutdown();
    clear_up();
    0
}

/// Waits for the shell to go, then ends the engine.
fn outlive(mut lifeline: Stream) {
    let mut waiting = [0; 64];
    while matches!(lifeline.read(&mut waiting), Ok(read) if read > 0) {}
    let mut end = End::new(());
    post_task(ThreadId::UI, Some(&mut end));
    // A page that will not close must not keep the engine.
    std::thread::sleep(std::time::Duration::from_secs(3));
    clear_up();
    std::process::exit(0);
}

/// Deletes a directory as far as the system lets it: a file that cannot be
/// deleted does not keep the others.
fn remove_what_can_be(directory: &std::path::Path) {
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => remove_what_can_be(&entry.path()),
            _ => {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let _ = std::fs::remove_dir(directory);
}

/// Whether the profile is only for this run.
fn is_ephemeral() -> bool {
    std::env::args().any(|argument| argument == "--ephemeral")
}

/// Whether what Chromium keeps secret is locked with its stand-in key and
/// not one that the system keeps: for a profile that lasts only as long as
/// this run, or when `BROWSER_MOCK_KEYCHAIN` is set.
fn mock_keychain() -> bool {
    is_ephemeral() || std::env::var_os("BROWSER_MOCK_KEYCHAIN").is_some()
}

/// Deletes a profile that was only for this run.
fn clear_up() {
    if is_ephemeral()
        && let Some(profile) = argument("profile")
    {
        // Chromium's other processes may still be ending, and Windows deletes
        // no file that one of them has open.
        for _ in 0..50 {
            remove_what_can_be(std::path::Path::new(&profile));
            if !std::path::Path::new(&profile).exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crash_is_told_in_words_with_what_chromium_gave_for_it() {
        assert_eq!(
            crash_reason(TerminationStatus::PROCESS_OOM, 5, "5"),
            "it ran out of memory (code 5)"
        );
        assert_eq!(
            crash_reason(TerminationStatus::PROCESS_CRASHED, 11, ""),
            "its process stopped unexpectedly (code 11)"
        );
        assert_eq!(
            crash_reason(TerminationStatus::PROCESS_WAS_KILLED, 9, "SIGKILL"),
            "its process was stopped (code 9: SIGKILL)"
        );
    }
}
