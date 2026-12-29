//! One file as a tab beside a session. The editor of the session has the files, and works with
//! the one that has the cursor.

use crate::editor::EditorView;
use crate::review_bar::ReviewBar;
use crate::theme::{palette, scaled};
use crate::ui::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::v_flex;
use gpui_kit::*;
use std::path::{Path, PathBuf};

pub struct FilePage {
    files: Entity<EditorView>,
    /// It is another one after the file was renamed.
    pub path: PathBuf,
    _changed: Subscription,
}

impl FilePage {
    pub fn new(files: Entity<EditorView>, path: PathBuf, cx: &mut Context<Self>) -> Self {
        let changed = cx.observe(&files, |_, _, cx| cx.notify());
        Self {
            files,
            path,
            _changed: changed,
        }
    }
}

impl Render for FilePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.path.clone();
        self.files
            .update(cx, |files, cx| files.file_page(&path, window, cx))
    }
}

impl EditorView {
    /// Goes on with this file, if it was read already.
    pub fn enter_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.make_active(path, cx) {
            self.focus_file(window, cx);
        }
    }

    fn make_active(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.open.iter().position(|f| f.path == path) else {
            return false;
        };
        if std::mem::replace(&mut self.active, index) != index {
            self.reveal(cx);
            cx.notify();
        }
        true
    }

    /// Whether the file can be closed without a question.
    pub fn is_saved(&self, path: &Path) -> bool {
        !self.open.iter().any(|f| f.path == path && f.dirty)
    }

    /// Closes the file of a tab, or asks what to do with its changes. Returns `false` if it was
    /// not read, so that there is only the tab.
    pub fn close_tab(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.opens.remove(path);
        self.failed.remove(path);
        let there = self.open.iter().any(|f| f.path == path);
        self.close(path, window, cx);
        there
    }

    fn file_page(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(index) = self.open.iter().position(|f| f.path == path) else {
            return self.missing(path, cx);
        };
        // What the keys and buttons do is about the file that has the keyboard.
        if self.open[index].focus.contains_focused(window, cx) {
            self.make_active(path, cx);
        }
        let front = self.active == index;
        if front {
            self.sync_debug(window, cx);
        }
        let before = std::mem::replace(&mut self.active, index);
        let page = self.drawn(index, front, window, cx);
        self.active = before;
        page
    }

    fn drawn(
        &self,
        index: usize,
        front: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (p, file) = (palette(cx), &self.open[index]);
        let view = cx.weak_entity();
        let step = move |back, window: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.step_change(back, window, cx));
        };
        let review = self.review.as_ref().and_then(|(review, _)| {
            ReviewBar::bar(review, Some((&*file.path, file.dirty)), step, cx)
        });
        let bar = div()
            .flex()
            .items_center()
            .flex_none()
            .w_full()
            .h(px(28.))
            .pl_3()
            .border_b_1()
            .border_color(p.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(scaled(12.))
                    .text_color(p.soft)
                    .child(self.crumbs(&file.path)),
            )
            .child(self.tools(cx));
        let path = file.path.clone();
        self.keys(v_flex(), cx)
            .size_full()
            .track_focus(&file.focus)
            // Before anything in it gets the click.
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                this.make_active(&path, cx);
            }))
            .child(bar)
            .child(self.body(file, front, window, cx))
            .children(review)
            .into_any_element()
    }

    /// It is still being read, or cannot be.
    fn missing(&self, path: &Path, cx: &mut Context<Self>) -> AnyElement {
        let Some(why) = self.failed.get(path) else {
            return div().size_full().into_any_element();
        };
        let path = path.to_owned();
        blank(IconName::FileX, "The file is not shown", visible(why), cx)
            .child(
                Button::new("read-again")
                    .outline()
                    .label("Try again")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.read(path.clone(), None, true, window, cx);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}
