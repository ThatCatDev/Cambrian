//! Content process that renders the legacy web with Servo.
//!
//! The shell starts this binary with one end of a Unix socket pair as its
//! standard input. Commands arrive on it as [`ToEngine`] messages; painted
//! frames and page state go back on it as [`FromEngine`] messages. Standard
//! output and error stay free for logging.
//!
//! Frames reach the shell one of two ways. Started with
//! `--surface-service <name>` (macOS), the engine renders on the GPU into
//! surfaces it shares with the shell. Otherwise it renders in software and
//! sends each frame's pixels over the socket.
//!
//! `--enable-pref <name>` switches on a Servo feature that is off by default.
//!
//! Servo is single-threaded from the embedder's side, so everything that
//! touches it runs on the main thread. A reader thread turns socket input into
//! events, and Servo's own waker posts to the same queue.

#[cfg(target_os = "macos")]
mod shared_surface_context;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::error::Error;
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};

use dpi::PhysicalSize;
use engine_ipc::{FromEngine, ToEngine, read_message, write_message};
use euclid::{Box2D, Point2D, Scale};
use servo::{
    CreateNewWebViewRequest, DevicePoint, EventLoopWaker, InputEvent, JSValue, Key, KeyState,
    KeyboardEvent, LoadStatus, Modifiers, MouseButton, MouseButtonAction, MouseButtonEvent,
    MouseLeftViewportEvent, MouseMoveEvent, NamedKey, PermissionFeature, PermissionRequest,
    PixelFormat, PrefValue, RenderingContext, ServoBuilder, SoftwareRenderingContext,
    WebResourceLoad, WebView, WebViewBuilder, WebViewDelegate, WheelDelta, WheelEvent, WheelMode,
};
use url::Url;

/// Size used until the shell reports the real content area.
const INITIAL_SIZE: PhysicalSize<u32> = PhysicalSize::new(1024, 768);

enum Event {
    /// Servo has work to do on the main thread.
    Wake,
    Command(ToEngine),
    /// The shell closed the connection.
    Disconnected,
}

#[derive(Clone)]
struct Waker(Sender<Event>);

impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        // The receiver only goes away at shutdown, when there is nothing left to wake.
        let _ = self.0.send(Event::Wake);
    }
}

/// Receives Servo's callbacks and relays page state to the shell.
struct Delegate {
    shell: RefCell<UnixStream>,
    frame_ready: Cell<bool>,
    /// Set once a write to the shell fails, so the main loop can exit.
    disconnected: Cell<bool>,
    rendering_context: Rc<dyn RenderingContext>,
    /// Permission requests waiting for the user's answer, by the ID sent to the shell.
    pending_permissions: RefCell<HashMap<u64, PermissionRequest>>,
    next_permission_id: Cell<u64>,
    /// Views opened by the page that have not said where they are going yet.
    new_views: RefCell<Vec<WebView>>,
    /// The page's own view once it exists; delegates of new views report to it.
    this: RefCell<std::rc::Weak<Delegate>>,
}

impl Delegate {
    fn send(&self, message: FromEngine, payload: &[u8]) {
        if write_message(&mut *self.shell.borrow_mut(), &message, payload).is_err() {
            self.disconnected.set(true);
        }
    }
}

impl WebViewDelegate for Delegate {
    fn notify_new_frame_ready(&self, _: WebView) {
        self.frame_ready.set(true);
    }

    fn notify_url_changed(&self, _: WebView, url: Url) {
        self.send(FromEngine::UrlChanged { url: url.into() }, &[]);
    }

    fn notify_page_title_changed(&self, _: WebView, title: Option<String>) {
        self.send(FromEngine::TitleChanged { title }, &[]);
    }

    fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
        if status == LoadStatus::Complete {
            self.report_app_document(&webview);
        }
        let status = match status {
            LoadStatus::Started => engine_ipc::LoadStatus::Started,
            LoadStatus::HeadParsed => engine_ipc::LoadStatus::HeadParsed,
            LoadStatus::Complete => engine_ipc::LoadStatus::Complete,
            LoadStatus::Stopped => engine_ipc::LoadStatus::Stopped,
        };
        self.send(FromEngine::LoadStatus { status }, &[]);
    }

    fn notify_history_changed(&self, _: WebView, entries: Vec<Url>, current: usize) {
        let Some(url) = entries.get(current) else {
            return;
        };
        self.send(
            FromEngine::HistoryChanged {
                position: current as u32,
                length: entries.len() as u32,
                url: url.as_str().into(),
            },
            &[],
        );
    }

    fn load_web_resource(&self, _: WebView, load: WebResourceLoad) {
        // Only looked at: dropping the load lets it go on as normal.
        let request = load.request();
        let headers = request
            .headers
            .iter()
            .map(|(name, value)| {
                let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
                (name.to_string(), value)
            })
            .collect();
        let purpose = format!("{:?}", request.destination).to_lowercase();
        self.send(
            FromEngine::Request {
                method: request.method.to_string(),
                url: request.url.as_str().into(),
                headers,
                navigation: request.is_for_main_frame
                    && !request.is_redirect
                    && purpose == "document",
                purpose,
            },
            &[],
        );
    }

    fn notify_crashed(&self, _: WebView, reason: String, _: Option<String>) {
        self.send(FromEngine::Crashed { reason }, &[]);
    }

    fn notify_favicon_changed(&self, webview: WebView) {
        let icon = webview.favicon().and_then(|image| {
            let pixels = bgra_pixels(image.format, image.data())?;
            Some((image.width, image.height, pixels))
        });
        match icon {
            Some((width, height, pixels)) => {
                self.send(FromEngine::Favicon { width, height }, &pixels)
            }
            None => self.send(
                FromEngine::Favicon {
                    width: 0,
                    height: 0,
                },
                &[],
            ),
        }
    }

    fn request_permission(&self, _: WebView, request: PermissionRequest) {
        let feature = match request.feature() {
            PermissionFeature::Geolocation => engine_ipc::Permission::Location,
            PermissionFeature::Notifications => engine_ipc::Permission::Notifications,
            PermissionFeature::Camera => engine_ipc::Permission::Camera,
            PermissionFeature::Microphone => engine_ipc::Permission::Microphone,
            _ => engine_ipc::Permission::Other,
        };
        let id = self.next_permission_id.get();
        self.next_permission_id.set(id + 1);
        // Held until the shell answers. Dropping a request denies it, which
        // is what happens to any still waiting when the page goes away.
        self.pending_permissions.borrow_mut().insert(id, request);
        self.send(FromEngine::PermissionRequest { id, feature }, &[]);
    }

    /// Each view lives in its own engine process, so a view the page opens is
    /// handed to the shell as a URL for a new tab. The view created here only
    /// exists to learn that URL: Servo does not say where a new view is going
    /// until the view has been built and starts to load.
    fn request_create_new(&self, _: WebView, request: CreateNewWebViewRequest) {
        let Some(this) = self.this.borrow().upgrade() else {
            return;
        };
        let view = request
            .builder(self.rendering_context.clone())
            .delegate(Rc::new(NewViewDelegate { opener: this }))
            .build();
        view.hide();
        self.new_views.borrow_mut().push(view);
    }
}

/// The media types the app platform shows, not Servo: apps, and documents in
/// both their forms (`platform_host::document`).
const PLATFORM_MEDIA_TYPES: [&str; 3] = [
    "application/wasm",
    "text/vnd.browser.document",
    "application/vnd.browser.document-stream",
];

impl Delegate {
    /// Tells the shell if what was just loaded is an app or a document of
    /// the app platform rather than a page: a link in a page can lead to
    /// one, as can going back or reloading, and Servo cannot show it. The
    /// shell checks the claim against the server's own answer, so a page
    /// that lies here gains nothing.
    fn report_app_document(&self, webview: &WebView) {
        let Some(this) = self.this.borrow().upgrade() else {
            return;
        };
        let Some(url) = webview.url() else {
            return;
        };
        webview.evaluate_javascript("document.contentType", move |result| {
            let Ok(JSValue::String(media_type)) = result else {
                return;
            };
            if PLATFORM_MEDIA_TYPES
                .iter()
                .any(|known| media_type.eq_ignore_ascii_case(known))
            {
                this.send(FromEngine::AppDocument { url: url.into() }, &[]);
            }
        });
    }
}

