//! The browser as a tab among the files of the editor.

use crate::browser_view::BrowserView;
use crate::editor::{EditorView, Side};
use crate::theme::{palette, scaled};
use crate::ui::*;
use debil_core::event::Level;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many editors there are.
static EDITORS: AtomicUsize = AtomicUsize::new(0);

pub(crate) struct Pages {
    /// The name of the pages while no session is beside the editor.
    alone: String,
    /// By session, since each has its own pages. Only the last one shown is kept; the pages
    /// themselves stay in the browser.
    views: HashMap<String, Entity<BrowserView>>,
    /// The tab is there.
    pub(crate) open: bool,
    /// It is in front of the files.
    front: bool,
}

impl Default for Pages {
    fn default() -> Self {
        let alone = match EDITORS.fetch_add(1, Ordering::Relaxed) {
            0 => "ide".to_owned(),
            n => format!("ide-{n}"),
        };
        Self {
            alone,
            views: HashMap::new(),
            open: false,
            front: false,
        }
    }
}

impl EditorView {
    fn pages_id(&self, cx: &App) -> String {
        self.session_id(cx).unwrap_or_else(|| self.pages_alone())
    }

    /// Pages stay with the computer they came from, since `localhost` means that one.
    fn pages_alone(&self) -> String {
        match self.root.as_deref().and_then(debil_core::host::of) {
            Some(host) => format!("{}@{}", self.pages.alone, host.key()),
            None => self.pages.alone.clone(),
        }
    }

    pub(crate) fn shows_pages(&self) -> bool {
        self.pages.open && self.pages.front && self.shows_file()
    }

    pub(crate) fn hide_pages(&mut self) {
        self.pages.front = false;
    }

    /// Opens the browser tab, or closes it if it is in front.
    pub fn toggle_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shows_pages() {
            return self.close_pages(window, cx);
        }
        if !self.shows_file() {
            self.side = Side::Explorer;
        }
        (self.pages.open, self.pages.front) = (true, true);
        if let Some(view) = self.pages(window, cx) {
            view.update(cx, |view, cx| view.focus(window, cx));
        }
        cx.notify();
    }

    /// The pages stay loaded, for the next time and for the agent.
    pub(crate) fn close_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.pages.open, self.pages.front) = (false, false);
        self.pages.views.clear();
        self.focus_file(window, cx);
        cx.notify();
    }

    /// The folder is another one, and with it maybe the computer that `localhost` means.
    pub(crate) fn place_pages(&self, cx: &App) {
        if let Some(root) = &self.root {
            self.model.read(cx).hub.belongs(&self.pages_alone(), root);
        }
    }

    fn pages(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<BrowserView>> {
        let id = self.pages_id(cx);
        if let Some(view) = self.pages.views.get(&id) {
            return Some(view.clone());
        }
        let (model, root, editor) = (self.model.clone(), self.root.clone()?, cx.weak_entity());
        let from = id.clone();
        let to_chat = Rc::new(move |prompt, window: &mut Window, cx: &mut App| {
            let _ = editor.update(cx, |editor, cx| match editor.pages_id(cx) == from {
                true => editor.send_to_chat(prompt, window, cx),
                false => {
                    let text = "It was not added to the message, as another session is open now.";
                    editor.say(Level::Warning, text, cx)
                }
            });
        });
        let session = id.clone();
        let view = cx.new(|cx| BrowserView::new(session, model, Some(&root), to_chat, window, cx));
        self.pages.views.clear();
        self.pages.views.insert(id, view.clone());
        Some(view)
    }

    /// What is in front of the files, if it is there.
    pub(crate) fn pages_shown(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<BrowserView>> {
        match self.shows_pages() {
            true => self.pages(window, cx),
            false => None,
        }
    }

    pub(crate) fn pages_tab(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.pages.open {
            return None;
        }
        let p = palette(cx);
        let on = self.pages.front;
        let title = (self.pages.views.get(&self.pages_id(cx)))
            .and_then(|view| view.read(cx).title())
            .unwrap_or_else(|| "Browser".into());
        let tab = h_flex()
            .id("pages-tab")
            .role(Role::Tab)
            .tab_index(0)
            .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
            .aria_label(format!("Browser: {title}"))
            .aria_selected(on)
            .flex_none()
            .max_w(px(220.))
            .h_full()
            .pl_3()
            .pr_1()
            .gap_1()
            .text_size(scaled(13.))
            .border_r_1()
            .border_color(p.line)
            .map(|this| match on {
                true => this.bg(p.page),
                false => this.text_color(p.soft),
            })
            .child(Icon::new(IconName::Globe).xsmall().flex_none())
            .child(div().min_w_0().truncate().child(visible(&title)))
            .child(
                quiet("close-pages", cx)
                    .xsmall()
                    .icon(IconName::X)
                    .tooltip("Close")
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_pages(window, cx);
                    })),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.pages.front = true;
                if let Some(view) = this.pages(window, cx) {
                    view.update(cx, |view, cx| view.focus(window, cx));
                }
                cx.notify();
            }));
        Some(tab.into_any_element())
    }
}
