//! One tab: a page, the engine process that renders it, and what that engine
//! has reported about it.

use std::collections::VecDeque;
use std::sync::Arc;

use engine_ipc::{FromEngine, LoadStatus, Permission, ToEngine};
use gpui::{App, Bounds, Entity, Pixels, RenderImage, Window};
use image::{Frame, RgbaImage};
use platform_render::AppView;
use platform_render::network::{Asked, Initiator, NetworkLog};

use crate::engine::Engine;
use crate::history::History;

pub type TabId = u64;

/// Something a tab's engine asked for that the tab cannot do itself.
pub enum TabRequest {
    /// Open a URL in a new tab.
    OpenTab(String),
    /// The engine's page went to a URL that it says is an app.
    OpenApp(String),
    /// The user asked for the menu of what is under the pointer.
    Menu(PageMenu),
    /// News of a file being saved.
    Download(Download),
    /// The page asks the user to choose files.
    ChooseFiles { id: u64, multiple: bool },
    /// The page went into full screen, or came out.
    Fullscreen(bool),
}

/// What the user pressed on when they asked for a page's menu.
#[derive(Debug, Clone, PartialEq)]
pub struct PageMenu {
    /// Where in the page, in points from its top left corner.
    pub x: f32,
    pub y: f32,
    pub link: Option<String>,
    pub image: Option<String>,
    pub selection: String,
    pub editable: bool,
}

/// A file being saved, or one that has been.
#[derive(Debug, Clone, PartialEq)]
pub struct Download {
    pub id: u32,
    pub path: String,
    pub received: u64,
    pub total: Option<u64>,
    pub state: engine_ipc::DownloadState,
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
    /// The colour at the top of the engine's page, taken from what it paints.
    page_colour: Option<(u8, u8, u8)>,
    /// The colour the page names for the browser's interface, which is
    /// taken before the one seen at its top edge.
    named_colour: Option<(u8, u8, u8)>,
    /// When the page's colour was last looked at.
    #[cfg(target_os = "macos")]
    colour_seen: Option<std::time::Instant>,
    /// The size last sent to the engine, in device pixels, with the scale factor.
    sent_size: Option<(u32, u32, f32)>,
    /// Whether the engine was last told the page is on screen.
    visible: bool,
    /// Whether this is the tab on screen.
    shown: bool,
    /// Whether the engine has said it is ready for commands.
    engine_ready: bool,
    /// A page for the engine to load once it is ready.
    queued_url: Option<String>,
    /// The pages, apps and documents the tab has been to.
    history: History,
    /// The requests made for what the tab shows, for the developer tools.
    pub network: NetworkLog,
    /// Whether the engine's next page is one the browser sent it to, whose
    /// requests so far are already in `network`.
    page_expected: bool,
    /// An app shown in place of the engine's page, and the URL it came from.
    app: Option<(String, Entity<AppView>)>,
    /// How many times its usual size the tab's content is shown.
    pub zoom: f32,
    /// Kept at the start of the strip, as its picture alone.
    pub pinned: bool,
    /// Whether the page says it is making a sound.
    sounding: bool,
    /// Whether the tab has been silenced.
    muted: bool,
    /// The app this tab showed before the one it shows now, kept on screen
    /// until the new one has drawn, so that going from one page of a site
    /// to the next does not pass through an empty page.
    held: Option<Entity<AppView>>,
    /// The address last written down as visited, so that it is written once.
    pub recorded: Option<String>,
    /// The site whose kept size the tab last took.
    pub zoom_site: String,
    /// A URL being looked up, before it is known which engine it is for.
    pending_url: Option<String>,
    /// Counts navigations, to tell the answer to an old lookup from the current one.
    navigation: u64,
    /// The engine's page: its URL, or the one it was asked to load before it reports one.
    url: String,
    title: Option<String>,
    favicon: Option<Arc<RenderImage>>,
    loading: bool,
    /// Shown in place of the page when it cannot be displayed.
    pub error: Option<String>,
    /// Permission requests the user has not answered, oldest first.
    pub permission_requests: VecDeque<(u64, Permission)>,
    /// The shape the engine's page wants the pointer to have.
    pub cursor: engine_ipc::Cursor,
    /// What the engine's page says the pointer is over: a link's address.
    pub status: String,
    /// How many matches a search of the engine's page has, and which is
    /// the current one.
    pub found: (u32, u32),
    /// Whether the engine's page has asked to fill the screen.
    pub fullscreen: bool,
    /// The page the engine could not load, and its name for why.
    pub failure: Option<(String, String)>,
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

/// How often the colour at the top of an engine's page is read from a
/// surface, which is slow.
#[cfg(target_os = "macos")]
const COLOUR_EVERY: std::time::Duration = std::time::Duration::from_millis(250);

/// The colour of a page's top row, from the pixels at its two ends (blue,
/// green, red, alpha). The ends are where a page's own background shows;
/// when they differ, something else is passing under them and the answer is
/// to keep what was there.
fn edge_colour(left: Option<[u8; 4]>, right: Option<[u8; 4]>) -> Option<(u8, u8, u8)> {
    let (left, right) = (left?, right?);
    let near = left
        .iter()
        .zip(&right)
        .take(3)
        .all(|(a, b)| a.abs_diff(*b) <= 12);
    let mean = |at: usize| ((u16::from(left[at]) + u16::from(right[at])) / 2) as u8;
    near.then(|| (mean(2), mean(1), mean(0)))
}

impl Tab {
    /// The colour at the top of the engine's page, once it has painted.
    pub fn page_colour(&self) -> Option<(u8, u8, u8)> {
        self.named_colour.or(self.page_colour)
    }

