//! The browser shell: window, toolbar and the page view.

mod engine;

use std::io;
use std::sync::Arc;

use engine_ipc::{FromEngine, LoadStatus, ToEngine};
use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{
    App, Bounds, Context, FocusHandle, KeyBinding, KeyDownEvent, KeyUpEvent, Keystroke,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point,
    RenderImage, ScrollEvent, Window, WindowBounds, WindowOptions, actions, canvas, div, img,
    prelude::*, px, rgb, size,
};
use gpui_platform::application;
use image::{Frame, RgbaImage};

use crate::engine::{Engine, EngineMessage};

const HOME_URL: &str = "https://servo.org/";

actions!(browser, [FocusAddressBar, Reload, GoBack, GoForward, Quit]);

struct Browser {
    /// `None` when the engine failed to start or has exited.
    engine: Option<Engine>,
    /// The most recent frame painted by the engine.
    frame: Option<Arc<RenderImage>>,
    /// Where the page is shown, in window coordinates, and the size last sent
    /// to the engine in device pixels.
    page_bounds: Bounds<Pixels>,
    sent_size: Option<(u32, u32, f32)>,
    /// Text in the address bar. Follows the page's URL unless being edited.
    address: String,
    title: Option<String>,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    /// Shown in place of the page when the engine cannot run.
    engine_error: Option<String>,
    address_focus: FocusHandle,
    page_focus: FocusHandle,
}

impl Browser {
    /// `engine` is the engine process and its message stream, or why it could
    /// not be started.
    fn new(
        engine: io::Result<(Engine, UnboundedReceiver<EngineMessage>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut browser = Self {
            engine: None,
            frame: None,
            page_bounds: Bounds::default(),
            sent_size: None,
            address: HOME_URL.into(),
            title: None,
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            engine_error: None,
            address_focus: cx.focus_handle(),
            page_focus: cx.focus_handle(),
        };

        match engine {
            Ok((engine, mut messages)) => {
                browser.engine = Some(engine);
                cx.spawn_in(window, async move |this, cx| {
                    while let Some(message) = messages.next().await {
                        let updated = this.update_in(cx, |this, window, cx| {
                            this.handle_engine_message(message, window, cx)
                        });
                        if updated.is_err() {
                            return;
                        }
                    }
                    // The stream ends when the engine process goes away.
                    let _ = this.update(cx, |this, cx| {
                        this.engine = None;
                        this.engine_error
                            .get_or_insert_with(|| "The page's engine process exited.".into());
                        cx.notify();
                    });
                })
                .detach();
            },
            Err(error) => {
                browser.engine_error = Some(format!("Could not start the Servo engine: {error}"));
            },
        }

        window.focus(&browser.page_focus, cx);
        browser
    }

    fn send(&mut self, command: ToEngine) {
        if let Some(engine) = &mut self.engine {
            engine.send(command);
        }
    }

    fn handle_engine_message(
        &mut self,
        (message, payload): EngineMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match message {
            FromEngine::Ready => {
                // Size first, so the first layout is already at the right width.
                self.sent_size = None;
                self.sync_page_size(window);
                self.send(ToEngine::Navigate { url: self.address.clone() });
            },
            FromEngine::Frame { width, height } => {
                let Some(pixels) = RgbaImage::from_raw(width, height, payload) else {
                    return;
                };
                let frame = Arc::new(RenderImage::new([Frame::new(pixels)]));
                if let Some(old) = self.frame.replace(frame) {
                    // Frees the previous frame's texture; nothing else does.
                    cx.drop_image(old, Some(window));
                }
            },
            FromEngine::UrlChanged { url } => {
                if !self.address_focus.is_focused(window) {
                    self.address = url;
                }
            },
            FromEngine::TitleChanged { title } => {
                window.set_window_title(title.as_deref().unwrap_or("Browser"));
                self.title = title;
            },
            FromEngine::LoadStatus { status } => {
                self.loading = matches!(status, LoadStatus::Started | LoadStatus::HeadParsed);
            },
            FromEngine::HistoryChanged { can_go_back, can_go_forward } => {
                self.can_go_back = can_go_back;
                self.can_go_forward = can_go_forward;
            },
            FromEngine::Crashed { reason } => {
                self.engine_error = Some(format!("The page crashed: {reason}"));
            },
        }
        cx.notify();
    }

    /// Records where the page is laid out and tells the engine when its size
    /// in device pixels changes.
    fn set_page_bounds(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        self.page_bounds = bounds;
        self.sync_page_size(window);
    }

    fn sync_page_size(&mut self, window: &mut Window) {
        let scale = window.scale_factor();
        let width = (f32::from(self.page_bounds.size.width) * scale).round() as u32;
        let height = (f32::from(self.page_bounds.size.height) * scale).round() as u32;
        let size = (width, height, scale);
        if width == 0 || height == 0 || self.sent_size == Some(size) {
            return;
        }
        self.sent_size = Some(size);
        self.send(ToEngine::Resize { width, height, scale });
    }

    /// Converts a window position to device pixels relative to the page.
    fn page_point(&self, position: Point<Pixels>, window: &Window) -> (f32, f32) {
        let scale = window.scale_factor();
        let local = position - self.page_bounds.origin;
        (f32::from(local.x) * scale, f32::from(local.y) * scale)
    }

    fn navigate_to_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = normalize_address(&self.address);
        self.address = url.clone();
        self.send(ToEngine::Navigate { url });
        window.focus(&self.page_focus, cx);
        cx.notify();
    }

