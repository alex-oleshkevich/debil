//! A Markdown file shown as a page, and looking for text in it.

use crate::editor::{EditorView, OpenFile};
use crate::find::{FindBar, FindEvent};
use crate::picture::with_menus;
use crate::ui::*;
use debil_core::tools;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::text::{RangeHighlight, TextView, TextViewState};
use gpui_kit::*;
use std::path::Path;

/// What is looked for in a page.
pub(crate) struct Finder {
    bar: Entity<FindBar>,
    page: Entity<TextViewState>,
    _events: Subscription,
}

pub(crate) fn is_diagram(path: &Path) -> bool {
    let ending = path.extension().and_then(|e| e.to_str());
    matches!(ending, Some("mmd" | "mermaid" | "svg"))
}

impl EditorView {
    /// Whether the open file is shown as a page.
    pub(crate) fn page(&self) -> Option<&OpenFile> {
        let file = self.open.get(self.active)?;
        (file.preview && self.shows_file() && !is_diagram(&file.path)).then_some(file)
    }

    pub(crate) fn find_in_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page().map(|file| file.page.clone()) else {
            return cx.propagate();
        };
        if let Some(finder) = self.finder_of(&page) {
            return finder.bar.update(cx, |bar, cx| bar.focus(window, cx));
        }
        self.end_find(cx);
        let bar = cx.new(|cx| FindBar::new(window, cx));
        bar.update(cx, |bar, cx| bar.focus(window, cx));
        let events =
            cx.subscribe_in(
                &bar,
                window,
                |this, _, event: &FindEvent, window, cx| match event {
                    FindEvent::Typed => this.mark_page(true, cx),
                    FindEvent::Moved => this.mark_page(false, cx),
                    FindEvent::Closed => {
                        this.end_find(cx);
                        this.focus_file(window, cx);
                    }
                },
            );
        self.finder = Some(Finder {
            bar,
            page,
            _events: events,
        });
        cx.notify();
    }

    fn finder_of(&self, page: &Entity<TextViewState>) -> Option<&Finder> {
        self.finder.as_ref().filter(|finder| finder.page == *page)
    }

    pub(crate) fn find_bar(&self, file: &OpenFile) -> Option<Entity<FindBar>> {
        self.finder_of(&file.page).map(|finder| finder.bar.clone())
    }

    fn end_find(&mut self, cx: &mut Context<Self>) {
        if let Some(finder) = self.finder.take() {
            finder
                .page
                .update(cx, |page, cx| page.clear_range_highlights(cx));
            cx.notify();
        }
    }

    fn mark_page(&self, first: bool, cx: &mut Context<Self>) {
        let Some(Finder { bar, page, .. }) = &self.finder else {
            return;
        };
        let what = bar.read(cx).text(cx);
        let rendered = page.read(cx).rendered_text();
        let found = tools::find_text(rendered.as_str(), &what);
        bar.update(cx, |bar, cx| bar.found(found.len(), first, cx));
        let at = bar.read(cx).at();
        let (mark, here) = (
            cx.theme().warning.opacity(0.25),
            cx.theme().warning.opacity(0.6),
        );
        page.update(cx, |page, cx| {
            let marks = found.iter().enumerate().map(|(index, range)| {
                RangeHighlight::new(range.clone(), if index == at { here } else { mark })
            });
            if let Err(error) = page.set_range_highlights(marks, cx) {
                log::warn!("Places in a page cannot be marked: {error}");
            }
            if let Some(range) = found.get(at) {
                let _ = page.reveal_range(range.clone(), cx);
            }
        });
        cx.notify();
    }

    pub(crate) fn page_view(&self, file: &OpenFile, cx: &mut Context<Self>) -> AnyElement {
        let dir = file.path.parent().unwrap_or(Path::new("/")).to_owned();
        let (view, pictures) = (cx.weak_entity(), dir.clone());
        let scroll = self.page_scroll.clone();
        with_menus(dressed(TextView::new(&file.page)), dir.clone())
            .image_source(move |url| match local_picture(url, &pictures) {
                Some(path) => ImageSource::from(path),
                None => ImageSource::from("icons/image-off.svg"),
            })
            .on_link_click(move |url, click, window, cx| {
                if click.is_right_click() {
                    return;
                }
                if is_web_link(url) {
                    return cx.open_url(url);
                }
                let place = url.split('#').next().unwrap_or_default();
                if !place.is_empty() {
                    let path = dir.join(place.replace("%20", " "));
                    let _ = view.update(cx, |this, cx| this.open_file(path, None, window, cx));
                }
            })
            .on_reveal(move |line, _, _| {
                let (seen, offset) = (scroll.bounds(), scroll.offset());
                if line.top() < seen.top() || line.bottom() > seen.bottom() {
                    let y = offset.y + seen.center().y - line.center().y;
                    scroll.set_offset(point(offset.x, y.min(px(0.))));
                }
            })
            .into_any_element()
    }
}