    /// `engine` is the engine process, or why it could not be started.
    pub fn new(id: TabId, engine: std::io::Result<Engine>) -> Self {
        let (engine, error) = match engine {
            Ok(engine) => (Some(engine), None),
            Err(error) => (
                None,
                Some(format!("Could not start the web engine: {error}")),
            ),
        };
        Self {
            id,
            engine,
            frame: None,
            #[cfg(target_os = "macos")]
            surface_view: SurfaceView::NotCreated,
            page_colour: None,
            named_colour: None,
            #[cfg(target_os = "macos")]
            colour_seen: None,
            sent_size: None,
            visible: false,
            shown: false,
            engine_ready: false,
            queued_url: None,
            history: History::default(),
            network: NetworkLog::default(),
            page_expected: false,
            app: None,
            zoom: 1.0,
            pinned: false,
            sounding: false,
            muted: false,
            pending_url: None,
            navigation: 0,
            url: String::new(),
            title: None,
            favicon: None,
            loading: false,
            held: None,
            recorded: None,
            zoom_site: String::new(),
            error,
            permission_requests: VecDeque::new(),
            cursor: engine_ipc::Cursor::Default,
            status: String::new(),
            found: (0, 0),
            fullscreen: false,
            failure: None,
        }
    }

    pub fn send(&mut self, command: ToEngine) {
        if let Some(engine) = &mut self.engine {
            engine.send(command);
        }
    }

    /// The URL of what the tab shows or is about to show.
    pub fn display_url(&self) -> &str {
        match (&self.pending_url, &self.app) {
            (Some(url), _) | (None, Some((url, _))) => url,
            (None, None) => &self.url,
        }
    }

    /// The page's own name for itself, if it is a page with one.
    pub fn page_title(&self) -> Option<&str> {
        match (&self.pending_url, &self.app) {
            (None, None) => self.title.as_deref().filter(|title| !title.is_empty()),
            _ => None,
        }
    }

    /// What to show for the tab in the tab strip and the window title.
    pub fn label(&self) -> &str {
        let url = self.display_url();
        let title = match (&self.pending_url, &self.app) {
            (None, None) => self.title.as_deref(),
            // Apps cannot name themselves yet; their file name stands in.
            (None, Some(_)) => {
                let path = url.split(['?', '#']).next().unwrap_or(url);
                path.rsplit('/').next()
            }
            (Some(_), _) => None,
        };
        match title {
            Some(title) if !title.trim().is_empty() => title,
            _ if url == "about:blank" => "New Tab",
            _ => url,
        }
    }

    /// The app shown in place of the engine's page, if the tab is showing one.
    pub fn app(&self) -> Option<&Entity<AppView>> {
        self.app.as_ref().map(|(_, view)| view)
    }

