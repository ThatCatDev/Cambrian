//! Content process that renders the web with Chromium.
//!
//! The shell starts this program with one end of a Unix socket pair as its
//! standard input, exactly as it starts the Servo engine. Commands arrive on
//! it as [`ToEngine`] messages; page state goes back as [`FromEngine`]
//! messages. Standard output and error stay free for logging.
//!
//! Chromium paints off screen. Started with `--surface-service=<name>`
//! (macOS), each frame is copied into a surface shared with the shell;
//! otherwise its pixels go over the socket.
//!
//! Chromium is itself several processes. This one is its browser process;
//! the helper program beside it is the rest. On macOS both must sit in an
//! app bundle (see `bundle.sh`).
//!
//! Chromium calls back on its own threads. What belongs to the page (the
//! browser, its size, the surfaces) lives on the UI thread, in [`STATE`];
//! commands from the shell are read on a thread of their own and posted to
//! the UI thread. The socket's writing end can be used from any thread.

mod input;
#[cfg(target_os = "macos")]
mod mac;

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, OnceLock};

use cef::{args::Args, *};
use engine_ipc::{FromEngine, LoadStatus, Permission, ToEngine, read_message, write_message};

/// Media types the app platform shows and this engine cannot.
const PLATFORM_MEDIA_TYPES: [&str; 3] = [
    "application/wasm",
    "text/vnd.browser.document",
    "application/vnd.browser.document-stream",
];

/// The socket to the shell, for writing.
static SHELL: OnceLock<Mutex<UnixStream>> = OnceLock::new();

/// Sends a message to the shell. A failure means the shell has gone, which
/// the reading thread notices and ends the process for.
fn send(message: FromEngine, payload: &[u8]) {
    if let Some(shell) = SHELL.get()
        && let Ok(mut shell) = shell.lock()
    {
        let _ = write_message(&mut *shell, &message, payload);
    }
}

/// What the UI thread holds about the page.
struct State {
    browser: Option<Browser>,
    /// The page area in device pixels, and device pixels per point.
    width: u32,
    height: u32,
    scale: f32,
    /// A page the shell asked for before the browser existed.
    wanted_url: Option<String>,
    zoom: f32,
    visible: bool,
    pointer: input::Pointer,
    #[cfg(target_os = "macos")]
    surfaces: Option<mac::Surfaces>,
    /// Permission requests waiting for the user's answer, by the id sent to
    /// the shell.
    permissions: HashMap<u64, Asked>,
    next_permission: u64,
}

/// A permission request Chromium is waiting on.
enum Asked {
    Prompt(PermissionPromptCallback),
    /// Camera or microphone, with what was asked for.
    Media(MediaAccessCallback, u32),
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        browser: None,
        width: 1024,
        height: 768,
        scale: 1.0,
        wanted_url: None,
        zoom: 1.0,
        visible: true,
        pointer: input::Pointer::default(),
        #[cfg(target_os = "macos")]
        surfaces: None,
        permissions: HashMap::new(),
        next_permission: 1,
    });
}

/// The browser, for calling into Chromium. Never call Chromium while
/// [`STATE`] is borrowed: it may call straight back into a handler here.
fn browser() -> Option<Browser> {
    STATE.with_borrow(|state| state.browser.clone())
}

fn host() -> Option<BrowserHost> {
    browser()?.host()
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
            // The system keychain would ask the user for access on behalf
            // of a program they have never heard of.
            command_line.append_switch(Some(&"use-mock-keychain".into()));
            // The shell passes on the scrolling the user did, already as
            // smooth as their hand; easing it again makes it lag.
            command_line.append_switch(Some(&"disable-smooth-scrolling".into()));
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(EngineBrowserProcess::new(()))
        }
    }
}

