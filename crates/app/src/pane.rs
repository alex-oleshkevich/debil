//! The right side of a session: files, browser, changes, progress, terminal and side chat.

use crate::android_view::AndroidView;
use crate::browser_view::BrowserView;
use crate::changes::Changes;
use crate::editor::EditorView;
use crate::model::Model;
use crate::overview::Overview;
use crate::progress::Progress;
use crate::pull_view::{PullEvent, PullView};
use crate::session_view::{SessionView, ask};
use crate::shell::Shell;
use crate::terminal::{self, Terminal, ToChat};
use crate::theme::{HEADER, palette};
use crate::tui_view::TuiView;
use crate::ui::*;
use debil_core::event::{Level, Prompt};
use debil_core::server::{self, Do};
use debil_core::store;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Overview,
    Files,
    Browser,
    TerminalApp,
    Android,
    Changes,
    Pull,
    Progress,
    Terminal,
    SideChat,
}

impl Kind {
    const ALL: [Kind; 10] = [
        Kind::Overview,
        Kind::Files,
        Kind::Browser,
        Kind::TerminalApp,
        Kind::Android,
        Kind::Changes,
        Kind::Pull,
        Kind::Progress,
        Kind::Terminal,
        Kind::SideChat,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Overview => "Overview",
            Kind::Files => "Files",
            Kind::Browser => "Browser",
            Kind::TerminalApp => "Terminal app",
            Kind::Android => "Android",
            Kind::Changes => "Changes",
            Kind::Pull => "Pull request",
            Kind::Progress => "Progress",
            Kind::Terminal => "Terminal",
            Kind::SideChat => "Side chat",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Kind::Overview => "Tasks, changed files and use of this session",
            Kind::Files => "Browse and edit files in this workspace",
            Kind::Browser => "Browse any site in a tab on your machine",
            Kind::TerminalApp => "Try a terminal program together with the agent",
            Kind::Android => "Run apps in an emulator you share with the agent",
            Kind::Changes => "See the agent's file edits",
            Kind::Pull => "Checks and comments of the branch",
            Kind::Progress => "Understand the agent's history and actions",
            Kind::Terminal => "Open a terminal that belongs to this session",
            Kind::SideChat => "Ask questions without interrupting main agent",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Kind::Overview => IconName::LayoutList,
            Kind::Files => IconName::Folder,
            Kind::Browser => IconName::Globe,
            Kind::TerminalApp => IconName::AppWindow,
            Kind::Android => IconName::Smartphone,
            Kind::Changes => IconName::Diff,
            Kind::Pull => IconName::GitPullRequest,
            Kind::Progress => IconName::TextSearch,
            Kind::Terminal => IconName::SquareTerminal,
            Kind::SideChat => IconName::MessageCircle,
        }
    }
}

/// The tabs beside each session, for the next start.
#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
struct SavedPanes(BTreeMap<String, SavedPane>);

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct SavedPane {
    tabs: Vec<Kind>,
    active: Option<Kind>,
}

/// Puts text into the message of a session, and the keyboard there.
fn into_message(session: WeakEntity<SessionView>) -> ToChat {
    Rc::new(move |text, window, cx| {
        let _ = session.update(cx, |view, cx| {
            view.insert(text, window, cx);
            view.focus(window, cx);
        });
    })
}

pub struct Pane {
    id: String,
    model: Entity<Model>,
    shell: WeakEntity<Shell>,
    session: WeakEntity<SessionView>,
    tabs: Vec<Kind>,
    active: Option<Kind>,
    /// The tab that was in front at the last end.
    front: Option<Kind>,
    overview: Option<Entity<Overview>>,
    files: Option<Entity<EditorView>>,
    browser: Option<Entity<BrowserView>>,
    app: Option<Entity<TuiView>>,
    android: Option<Entity<AndroidView>>,
    changes: Option<Entity<Changes>>,
    pull: Option<Entity<PullView>>,
    progress: Option<Entity<Progress>>,
    terminal: Option<Entity<Terminal>>,
    side: Option<Entity<SessionView>>,
    /// The server makes a side chat. These questions wait for it.
    coming: Option<Vec<Prompt>>,
}