/// Delegate of a view the page opened: reports its first real URL to the
/// shell as a new tab, after which the view is discarded.
struct NewViewDelegate {
    opener: Rc<Delegate>,
}

impl WebViewDelegate for NewViewDelegate {
    fn notify_url_changed(&self, webview: WebView, url: Url) {
        if url.as_str() == "about:blank" {
            return;
        }
        self.opener
            .send(FromEngine::OpenTab { url: url.into() }, &[]);
        self.opener
            .new_views
            .borrow_mut()
            .retain(|view| view.id() != webview.id());
    }
}

/// Converts an image's pixels to BGRA, or `None` for a malformed buffer.
fn bgra_pixels(format: PixelFormat, data: &[u8]) -> Option<Vec<u8>> {
    let pixels: Vec<u8> = match format {
        PixelFormat::BGRA8 => data.to_vec(),
        PixelFormat::RGBA8 => data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[r, g, b, a]| [b, g, r, a])
            .collect(),
        PixelFormat::RGB8 => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [b, g, r, 255])
            .collect(),
        PixelFormat::KA8 => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[k, a]| [k, k, k, a])
            .collect(),
        PixelFormat::K8 => data.iter().flat_map(|&k| [k, k, k, 255]).collect(),
    };
    (!pixels.is_empty()).then_some(pixels)
}

/// Servo starts this program again, with these arguments, for each process
/// that is to run a site's scripts and layout.
fn content_process_token() -> Option<String> {
    let mut args = std::env::args().skip(1);
    (args.next()? == "--content-process")
        .then(|| args.next())
        .flatten()
}