wrap_browser_process_handler! {
    struct EngineBrowserProcess {
        _nothing: (),
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            let window = WindowInfo {
                windowless_rendering_enabled: 1,
                ..Default::default()
            };
            let settings = BrowserSettings {
                windowless_frame_rate: 60,
                ..Default::default()
            };
            let mut client = EngineClient::new(());
            browser_host_create_browser(
                Some(&window),
                Some(&mut client),
                Some(&"about:blank".into()),
                Some(&settings),
                None,
                None,
            );
        }
    }
}

// ------------------------------------------------------------- client

wrap_client! {
    struct EngineClient {
        _nothing: (),
    }

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(Painter::new(()))
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(Display::new(()))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(Loads::new(()))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(LifeSpan::new(()))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(Requests::new(()))
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(Permissions::new(()))
        }
    }
}

wrap_render_handler! {
    struct Painter {
        _nothing: (),
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            let Some(rect) = rect else {
                return;
            };
            // Chromium lays out in points and must never be given no room.
            let (width, height, scale) =
                STATE.with_borrow(|state| (state.width, state.height, state.scale));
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
            screen_info.device_scale_factor = STATE.with_borrow(|state| state.scale);
            1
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
            // Only the page itself; a pop-up such as a select's list is
            // painted apart and not shown yet.
            if type_ != PaintElementType::VIEW || buffer.is_null() || width <= 0 || height <= 0 {
                return;
            }
            let (width, height) = (width as usize, height as usize);
            // SAFETY: Chromium hands over `width * height` four-byte pixels
            // that stay valid for this call.
            let pixels = unsafe { std::slice::from_raw_parts(buffer, width * height * 4) };

            #[cfg(target_os = "macos")]
            {
                let shared = STATE.with_borrow_mut(|state| {
                    state
                        .surfaces
                        .as_mut()
                        .map(|surfaces| surfaces.show(pixels, width, height))
                });
                if shared == Some(true) {
                    return;
                }
            }
            send(
                FromEngine::Frame {
                    width: width as u32,
                    height: height as u32,
                },
                pixels,
            );
        }
    }
}

wrap_display_handler! {
    struct Display {
        _nothing: (),
    }

    impl DisplayHandler {
        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if frame.is_some_and(|frame| frame.is_main() != 0) {
                send(FromEngine::UrlChanged { url: text(url) }, &[]);
                // Until the new page names an icon it has none.
                send(FromEngine::Favicon { width: 0, height: 0 }, &[]);
                report_history();
            }
        }

        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = Some(text(title)).filter(|title| !title.is_empty());
            send(FromEngine::TitleChanged { title }, &[]);
        }

        fn on_favicon_urlchange(
            &self,
            _browser: Option<&mut Browser>,
            icon_urls: Option<&mut CefStringList>,
        ) {
            let first = icon_urls.and_then(first_of);
            if let (Some(url), Some(host)) = (first, host()) {
                let mut arrived = IconArrived::new(());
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
        _nothing: (),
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
            match icon {
                Some((width, height, pixels)) => {
                    send(FromEngine::Favicon { width, height }, &pixels);
                }
                None => send(FromEngine::Favicon { width: 0, height: 0 }, &[]),
            }
        }
    }
}

wrap_load_handler! {
    struct Loads {
        _nothing: (),
    }

    impl LoadHandler {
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
            send(FromEngine::LoadStatus { status }, &[]);
            report_history();
        }
    }
}

wrap_life_span_handler! {
    struct LifeSpan {
        _nothing: (),
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let Some(browser) = browser.cloned() else {
                return;
            };
            let wanted = STATE.with_borrow_mut(|state| {
                state.browser = Some(browser.clone());
                state.wanted_url.take()
            });
            if let Some(host) = browser.host() {
                host.set_focus(1);
                host.was_resized();
            }
            if let (Some(url), Some(frame)) = (wanted, browser.main_frame()) {
                frame.load_url(Some(&url.as_str().into()));
            }
            send(FromEngine::Ready, &[]);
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
                send(FromEngine::OpenTab { url }, &[]);
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            STATE.with_borrow_mut(|state| state.browser = None);
            quit_message_loop();
        }
    }
}