impl Pane {
    pub fn new(
        id: String,
        model: Entity<Model>,
        shell: WeakEntity<Shell>,
        session: WeakEntity<SessionView>,
        cx: &App,
    ) -> Self {
        let file = model.read(cx).store.root.join("panes.json");
        let saved: SavedPanes = store::read_json(&file).unwrap_or_default();
        let mut saved = saved.0.get(&id).cloned().unwrap_or_default();
        // A side chat is a conversation of its own, which would begin anew.
        saved.tabs.retain(|kind| *kind != Kind::SideChat);
        let front = saved.active.filter(|kind| saved.tabs.contains(kind));
        Self {
            id,
            model,
            shell,
            session,
            tabs: saved.tabs,
            active: None,
            front,
            overview: None,
            files: None,
            browser: None,
            app: None,
            android: None,
            changes: None,
            pull: None,
            progress: None,
            terminal: None,
            side: None,
            coming: None,
        }
    }

    pub fn active(&self) -> Option<Kind> {
        self.active
    }

    /// Opens the tab that was in front beside this session before. The keyboard stays where
    /// it is.
    pub fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.front.take().or(self.tabs.first().copied());
        let focused = window.focused(cx);
        self.open(front.unwrap_or(Kind::Overview), window, cx);
        if let Some(focused) = focused {
            focused.focus(window, cx);
        }
    }

    fn save(&self, cx: &mut Context<Self>) {
        let file = self.model.read(cx).store.root.join("panes.json");
        let mut saved: SavedPanes = store::read_json(&file).unwrap_or_default();
        let now = SavedPane {
            tabs: self.tabs.clone(),
            active: self.active,
        };
        if saved.0.get(&self.id) == Some(&now) {
            return;
        }
        // Those of deleted sessions are of no use.
        let model = self.model.read(cx);
        saved.0.retain(|id, _| model.session(id).is_some());
        saved.0.insert(self.id.clone(), now);
        if let Err(error) = store::write_json(&file, &saved) {
            log::warn!("the tabs of the panel were not saved: {error:#}");
        }
    }

    /// Files of this session with edits that are not saved.
    pub fn unsaved(&self, cx: &App) -> usize {
        self.files.as_ref().map_or(0, |f| f.read(cx).unsaved())
    }

    pub fn files(&self) -> Option<Entity<EditorView>> {
        self.files.clone()
    }

    pub fn open(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.contains(&kind) {
            self.tabs.push(kind);
        }
        self.active = Some(kind);
        let (id, model, session) = (self.id.clone(), self.model.clone(), self.session.clone());
        match kind {
            Kind::Overview => {
                self.overview
                    .get_or_insert_with(|| cx.new(|cx| Overview::new(id, model, session, cx)));
            }
            Kind::Files => {
                self.files.get_or_insert_with(|| {
                    cx.new(|cx| {
                        let mut view = EditorView::new(model, Some(session), true, window, cx);
                        view.watch_changes(Some(id), cx);
                        view
                    })
                });
                self.point_files(cx);
            }
            Kind::Browser => {
                let view = self.browser(window, cx);
                view.update(cx, |view, cx| view.focus(window, cx));
            }
            Kind::TerminalApp => {
                let view = self.app(window, cx);
                view.update(cx, |view, cx| view.focus(window, cx));
            }
            Kind::Android => {
                let view = self.android(window, cx);
                view.update(cx, |view, cx| view.focus(window, cx));
            }
            Kind::Changes => {
                let changes = self.changes.get_or_insert_with(|| {
                    cx.new(|cx| Changes::new(id, model, session, window, cx))
                });
                changes.update(cx, |changes, cx| changes.refresh(cx));
            }
            Kind::Pull => {
                if self.pull.is_none() {
                    let view = cx.new(|cx| PullView::new(id, model, session, window, cx));
                    cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                        PullEvent::ShowChanges => {
                            this.open(Kind::Changes, window, cx);
                            if let Some(changes) = &this.changes {
                                changes.update(cx, |changes, cx| changes.show_pull(window, cx));
                            }
                        }
                    })
                    .detach();
                    self.pull = Some(view);
                }
                if let Some(view) = &self.pull {
                    view.update(cx, |view, cx| view.look(window, cx));
                }
            }
            Kind::Progress => {
                self.progress
                    .get_or_insert_with(|| cx.new(|cx| Progress::new(id, model, cx)));
            }
            Kind::Terminal => {
                if let Some(terminal) = self.terminal(cx) {
                    terminal.update(cx, |terminal, cx| terminal.focus(window, cx));
                }
            }
            Kind::SideChat => {
                self.open_side(false, window, cx);
                if let Some(id) = self.side_id(cx) {
                    self.model.read(cx).mark_read(&id);
                }
            }
        }
        self.save(cx);
        cx.notify();
    }

    fn app(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TuiView> {
        let (id, model, session) = (self.id.clone(), self.model.clone(), self.session.clone());
        let new = || cx.new(|cx| TuiView::new(id, model, into_message(session), window, cx));
        self.app.get_or_insert_with(new).clone()
    }

    /// Adds the tab for a terminal app, as [`Self::offer`] does.
    pub fn offer_app(&mut self, front: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.app(window, cx);
        if !self.tabs.contains(&Kind::TerminalApp) {
            self.tabs.push(Kind::TerminalApp);
        }
        if front || self.active.is_none() {
            self.active = Some(Kind::TerminalApp);
        }
        self.save(cx);
        cx.notify();
    }

    fn browser(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<BrowserView> {
        if let Some(browser) = &self.browser {
            return browser.clone();
        }
        let (id, model, session) = (self.id.clone(), self.model.clone(), self.session.clone());
        let folder = model.read(cx).session(&id).map(|s| s.meta.cwd.clone());
        let new = || {
            let to_chat = Rc::new(move |prompt, window: &mut Window, cx: &mut App| {
                let _ = session.update(cx, |view, cx| view.insert(prompt, window, cx));
            });
            cx.new(|cx| BrowserView::new(id, model, folder.as_deref(), to_chat, window, cx))
        };
        self.browser.get_or_insert_with(new).clone()
    }

    fn android(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<AndroidView> {
        let (id, model, session) = (self.id.clone(), self.model.clone(), self.session.clone());
        let new = || {
            let to_chat = Rc::new(move |prompt, window: &mut Window, cx: &mut App| {
                let _ = session.update(cx, |view, cx| view.insert(prompt, window, cx));
            });
            cx.new(|cx| AndroidView::new(id, model, to_chat, window, cx))
        };
        self.android.get_or_insert_with(new).clone()
    }

    /// Adds the tab of the browser or of the emulator. In front only if the pane was not in use.
    pub fn offer(&mut self, kind: Kind, front: bool, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            Kind::Android => drop(self.android(window, cx)),
            _ => drop(self.browser(window, cx)),
        }
        if !self.tabs.contains(&kind) {
            self.tabs.push(kind);
        }
        if front || self.active.is_none() {
            self.active = Some(kind);
        }
        self.save(cx);
        cx.notify();
    }

    /// Shows the folders the session has now.
    pub fn point_files(&self, cx: &mut Context<Self>) {
        let folders = self
            .model
            .read(cx)
            .session(&self.id)
            .map(|s| s.meta.folders());
        if let (Some(files), Some(folders)) = (&self.files, folders) {
            files.update(cx, |files, cx| files.set_folders(folders, cx));
        }
    }

    fn close(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        // Its unsaved text would be gone without a word.
        if kind == Kind::Files && self.unsaved(cx) > 0 {
            return self.model.update(cx, |model, cx| {
                model.message(Level::Warning, "Save or close the changed files first.", cx)
            });
        }
        let at = self.tabs.iter().position(|t| *t == kind).unwrap_or(0);
        self.tabs.retain(|t| *t != kind);
        match kind {
            Kind::Overview => self.overview = None,
            Kind::Files => self.files = None,
            Kind::Browser => {
                self.browser = None;
                let id = self.id.clone();
                self.model.update(cx, |model, cx| {
                    let closed = model.browse(cx, move |hub| async move {
                        hub.close_session(&id).await;
                        Ok(())
                    });
                    cx.spawn(async move |_, _| closed.await).detach();
                });
            }
            Kind::TerminalApp => {
                self.app = None;
                self.model.read(cx).to(&self.id, Do::App(server::App::Close));
            }
            Kind::Android => {
                self.android = None;
                self.model.read(cx).android.leave(&self.id);
            }
            Kind::Changes => self.changes = None,
            Kind::Pull => self.pull = None,
            Kind::Progress => self.progress = None,
            Kind::Terminal => self.terminal = None,
            Kind::SideChat => self.side = None,
        }
        if self.active == Some(kind) {
            self.active = None;
            let next = self.tabs.get(at.min(self.tabs.len().saturating_sub(1)));
            // It may not have been open yet since the start.
            if let Some(next) = next.copied() {
                self.open(next, window, cx);
            }
        }
        self.save(cx);
        cx.notify();
    }

    /// The shell of this session, started again if it has ended.
    fn terminal(&mut self, cx: &mut Context<Self>) -> Option<Entity<Terminal>> {
        let meta = &self.model.read(cx).session(&self.id)?.meta;
        // The folder is another one after the worktree is removed.
        let fits = |t: &&Entity<Terminal>| {
            let terminal = t.read(cx);
            !terminal.exited && terminal.dir == meta.cwd
        };
        if let Some(terminal) = self.terminal.as_ref().filter(fits) {
            return Some(terminal.clone());
        }
        let (dir, agent) = (meta.cwd.clone(), Some(meta.agent.clone()));
        let shell = self.model.read(cx).settings.shell.clone();
        match terminal::Shell::start(&dir, &shell) {
            Ok(shell) => {
                let session = self.session.clone();
                let to_chat = into_message(session);
                let model = self.model.clone();
                let terminal = cx.new(|cx| Terminal::new(shell, dir, agent, model, to_chat, cx));
                self.terminal = Some(terminal.clone());
                self.model.update(cx, |model, _| {
                    model
                        .terminals
                        .insert(self.id.clone(), terminal.downgrade())
                });
                Some(terminal)
            }
            Err(error) => {
                self.model.update(cx, |model, cx| {
                    let text = format!("The terminal could not start: {error}");
                    model.message(Level::Error, text, cx)
                });
                None
            }
        }
    }

    pub fn run_in_terminal(&mut self, command: &str, cx: &mut Context<Self>) {
        if let Some(terminal) = self.terminal(cx) {
            terminal.update(cx, |terminal, cx| terminal.run(command, cx));
        }
    }

    pub fn type_into_terminal(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(terminal) = self.terminal(cx) {
            terminal.update(cx, |terminal, cx| terminal.put(text, cx));
        }
    }

    pub fn open_file(
        &mut self,
        path: &Path,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(files) = self.files.clone() {
            files.update(cx, |files, cx| {
                files.open_file(path.into(), line, window, cx)
            });
        }
    }

    fn open_side(&mut self, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.coming.is_some() {
            return;
        }
        let model = self.model.read(cx);
        // It may have been deleted, or marked as done, somewhere else.
        let there = |side: &Entity<SessionView>| {
            let session = model.session(&side.read(cx).id);
            session.is_some_and(|s| !s.meta.archived)
        };
        if self.side.as_ref().is_some_and(there) && !fresh {
            return;
        }
        let known = model
            .sessions
            .iter()
            .filter(|s| s.meta.side && s.meta.parent.as_ref() == Some(&self.id))
            .filter(|s| !s.meta.archived)
            .max_by_key(|s| s.meta.updated)
            .map(|s| s.meta.id.clone())
            .filter(|_| !fresh);
        if let Some(id) = known {
            return self.put_side(id, window, cx);
        }
        self.coming = Some(Vec::new());
        let id = self.id.clone();
        let new = self
            .model
            .update(cx, |model, cx| model.new_from(&id, Do::SideChat, cx));
        cx.spawn_in(window, async move |this, cx| {
            let new = new.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let asked = this.coming.take().unwrap_or_default();
                if let Ok(id) = new {
                    this.put_side(id, window, cx);
                }
                for prompt in asked {
                    if !this.ask_side(prompt.clone(), cx) {
                        let _ = this
                            .session
                            .update(cx, |session, cx| session.insert(prompt, window, cx));
                    }
                }
            });
        })
        .detach();
    }

    fn put_side(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let (model, shell) = (self.model.clone(), self.shell.clone());
        let side = cx.new(|cx| SessionView::new(id, true, model, shell, window, cx));
        // The person may have gone on to another tab meanwhile.
        if self.active == Some(Kind::SideChat) {
            side.update(cx, |side, cx| side.focus(window, cx));
        }
        self.side = Some(side);
        cx.notify();
    }

    /// The side chat, while it is in front.
    pub fn side_id(&self, cx: &App) -> Option<String> {
        let side = self.side.as_ref()?;
        (self.active == Some(Kind::SideChat)).then(|| side.read(cx).id.clone())
    }

    /// Returns whether the question was taken.
    pub fn ask_side(&mut self, prompt: Prompt, cx: &mut Context<Self>) -> bool {
        if let Some(coming) = &mut self.coming {
            coming.push(prompt);
            return true;
        }
        self.side.as_ref().is_some_and(|side| ask(side, prompt, cx))
    }

    fn launcher(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .pb(HEADER)
            .child(v_flex().children(Kind::ALL.map(|kind| {
                h_flex()
                    .id(kind.label())
                    .role(Role::Button)
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .aria_label(kind.label())
                    .items_start()
                    .gap(px(10.))
                    .px_3()
                    .py(px(6.))
                    .rounded(px(6.))
                    .hover(|style| style.bg(p.fill))
                    .child(
                        Icon::new(kind.icon())
                            .size(px(16.))
                            .text_color(p.soft)
                            .mt(px(2.)),
                    )
                    .child(
                        v_flex().child(kind.label()).child(
                            div()
                                .text_size(crate::theme::scaled(13.))
                                .line_height(px(18.))
                                .text_color(p.soft)
                                .child(kind.about()),
                        ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.open(kind, window, cx)))
            })))
            .into_any_element()
    }

    /// Opens a web page in the browser tab.
    pub fn open_page(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Kind::Browser, window, cx);
        if let Some(browser) = &self.browser {
            browser.update(cx, |browser, cx| browser.show(url, window, cx));
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let view = cx.weak_entity();
        let full = self.session.upgrade().is_some_and(|s| s.read(cx).pane_full);
        let tabs = self.tabs.iter().map(|kind| {
            let kind = *kind;
            let on = self.active == Some(kind);
            let group = SharedString::from(format!("tab-{}", kind.label()));
            h_flex()
                .id(group.clone())
                .group(group.clone())
                .role(Role::Tab)
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .aria_label(kind.label())
                .aria_selected(on)
                .min_w(px(58.))
                .when(on, |this| this.flex_none())
                .h(px(24.))
                .pl(px(8.))
                .pr(px(if on { 4. } else { 10. }))
                .gap(px(6.))
                .rounded(px(4.))
                .map(|this| {
                    if on {
                        this.bg(p.fill)
                    } else {
                        this.text_color(p.soft).hover(|style| style.bg(p.fill))
                    }
                })
                .tooltip(move |window, cx| Tooltip::new(kind.about()).build(window, cx))
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| this.close(kind, window, cx)),
                )
                .child(Icon::new(kind.icon()).small().flex_none())
                .child(div().min_w_0().truncate().child(kind.label()))
                // The others keep their room for the name.
                .children(on.then(|| {
                    quiet(SharedString::from(format!("close-{}", kind.label())), cx)
                        .xsmall()
                        .icon(IconName::X)
                        .tooltip("Close")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close(kind, window, cx);
                        }))
                }))
                .on_click(cx.listener(move |this, _, window, cx| this.open(kind, window, cx)))
        });
        h_flex()
            .flex_none()
            .w_full()
            .h(HEADER)
            .border_b_1()
            .border_color(p.line)
            .px_2()
            .gap_1()
            .child(
                h_flex()
                    .id("pane-tabs")
                    .role(Role::TabList)
                    .min_w_0()
                    .gap_1()
                    .overflow_hidden()
                    .children(tabs),
            )
            .child(
                quiet("add-tab", cx)
                    .icon(IconName::Plus)
                    .tooltip("Open a tab")
                    .dropdown_menu(move |mut menu, _, _| {
                        for kind in Kind::ALL {
                            let view = view.clone();
                            menu = menu.item(
                                PopupMenuItem::new(kind.label()).icon(kind.icon()).on_click(
                                    move |_, window, cx| {
                                        let _ =
                                            view.update(cx, |this, cx| this.open(kind, window, cx));
                                    },
                                ),
                            );
                        }
                        menu
                    }),
            )
            .child(div().flex_1())
            .when(self.active == Some(Kind::SideChat), |this| {
                this.child(
                    quiet("new-side", cx)
                        .icon(IconName::MessageCirclePlus)
                        .tooltip("New side chat")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_side(true, window, cx)),
                        ),
                )
            })
            .child(
                quiet("expand", cx)
                    .icon(if full {
                        IconName::Minimize2
                    } else {
                        IconName::Maximize2
                    })
                    .tooltip(if full {
                        "Show the conversation"
                    } else {
                        "Use the whole width"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.session.update(cx, |session, cx| {
                            session.pane_full = !session.pane_full;
                            cx.notify();
                        });
                    })),
            )
            .child(
                quiet("close-pane", cx)
                    .icon(IconName::PanelRight)
                    .tooltip("Close panel")
                    .on_click(cx.listener(|this, _, window, cx| {
                        let _ = this
                            .session
                            .update(cx, |session, cx| session.toggle_pane(window, cx));
                    })),
            )
            .into_any_element()
    }
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let content = match self.active {
            Some(Kind::Overview) => self.overview.clone().map(IntoElement::into_any_element),
            Some(Kind::Files) => self.files.clone().map(IntoElement::into_any_element),
            Some(Kind::Browser) => self.browser.clone().map(IntoElement::into_any_element),
            Some(Kind::TerminalApp) => self.app.clone().map(IntoElement::into_any_element),
            Some(Kind::Android) => self.android.clone().map(IntoElement::into_any_element),
            Some(Kind::Changes) => self.changes.clone().map(IntoElement::into_any_element),
            Some(Kind::Pull) => self.pull.clone().map(IntoElement::into_any_element),
            Some(Kind::Progress) => self.progress.clone().map(IntoElement::into_any_element),
            Some(Kind::Terminal) => self
                .terminal
                .clone()
                .map(|t| div().size_full().p_2().child(t).into_any_element()),
            Some(Kind::SideChat) => self.side.clone().map(IntoElement::into_any_element),
            None => Some(self.launcher(cx)),
        };
        v_flex()
            .size_full()
            .bg(p.page)
            .child(self.header(cx))
            .child(div().flex_1().min_h_0().w_full().children(content))
    }
}