    fn on_address_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "enter" => return self.navigate_to_address(window, cx),
            "escape" => window.focus(&self.page_focus, cx),
            "backspace" => {
                if keystroke.modifiers.platform {
                    self.address.clear();
                } else {
                    self.address.pop();
                }
            },
            "v" if keystroke.modifiers.platform => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.address.push_str(text.trim());
                }
            },
            "a" if keystroke.modifiers.platform => self.address.clear(),
            _ => {
                let modified = keystroke.modifiers.platform || keystroke.modifiers.control;
                match &keystroke.key_char {
                    Some(text) if !modified => self.address.push_str(text),
                    _ => return,
                }
            },
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_page_key(&mut self, keystroke: &Keystroke, down: bool, cx: &mut Context<Self>) {
        // Command shortcuts belong to the shell, not the page.
        if keystroke.modifiers.platform {
            return;
        }
        let Some(key) = engine_key(keystroke) else {
            return;
        };
        let modifiers = engine_ipc::Modifiers {
            shift: keystroke.modifiers.shift,
            control: keystroke.modifiers.control,
            alt: keystroke.modifiers.alt,
            meta: keystroke.modifiers.platform,
        };
        self.send(ToEngine::Key { key, down, modifiers });
        cx.stop_propagation();
    }

    fn on_page_mouse_button(
        &mut self,
        position: Point<Pixels>,
        button: MouseButton,
        down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if down {
            window.focus(&self.page_focus, cx);
        }
        let button = match button {
            MouseButton::Left => engine_ipc::MouseButton::Primary,
            MouseButton::Middle => engine_ipc::MouseButton::Auxiliary,
            MouseButton::Right => engine_ipc::MouseButton::Secondary,
            MouseButton::Navigate(_) => return,
        };
        let (x, y) = self.page_point(position, window);
        self.send(ToEngine::MouseButton { x, y, button, down });
    }

    fn toolbar_button(
        &self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        command: fn() -> ToEngine,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size_7()
            .rounded_md()
            .text_color(rgb(if enabled { 0xdddddd } else { 0x666666 }))
            .when(enabled, |button| {
                button
                    .hover(|style| style.bg(rgb(0x3a3a3a)))
                    .on_click(cx.listener(move |this, _, _, _| this.send(command())))
            })
            .child(label)
    }
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.address_focus.is_focused(window);
        let weak = cx.weak_entity();

        let toolbar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h_10()
            .px_2()
            .bg(rgb(0x262626))
            .border_b_1()
            .border_color(rgb(0x3a3a3a))
            .child(self.toolbar_button("back", "‹", self.can_go_back, || ToEngine::GoBack, cx))
            .child(self.toolbar_button(
                "forward",
                "›",
                self.can_go_forward,
                || ToEngine::GoForward,
                cx,
            ))
            .child(self.toolbar_button("reload", "↻", true, || ToEngine::Reload, cx))
            .child(
                div()
                    .id("address")
                    .track_focus(&self.address_focus)
                    .on_key_down(cx.listener(Self::on_address_key))
                    .on_click(cx.listener(|this, _, window, cx| {
                        window.focus(&this.address_focus, cx);
                        cx.notify();
                    }))
                    .flex_1()
                    .min_w_0()
                    .h_7()
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .bg(rgb(0x1a1a1a))
                    .border_1()
                    .border_color(rgb(if editing { 0x4a90d9 } else { 0x3a3a3a }))
                    .text_sm()
                    .text_color(rgb(0xe6e6e6))
                    .overflow_hidden()
                    .child(if editing {
                        format!("{}▏", self.address)
                    } else {
                        self.address.clone()
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .w_16()
                    .text_xs()
                    .text_color(rgb(0x888888))
                    .child(if self.loading { "Loading…" } else { "" }),
            );

        let page = div()
            .id("page")
            .track_focus(&self.page_focus)
            .relative()
            .flex_1()
            .min_h_0()
            .bg(rgb(0xffffff))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.on_page_key(&event.keystroke, true, cx)
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                this.on_page_key(&event.keystroke, false, cx)
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, _| {
                let (x, y) = this.page_point(event.position, window);
                this.send(ToEngine::MouseMove { x, y });
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, _| {
                if !hovered {
                    this.send(ToEngine::MouseLeft);
                }
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, _| {
                let scale = window.scale_factor();
                let delta = event.delta.pixel_delta(window.line_height());
                let (x, y) = this.page_point(event.position, window);
                this.send(ToEngine::Wheel {
                    x,
                    y,
                    dx: f64::from(f32::from(delta.x) * scale),
                    dy: f64::from(f32::from(delta.y) * scale),
                });
            }));
        let page = [MouseButton::Left, MouseButton::Middle, MouseButton::Right]
            .into_iter()
            .fold(page, |page, button| {
                page.on_mouse_down(
                    button,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        this.on_page_mouse_button(event.position, button, true, window, cx)
                    }),
                )
                .on_mouse_up(
                    button,
                    cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                        this.on_page_mouse_button(event.position, button, false, window, cx)
                    }),
                )
            })
            // Reports the page's laid-out bounds, which decide the size the engine renders at.
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let _ = weak.update(cx, |this, _| this.set_page_bounds(bounds, window));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when_some(self.frame.clone(), |page, frame| {
                page.child(img(frame).absolute().size_full().object_fit(ObjectFit::Fill))
            })
            .when_some(self.engine_error.clone(), |page, error| {
                page.child(
                    div()
                        .absolute()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(0x1e1e1e))
                        .text_color(rgb(0xe6e6e6))
                        .child(error),
                )
            });

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(0x1e1e1e))
            .on_action(cx.listener(|this, _: &FocusAddressBar, window, cx| {
                window.focus(&this.address_focus, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Reload, _, _| this.send(ToEngine::Reload)))
            .on_action(cx.listener(|this, _: &GoBack, _, _| this.send(ToEngine::GoBack)))
            .on_action(cx.listener(|this, _: &GoForward, _, _| this.send(ToEngine::GoForward)))
            .child(toolbar)
            .child(page)
    }
}