    /// The app to put on screen: the tab's own, or the one before it while
    /// the tab's own has not drawn yet.
    pub fn app_on_screen(&self, cx: &gpui::App) -> Option<&Entity<AppView>> {
        let app = self.app()?;
        match &self.held {
            Some(held) if !app.read(cx).has_drawn() => Some(held),
            _ => Some(app),
        }
    }

    /// Whether the app before this one is still being kept for the screen.
    pub fn is_holding(&self) -> bool {
        self.held.is_some()
    }

    /// Lets go of the app before this one. It stops running.
    pub fn release_held(&mut self) {
        self.held = None;
    }

    pub fn favicon(&self) -> Option<&Arc<RenderImage>> {
        self.favicon.as_ref().filter(|_| self.app.is_none())
    }

    /// What the tab says about sound: that it has been silenced, or that
    /// its page is making one. A page drawn by an app makes none.
    pub fn sound(&self) -> Option<design::Sound> {
        match (self.muted, self.sounding && self.app.is_none()) {
            (true, _) => Some(design::Sound::Muted),
            (false, true) => Some(design::Sound::Playing),
            (false, false) => None,
        }
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    /// Silences the tab, or lets it be heard again. It stays so as the tab
    /// goes from page to page.
    pub fn set_muted(&mut self, muted: bool) {
        if muted != self.muted {
            self.muted = muted;
            self.send(ToEngine::SetMuted { muted });
        }
    }

    pub fn is_loading(&self) -> bool {
        self.pending_url.is_some() || (self.app.is_none() && self.loading)
    }

    pub fn can_go_back(&self) -> bool {
        self.history.can_go_back()
    }

    pub fn can_go_forward(&self) -> bool {
        self.history.can_go_forward()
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

    /// Starts going to `url`. What it shows stays until it is known whether
    /// the URL is a page or an app; pass the returned number to
    /// [`Self::is_current_navigation`] to check that answer is still wanted.
    pub fn begin_navigation(&mut self, url: String) -> u64 {
        self.network.navigated();
        self.page_expected = false;
        self.navigation += 1;
        self.pending_url = Some(url);
        self.navigation
    }

    pub fn is_current_navigation(&self, navigation: u64) -> bool {
        self.pending_url.is_some() && self.navigation == navigation
    }

    /// Whether the tab is on its way somewhere and does not yet know what
    /// is there.
    pub fn is_navigating(&self) -> bool {
        self.pending_url.is_some()
    }

    pub fn cancel_navigation(&mut self) {
        self.pending_url = None;
    }

    /// Has the engine load `url` as a page and shows it.
    pub fn load_page(&mut self, url: String) {
        self.cancel_navigation();
        self.app = None;
        self.held = None;
        self.error = None;
        self.failure = None;
        self.url = url.clone();
        self.title = None;
        self.history.page_requested(url.clone());
        self.page_expected = true;
        if self.engine_ready {
            self.send(ToEngine::Navigate { url });
        } else {
            self.queued_url = Some(url);
        }
        self.sync_engine_visibility();
    }

    /// Shows an app, loaded from `url`, in place of the engine's page. With
    /// `engine_is_there`, the engine itself followed a link to `url` and is
    /// showing an empty document for it.
    pub fn show_app(
        &mut self,
        url: String,
        view: Entity<AppView>,
        engine_is_there: bool,
        cx: &gpui::App,
    ) {
        self.cancel_navigation();
        self.history.app_shown(url.clone(), engine_is_there);
        // Only a page of the same site is held: another site's page must
        // not stand under this one's address.
        self.held = match self.app.take() {
            Some((was, shown)) if crate::broker::origin(&was) == crate::broker::origin(&url) => {
                // What was itself still waiting to draw has nothing to show.
                match shown.read(cx).has_drawn() {
                    true => Some(shown),
                    false => self.held.take(),
                }
            }
            _ => None,
        };
        self.app = Some((url, view));
        self.sync_engine_visibility();
    }

    /// Goes one stop back or forward in the tab's history. A page of the
    /// engine's is shown at once; for an app or document, returns its URL
    /// to be navigated to again.
    pub fn travel(&mut self, forward: bool) -> Option<String> {
        self.cancel_navigation();
        let step = self.history.step(forward)?;
        if step.engine_delta != 0 {
            self.send(ToEngine::Traverse {
                delta: step.engine_delta,
            });
        }
        if step.app.is_none() {
            self.app = None;
            self.held = None;
            self.sync_engine_visibility();
        }
        step.app
    }

    /// Gives up on what is loading: a lookup is dropped, and the engine
    /// keeps what it has of a page.
    pub fn stop(&mut self) {
        if self.pending_url.is_some() {
            self.cancel_navigation();
        } else if self.app.is_none() && self.loading {
            self.loading = false;
            self.send(ToEngine::Stop);
        }
    }

    /// Reloads a page. For an app, returns its URL to be navigated to again.
    pub fn reload(&mut self) -> Option<String> {
        self.cancel_navigation();
        // A page that failed is asked for again from the start.
        if let Some((url, _)) = self.failure.take() {
            return Some(url);
        }
        match &self.app {
            Some((url, _)) => Some(url.clone()),
            None => {
                self.send(ToEngine::Reload);
                None
            }
        }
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
        self.shown = visible;
        self.sync_engine_visibility();
    }

    /// The engine's page is on screen when the tab is and no app covers it.
    fn sync_engine_visibility(&mut self) {
        let visible = self.shown && self.app.is_none();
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
                self.shown = visible;
                self.visible = visible && self.app.is_none();
                self.send(ToEngine::SetVisible {
                    visible: self.visible,
                });
                self.engine_ready = true;
                if let Some(url) = self.queued_url.take() {
                    self.send(ToEngine::Navigate { url });
                }
            }
            FromEngine::Frame { width, height } => {
                let (across, down) = (width as usize, height as usize);
                self.look_at_colour(across, down, |x| pixel_at(&payload, across, x, 2));
                if let Some(frame) = render_image(width, height, payload) {
                    replace_image(&mut self.frame, Some(frame), window, cx);
                }
            }
            FromEngine::UrlChanged { url } => {
                // Another page names its own colour, or none.
                if self.url != url {
                    self.named_colour = None;
                }
                // Somewhere else: what failed before is behind it.
                if self
                    .failure
                    .as_ref()
                    .is_some_and(|(failed, _)| *failed != url)
                {
                    self.failure = None;
                }
                self.url = url;
                self.status.clear();
            }
            FromEngine::LoadFailed { url, reason } => {
                self.loading = false;
                self.failure = Some((url, reason));
            }
            FromEngine::Cursor { kind } => self.cursor = kind,
            FromEngine::Status { text } => self.status = text,
            FromEngine::Found { matches, current } => self.found = (matches, current),
            FromEngine::ContextMenu {
                x,
                y,
                link,
                image,
                selection,
                editable,
            } => {
                return Some(TabRequest::Menu(PageMenu {
                    x,
                    y,
                    link,
                    image,
                    selection,
                    editable,
                }));
            }
            FromEngine::Download {
                id,
                path,
                received,
                total,
                state,
            } => {
                return Some(TabRequest::Download(Download {
                    id,
                    path,
                    received,
                    total,
                    state,
                }));
            }
            FromEngine::ChooseFiles { id, multiple } => {
                return Some(TabRequest::ChooseFiles { id, multiple });
            }
            FromEngine::Fullscreen { on } => {
                self.fullscreen = on;
                return Some(TabRequest::Fullscreen(on));
            }
            FromEngine::TitleChanged { title } => self.title = title,
            FromEngine::PageColour { colour } => self.named_colour = colour,
            FromEngine::Sound { playing } => self.sounding = playing,
            FromEngine::LoadStatus { status } => {
                self.loading = matches!(status, LoadStatus::Started | LoadStatus::HeadParsed);
            }
            FromEngine::HistoryChanged {
                position,
                length,
                url,
            } => {
                let moved = self
                    .history
                    .engine_moved(position as usize, length as usize, url);
                // A page that navigates or goes back by itself is shown,
                // whatever covered the engine before.
                if moved && self.history.on_page() {
                    self.app = None;
                    self.held = None;
                    self.sync_engine_visibility();
                }
            }
            FromEngine::Favicon { width, height } => {
                let icon = render_image(width, height, payload);
                replace_image(&mut self.favicon, icon, window, cx);
            }
            FromEngine::Request {
                method,
                url,
                headers,
                purpose,
                navigation,
            } => {
                // A page that goes somewhere by itself starts the log
                // afresh, as going there from the address bar does.
                if navigation && !std::mem::take(&mut self.page_expected) {
                    self.network.navigated();
                }
                let asked = Asked {
                    initiator: Initiator::Page,
                    method: &method,
                    url: &url,
                    headers,
                    body: &[],
                };
                self.network.observed(asked, purpose);
            }
            FromEngine::OpenTab { url } => return Some(TabRequest::OpenTab(url)),
            FromEngine::AppDocument { url } => {
                // Going back or forward to an app the engine holds an entry
                // for moves the engine there too; the app is already on its way.
                let expected = self.pending_url.as_ref() == Some(&url)
                    || self.app.as_ref().is_some_and(|(shown, _)| *shown == url);
                if !expected {
                    return Some(TabRequest::OpenApp(url));
                }
            }
            FromEngine::PermissionRequest { id, feature } => {
                self.permission_requests.push_back((id, feature));
            }
            FromEngine::Crashed { reason } => {
                self.error = Some(format!("The page crashed: {reason}"));
            }
        }
        None
    }