/// Runs one of Servo's content processes: the scripts and layout of the pages
/// of one site, apart from the engine process that has the network and the
/// screen.
fn run_content_process(token: String) -> Result<(), Box<dyn Error>> {
    // Whatever the engine had open, such as GPU surfaces and its sockets, is
    // none of this process's business. It reaches the engine by name.
    sandbox::close_inherited_descriptors();
    // This process inherited the engine's link to the shell as standard
    // input. It has no business with it: swap it for nothing.
    // SAFETY: nothing in this process has used descriptor 0 yet.
    drop(unsafe { std::os::fd::OwnedFd::from_raw_fd(0) });
    // Takes the lowest free descriptor, which is now 0.
    let _nothing = std::fs::File::open("/dev/null");

    // Killing the engine does not end this process, so it watches for that.
    let engine = std::os::unix::process::parent_id();
    let watch = move || {
        while std::os::unix::process::parent_id() == engine {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        std::process::exit(0);
    };
    if let Err(error) = std::thread::Builder::new()
        .name("engine-watch".into())
        .spawn(watch)
    {
        return Err(format!("could not watch the engine process: {error}").into());
    }

    // Confined before anything from a site is read. Pages are fetched and
    // drawn by the engine process; this one only needs to reach it.
    if std::env::var_os("BROWSER_NO_SANDBOX").is_none() {
        let user_fonts = std::env::var_os("HOME")
            .map(|home| std::path::PathBuf::from(home).join("Library/Fonts"))
            .filter(|fonts| fonts.is_dir());
        let profile = sandbox::Profile::Page {
            engine_service: token.clone(),
            user_fonts,
        };
        match sandbox::enter(profile) {
            Ok(()) => {}
            Err(sandbox::Error::Unsupported) => {
                eprintln!("browser-servo: no sandbox on this platform; pages are not confined");
            }
            Err(error) => return Err(error.to_string().into()),
        }
    }
    servo::run_content_process(token);
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    if let Some(token) = content_process_token() {
        return run_content_process(token);
    }

    // SAFETY: The shell passes a connected Unix socket as file descriptor 0,
    // and nothing else in this process reads standard input.
    let shell = unsafe { UnixStream::from_raw_fd(0) };
    // Fails if descriptor 0 is not a socket, which means we were not started by the shell.
    shell
        .peer_addr()
        .map_err(|_| "browser-servo must be started by the browser shell")?;
    let mut commands = shell.try_clone()?;

    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|_| "a TLS crypto provider was already installed")?;

    let (events, queue) = mpsc::channel();

    let reader_events = events.clone();
    std::thread::Builder::new()
        .name("shell-reader".into())
        .spawn(move || {
            loop {
                match read_message::<ToEngine>(&mut commands) {
                    Ok((command, _)) => {
                        if reader_events.send(Event::Command(command)).is_err() {
                            return;
                        }
                    }
                    Err(_) => {
                        let _ = reader_events.send(Event::Disconnected);
                        return;
                    }
                }
            }
        })?;

    let options = Options::from_args()?;
    let (rendering_context, frames) = create_rendering_context(&options)?;
    rendering_context
        .make_current()
        .map_err(|error| format!("could not make rendering context current: {error:?}"))?;

    // Each site's scripts and layout run in a process of their own, so that
    // one site's page cannot read another's memory or take the others down.
    let servo_options = servo::Opts {
        multiprocess: !options.single_process,
        ..Default::default()
    };
    let servo = ServoBuilder::default()
        .opts(servo_options)
        .event_loop_waker(Box::new(Waker(events)))
        .build();
    servo.setup_logging();
    for name in &options.enabled_preferences {
        servo.set_preference(name, PrefValue::Bool(true));
    }

    let delegate = Rc::new(Delegate {
        shell: RefCell::new(shell),
        frame_ready: Cell::new(false),
        disconnected: Cell::new(false),
        rendering_context: rendering_context.clone(),
        pending_permissions: RefCell::default(),
        next_permission_id: Cell::new(0),
        new_views: RefCell::default(),
        this: RefCell::default(),
    });
    *delegate.this.borrow_mut() = Rc::downgrade(&delegate);

    delegate.send(FromEngine::Ready, &[]);

    // The view is created by the first navigation, with its URL. Creating it
    // empty and loading afterwards races with Servo's initial blank page, and
    // the navigation is dropped.
    let mut webview: Option<WebView> = None;
    let mut scale = 1.0;
    let mut visible = true;

    for event in queue {
        match event {
            Event::Wake => {}
            Event::Disconnected | Event::Command(ToEngine::Shutdown) => break,
            Event::Command(ToEngine::Resize {
                width,
                height,
                scale: new_scale,
            }) => {
                if width > 0 && height > 0 {
                    scale = new_scale;
                    let size = PhysicalSize::new(width, height);
                    match &webview {
                        Some(webview) => {
                            webview.set_hidpi_scale_factor(Scale::new(scale));
                            webview.resize(size);
                        }
                        None => rendering_context.resize(size),
                    }
                }
            }
            Event::Command(ToEngine::Navigate { url }) => match (Url::parse(&url), &webview) {
                (Ok(url), Some(webview)) => webview.load(url),
                (Ok(url), None) => {
                    let new_webview = WebViewBuilder::new(&servo, rendering_context.clone())
                        .url(url)
                        .hidpi_scale_factor(Scale::new(scale))
                        .delegate(delegate.clone())
                        .build();
                    new_webview.set_focused(true);
                    if !visible {
                        new_webview.hide();
                    }
                    webview = Some(new_webview);
                }
                (Err(error), _) => eprintln!("ignoring unparsable URL {url:?}: {error}"),
            },
            Event::Command(ToEngine::SetVisible {
                visible: now_visible,
            }) => {
                visible = now_visible;
                match &webview {
                    Some(webview) if visible => webview.show(),
                    Some(webview) => webview.hide(),
                    None => {}
                }
            }
            Event::Command(ToEngine::PermissionResponse { id, allow }) => {
                // An unknown ID is a request that has already been answered or dropped.
                if let Some(request) = delegate.pending_permissions.borrow_mut().remove(&id) {
                    if allow {
                        request.allow()
                    } else {
                        request.deny()
                    }
                }
            }
            Event::Command(command) => {
                if let Some(webview) = &webview {
                    handle_input(webview, command);
                }
            }
        }
        servo.spin_event_loop();

        if delegate.frame_ready.replace(false)
            && visible
            && let Some(webview) = &webview
        {
            match frames {
                FrameDelivery::SharedSurface => {
                    webview.paint();
                    // Presenting hands the frame's surface to the shell.
                    rendering_context.present();
                }
                FrameDelivery::Pixels => {
                    send_frame_pixels(webview, rendering_context.as_ref(), &delegate)
                }
            }
        }
        if delegate.disconnected.get() {
            break;
        }
    }
    Ok(())
}