/// Turns what was typed in the address bar into a URL to load.
fn normalize_address(input: &str) -> String {
    let input = input.trim();
    if input.contains("://") || input.starts_with("about:") || input.starts_with("data:") {
        input.to_owned()
    } else if input.starts_with("localhost") || input.starts_with("127.0.0.1") {
        format!("http://{input}")
    } else {
        format!("https://{input}")
    }
}

/// Maps a GPUI keystroke to the protocol's key, or `None` for keys the page
/// does not receive yet.
fn engine_key(keystroke: &Keystroke) -> Option<engine_ipc::Key> {
    use engine_ipc::{Key, NamedKey};
    let named = match keystroke.key.as_str() {
        "enter" => NamedKey::Enter,
        "tab" => NamedKey::Tab,
        "backspace" => NamedKey::Backspace,
        "delete" => NamedKey::Delete,
        "escape" => NamedKey::Escape,
        "left" => NamedKey::ArrowLeft,
        "right" => NamedKey::ArrowRight,
        "up" => NamedKey::ArrowUp,
        "down" => NamedKey::ArrowDown,
        "home" => NamedKey::Home,
        "end" => NamedKey::End,
        "pageup" => NamedKey::PageUp,
        "pagedown" => NamedKey::PageDown,
        _ => return keystroke.key_char.clone().map(Key::Character),
    };
    Some(Key::Named(named))
}

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-l", FocusAddressBar, None),
        KeyBinding::new("cmd-r", Reload, None),
        KeyBinding::new("cmd-[", GoBack, None),
        KeyBinding::new("cmd-]", GoForward, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
}

