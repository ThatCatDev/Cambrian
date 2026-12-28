//! One tab: a page, the engine process that renders it, and what that engine
//! has reported about it.

use std::collections::VecDeque;
use std::sync::Arc;

use engine_ipc::{FromEngine, LoadStatus, Permission, ToEngine};
use gpui::{App, Bounds, Pixels, RenderImage, Window};
use image::{Frame, RgbaImage};

use crate::engine::Engine;

pub type TabId = u64;

/// Something a tab's engine asked for that the tab cannot do itself.
pub enum TabRequest {
    /// Open a URL in a new tab.
    OpenTab(String),
}

pub struct Tab {
    pub id: TabId,
    /// `None` when the engine failed to start or has exited.
    engine: Option<Engine>,
    /// The most recent frame, when the engine sends frames as pixels.
    pub frame: Option<Arc<RenderImage>>,
    /// Shows the engine's frames when it shares them as GPU surfaces.
    #[cfg(target_os = "macos")]
    pub surface_view: SurfaceView,
    /// The size last sent to the engine, in device pixels, with the scale factor.
    sent_size: Option<(u32, u32, f32)>,
    /// Whether the engine was last told the page is on screen.
    visible: bool,
    /// The page's URL, or the one it was asked to load before it reports one.
    pub url: String,
    pub title: Option<String>,
    pub favicon: Option<Arc<RenderImage>>,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// Shown in place of the page when it cannot be displayed.
    pub error: Option<String>,
    /// Permission requests the user has not answered, oldest first.
    pub permission_requests: VecDeque<(u64, Permission)>,
}

/// The native view that displays shared GPU surfaces, once one has arrived.
#[cfg(target_os = "macos")]
pub enum SurfaceView {
    NotCreated,
    Showing {
        layer: crate::page_layer::PageLayer,
        view: gpui::NativeView,
    },
    /// The window could not host a native view.
    Unavailable,
}

impl Tab {
    /// `engine` is the engine process, or why it could not be started.
    pub fn new(id: TabId, url: String, engine: std::io::Result<Engine>) -> Self {
        let (engine, error) = match engine {
            Ok(engine) => (Some(engine), None),
            Err(error) => (
                None,
                Some(format!("Could not start the Servo engine: {error}")),
            ),
        };
        Self {
            id,
            engine,
            frame: None,
            #[cfg(target_os = "macos")]
            surface_view: SurfaceView::NotCreated,
            sent_size: None,
            visible: false,
            url,
            title: None,
            favicon: None,
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            error,
            permission_requests: VecDeque::new(),
        }
    }

    pub fn send(&mut self, command: ToEngine) {
        if let Some(engine) = &mut self.engine {
            engine.send(command);
        }
    }

    /// What to show for the tab in the tab strip and the window title.
    pub fn label(&self) -> &str {
        match self.title.as_deref() {
            Some(title) if !title.trim().is_empty() => title,
            _ if self.url == "about:blank" => "New Tab",
            _ => &self.url,
        }
    }

