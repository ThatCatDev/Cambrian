//! Content process that renders the legacy web with Servo.
//!
//! The shell starts this binary with one end of a Unix socket pair as its
//! standard input. Commands arrive on it as [`ToEngine`] messages; painted
//! frames and page state go back on it as [`FromEngine`] messages. Standard
//! output and error stay free for logging.
//!
//! Servo is single-threaded from the embedder's side, so everything that
//! touches it runs on the main thread. A reader thread turns socket input into
//! events, and Servo's own waker posts to the same queue.

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};

use dpi::PhysicalSize;
use engine_ipc::{FromEngine, ToEngine, read_message, write_message};
use euclid::{Box2D, Point2D, Scale};
use servo::{
    DevicePoint, EventLoopWaker, InputEvent, Key, KeyState, KeyboardEvent, LoadStatus, Modifiers,
    MouseButton, MouseButtonAction, MouseButtonEvent, MouseLeftViewportEvent, MouseMoveEvent,
    NamedKey, RenderingContext, ServoBuilder, SoftwareRenderingContext, WebView,
    WebViewBuilder, WebViewDelegate, WheelDelta, WheelEvent, WheelMode,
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

    fn notify_load_status_changed(&self, _: WebView, status: LoadStatus) {
        let status = match status {
            LoadStatus::Started => engine_ipc::LoadStatus::Started,
            LoadStatus::HeadParsed => engine_ipc::LoadStatus::HeadParsed,
            LoadStatus::Complete => engine_ipc::LoadStatus::Complete,
            LoadStatus::Stopped => engine_ipc::LoadStatus::Stopped,
        };
        self.send(FromEngine::LoadStatus { status }, &[]);
    }

    fn notify_history_changed(&self, webview: WebView, _: Vec<Url>, _: usize) {
        self.send(
            FromEngine::HistoryChanged {
                can_go_back: webview.can_go_back(),
                can_go_forward: webview.can_go_forward(),
            },
            &[],
        );
    }

    fn notify_crashed(&self, _: WebView, reason: String, _: Option<String>) {
        self.send(FromEngine::Crashed { reason }, &[]);
    }
}

fn main() -> Result<(), Box<dyn Error>> {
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
                    },
                    Err(_) => {
                        let _ = reader_events.send(Event::Disconnected);
                        return;
                    },
                }
            }
        })?;

    let rendering_context = Rc::new(
        SoftwareRenderingContext::new(INITIAL_SIZE)
            .map_err(|error| format!("could not create rendering context: {error:?}"))?,
    );
    rendering_context
        .make_current()
        .map_err(|error| format!("could not make rendering context current: {error:?}"))?;

    let servo = ServoBuilder::default()
        .event_loop_waker(Box::new(Waker(events)))
        .build();
    servo.setup_logging();

    let delegate = Rc::new(Delegate {
        shell: RefCell::new(shell),
        frame_ready: Cell::new(false),
        disconnected: Cell::new(false),
    });

    delegate.send(FromEngine::Ready, &[]);

    // The view is created by the first navigation, with its URL. Creating it
    // empty and loading afterwards races with Servo's initial blank page, and
    // the navigation is dropped.
    let mut webview: Option<WebView> = None;
    let mut scale = 1.0;

    for event in queue {
        match event {
            Event::Wake => {},
            Event::Disconnected | Event::Command(ToEngine::Shutdown) => break,
            Event::Command(ToEngine::Resize { width, height, scale: new_scale }) => {
                if width > 0 && height > 0 {
                    scale = new_scale;
                    let size = PhysicalSize::new(width, height);
                    match &webview {
                        Some(webview) => {
                            webview.set_hidpi_scale_factor(Scale::new(scale));
                            webview.resize(size);
                        },
                        None => rendering_context.resize(size),
                    }
                }
            },
            Event::Command(ToEngine::Navigate { url }) => match (Url::parse(&url), &webview) {
                (Ok(url), Some(webview)) => webview.load(url),
                (Ok(url), None) => {
                    let new_webview = WebViewBuilder::new(&servo, rendering_context.clone())
                        .url(url)
                        .hidpi_scale_factor(Scale::new(scale))
                        .delegate(delegate.clone())
                        .build();
                    new_webview.set_focused(true);
                    webview = Some(new_webview);
                },
                (Err(error), _) => eprintln!("ignoring unparsable URL {url:?}: {error}"),
            },
            Event::Command(command) => {
                if let Some(webview) = &webview {
                    handle_input(webview, command);
                }
            },
        }
        servo.spin_event_loop();

        if delegate.frame_ready.replace(false)
            && let Some(webview) = &webview
        {
            send_frame(webview, rendering_context.as_ref(), &delegate);
        }
        if delegate.disconnected.get() {
            break;
        }
    }
    Ok(())
}

/// Applies an input or history command to the view.
fn handle_input(webview: &WebView, command: ToEngine) {
    match command {
        // Handled by the main loop, which owns the view's creation and size.
        ToEngine::Navigate { .. } | ToEngine::Resize { .. } | ToEngine::Shutdown => {},
        ToEngine::MouseMove { x, y } => {
            webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
                device_point(x, y).into(),
            )));
        },
        ToEngine::MouseLeft => {
            webview.notify_input_event(InputEvent::MouseLeftViewport(
                MouseLeftViewportEvent::default(),
            ));
        },
        ToEngine::MouseButton { x, y, button, down } => {
            let action = if down { MouseButtonAction::Down } else { MouseButtonAction::Up };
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
        },
        ToEngine::Wheel { x, y, dx, dy } => {
            let delta = WheelDelta { x: dx, y: dy, z: 0.0, mode: WheelMode::DeltaPixel };
            webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
                delta,
                device_point(x, y).into(),
                Modifiers::empty(),
            )));
        },
        ToEngine::Key { key, down, modifiers } => {
            let state = if down { KeyState::Down } else { KeyState::Up };
            let mut event = KeyboardEvent::from_state_and_key(state, servo_key(key));
            event.event.modifiers = servo_modifiers(modifiers);
            webview.notify_input_event(InputEvent::Keyboard(event));
        },
        ToEngine::GoBack => {
            if webview.can_go_back() {
                webview.go_back(1);
            }
        },
        ToEngine::GoForward => {
            if webview.can_go_forward() {
                webview.go_forward(1);
            }
        },
        ToEngine::Reload => webview.reload(),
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
/// This is the slow, simple path: a CPU readback and a copy over the socket
/// per frame. It is replaced by a shared GPU surface once the plumbing works.
fn send_frame(webview: &WebView, rendering_context: &dyn RenderingContext, delegate: &Delegate) {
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
