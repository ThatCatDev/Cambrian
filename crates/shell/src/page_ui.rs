//! What the browser shows around a web page at the page's asking: the menu
//! of what was pressed on, where a link goes, the files being saved, and
//! the pointer's shape.

use design::{
    Chip, EDGE, Fit, Glyph, Icon, IconButton, MenuRow, Meter, Tone, radius, size, space, text,
};

use super::*;
use engine_ipc::{Cursor, DownloadState, Edit};
use tab::{Download, PageMenu};

/// The most downloads the bar lists; older ones drop off it.
const MAX_DOWNLOADS: usize = 4;

pub fn cursor_style(cursor: Cursor) -> gpui::CursorStyle {
    use gpui::CursorStyle as Style;
    match cursor {
        Cursor::Default => Style::Arrow,
        Cursor::Pointer => Style::PointingHand,
        Cursor::Text => Style::IBeam,
        Cursor::Crosshair => Style::Crosshair,
        Cursor::Grab => Style::OpenHand,
        Cursor::Grabbing => Style::ClosedHand,
        Cursor::NotAllowed => Style::OperationNotAllowed,
        Cursor::ResizeColumn => Style::ResizeColumn,
        Cursor::ResizeRow => Style::ResizeRow,
        Cursor::ResizeLeftRight => Style::ResizeLeftRight,
        Cursor::ResizeUpDown => Style::ResizeUpDown,
    }
}

/// A part that can be reached with the keyboard takes the keyboard when it
/// is pressed with the pointer. One that goes away once pressed would take
/// the keyboard away with it, so a press on these leaves it where it was.
pub(crate) fn keys_stay(part: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    part.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// What a row of a page's menu does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MenuAct {
    OpenLink,
    CopyLink,
    OpenImage,
    CopyImage,
    Edit(Edit),
    Search,
    Back,
    Forward,
    Reload,
    Inspect,
    /// Chromium's own tools, on what was pressed.
    InspectElement,
}

/// The rows of the menu for what was pressed on: what each does, what it
/// is called and whether it can be used. `None` is a rule between groups.
pub fn menu_rows(menu: &PageMenu, can_go: (bool, bool)) -> Vec<Option<(MenuAct, String, bool)>> {
    let mut groups: Vec<Vec<(MenuAct, String, bool)>> = Vec::new();
    let row = |act, name: &str| (act, name.to_owned(), true);
    if menu.link.is_some() {
        groups.push(vec![
            row(MenuAct::OpenLink, "Open link in new tab"),
            row(MenuAct::CopyLink, "Copy link address"),
        ]);
    }
    if menu.image.is_some() {
        groups.push(vec![
            row(MenuAct::OpenImage, "Open image in new tab"),
            row(MenuAct::CopyImage, "Copy image address"),
        ]);
    }
    let selected = !menu.selection.trim().is_empty();
    if menu.editable {
        groups.push(vec![
            (MenuAct::Edit(Edit::Cut), "Cut".into(), selected),
            (MenuAct::Edit(Edit::Copy), "Copy".into(), selected),
            row(MenuAct::Edit(Edit::Paste), "Paste"),
            row(MenuAct::Edit(Edit::SelectAll), "Select all"),
        ]);
    } else if selected {
        // Long selections are named by how they start.
        let words: String = menu.selection.trim().chars().take(24).collect();
        let more = if menu.selection.trim().chars().count() > 24 {
            "…"
        } else {
            ""
        };
        groups.push(vec![
            row(MenuAct::Edit(Edit::Copy), "Copy"),
            row(MenuAct::Search, &format!("Search for “{words}{more}”")),
        ]);
    }
    if menu.link.is_none() && menu.image.is_none() && !menu.editable && !selected {
        groups.push(vec![
            (MenuAct::Back, "Back".into(), can_go.0),
            (MenuAct::Forward, "Forward".into(), can_go.1),
            row(MenuAct::Reload, "Reload"),
        ]);
    }
    groups.push(vec![
        row(MenuAct::Inspect, "Developer tools"),
        row(MenuAct::InspectElement, "Inspect with Chromium's tools"),
    ]);
    let mut rows = Vec::new();
    for group in groups {
        if !rows.is_empty() {
            rows.push(None);
        }
        rows.extend(group.into_iter().map(Some));
    }
    rows
}

/// How much of a file has arrived, in words.
pub fn progress(download: &Download) -> String {
    let size = |bytes: u64| match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.0} kB", bytes as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.2} GB", bytes as f64 / 1e9),
    };
    match (download.state, download.total) {
        (DownloadState::Complete, _) => size(download.received),
        (DownloadState::Failed, _) => "Failed".to_owned(),
        (DownloadState::Arriving, Some(total)) => {
            format!("{} of {}", size(download.received), size(total))
        }
        (DownloadState::Arriving, None) => size(download.received),
    }
}