fn main() {
    application().run(|cx: &mut App| {
        bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());

        let bounds = Bounds::centered(None, size(px(1100.0), px(750.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Browser::new(Engine::spawn_servo(), window, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use futures::channel::mpsc::{UnboundedSender, unbounded};
    use gpui::{Entity, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point};

    use super::*;

    #[test]
    fn address_gets_a_scheme_when_it_has_none() {
        assert_eq!(normalize_address(" servo.org "), "https://servo.org");
        assert_eq!(normalize_address("localhost:8000/x"), "http://localhost:8000/x");
        assert_eq!(normalize_address("http://example.org/"), "http://example.org/");
        assert_eq!(normalize_address("about:blank"), "about:blank");
    }

    /// A browser window wired to a fake engine.
    struct Harness<'a> {
        browser: Entity<Browser>,
        cx: &'a mut VisualTestContext,
        commands: Receiver<ToEngine>,
        from_engine: UnboundedSender<EngineMessage>,
    }

    impl<'a> Harness<'a> {
        fn new(cx: &'a mut TestAppContext) -> Self {
            cx.update(bind_keys);
            let (engine, commands) = Engine::fake();
            let (from_engine, messages) = unbounded();
            let (browser, cx) =
                cx.add_window_view(|window, cx| Browser::new(Ok((engine, messages)), window, cx));
            let mut harness = Self { browser, cx, commands, from_engine };
            harness.engine_says(FromEngine::Ready);
            harness
        }

        fn engine_says(&mut self, message: FromEngine) {
            self.from_engine.unbounded_send((message, Vec::new())).unwrap();
            self.cx.run_until_parked();
        }

        /// Commands sent to the engine since the last call.
        fn sent(&mut self) -> Vec<ToEngine> {
            self.cx.run_until_parked();
            self.commands.try_iter().collect()
        }

        fn page_bounds(&mut self) -> Bounds<Pixels> {
            self.browser.read_with(self.cx, |browser, _| browser.page_bounds)
        }
    }

    #[gpui::test]
    fn sizes_the_engine_to_the_page_area_and_loads_the_home_page(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        let sent = harness.sent();
        let page = harness.page_bounds();
        let scale = harness.cx.update(|window, _| window.scale_factor());

        assert!(page.size.width > px(0.0) && page.size.height > px(0.0));
        assert!(sent.contains(&ToEngine::Resize {
            width: (f32::from(page.size.width) * scale).round() as u32,
            height: (f32::from(page.size.height) * scale).round() as u32,
            scale,
        }));
        assert!(sent.contains(&ToEngine::Navigate { url: HOME_URL.into() }));
    }

    #[gpui::test]
    fn forwards_page_input_in_device_pixels_relative_to_the_page(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        harness.sent();
        let page = harness.page_bounds();
        let scale = harness.cx.update(|window, _| window.scale_factor());
        let position = page.origin + point(px(10.0), px(20.0));
        let (x, y) = (10.0 * scale, 20.0 * scale);

        harness.cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-30.0))),
            ..Default::default()
        });
        assert_eq!(
            harness.sent(),
            [ToEngine::Wheel { x, y, dx: 0.0, dy: f64::from(-30.0 * scale) }]
        );

        harness.cx.simulate_click(position, Modifiers::default());
        let button = engine_ipc::MouseButton::Primary;
        assert_eq!(
            harness.sent(),
            [
                ToEngine::MouseButton { x, y, button, down: true },
                ToEngine::MouseButton { x, y, button, down: false },
            ]
        );
    }

    #[gpui::test]
    fn toolbar_clicks_do_not_reach_the_page(cx: &mut TestAppContext) {
        let mut harness = Harness::new(cx);
        harness.sent();
        let page = harness.page_bounds();
        let in_toolbar = point(page.origin.x + page.size.width / 2.0, page.origin.y - px(10.0));

        harness.cx.simulate_click(in_toolbar, Modifiers::default());
        assert_eq!(harness.sent(), []);
    }

    #[gpui::test]
    fn typing_in_the_address_bar_navigates_and_page_keys_go_to_the_engine(
        cx: &mut TestAppContext,
    ) {
        let mut harness = Harness::new(cx);
        harness.sent();

        // With the page focused, keys go to the engine. (The test window only
        // simulates the key going down.)
        harness.cx.simulate_keystrokes("down");
        let key = engine_ipc::Key::Named(engine_ipc::NamedKey::ArrowDown);
        let modifiers = engine_ipc::Modifiers::default();
        assert_eq!(harness.sent(), [ToEngine::Key { key, down: true, modifiers }]);

        // In the address bar they edit the address instead.
        harness.cx.simulate_keystrokes("cmd-l cmd-a");
        harness.cx.simulate_input("example.org");
        assert_eq!(harness.sent(), []);
        harness.cx.simulate_keystrokes("enter");
        assert_eq!(harness.sent(), [ToEngine::Navigate { url: "https://example.org".into() }]);

        // The address follows the page once editing is over.
        harness.engine_says(FromEngine::UrlChanged { url: "https://example.org/".into() });
        let address = harness.browser.read_with(harness.cx, |browser, _| browser.address.clone());
        assert_eq!(address, "https://example.org/");
    }
}