    /// The site asking for things in this tab, for prompts: the URL without
    /// its scheme, path or credentials.
    pub fn site(&self) -> &str {
        let rest = self
            .url
            .split_once("://")
            .map_or(self.url.as_str(), |(_, rest)| rest);
        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host)
    }

    pub fn navigate(&mut self, url: String) {
        self.error = None;
        self.url = url.clone();
        self.send(ToEngine::Navigate { url });
    }

    /// Tells the engine the size of the page area when it differs from what
    /// the engine last heard.
    pub fn sync_size(&mut self, bounds: Bounds<Pixels>, scale: f32) {
        let width = (f32::from(bounds.size.width) * scale).round() as u32;
        let height = (f32::from(bounds.size.height) * scale).round() as u32;
        let size = (width, height, scale);
        if width == 0 || height == 0 || self.sent_size == Some(size) {
            return;
        }
        self.sent_size = Some(size);
        self.send(ToEngine::Resize {
            width,
            height,
            scale,
        });
    }

    /// Tells the engine whether the page is on screen, so a background tab
    /// stops painting.
    pub fn set_visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            self.send(ToEngine::SetVisible { visible });
        }
    }

    /// Answers the oldest waiting permission request.
    pub fn answer_permission_request(&mut self, allow: bool) {
        if let Some((id, _)) = self.permission_requests.pop_front() {
            self.send(ToEngine::PermissionResponse { id, allow });
        }
    }

    /// The engine process has gone away.
    pub fn engine_exited(&mut self) {
        self.engine = None;
        self.loading = false;
        self.permission_requests.clear();
        self.error
            .get_or_insert_with(|| "The page's engine process exited.".into());
    }

    /// Applies a message from the engine. `page_bounds` and `visible` describe
    /// where and whether the tab is currently shown.
    pub fn handle_message(
        &mut self,
        message: FromEngine,
        payload: Vec<u8>,
        page_bounds: Bounds<Pixels>,
        visible: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<TabRequest> {
        match message {
            FromEngine::Ready => {
                // Size and visibility first, so the first layout is at the
                // right width and a background tab never paints.
                self.sent_size = None;
                self.sync_size(page_bounds, window.scale_factor());
                self.visible = visible;
                self.send(ToEngine::SetVisible { visible });
                self.send(ToEngine::Navigate {
                    url: self.url.clone(),
                });
            }
            FromEngine::Frame { width, height } => {
                if let Some(frame) = render_image(width, height, payload) {
                    replace_image(&mut self.frame, Some(frame), window, cx);
                }
            }
            FromEngine::UrlChanged { url } => self.url = url,
            FromEngine::TitleChanged { title } => self.title = title,
            FromEngine::LoadStatus { status } => {
                self.loading = matches!(status, LoadStatus::Started | LoadStatus::HeadParsed);
            }
            FromEngine::HistoryChanged {
                can_go_back,
                can_go_forward,
            } => {
                self.can_go_back = can_go_back;
                self.can_go_forward = can_go_forward;
            }
            FromEngine::Favicon { width, height } => {
                let icon = render_image(width, height, payload);
                replace_image(&mut self.favicon, icon, window, cx);
            }
            FromEngine::OpenTab { url } => return Some(TabRequest::OpenTab(url)),
            FromEngine::PermissionRequest { id, feature } => {
                self.permission_requests.push_back((id, feature));
            }
            FromEngine::Crashed { reason } => {
                self.error = Some(format!("The page crashed: {reason}"));
            }
        }
        None
    }

    /// Puts a shared GPU surface on screen, creating the native view that
    /// displays surfaces the first time one arrives. Returns whether the
    /// tab's element tree changed.
    #[cfg(target_os = "macos")]
    pub fn show_surface(
        &mut self,
        surface: surface_share::SharedSurface,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let mut changed = false;
        if matches!(self.surface_view, SurfaceView::NotCreated) {
            let layer = crate::page_layer::PageLayer::new();
            // SAFETY: `layer.view()` is a live `NSView` that is in no view
            // hierarchy yet, and `layer` is kept alongside the handle.
            match unsafe { gpui::NativeView::new(layer.view(), window, cx) } {
                Ok(view) => {
                    view.set_background(gpui::white(), cx);
                    self.surface_view = SurfaceView::Showing { layer, view };
                }
                Err(error) => {
                    self.surface_view = SurfaceView::Unavailable;
                    self.error = Some(format!("Cannot display the page: {error}"));
                }
            }
            changed = true;
        }
        // A new surface needs no GPUI repaint: the layer shows it directly.
        if let SurfaceView::Showing { layer, .. } = &mut self.surface_view {
            layer.show(surface);
        }
        changed
    }

    /// Frees the textures the tab holds. Call before dropping a tab; nothing
    /// else releases them.
    pub fn release_images(&mut self, window: &mut Window, cx: &mut App) {
        replace_image(&mut self.frame, None, window, cx);
        replace_image(&mut self.favicon, None, window, cx);
    }
}

/// Wraps BGRA pixels for display, or `None` if there are none or their length
/// does not match the size.
fn render_image(width: u32, height: u32, pixels: Vec<u8>) -> Option<Arc<RenderImage>> {
    if pixels.is_empty() {
        return None;
    }
    let pixels = RgbaImage::from_raw(width, height, pixels)?;
    Some(Arc::new(RenderImage::new([Frame::new(pixels)])))
}

/// Swaps an image for a new one, freeing the old one's texture.
fn replace_image(
    slot: &mut Option<Arc<RenderImage>>,
    new: Option<Arc<RenderImage>>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(old) = std::mem::replace(slot, new) {
        cx.drop_image(old, Some(window));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab_at(url: &str) -> Tab {
        Tab::new(
            0,
            url.into(),
            Err(std::io::Error::other("no engine in this test")),
        )
    }

    #[test]
    fn label_prefers_the_title_then_the_url() {
        let mut tab = tab_at("https://example.org/page");
        assert_eq!(tab.label(), "https://example.org/page");
        tab.title = Some("  ".into());
        assert_eq!(tab.label(), "https://example.org/page");
        tab.title = Some("Example".into());
        assert_eq!(tab.label(), "Example");
        assert_eq!(tab_at("about:blank").label(), "New Tab");
    }

    #[test]
    fn site_is_the_host_without_scheme_path_or_credentials() {
        assert_eq!(tab_at("https://example.org/a/b?c#d").site(), "example.org");
        assert_eq!(tab_at("http://localhost:8000").site(), "localhost:8000");
        assert_eq!(
            tab_at("https://user:secret@example.org/").site(),
            "example.org"
        );
        // A path made to look like another site must not be shown as the site.
        assert_eq!(
            tab_at("https://evil.example/https://bank.example/").site(),
            "evil.example"
        );
    }
}