impl Browser {
    /// The address of the link the pointer is over in the active tab.
    pub(crate) fn hovered_link(&self, cx: &App) -> Option<String> {
        let tab = self.active_tab();
        // An app or document says what it wrote, which may be only the
        // last part of an address.
        if let Some(app) = tab.app() {
            let written = app.read(cx).hovered_link()?;
            return broker::resolve_link(tab.display_url(), written);
        }
        let status = tab.status.as_str();
        let is_link = ["http://", "https://", "file://"]
            .iter()
            .any(|scheme| status.starts_with(scheme));
        is_link.then(|| status.to_owned())
    }

    /// Opens a tab after the active one and leaves the active one showing.
    pub(crate) fn open_tab_behind(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (showing, count) = (self.active, self.tabs.len());
        self.open_tab(url, window, cx);
        if self.tabs.len() > count {
            self.activate_tab(showing, window, cx);
        }
    }

    /// A file being saved has news: it is listed, or its line brought up to date.
    pub(crate) fn note_download(&mut self, download: Download) {
        match self
            .downloads
            .iter_mut()
            .find(|known| known.id == download.id)
        {
            Some(known) => *known = download,
            None => {
                self.downloads.push(download);
                self.downloads_shown = true;
            }
        }
    }

    /// Asks the user which files to give the page that asked, and tells
    /// the page's engine. Choosing none is an answer too.
    pub(crate) fn choose_files(
        &mut self,
        tab: tab::TabId,
        id: u64,
        multiple: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let paths: Vec<String> = match chosen.await {
                Ok(Ok(Some(paths))) => paths
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect(),
                _ => Vec::new(),
            };
            let _ = this.update(cx, |this, _| {
                if let Some(index) = this.tab_index(tab) {
                    this.tabs[index].send(ToEngine::FilesChosen { id, paths });
                }
            });
        })
        .detach();
    }

    pub(crate) fn do_menu(&mut self, act: MenuAct, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.page_menu.take() else {
            return;
        };
        let copy = |text: String, cx: &mut Context<Self>| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        };
        match act {
            MenuAct::OpenLink => {
                if let Some(link) = menu.link {
                    self.open_tab_behind(link, window, cx);
                }
            }
            MenuAct::CopyLink => {
                if let Some(link) = menu.link {
                    copy(link, cx);
                }
            }
            MenuAct::OpenImage => {
                if let Some(image) = menu.image {
                    self.open_tab_behind(image, window, cx);
                }
            }
            MenuAct::CopyImage => {
                if let Some(image) = menu.image {
                    copy(image, cx);
                }
            }
            MenuAct::Edit(action) => match self.active_tab().app().cloned() {
                // In an app or document the browser does the editing itself.
                Some(app) => {
                    let action = match action {
                        Edit::Cut => Some(platform_render::Edit::Cut),
                        Edit::Copy => Some(platform_render::Edit::Copy),
                        Edit::Paste => Some(platform_render::Edit::Paste),
                        Edit::SelectAll => Some(platform_render::Edit::SelectAll),
                        Edit::Undo | Edit::Redo => None,
                    };
                    if let Some(action) = action {
                        app.update(cx, |app, cx| app.edit(action, cx));
                    }
                }
                None => self.send(ToEngine::Edit { action }),
            },
            MenuAct::Search => {
                let url = search_for(&menu.selection, self.prefs.borrow().search_url());
                self.open_tab(url, window, cx);
            }
            MenuAct::Back => self.travel(Travel::Back, window, cx),
            MenuAct::Forward => self.travel(Travel::Forward, window, cx),
            MenuAct::Reload => self.travel(Travel::Reload, window, cx),
            MenuAct::Inspect => {
                if !self.devtools_open {
                    self.toggle_devtools(cx);
                }
            }
            MenuAct::InspectElement => self.send(engine_ipc::ToEngine::ShowDevTools {
                at: Some((menu.x, menu.y)),
            }),
        }
        cx.notify();
    }

    /// The menu of what was pressed on, where it was pressed.
    pub(crate) fn render_page_menu(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let menu = self.page_menu.as_ref()?;
        let look = self.palette(cx);
        let tab = self.active_tab();
        let rows = menu_rows(menu, (tab.can_go_back(), tab.can_go_forward()));
        // Kept inside the page: a menu asked for near an edge opens away from it.
        let width = 232.0;
        let (row_height, rule_height) = (
            f32::from(size::CONTROL),
            f32::from(size::RULE + space::TIGHT * 2.0),
        );
        let around = f32::from((space::TIGHT + EDGE) * 2.0);
        let height: f32 = rows
            .iter()
            .map(|row| match row {
                Some(_) => row_height,
                None => rule_height,
            })
            .sum::<f32>()
            + around;
        let room = self.page_bounds.size;
        let left = menu.x.min(f32::from(room.width) - width - 4.0).max(4.0);
        let top = menu.y.min(f32::from(room.height) - height - 4.0).max(4.0);
        let panel = design::panel(look)
            .id("page-menu")
            .debug_selector(|| "page-menu".into())
            .occlude()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .py(space::TIGHT)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.page_menu = None;
                cx.notify();
            }))
            .children(rows.into_iter().enumerate().map(|(at, row)| {
                match row {
                    None => design::rule(look).my(space::TIGHT).into_any_element(),
                    Some((act, name, usable)) => keys_stay(
                        MenuRow::new(("page-menu-row", at), name, look)
                            .enabled(usable)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.do_menu(act, window, cx);
                            }))
                            .element()
                            .debug_selector(move || format!("page-menu-{act:?}")),
                    )
                    .into_any_element(),
                }
            }));
        Some(gpui::deferred(panel).with_priority(2))
    }

    /// Where the link under the pointer goes, in the page's bottom corner.
    pub(crate) fn render_link_preview(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let link = self.hovered_link(cx)?;
        let look = self.palette(cx);
        Some(
            div()
                .debug_selector(|| "link-preview".into())
                .absolute()
                .left_0()
                .bottom_0()
                .max_w(gpui::relative(0.6))
                .px(space::BASE)
                .py(space::TIGHT)
                .rounded_tr(radius::CONTROL)
                .border_t(EDGE)
                .border_r(EDGE)
                .border_color(look.edge)
                .bg(look.sheet)
                .text_size(text::SMALL)
                .text_color(look.dim)
                .truncate()
                .child(link),
        )
    }

    /// The files saved lately, in a bar under the page.
    pub(crate) fn render_downloads(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.downloads_shown || self.downloads.is_empty() {
            return None;
        }
        let look = self.palette(cx);
        let from = self.downloads.len().saturating_sub(MAX_DOWNLOADS);
        let files = self.downloads[from..].iter().rev().map(|download| {
            let path = std::path::PathBuf::from(&download.path);
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| download.path.clone());
            // How it stands: a failure is said in a word and its colour, a
            // file that is all here is ticked, and one on its way has a
            // line that fills (or, with no telling how big it is, runs).
            let state = match download.state {
                DownloadState::Failed => Chip::new("Failed", look)
                    .tone(Tone::Danger)
                    .into_any_element(),
                DownloadState::Complete | DownloadState::Arriving => div()
                    .flex()
                    .items_center()
                    .gap(space::TIGHT)
                    .text_size(text::SMALL)
                    // The sizes change in place as the file arrives.
                    .font_features(text::numerals())
                    .text_color(look.dim)
                    .when(download.state == DownloadState::Complete, |state| {
                        state.child(Glyph::new(Icon::Check, look.good).small())
                    })
                    .child(progress(download))
                    .into_any_element(),
            };
            let arriving = (download.state == DownloadState::Arriving).then(|| {
                let done = download
                    .total
                    .filter(|total| *total > 0)
                    .map(|total| download.received as f32 / total as f32);
                div().pt(space::TIGHT).child(Meter::new(done, look))
            });
            div()
                .id(("download", download.id as usize))
                .debug_selector({
                    let id = download.id;
                    move || format!("download-{id}")
                })
                .flex()
                .flex_col()
                .gap(space::TIGHT)
                .min_w_0()
                .max_w(px(260.0))
                .px(space::PANEL)
                .py(space::TIGHT)
                .rounded(radius::CONTROL)
                .border(EDGE)
                .border_color(look.edge)
                .bg(look.pill)
                .hover(|style| style.bg(look.hover))
                // A press shows the file where it was saved.
                .on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&path)))
                .child(
                    div()
                        .text_size(text::BODY)
                        .truncate()
                        .text_color(look.text)
                        .child(name),
                )
                .child(state)
                .children(arriving)
        });
        Some(
            div()
                .id("downloads")
                .debug_selector(|| "downloads".into())
                .flex()
                .flex_none()
                .items_center()
                .gap(space::BASE)
                .px(space::PANEL)
                .py(space::BASE)
                .bg(look.bar)
                .border_t(EDGE)
                .border_color(look.line)
                .children(files)
                .child(div().flex_1())
                .child(keys_stay(
                    IconButton::new("downloads-close", Icon::Close, look)
                        .named("downloads-close")
                        .label("Hide downloads")
                        .fit(Fit::Field)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.downloads_shown = false;
                            cx.notify();
                        }))
                        .element(),
                )),
        )
    }
}
