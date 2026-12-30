//! The page a new tab opens on: the browser's own, in the bar's colour, so
//! that the bar and the page are one surface. It holds a way into the
//! address field, the pages that were kept, and the ones lately visited.

use design::{Glyph, Icon, radius, size, space, text};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};

use crate::{Browser, NEW_TAB_URL, Palette, visited};

/// The most kept pages shown, and the most visited ones.
const MOST_KEPT: usize = 8;
const MOST_VISITED: usize = 6;

impl Browser {
    /// Whether the tab on screen is a new one, with nothing asked for yet.
    pub(crate) fn on_new_tab(&self) -> bool {
        let tab = self.active_tab();
        tab.display_url() == NEW_TAB_URL && tab.error.is_none() && tab.failure.is_none()
    }

    /// The picture kept for the site an address is on.
    pub(crate) fn site_icon(&self, url: &str) -> Option<std::sync::Arc<gpui::RenderImage>> {
        self.icons.borrow_mut().of(crate::site_of(url))
    }

    /// A site's picture, or the mark that stands for a site without one.
    pub(crate) fn site_picture(&self, url: &str, look: Palette) -> AnyElement {
        match self.site_icon(url) {
            Some(icon) => gpui::img(icon)
                .flex_none()
                .size(size::ICON)
                .rounded(radius::MARK)
                .into_any_element(),
            None => Glyph::new(Icon::Globe, look.dim).into_any_element(),
        }
    }

    pub(crate) fn render_new_tab(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.on_new_tab() {
            return None;
        }
        let look = self.palette(cx);
        let kept: Vec<(String, String)> = self
            .prefs
            .borrow()
            .bookmarks()
            .iter()
            .take(MOST_KEPT)
            .map(|kept| (kept.url.clone(), kept.title.clone()))
            .collect();
        let kept_urls: Vec<&str> = kept.iter().map(|(url, _)| url.as_str()).collect();
        // What is already among the kept pages is not said twice.
        let visits: Vec<visited::Visit> = self
            .visited
            .borrow()
            .latest()
            .into_iter()
            .filter(|visit| visit.url != NEW_TAB_URL && !kept_urls.contains(&visit.url.as_str()))
            .take(MOST_VISITED)
            .collect();
        let nothing = kept.is_empty() && visits.is_empty();

        let heading = |label: &'static str| {
            div()
                .text_size(text::SMALL)
                .text_color(look.dim)
                .pb(space::SNUG)
                .child(label)
        };
        let way_in = div()
            .id("new-tab-search")
            .debug_selector(|| "new-tab-search".into())
            .flex()
            .items_center()
            .gap(space::BASE)
            .h(px(40.0))
            .px(space::PANEL)
            .rounded(radius::PANEL)
            .bg(look.pill)
            .border_1()
            .border_color(look.edge)
            .text_size(text::BODY)
            .text_color(look.dim)
            .hover(|style| style.border_color(look.dim))
            .cursor_text()
            .on_click(cx.listener(|this, _, window, cx| this.focus_address_bar(window, cx)))
            .child(Glyph::new(Icon::Search, look.dim))
            .child("Search or enter an address");

        let tiles = kept.into_iter().enumerate().map(|(at, (url, title))| {
            let name: SharedString = match title.is_empty() {
                true => visited::bare(&url).trim_end_matches('/').to_owned().into(),
                false => title.into(),
            };
            let picture = self.site_picture(&url, look);
            div()
                .id(("new-tab-kept", at))
                .flex()
                .items_center()
                .gap(space::BASE)
                .w(px(132.0))
                .h(size::BAR)
                .px(space::ROOMY)
                .rounded(radius::PANEL)
                .bg(look.pill)
                .text_size(text::BODY)
                .text_color(look.text)
                .hover(|style| style.bg(look.hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.navigate(this.active, url.clone(), false, window, cx);
                }))
                .child(div().flex_none().child(picture))
                .child(div().min_w_0().truncate().child(name))
        });

        let rows = visits.into_iter().enumerate().map(|(at, visit)| {
            let address: SharedString = visited::bare(&visit.url)
                .trim_end_matches('/')
                .to_owned()
                .into();
            // A page without a title of its own is its address, said once.
            let title: Option<SharedString> = Some(visit.title.clone())
                .filter(|title| !title.is_empty() && *title != address.as_ref())
                .map(Into::into);
            let picture = self.site_picture(&visit.url, look);
            let url = visit.url;
            div()
                .id(("new-tab-visited", at))
                .flex()
                .items_center()
                .gap(space::BASE)
                .h(size::CONTROL + space::TIGHT)
                .px(space::BASE)
                .rounded(radius::CONTROL)
                .text_size(text::BODY)
                .hover(|style| style.bg(look.pill))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.navigate(this.active, url.clone(), false, window, cx);
                }))
                .child(div().flex_none().child(picture))
                .map(|row| match title {
                    Some(title) => row
                        .child(
                            div()
                                .flex_none()
                                .max_w(gpui::relative(0.6))
                                .truncate()
                                .text_color(look.text)
                                .child(title),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(look.dim)
                                .child(address),
                        ),
                    None => row.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(look.text)
                            .child(address),
                    ),
                })
        });

        Some(
            div()
                .id("new-tab-page")
                .debug_selector(|| "new-tab-page".into())
                .occlude()
                .absolute()
                .size_full()
                .flex()
                .justify_center()
                .overflow_y_scroll()
                .bg(look.bar)
                .child(
                    div()
                        .mt(gpui::relative(0.16))
                        .w(px(560.0))
                        .max_w(gpui::relative(0.9))
                        .flex()
                        .flex_col()
                        .gap(space::APART)
                        .child(way_in)
                        .when(nothing, |page| {
                            page.child(
                                div()
                                    .text_size(text::BODY)
                                    .text_color(look.dim)
                                    .child("Pages you keep and pages you visit will be here."),
                            )
                        })
                        .when(!nothing, |page| {
                            page.children(tiles.len().gt(&0).then(|| {
                                div().child(heading("Kept")).child(
                                    div().flex().flex_wrap().gap(space::BASE).children(tiles),
                                )
                            }))
                            .children(rows.len().gt(&0).then(|| {
                                div()
                                    .child(heading("Lately"))
                                    .child(div().flex().flex_col().mx(-space::BASE).children(rows))
                            }))
                        }),
                ),
        )
    }
}