    /// Takes the colour at the top of the page, which the browser's bar is
    /// drawn in, from a frame of the page. `pixel` reads a pixel of the
    /// page's top edge. Returns whether the colour changed.
    fn look_at_colour(
        &mut self,
        width: usize,
        height: usize,
        pixel: impl Fn(usize) -> Option<[u8; 4]>,
    ) -> bool {
        if width <= 16 || height <= 8 {
            return false;
        }
        let colour = edge_colour(pixel(4), pixel(width - 5));
        if colour.is_none() || colour == self.page_colour {
            return false;
        }
        self.page_colour = colour;
        true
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
        let now = std::time::Instant::now();
        let due = self
            .colour_seen
            .is_none_or(|seen| now.duration_since(seen) >= COLOUR_EVERY);
        if due {
            self.colour_seen = Some(now);
            // The top row of the page is the last row of the surface.
            let (width, height) = (surface.width(), surface.height());
            let row = height.saturating_sub(3);
            changed |= self.look_at_colour(width, height, |x| surface.read_pixel(x, row));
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

/// A pixel of a frame of four-byte pixels, or `None` if it has none there.
fn pixel_at(pixels: &[u8], width: usize, x: usize, y: usize) -> Option<[u8; 4]> {
    let start = (y * width + x) * 4;
    pixels.get(start..start + 4)?.try_into().ok()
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
        let mut tab = Tab::new(0, Err(std::io::Error::other("no engine in this test")));
        tab.load_page(url.into());
        tab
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

    #[test]
    fn a_pages_colour_is_what_both_ends_of_its_top_row_agree_on() {
        use super::edge_colour;
        // Pixels are blue, green, red, alpha.
        let pink = [200, 190, 240, 255];
        assert_eq!(edge_colour(Some(pink), Some(pink)), Some((240, 190, 200)));
        assert_eq!(
            edge_colour(Some(pink), Some([204, 186, 236, 255])),
            Some((238, 188, 202))
        );
        // Something else is under one end: no answer.
        assert_eq!(edge_colour(Some(pink), Some([0, 0, 0, 255])), None);
        assert_eq!(edge_colour(None, Some(pink)), None);
    }

    #[test]
    fn a_pages_colour_is_taken_from_a_frame_of_pixels() {
        let (width, height) = (20, 10);
        let pink = [200, 190, 240, 255];
        let frame = pink.repeat(width * height);
        let mut tab = tab_at("https://example.org/");
        let look = |tab: &mut Tab, frame: &[u8]| {
            tab.look_at_colour(width, height, |x| pixel_at(frame, width, x, 2))
        };
        // A frame that is shorter than it says has no colour.
        assert!(!look(&mut tab, &[]));
        assert_eq!(tab.page_colour(), None);
        assert!(look(&mut tab, &frame));
        assert_eq!(tab.page_colour(), Some((240, 190, 200)));
        // The next frame counts however soon it comes, as it may be the last.
        let green = [0, 255, 0, 255].repeat(width * height);
        assert!(look(&mut tab, &green));
        assert_eq!(tab.page_colour(), Some((0, 255, 0)));
    }
}