wrap_request_handler! {
    struct Requests {
        _nothing: (),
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
            Some(Resources::new(()))
        }

        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            _status: TerminationStatus,
            error_code: ::std::os::raw::c_int,
            error_string: Option<&CefString>,
        ) {
            let reason = match text(error_string) {
                reason if reason.is_empty() => format!("the page's process ended ({error_code})"),
                reason => reason,
            };
            send(FromEngine::Crashed { reason }, &[]);
        }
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
        _nothing: (),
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
                    send(FromEngine::AppDocument { url }, &[]);
                }
            }
            0
        }
    }
}

wrap_permission_handler! {
    struct Permissions {
        _nothing: (),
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
            ask(feature, Asked::Media(callback, requested_permissions));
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
            ask(feature, Asked::Prompt(callback));
            1
        }
    }
}

/// Passes a permission request on to the shell and keeps it until answered.
fn ask(feature: Permission, asked: Asked) {
    let id = STATE.with_borrow_mut(|state| {
        let id = state.next_permission;
        state.next_permission += 1;
        state.permissions.insert(id, asked);
        id
    });
    send(FromEngine::PermissionRequest { id, feature }, &[]);
}

// ------------------------------------------------------------ history

wrap_navigation_entry_visitor! {
    struct History {
        _nothing: (),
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
fn report_history() {
    if let Some(host) = host() {
        let mut visitor = History::new(());
        host.navigation_entries(Some(&mut visitor), 0);
    }
}

// ----------------------------------------------------------- commands

wrap_task! {
    struct Command {
        command: ToEngine,
    }

    impl Task {
        fn execute(&self) {
            obey(self.command.clone());
        }
    }
}

/// Carries out a command from the shell, on the UI thread.
fn obey(command: ToEngine) {
    match command {
        ToEngine::Navigate { url } => match browser().and_then(|browser| browser.main_frame()) {
            Some(frame) => frame.load_url(Some(&url.as_str().into())),
            None => STATE.with_borrow_mut(|state| state.wanted_url = Some(url)),
        },
        ToEngine::Resize {
            width,
            height,
            scale,
        } => {
            let scale_changed = STATE.with_borrow_mut(|state| {
                let changed = (state.scale - scale).abs() > f32::EPSILON;
                (state.width, state.height, state.scale) = (width.max(1), height.max(1), scale);
                changed
            });
            if let Some(host) = host() {
                if scale_changed {
                    host.notify_screen_info_changed();
                }
                host.was_resized();
            }
        }
        ToEngine::MouseMove { x, y } => {
            let event = STATE.with_borrow_mut(|state| state.pointer.moved(x, y, state.scale));
            if let Some(host) = host() {
                host.send_mouse_move_event(Some(&event), 0);
            }
        }
        ToEngine::MouseLeft => {
            let event = STATE.with_borrow(|state| state.pointer.event());
            if let Some(host) = host() {
                host.send_mouse_move_event(Some(&event), 1);
            }
        }
        ToEngine::MouseButton { x, y, button, down } => {
            let pressed = STATE
                .with_borrow_mut(|state| state.pointer.pressed(x, y, state.scale, button, down));
            let Some(host) = host() else {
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
                        obey(ToEngine::Traverse { delta });
                    }
                }
            }
        }
        ToEngine::Wheel { x, y, dx, dy } => {
            let (event, scale) = STATE.with_borrow_mut(|state| {
                (
                    state.pointer.moved(x, y, state.scale),
                    f64::from(state.scale),
                )
            });
            if let Some(host) = host() {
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
            let Some(browser) = browser() else {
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
            let Some(browser) = browser() else {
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
            if let Some(browser) = browser() {
                browser.reload();
            }
        }
        ToEngine::SetZoom { factor } => {
            STATE.with_borrow_mut(|state| state.zoom = factor);
            if let Some(host) = host() {
                // Chromium counts zoom in steps of a fifth: level n shows
                // the page 1.2ⁿ times its usual size.
                host.set_zoom_level(f64::from(factor.max(0.1)).ln() / 1.2_f64.ln());
            }
        }
        ToEngine::SetVisible { visible } => {
            STATE.with_borrow_mut(|state| state.visible = visible);
            if let Some(host) = host() {
                host.was_hidden((!visible).into());
                if visible {
                    host.invalidate(PaintElementType::VIEW);
                }
            }
        }
        ToEngine::PermissionResponse { id, allow } => {
            let asked = STATE.with_borrow_mut(|state| state.permissions.remove(&id));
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
        ToEngine::Shutdown => shut_down(),
    }
}

/// Closes the page, which ends the message loop once it has gone.
fn shut_down() {
    match host() {
        Some(host) => host.close_browser(1),
        None => quit_message_loop(),
    }
}

wrap_task! {
    struct ShellGone {
        _nothing: (),
    }

    impl Task {
        fn execute(&self) {
            shut_down();
        }
    }
}

fn main() -> std::process::ExitCode {
    let args = Args::new();

    #[cfg(target_os = "macos")]
    let _loader = {
        let Ok(program) = std::env::current_exe() else {
            return std::process::ExitCode::FAILURE;
        };
        let loader = library_loader::LibraryLoader::new(&program, false);
        if !loader.load() {
            eprintln!("browser-chromium: could not load Chromium");
            return std::process::ExitCode::FAILURE;
        }
        loader
    };

    // Says which version of Chromium's interface this program was built for.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    #[cfg(target_os = "macos")]
    mac::become_application();

    let mut app = EngineApp::new(());
    // Returns at once in this, the browser process.
    if execute_process(
        Some(args.as_main_args()),
        Some(&mut app),
        std::ptr::null_mut(),
    ) >= 0
    {
        return std::process::ExitCode::SUCCESS;
    }

    // SAFETY: The shell passes the socket as file descriptor 0 and nothing
    // else in this process uses standard input.
    let socket = unsafe { UnixStream::from_raw_fd(0) };
    let Ok(mut reader) = socket.try_clone() else {
        eprintln!("browser-chromium: standard input is not the shell's socket");
        return std::process::ExitCode::FAILURE;
    };
    let _ = SHELL.set(Mutex::new(socket));

    #[cfg(target_os = "macos")]
    {
        let service = std::env::args().find_map(|argument| {
            argument
                .strip_prefix("--surface-service=")
                .map(str::to_owned)
        });
        if let Some(service) = service {
            match mac::Surfaces::connect(&service) {
                Ok(surfaces) => STATE.with_borrow_mut(|state| state.surfaces = Some(surfaces)),
                Err(error) => {
                    eprintln!("browser-chromium: no surface sharing, sending pixels: {error}");
                }
            }
        }
    }

    // Each engine process keeps what it stores apart from every other, and
    // only for as long as it runs: Chromium allows one process to a profile.
    let profile = std::env::temp_dir().join(format!("browser-chromium-{}", std::process::id()));
    let settings = Settings {
        windowless_rendering_enabled: 1,
        root_cache_path: profile.to_string_lossy().as_ref().into(),
        ..Default::default()
    };
    if initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    ) != 1
    {
        eprintln!("browser-chromium: Chromium would not start");
        return std::process::ExitCode::FAILURE;
    }

    let spawned = std::thread::Builder::new()
        .name("shell-reader".into())
        .spawn(move || {
            while let Ok((command, _)) = read_message::<ToEngine>(&mut reader) {
                let mut task = Command::new(command);
                post_task(ThreadId::UI, Some(&mut task));
            }
            // The shell closed the connection.
            let mut task = ShellGone::new(());
            post_task(ThreadId::UI, Some(&mut task));
        });
    if spawned.is_err() {
        eprintln!("browser-chromium: could not start the thread that reads the shell");
        shutdown();
        return std::process::ExitCode::FAILURE;
    }

    run_message_loop();
    shutdown();
    let _ = std::fs::remove_dir_all(profile);
    std::process::ExitCode::SUCCESS
}