/// How painted frames get to the shell.
#[derive(Clone, Copy)]
enum FrameDelivery {
    /// The rendering context shares each frame's GPU surface when it presents.
    SharedSurface,
    /// Pixels are read back and sent over the socket.
    Pixels,
}

/// What the shell asked for on the command line.
#[derive(Default)]
struct Options {
    /// Name of the shell's surface service, for sharing GPU surfaces.
    surface_service: Option<String>,
    /// Servo features that are off by default, to switch on by preference name.
    enabled_preferences: Vec<String>,
    /// Run every site in the engine process, for debugging.
    single_process: bool,
}

impl Options {
    fn from_args() -> Result<Self, Box<dyn Error>> {
        const USAGE: &str = "usage: browser-servo [--surface-service <name>] [--enable-pref <name>]... [--single-process]";
        let mut options = Self::default();
        let mut args = std::env::args().skip(1);
        while let Some(flag) = args.next() {
            if flag == "--single-process" {
                options.single_process = true;
                continue;
            }
            let value = args.next().ok_or(USAGE)?;
            match flag.as_str() {
                "--surface-service" => options.surface_service = Some(value),
                "--enable-pref" => options.enabled_preferences.push(value),
                _ => return Err(USAGE.into()),
            }
        }
        Ok(options)
    }
}

/// Shared GPU surfaces when the shell offered a surface service, software
/// rendering otherwise.
fn create_rendering_context(
    options: &Options,
) -> Result<(Rc<dyn RenderingContext>, FrameDelivery), Box<dyn Error>> {
    #[cfg(target_os = "macos")]
    if let Some(name) = &options.surface_service {
        let sender = surface_share::SurfaceSender::connect(name)?;
        let context = shared_surface_context::SharedSurfaceContext::new(INITIAL_SIZE, sender)
            .map_err(|error| format!("could not create a GPU rendering context: {error:?}"))?;
        return Ok((Rc::new(context), FrameDelivery::SharedSurface));
    }
    #[cfg(not(target_os = "macos"))]
    if options.surface_service.is_some() {
        return Err("sharing GPU surfaces is not supported on this platform".into());
    }
    let context = SoftwareRenderingContext::new(INITIAL_SIZE)
        .map_err(|error| format!("could not create rendering context: {error:?}"))?;
    Ok((Rc::new(context), FrameDelivery::Pixels))
}

/// Applies an input or history command to the view.
fn handle_input(webview: &WebView, command: ToEngine) {
    match command {
        // Handled by the main loop, which owns the view's creation and size.
        ToEngine::Navigate { .. }
        | ToEngine::Resize { .. }
        | ToEngine::SetVisible { .. }
        | ToEngine::PermissionResponse { .. }
        | ToEngine::Shutdown => {}
        ToEngine::MouseMove { x, y } => {
            webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
                device_point(x, y).into(),
            )));
        }
        ToEngine::MouseLeft => {
            webview.notify_input_event(InputEvent::MouseLeftViewport(
                MouseLeftViewportEvent::default(),
            ));
        }
        ToEngine::MouseButton { x, y, button, down } => {
            let action = if down {
                MouseButtonAction::Down
            } else {
                MouseButtonAction::Up
            };
            let button = match button {
                engine_ipc::MouseButton::Primary => MouseButton::Primary,
                engine_ipc::MouseButton::Auxiliary => MouseButton::Auxiliary,
                engine_ipc::MouseButton::Secondary => MouseButton::Secondary,
                engine_ipc::MouseButton::Back => MouseButton::Back,
                engine_ipc::MouseButton::Forward => MouseButton::Forward,
            };
            webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
                action,
                button,
                device_point(x, y).into(),
            )));
        }
        ToEngine::Wheel { x, y, dx, dy } => {
            let delta = WheelDelta {
                x: dx,
                y: dy,
                z: 0.0,
                mode: WheelMode::DeltaPixel,
            };
            webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
                delta,
                device_point(x, y).into(),
                Modifiers::empty(),
            )));
        }
        ToEngine::Key {
            key,
            down,
            modifiers,
        } => {
            let state = if down { KeyState::Down } else { KeyState::Up };
            let mut event = KeyboardEvent::from_state_and_key(state, servo_key(key));
            event.event.modifiers = servo_modifiers(modifiers);
            webview.notify_input_event(InputEvent::Keyboard(event));
        }
        ToEngine::Traverse { delta } => {
            let amount = delta.unsigned_abs() as usize;
            if delta < 0 {
                webview.go_back(amount);
            } else if delta > 0 {
                webview.go_forward(amount);
            }
        }
        ToEngine::Reload => webview.reload(),
        ToEngine::SetZoom { factor } => {
            if factor.is_finite() {
                webview.set_page_zoom(factor.clamp(0.25, 5.0));
            }
        }
    }
}

fn device_point(x: f32, y: f32) -> DevicePoint {
    Point2D::new(x, y)
}

fn servo_key(key: engine_ipc::Key) -> Key {
    use engine_ipc::NamedKey as Ipc;
    match key {
        engine_ipc::Key::Character(text) => Key::Character(text),
        engine_ipc::Key::Named(named) => Key::Named(match named {
            Ipc::Enter => NamedKey::Enter,
            Ipc::Tab => NamedKey::Tab,
            Ipc::Backspace => NamedKey::Backspace,
            Ipc::Delete => NamedKey::Delete,
            Ipc::Escape => NamedKey::Escape,
            Ipc::ArrowLeft => NamedKey::ArrowLeft,
            Ipc::ArrowRight => NamedKey::ArrowRight,
            Ipc::ArrowUp => NamedKey::ArrowUp,
            Ipc::ArrowDown => NamedKey::ArrowDown,
            Ipc::Home => NamedKey::Home,
            Ipc::End => NamedKey::End,
            Ipc::PageUp => NamedKey::PageUp,
            Ipc::PageDown => NamedKey::PageDown,
        }),
    }
}

fn servo_modifiers(modifiers: engine_ipc::Modifiers) -> Modifiers {
    let mut result = Modifiers::empty();
    result.set(Modifiers::SHIFT, modifiers.shift);
    result.set(Modifiers::CONTROL, modifiers.control);
    result.set(Modifiers::ALT, modifiers.alt);
    result.set(Modifiers::META, modifiers.meta);
    result
}

/// Paints the view, reads the pixels back and sends them to the shell.
///
/// This is the slow path, used where surfaces cannot be shared: a CPU
/// readback and a copy over the socket per frame.
fn send_frame_pixels(
    webview: &WebView,
    rendering_context: &dyn RenderingContext,
    delegate: &Delegate,
) {
    webview.paint();
    let size = rendering_context.size();
    let rectangle = Box2D::new(
        Point2D::new(0, 0),
        Point2D::new(size.width as i32, size.height as i32),
    );
    let image = rendering_context.read_to_image(rectangle);
    rendering_context.present();

    let Some(image) = image else { return };
    let (width, height) = image.dimensions();
    let mut pixels = image.into_raw();
    // Servo reads back RGBA; the shell's renderer takes BGRA.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    delegate.send(FromEngine::Frame { width, height }, &pixels);
}
