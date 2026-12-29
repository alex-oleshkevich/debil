//! The window: title bar with tabs, sidebar, pages, and actions that work from anywhere.

use crate::automations::AutomationsView;
use crate::codemap_view::CodemapView;
use crate::customize_view::CustomizeView;
use crate::editor::{EditorView, Side, ToChat};
use crate::home::{Home, typed_path};
use crate::model::{Back, Model, ModelEvent, ago};
use crate::palette;
use crate::pane::Kind;
use crate::question::{Question, no_folder, prompt_text};
use crate::rail::Place;
use crate::session_view::{SessionView, go_back};
use crate::sessions_page::SessionsPage;
use crate::settings_view::{Section, SettingsView};
use crate::sidebar::{Dragged, below, ordered};
use crate::theme::{self, TITLE_BAR, palette as colors};
use crate::ui::*;
use crate::wiki::{OpenLink, WikiView};
use crate::*;
use debil_core::config::{Appearance, Backend, Grouping};
use debil_core::container::{self, Build};
use debil_core::event::Level;
use debil_core::server::{Ask, Do};
use debil_core::host::{self, Host};
use debil_core::store;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::menu::{AppMenuBar, ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, TitleBar, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Page {
    Home,
    /// One or more sessions side by side.
    Sessions(Vec<String>),
    /// The list with selection.
    All,
    Automations,
    Wiki,
    Codemaps,
    Customize,
    Settings,
}

const MAX_PANES: usize = 8;

/// The tabs of the window, for the next start.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct SavedTabs {
    pages: Vec<Page>,
    front: usize,
}

/// A tab of the window with the pages visited in it.
struct WindowTab {
    id: usize,
    /// The tab that was in front when this one was made.
    opener: Option<usize>,
    history: Vec<Page>,
    position: usize,
}

impl WindowTab {
    fn new(id: usize, page: Page) -> Self {
        Self {
            id,
            opener: None,
            history: vec![page],
            position: 0,
        }
    }

    fn page(&self) -> &Page {
        &self.history[self.position]
    }
}

/// Notices that a session waits or is done.
struct Waiting;
/// Marks a message, so that the same text is not there twice.
struct Said;

/// Marks the note that offers to undo something.
struct Undoable;

/// That an agent uses the computer.
struct Using;

/// Adds a button to a message with this text: next to a short one, under a long one, which would
/// be very narrow otherwise.
pub fn with_button(
    note: Notification,
    text: &str,
    button: impl Fn(&mut Window, &mut Context<Notification>) -> Button + 'static,
) -> Notification {
    if text.chars().count() <= 20 {
        return note.action(move |_, window, cx| button(window, cx));
    }
    note.content(move |_, window, cx| {
        let button = button(window, cx);
        h_flex().pt_2().child(button).into_any_element()
    })
}

/// Long enough to look at the files first.
const UNDO_TIME: std::time::Duration = std::time::Duration::from_secs(30);

/// Enough for a message of a few lines.
const READ_TIME: std::time::Duration = std::time::Duration::from_secs(20);

/// What the app was started with.
pub enum Start {
    New,
    Folder(PathBuf),
    File(PathBuf),
    /// Its id, from a link.
    Session(String),
}

impl Start {
    pub fn at(path: PathBuf) -> Self {
        match path.is_file() {
            true => Start::File(path),
            false => Start::Folder(path),
        }
    }
}

pub struct Shell {
    pub model: Entity<Model>,
    tabs: Vec<WindowTab>,
    tab: usize,
    pub ide: bool,
    /// The page of the agents that was open last, for the way back from another place.
    pub last_work: Page,
    menu_bar: Entity<AppMenuBar>,
    next_tab: usize,
    saved_tabs: SavedTabs,
    /// The first window keeps its tabs for the next start.
    keeps_tabs: bool,
    /// The session in front has to be brought into view in the sidebar.
    pub reveal: bool,
    pub list_scroll: ScrollHandle,
    tabs_scroll: ScrollHandle,
    sidebar_open: bool,
    /// Groups of the sidebar that are folded.
    pub folded: HashSet<String>,
    pub(crate) home: Entity<Home>,
    settings: Entity<SettingsView>,
    pub editor: Entity<EditorView>,
    all: Option<Entity<SessionsPage>>,
    automations: Option<Entity<AutomationsView>>,
    wiki: Option<Entity<WikiView>>,
    codemaps: Option<Entity<CodemapView>>,
    customize: Option<Entity<CustomizeView>>,
    pub sessions: HashMap<String, Entity<SessionView>>,
    /// Which of the sessions on screen was used last.
    lead: Option<(Vec<String>, String)>,
    /// What the title of the window says, for the task bar.
    named: String,
    focus: FocusHandle,
    /// Takes the keyboard if nothing else does.
    _keyboard: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(
        model: Entity<Model>,
        open: Option<Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shell = cx.weak_entity();
        let home = cx.new(|cx| Home::new(model.clone(), shell.clone(), window, cx));
        let settings = cx.new(|cx| SettingsView::new(model.clone(), shell, window, cx));
        let editor = cx.new(|cx| EditorView::new(model.clone(), None, false, window, cx));
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe_in(&model, window, |this, _, event, window, cx| {
                this.model_event(event, window, cx)
            }),
            cx.subscribe_in(&editor, window, |this, _, code: &ToChat, window, cx| {
                this.home.update(cx, |home, cx| {
                    home.composer
                        .update(cx, |c, cx| c.insert(code.0.clone(), window, cx))
                })
            }),
            cx.observe_window_appearance(window, |this, window, cx| this.apply_theme(window, cx)),
            // A button that goes away with the focus would take all shortcuts along.
            cx.on_focus_lost(window, Self::keep_keyboard),
        ];
        let ide = model.read(cx).settings.editor_surface;
        let mut this = Self {
            model,
            tabs: vec![WindowTab::new(0, Page::Home)],
            tab: 0,
            next_tab: 1,
            saved_tabs: SavedTabs::default(),
            keeps_tabs: crate::windows::none_open(cx),
            reveal: true,
            list_scroll: ScrollHandle::new(),
            tabs_scroll: ScrollHandle::new(),
            ide,
            last_work: Page::Home,
            menu_bar: AppMenuBar::new(cx),
            sidebar_open: true,
            folded: HashSet::new(),
            home,
            settings,
            editor,
            all: None,
            automations: None,
            wiki: None,
            codemaps: None,
            customize: None,
            sessions: HashMap::new(),
            lead: None,
            named: String::new(),
            focus: cx.focus_handle(),
            _keyboard: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.apply_theme(window, cx);
        if this.keeps_tabs {
            this.restore_tabs(cx);
        }
        if let Some(open) = open {
            if *this.page() != Page::Home {
                this.add_tab(this.tabs.len(), Page::Home);
            }
            this.start(open, window, cx);
        }
        this.show(window, cx);
        if let Some(problem) = this.model.read(cx).rules.problem() {
            let text = format!(
                "{problem} Agents ask about everything until this is mended. See Settings, Permissions."
            );
            window.defer(cx, |window, cx| {
                window.push_notification(Notification::error(text).autohide(false), cx)
            });
        }
        let lost = this.model.read(cx).lost.clone();
        if let Some(first) = lost.first() {
            let text = match lost.len() {
                1 => format!(
                    "A session could not be read and is not in the list. It is in {}",
                    first.display()
                ),
                n => format!(
                    "{n} sessions could not be read and are not in the list. One of them is in {}",
                    first.display()
                ),
            };
            window.defer(cx, |window, cx| {
                window.push_notification(Notification::error(text).autohide(false), cx)
            });
        }
        for kept in this.model.read(cx).broken.clone() {
            let name = kept.with_extension("");
            let text = format!(
                "{} could not be read, so the app starts without it. The old file is {}",
                name.file_name().unwrap_or_default().display(),
                kept.display()
            );
            // The window has nothing to show it on yet.
            window.defer(cx, |window, cx| {
                window.push_notification(Notification::error(text).autohide(false), cx)
            });
        }
        this
    }

    /// Goes to what this start, or a later one, was given.
    pub fn start(&mut self, start: Start, window: &mut Window, cx: &mut Context<Self>) {
        match start {
            Start::New => self.open(Page::Home, window, cx),
            Start::Folder(dir) => self.new_in(dir, window, cx),
            Start::File(path) => {
                let above = path.parent().unwrap_or(&path).to_owned();
                let dir = debil_core::git::root(&above).unwrap_or(above);
                self.new_in(dir, window, cx);
                self.open_in_ide(path, None, window, cx);
            }
            Start::Session(id) => self.open_session(&id, Modifiers::none(), window, cx),
        }
    }

    /// The page of MCP servers, once Customize is open.
    pub fn show_servers(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = &self.customize {
            view.update(cx, |view, cx| view.show_servers(cx));
        }
    }

    pub fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.model.read(cx).settings.clone();
        theme::apply(&settings, window, cx);
        cx.refresh_windows();
    }

    fn model_event(&mut self, event: &ModelEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ModelEvent::WantsKey(host, agent) if crate::windows::speaks(window, cx) => {
                let model = self.model.read(cx);
                let name = visible(&model.agent(agent).map_or(agent.clone(), |a| a.name.clone()));
                let (place, key) = (visible(host.name()), (host.clone(), agent.clone()));
                let model = self.model.clone();
                confirm(
                    format!("Send the key of {name} to {place}?"),
                    format!(
                        "You have not used {name} there from this computer. Whoever controls {place} can use the key. Nothing was sent yet, so do it again afterwards."
                    ),
                    "Send the key",
                    window,
                    cx,
                    move |_, cx| model.read(cx).lend_key(&key.0, &key.1),
                );
            }
            ModelEvent::Reached(_, said) => {
                for text in said {
                    window.remove_notification1::<Said>(SharedString::from(text.clone()), cx);
                }
            }
            ModelEvent::Message(level, text) if crate::windows::speaks(window, cx) => {
                let note = match level {
                    Level::Info => Notification::info(text.clone()),
                    Level::Warning => Notification::warning(text.clone()),
                    Level::Error => Notification::error(text.clone()),
                };
                // Five seconds are enough for a short one. A failure stays longer.
                let long = text.chars().count() > 100;
                let hides = *level != Level::Error && !long;
                // The same again takes the place of the first.
                let id = SharedString::from(text.clone());
                window.push_notification(note.id1::<Said>(id.clone()).autohide(hides), cx);
                // An error waits for somebody who looks at the window.
                let error = *level == Level::Error;
                if long || error {
                    let mut left = READ_TIME.as_secs() * if error { 3 } else { 1 };
                    cx.spawn_in(window, async move |_, cx| {
                        while left > 0 {
                            cx.background_executor().timer(Duration::from_secs(1)).await;
                            let seen = cx.update(|window, _| window.is_window_active())?;
                            left -= u64::from(seen || !error);
                        }
                        cx.update(|window, cx| window.remove_notification1::<Said>(id, cx))
                    })
                    .detach_and_log_err(cx);
                }
            }
            ModelEvent::Page(text, url) if crate::windows::speaks(window, cx) => {
                let url = url.clone();
                let note = with_button(Notification::info(text.clone()), text, move |_, cx| {
                    let url = url.clone();
                    Button::new("copy-page")
                        .small()
                        .label("Copy link")
                        .tooltip("If no page opened, or to open it in another browser")
                        .on_click(cx.listener(move |note, _, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                            note.dismiss(window, cx);
                        }))
                });
                window.push_notification(note, cx);
            }
            ModelEvent::Visit(dir) if window.is_window_active() => {
                let sessions = self.model.read(cx).sessions.iter();
                let mut inside = sessions.filter(|s| s.meta.cwd == *dir && !s.meta.archived);
                match inside.next().map(|s| s.meta.id.clone()) {
                    Some(id) => self.open(Page::Sessions(vec![id]), window, cx),
                    None => {
                        self.home.update(cx, |home, cx| home.set_dir(dir, cx));
                        self.open(Page::Home, window, cx);
                    }
                }
                self.ide = true;
                self.show(window, cx);
            }
            ModelEvent::Done(ids) if crate::windows::speaks(window, cx) => {
                let text = match ids.as_slice() {
                    [id] => match self.model.read(cx).session(id) {
                        Some(session) => {
                            let title = session.title();
                            let short: String = title.chars().take(50).collect();
                            let more = if short.len() < title.len() { "…" } else { "" };
                            format!("“{short}{more}” is done.")
                        }
                        None => return,
                    },
                    ids => format!("{} sessions are done.", ids.len()),
                };
                let (model, ids) = (self.model.clone(), ids.clone());
                let note = with_button(Notification::info(text.clone()), &text, move |_, cx| {
                    let (model, ids) = (model.clone(), ids.clone());
                    Button::new("not-done")
                        .small()
                        .label("Undo")
                        .on_click(cx.listener(move |note, _, window, cx| {
                            note.dismiss(window, cx);
                            model.update(cx, |model, _| {
                                for id in &ids {
                                    model.to(id, Do::Done(false));
                                }
                            });
                        }))
                });
                window.push_notification(note, cx);
            }
            ModelEvent::PutBack(id, level, text, undo) if crate::windows::speaks(window, cx) => {
                let note = match level {
                    Level::Info => Notification::info(text.clone()),
                    Level::Warning => Notification::warning(text.clone()),
                    Level::Error => Notification::error(text.clone()),
                };
                let (model, id, undo) = (self.model.clone(), id.clone(), undo.clone());
                let key = SharedString::from(format!("{undo:?}"));
                // What was undone can be brought back.
                let label = match text.starts_with("Undone.") {
                    true => "Redo",
                    false => "Undo",
                };
                let note = note.id1::<Undoable>(key.clone());
                if !undo.is_empty() {
                    cx.spawn_in(window, async move |_, cx| {
                        cx.background_executor().timer(UNDO_TIME).await;
                        cx.update(|window, cx| {
                            window.remove_notification1::<Undoable>(key, cx);
                        })
                    })
                    .detach_and_log_err(cx);
                }
                let note = match undo.is_empty() {
                    true => note,
                    // It has its own, longer time.
                    false => with_button(note, text, move |_, cx| {
                        let (model, id, undo) = (model.clone(), id.clone(), undo.clone());
                        Button::new("undo")
                            .small()
                            .label(label)
                            .on_click(cx.listener(move |note, _, window, cx| {
                                note.dismiss(window, cx);
                                let what = Back::Undo(undo.clone());
                                model.read(cx).to(&id, Do::PutBack(what));
                            }))
                    }),
                };
                window.push_notification(note, cx);
            }
            ModelEvent::Using(on) if !on => {
                window.remove_notification::<Using>(cx);
            }
            ModelEvent::Using(_) if crate::windows::speaks(window, cx) => {
                let model = self.model.clone();
                let text = "An agent uses this computer";
                let note = Notification::warning(text).id::<Using>();
                let note = with_button(note, text, move |_, cx| {
                    let model = model.clone();
                    Button::new("stop-agent")
                        .small()
                        .label("Stop")
                        .on_click(cx.listener(move |_, _, _, cx| model.read(cx).computer.stop()))
                });
                window.push_notification(note.autohide(false), cx);
            }
            ModelEvent::Draft if self.ide && self.shown().is_empty() => self.point_editor(cx),
            ModelEvent::Folders(id) if self.front_id().as_ref() == Some(id) => {
                self.point_editor(cx)
            }
            ModelEvent::Attention(id) => {
                // A side chat is on screen when its tab is in front.
                let beside = self.shown().iter().any(|shown| {
                    self.sessions.get(shown).is_some_and(|view| {
                        let view = view.read(cx);
                        let pane = view.pane.as_ref().filter(|_| view.pane_open);
                        pane.and_then(|pane| pane.read(cx).side_id(cx)).as_ref() == Some(id)
                    })
                });
                if beside {
                    self.model.read(cx).mark_read(id);
                }
                let model = self.model.read(cx);
                // What is on screen needs no notice, and without a window in front the system shows it.
                let seen = beside || self.shown().contains(id);
                if !model.settings.notifications || seen || !window.is_window_active() {
                    return;
                }
                let Some(session) = model.session(id) else {
                    return;
                };
                let text = session.reason().unwrap_or_else(|| "Finished".into());
                let (shell, id) = (cx.weak_entity(), id.clone());
                // The next one of the same session takes its place.
                let note = Notification::info(visible(&text))
                    .id1::<Waiting>(SharedString::from(id.clone()))
                    .title(visible(&session.title()))
                    .on_click(move |_, window, cx| {
                        let page = Page::Sessions(vec![id.clone()]);
                        let _ = shell.update(cx, |shell, cx| shell.open(page, window, cx));
                    });
                window.push_notification(note, cx);
            }
            _ => {}
        }
    }

    /// Files with edits that would be lost with this window.
    pub fn unsaved(&self, cx: &App) -> usize {
        let sessions = self.sessions.values().map(|view| view.read(cx).unsaved(cx));
        self.editor.read(cx).unsaved() + sessions.sum::<usize>()
    }

    /// The editor and those next to the sessions.
    fn editors(&self, cx: &App) -> Vec<Entity<EditorView>> {
        let beside = self.sessions.values().filter_map(|v| v.read(cx).files(cx));
        beside.chain([self.editor.clone()]).collect()
    }

    pub fn save_all(&self, window: &mut Window, cx: &mut App) {
        for editor in self.editors(cx) {
            editor.update(cx, |editor, cx| editor.save_all(window, cx));
        }
    }

    pub fn saving(&self, cx: &App) -> bool {
        self.editors(cx).iter().any(|e| e.read(cx).saving())
    }

    // ---- Pages and tabs ----

    pub fn page(&self) -> &Page {
        self.tabs[self.tab].page()
    }

    /// The tab that shows this session already. Twice the same would leave two message boxes
    /// for one agent.
    fn tab_of(&self, page: &Page) -> Option<usize> {
        let one = matches!(page, Page::Sessions(ids) if ids.len() == 1);
        self.tabs.iter().position(|t| one && t.page() == page)
    }

    pub fn open(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(there) = self.tab_of(&page) {
            self.tab = there;
            return self.show(window, cx);
        }
        let tab = &mut self.tabs[self.tab];
        if *tab.page() != page {
            tab.history.truncate(tab.position + 1);
            tab.history.push(page);
            tab.position += 1;
        }
        self.show(window, cx);
    }

    /// Opens a tab beside the session in front.
    pub fn show_beside(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.front().is_none() {
            let text = format!("Open a session first. {} is a tab beside it.", kind.label());
            return self.model.update(cx, |model, cx| {
                model.message(debil_core::event::Level::Info, text, cx)
            });
        }
        if self.ide {
            // In the IDE view there is no room beside the session.
            self.set_ide(false, window, cx);
        }
        self.on_front(window, cx, move |view, window, cx| {
            view.show(kind, window, cx)
        });
    }

    /// Goes to a message of the session in front.
    pub fn go_to(&mut self, item: &str, window: &mut Window, cx: &mut Context<Self>) {
        let item = item.to_owned();
        self.on_front(window, cx, move |view, _, cx| view.go_to(&item, cx));
    }

    pub fn new_tab(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab_of(&page) {
            Some(there) => self.tab = there,
            None => self.add_tab(self.tab + 1, page),
        }
        self.show(window, cx);
    }

    fn add_tab(&mut self, at: usize, page: Page) {
        let mut tab = WindowTab::new(self.next_tab, page);
        tab.opener = Some(self.tabs[self.tab].id);
        self.next_tab += 1;
        self.tabs.insert(at, tab);
        self.tab = at;
    }

    fn tabs_file(&self, cx: &App) -> PathBuf {
        self.model.read(cx).store.root.join("tabs.json")
    }

    fn restore_tabs(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = store::read_json::<SavedTabs>(&self.tabs_file(cx)) else {
            return;
        };
        let front = saved.front.min(saved.pages.len().saturating_sub(1));
        for (n, page) in saved.pages.iter().enumerate() {
            let page = match page {
                Page::Sessions(ids) => {
                    let model = self.model.read(cx);
                    let there = ids.iter().filter(|id| model.session(id).is_some());
                    Page::Sessions(there.cloned().collect())
                }
                page => page.clone(),
            };
            let there = self.tab_of(&page);
            if there.is_none() && page != Page::Sessions(vec![]) {
                self.tabs.push(WindowTab::new(self.next_tab, page));
                self.next_tab += 1;
            }
            if n == front {
                self.tab = there.unwrap_or(self.tabs.len() - 1);
            }
        }
        // The one the window began with.
        if self.tabs.len() > 1 {
            self.tabs.remove(0);
            self.tab = self.tab.saturating_sub(1);
        }
        self.saved_tabs = saved;
    }

    fn save_tabs(&mut self, cx: &mut Context<Self>) {
        let tabs = SavedTabs {
            pages: self.tabs.iter().map(|tab| tab.page().clone()).collect(),
            front: self.tab,
        };
        if !self.keeps_tabs || tabs == self.saved_tabs {
            return;
        }
        if let Err(error) = store::write_json(&self.tabs_file(cx), &tabs) {
            let text = format!("The open tabs could not be saved: {error:#}");
            self.model
                .update(cx, |model, cx| model.message(Level::Error, text, cx));
        }
        self.saved_tabs = tabs;
    }

    /// A click on a session: in place, with Ctrl in a new tab, with Alt beside what is open.
    pub fn open_session(
        &mut self,
        id: &str,
        keys: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = Page::Sessions(vec![id.to_owned()]);
        if self.model.read(cx).session(id).is_none() {
            let text = "The session of this link is not on this computer.";
            window.push_notification(Notification::warning(text), cx);
        } else if keys.alt {
            self.open_beside(id, window, cx);
        } else if keys.secondary(cx) {
            self.new_tab(page, window, cx);
        } else {
            self.open(page, window, cx);
        }
    }

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() == 1 {
            return self.open(Page::Home, window, cx);
        }
        let closed = self.tabs.remove(index);
        let opener = self.tabs.iter().position(|t| Some(t.id) == closed.opener);
        match opener {
            Some(opener) if self.tab == index => self.tab = opener,
            _ if self.tab > index || self.tab == self.tabs.len() => self.tab -= 1,
            _ => {}
        }
        self.show(window, cx);
    }

    fn cycle_tab(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = (self.tab + by) % self.tabs.len();
        self.show(window, cx);
    }

    fn travel(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[self.tab];
        let target = tab.position as isize + by;
        if (0..tab.history.len() as isize).contains(&target) {
            tab.position = target as usize;
            self.show(window, cx);
        }
    }

    /// Sessions on screen in either view.
    pub fn shown(&self) -> Vec<String> {
        match self.page() {
            Page::Sessions(ids) => ids.clone(),
            _ => vec![],
        }
    }

    /// The one of them that keys act on.
    pub fn front_id(&self) -> Option<String> {
        let ids = self.shown();
        let lead = self.lead.as_ref().filter(|(of, _)| *of == ids);
        lead.map(|(_, id)| id.clone()).or(ids.last().cloned())
    }

    fn front(&self) -> Option<Entity<SessionView>> {
        self.sessions.get(&self.front_id()?).cloned()
    }

    /// Prepares the current page: loads its views, marks them read and moves the focus.
    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs_scroll.scroll_to_item(self.tab);
        if self.ide && !matches!(self.page(), Page::Sessions(_) | Page::Home) {
            self.ide = false;
        }
        self.save_tabs(cx);
        self.reveal = true;
        let ids = self.shown();
        if matches!(self.page(), Page::Home | Page::Sessions(_) | Page::All) {
            self.last_work = self.page().clone();
        }
        if matches!(self.page(), Page::Settings) {
            self.settings.update(cx, |view, cx| view.look_again(cx));
        }
        crate::voice::hush(cx);
        // A window that is being made has no place for notifications yet.
        let seen = ids.clone();
        window.defer(cx, move |window, cx| {
            for id in seen {
                window.remove_notification1::<Waiting>(SharedString::from(id), cx);
            }
        });
        for id in &ids {
            if !self.sessions.contains_key(id) && self.model.read(cx).session(id).is_some() {
                let (model, shell) = (self.model.clone(), cx.weak_entity());
                let view =
                    cx.new(|cx| SessionView::new(id.clone(), false, model, shell, window, cx));
                if ids.len() == 1 {
                    view.update(cx, |view, cx| view.offer_details(window, cx));
                }
                self.sessions.insert(id.clone(), view);
            }
        }
        let ide = self.ide;
        for view in ids.iter().filter_map(|id| self.sessions.get(id)) {
            view.update(cx, |view, cx| view.set_narrow(ide, cx));
        }
        self.model.update(cx, |model, _| {
            let window = window.window_handle().window_id();
            model.shows(window, Some(ids.iter().cloned().collect()));
        });
        if self.ide {
            self.point_editor(cx);
        }
        let (model, shell) = (self.model.clone(), cx.weak_entity());
        match self.page().clone() {
            Page::Home => self.home.update(cx, |home, cx| home.focus(window, cx)),
            Page::Sessions(_) => {
                if let Some(view) = self.front() {
                    view.update(cx, |view, cx| view.focus(window, cx));
                }
            }
            page => {
                self.focus.focus(window, cx);
                match page {
                    Page::All => {
                        self.all.get_or_insert_with(|| {
                            cx.new(|cx| SessionsPage::new(model, shell, window, cx))
                        });
                    }
                    Page::Automations => {
                        self.automations.get_or_insert_with(|| {
                            cx.new(|cx| AutomationsView::new(model, shell, cx))
                        });
                    }
                    Page::Wiki => {
                        let open: OpenLink = Arc::new(move |dir, (path, line), window, cx| {
                            let _ = shell.update(cx, |shell, cx| {
                                shell.open_in_project(dir, path, line, window, cx)
                            });
                        });
                        self.wiki
                            .get_or_insert_with(|| cx.new(|cx| WikiView::new(model, open, cx)))
                            .update(cx, |wiki, cx| wiki.refresh(cx));
                    }
                    Page::Codemaps => {
                        let maps = self.codemaps.get_or_insert_with(|| {
                            cx.new(|cx| {
                                CodemapView::new(
                                    model,
                                    Rc::new(move |dir, (path, line), window, cx| {
                                        let _ = shell.update(cx, |shell, cx| {
                                            shell.open_in_project(dir, path, line, window, cx)
                                        });
                                    }),
                                    window,
                                    cx,
                                )
                            })
                        });
                        maps.update(cx, |maps, cx| maps.refresh(cx));
                    }
                    Page::Customize => {
                        self.customize
                            .get_or_insert_with(|| {
                                cx.new(|cx| CustomizeView::new(model, shell, window, cx))
                            })
                            .update(cx, |view, cx| view.refresh(cx));
                    }
                    _ => {}
                }
            }
        }
        cx.notify();
    }

    pub fn open_beside(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut ids = self.shown();
        ids.retain(|i| i != id);
        ids.push(id.to_owned());
        if ids.len() > MAX_PANES {
            ids.remove(0);
        }
        self.open(Page::Sessions(ids), window, cx);
    }

    fn close_pane(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut ids = self.shown();
        ids.retain(|i| i != id);
        let page = if ids.is_empty() {
            Page::Home
        } else {
            Page::Sessions(ids)
        };
        self.open(page, window, cx);
    }

    /// Closes what is in front: a pane, else the tab.
    fn close_front(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.shown().len();
        match self.front_id() {
            Some(id) if count > 1 || self.tabs.len() == 1 => self.close_pane(&id, window, cx),
            _ => self.close_tab(self.tab, window, cx),
        }
    }

    /// The session above or below in the sidebar.
    fn step_session(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        // Those that wait stand on top of the list.
        let mut ids = crate::needs::list(model);
        for session in ordered(model) {
            let children = below(model, &session.meta.id, 1);
            let all = std::iter::once(session).chain(children.into_iter().map(|c| c.1));
            for id in all.map(|s| &s.meta.id) {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
        }
        if ids.is_empty() {
            return;
        }
        let at = self
            .front_id()
            .and_then(|id| ids.iter().position(|i| *i == id));
        let next = match at {
            None => 0,
            Some(at) if down => (at + 1).min(ids.len() - 1),
            Some(at) => at.saturating_sub(1),
        };
        self.open(Page::Sessions(vec![ids[next].clone()]), window, cx);
    }

    // ---- IDE view ----

    /// Shows the files of the session in front, or of the folder for the next session.
    fn point_editor(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let id = self.front_id();
        let session = id.as_ref().and_then(|id| model.session(id));
        let folders = match session {
            Some(session) => session.meta.folders(),
            None => {
                let draft = &model.draft;
                let dir = draft.dir.clone().filter(|d| host::may_be_dir(d));
                dir.into_iter().chain(draft.extra.clone()).collect()
            }
        };
        let view = self.front().map(|v| v.downgrade());
        self.editor.update(cx, |editor, cx| {
            editor.set_session(id, view, cx);
            if !folders.is_empty() {
                editor.set_folders(folders, cx);
            }
        });
    }

    /// Switches between the two views, and starts with the same one the next time.
    pub fn set_ide(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.ide = on;
        if on && !matches!(self.page(), Page::Sessions(_) | Page::Home) {
            let page = match self.last_work.clone() {
                page @ Page::Sessions(_) => page,
                _ => Page::Home,
            };
            self.open(page, window, cx);
            self.ide = true;
        }
        self.model.update(cx, |model, cx| {
            model.settings.editor_surface = on;
            model.save_settings(cx);
        });
        self.show(window, cx);
    }

    pub fn open_in_ide(
        &mut self,
        path: PathBuf,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ide || !matches!(self.page(), Page::Sessions(_) | Page::Home) {
            if !matches!(self.page(), Page::Sessions(_) | Page::Home) {
                self.open(Page::Home, window, cx);
            }
            // Only looking something up does not change how the app starts.
            self.ide = true;
            self.show(window, cx);
        }
        self.editor
            .update(cx, |editor, cx| editor.open_file(path, line, window, cx));
    }

    /// The same with the files of that project around it.
    pub fn open_in_project(
        &mut self,
        dir: &std::path::Path,
        path: PathBuf,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.front_id().is_none() && self.model.read(cx).draft.dir.as_deref() != Some(dir) {
            self.home.update(cx, |home, cx| home.set_dir(dir, cx));
        }
        self.open_in_ide(path, line, window, cx);
    }

    fn open_in_editor(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Page::Sessions(vec![id.to_owned()]), window, cx);
        self.set_ide(true, window, cx);
    }

    /// A file by name, in the pane of the session or in the IDE view.
    /// Without a focus no shortcut works, so the window takes it when nothing else has it.
    fn keep_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A dialog that closes gives it back to where it was, once it is gone.
        self._keyboard = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                // What had it may still be known without being on screen any more.
                let has_it = this.focus.contains_focused(window, cx);
                if !has_it && !window.has_active_dialog(cx) {
                    this.focus.focus(window, cx);
                }
            });
        });
    }

    fn find_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let session = self.front_id().and_then(|id| model.session(&id));
        let folders = match session {
            Some(session) => session.meta.folders(),
            None => {
                let draft = &model.draft;
                draft.dir.iter().chain(&draft.extra).cloned().collect()
            }
        };
        if !folders.is_empty() {
            palette::open_files(cx.weak_entity(), self.model.clone(), folders, window, cx);
        }
    }

    pub fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match self.front().filter(|_| !self.ide) {
            Some(view) => view.update(cx, |view, cx| view.open_file(&path, None, window, cx)),
            None => self.open_in_ide(path, None, window, cx),
        }
    }

    // ---- Session actions ----

    pub fn session_menu(
        menu: PopupMenu,
        shell: WeakEntity<Shell>,
        id: &str,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = shell.upgrade() else {
            return menu;
        };
        let model = this.read(cx).model.read(cx);
        let Some(session) = model.session(id) else {
            return menu;
        };
        let backend = model.agent(&session.meta.agent).map(|a| a.backend);
        let (running, done, unread, worktree) = (
            session.is_running(),
            session.meta.archived,
            session.meta.unread,
            session.meta.worktree.is_some(),
        );
        // It is listed under its parent, wherever that is.
        let parent = session.meta.parent.as_deref();
        let below = parent.is_some_and(|id| model.session(id).is_some());
        let checkpoints = !session.meta.checkpoints.is_empty();
        let undo = model.undos.contains_key(id);
        let folder = session.meta.folder.clone();
        let folders: std::collections::BTreeSet<String> = (model.sessions.iter())
            .filter_map(|s| s.meta.folder.clone())
            .collect();
        let into = (shell.clone(), id.to_owned());
        let on_screen = this.read(cx).shown();
        let shown = on_screen.iter().any(|i| i == id);
        type Run = fn(&mut Shell, &str, &mut Window, &mut Context<Shell>);
        let item = |label: &str, icon: IconName, run: Run| {
            let (shell, id) = (shell.clone(), id.to_owned());
            PopupMenuItem::new(label.to_owned())
                .icon(icon)
                .on_click(move |_, window, cx| {
                    let _ = shell.update(cx, |shell, cx| run(shell, &id, window, cx));
                })
        };
        let mut menu = menu
            .item(item(
                if done {
                    "Mark not done"
                } else {
                    "Mark as done"
                },
                if done {
                    IconName::ArchiveRestore
                } else {
                    IconName::CircleCheck
                },
                Self::toggle_done,
            ))
            .item(item(
                if unread {
                    "Mark as read"
                } else {
                    "Mark as unread"
                },
                IconName::Mail,
                Self::toggle_unread,
            ))
            .item(item("Rename…", IconName::Pencil, Self::rename))
            .when(!below, |menu| {
                let icon = Some(Icon::new(IconName::FolderInput));
                let new = item("New folder…", IconName::FolderPlus, Self::move_to_folder);
                let new = std::cell::Cell::new(Some(new));
                menu.submenu_with_icon(icon, "Move to folder", window, cx, move |mut menu, _, _| {
                    let none = folder.is_some().then_some(None);
                    let all = folders.iter().cloned().map(Some).chain(none);
                    for to in all {
                        let name = to.clone().unwrap_or_else(|| "No folder".into());
                        let (shell, id, on) = (into.0.clone(), into.1.clone(), to == folder);
                        menu = menu.item(PopupMenuItem::new(name).checked(on).on_click(
                            move |_, _, cx| {
                                let _ = shell.update(cx, |shell, cx| {
                                    shell.put_into(&id, to.clone(), cx);
                                });
                            },
                        ));
                    }
                    let some = !folders.is_empty();
                    menu.when(some, |menu| menu.separator())
                        .when_some(new.take(), |menu, new| menu.item(new))
                })
            })
            .item(item(
                "New child session",
                IconName::CornerDownRight,
                Self::new_child,
            ))
            .item(item(
                "Save a checkpoint…",
                IconName::Bookmark,
                Self::checkpoint,
            ))
            .when(checkpoints, |menu| {
                menu.item(item(
                    "Go back to a checkpoint…",
                    IconName::Undo2,
                    Self::checkpoints,
                ))
            })
            .when(undo, |menu| {
                menu.item(item(
                    "Undo putting files back",
                    IconName::Undo2,
                    |this, id, window, cx| {
                        let Some(undo) = this.model.read(cx).undos.get(id).cloned() else {
                            return;
                        };
                        // Its message offers the same.
                        let key = SharedString::from(format!("{undo:?}"));
                        window.remove_notification1::<Undoable>(key, cx);
                        let what = Back::Undo(undo);
                        this.model
                            .read(cx).to(id, Do::PutBack(what));
                    },
                ))
            })
            .separator()
            .item(item(
                "Open in new tab",
                IconName::AppWindow,
                |this, id, window, cx| this.new_tab(Page::Sessions(vec![id.into()]), window, cx),
            ));
        menu = menu.item(item(
            "Open in new window",
            IconName::AppWindowMac,
            |this, id, _, cx| {
                let (model, start) = (this.model.clone(), Start::Session(id.to_owned()));
                cx.defer(move |cx| crate::windows::open(model, Some(start), cx));
            },
        ));
        if !on_screen.is_empty() && !shown {
            menu = menu.item(item("Open beside", IconName::Columns2, Self::open_beside));
        }
        if on_screen.len() > 1 && shown {
            menu = menu.item(item("Close pane", IconName::X, Self::close_pane));
        }
        menu = menu.item(item(
            "Open in IDE view",
            IconName::FileCode,
            Self::open_in_editor,
        ));
        menu = menu
            .item(item("Copy as Markdown", IconName::Copy, Self::copy_text))
            .item(item("Copy link", IconName::Link, Self::copy_link));
        // The protocol gives ACP clients no way to copy a conversation.
        if backend != Some(Backend::Acp) {
            menu =
                menu.item(item("Duplicate", IconName::CopyPlus, Self::duplicate).disabled(running));
        }
        menu = menu.separator();
        if worktree {
            menu = menu.item(
                item("Bring changes back…", IconName::FolderInput, Self::bring).disabled(running),
            );
            menu = menu.item(
                item(
                    "Remove worktree…",
                    IconName::GitBranch,
                    Self::remove_worktree,
                )
                .disabled(running),
            );
        }
        menu.item(item("Delete…", IconName::Trash, Self::delete).danger())
    }

    pub fn rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = self
            .model
            .read(cx)
            .session(id)
            .map(|s| s.meta.title.clone())
            .unwrap_or_default();
        let (model, id) = (self.model.clone(), id.to_owned());
        prompt_text(
            "Rename session",
            "Name",
            "Rename",
            title,
            window,
            cx,
            move |text, _, cx| {
                model.read(cx).to(&id, Do::Rename(text));
            },
        );
    }

    pub fn checkpoint(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (model, id) = (self.model.clone(), id.to_owned());
        prompt_text(
            "Save a checkpoint",
            "Name, for example “Before the new login”",
            "Save",
            String::new(),
            window,
            cx,
            move |text, _, cx| model.read(cx).to(&id, Do::Checkpoint(text)),
        );
    }

    /// The checkpoints of a session, to go back to or to remove.
    fn checkpoints(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (model, id) = (self.model.clone(), id.to_owned());
        window.open_dialog(cx, move |dialog, _, cx| {
            let p = colors(cx);
            let session = model.read(cx).session(&id);
            let list = session.map(|s| s.meta.checkpoints.clone());
            let list = list.unwrap_or_default();
            let none = list.is_empty();
            let rows = list.into_iter().enumerate().rev().map(|(n, checkpoint)| {
                let (model, id) = (model.clone(), id.clone());
                let (own, gone, forget) = (id.clone(), checkpoint.clone(), model.clone());
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(visible(&checkpoint.name)),
                    )
                    .child(div().text_color(p.faint).child(ago(checkpoint.time)))
                    .child(
                        quiet(("checkpoint", n), cx)
                            .small()
                            .label("Go back")
                            .on_click(move |_, window, cx| {
                                let moment = format!("at the checkpoint “{}”", checkpoint.name);
                                let (model, id) = (model.clone(), id.clone());
                                let trees = checkpoint.trees.clone();
                                window.close_dialog(cx);
                                window.defer(cx, move |window, cx| {
                                    go_back(&model, &id, trees, &moment, window, cx)
                                });
                            }),
                    )
                    .child(
                        quiet(("forget", n), cx)
                            .small()
                            .icon(IconName::Trash)
                            .tooltip("Remove from this list")
                            .on_click(move |_, _, cx| {
                                forget.read(cx).to(&own, Do::ForgetCheckpoint(gone.clone()));
                            }),
                    )
            });
            dialog.title("Checkpoints").child(
                v_flex()
                    .id("checkpoints")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .gap_1()
                    .children(rows)
                    .when(none, |this| {
                        this.child(div().text_color(p.soft).child("There are none left."))
                    }),
            )
        });
    }

    fn move_to_folder(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (view, id) = (cx.weak_entity(), id.to_owned());
        prompt_text(
            "New folder",
            "Name in the list of sessions",
            "Move",
            String::new(),
            window,
            cx,
            move |text, _, cx| {
                let _ = view.update(cx, |this, cx| this.put_into(&id, Some(text), cx));
            },
        );
    }

    /// Puts a session into a folder of the list, or into none.
    pub fn put_into(&mut self, id: &str, folder: Option<String>, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.to(id, Do::Folder(folder));
            // Folders are only visible when the list is grouped by them.
            let grouping = &mut model.settings.sidebar.grouping;
            if *grouping != Grouping::Folder {
                *grouping = Grouping::Folder;
                model.save_settings(cx);
                let text = "The list is grouped by folder now. The button above it changes that.";
                model.message(Level::Info, text, cx);
            }
        });
    }

    pub fn rename_space(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .model
            .read(cx)
            .space(id)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        let (model, id) = (self.model.clone(), id.to_owned());
        prompt_text(
            "Rename workspace",
            "Name",
            "Rename",
            name,
            window,
            cx,
            move |text, _, cx| {
                model.read(cx).tell(Ask::RenameSpace(id.clone(), text));
            },
        );
    }

    pub fn duplicate(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let copy = self.model.update(cx, |model, cx| model.new_from(id, Do::Duplicate, cx));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(copy) = copy.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.new_tab(Page::Sessions(vec![copy]), window, cx);
                window.push_notification(Notification::info("The copy works in the same folder as the original, so both see each other's file changes."), cx);
            });
        })
        .detach();
    }

    /// A new session that works in the same place and is listed below this one.
    fn new_child(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.draft_child(id, cx));
        self.open(Page::Home, window, cx);
    }

    fn copy_text(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let there = self.model.update(cx, |model, cx| model.new_from(id, Do::Open, cx));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(id) = there.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let session = this.model.read(cx).session(&id);
                if let Some(text) = session.map(crate::model::transcript) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    window.push_notification(Notification::info("The conversation was copied."), cx);
                }
            });
        })
        .detach();
    }

    fn copy_link(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let link = format!("{SESSION_LINK}{id}");
        cx.write_to_clipboard(ClipboardItem::new_string(link));
        window.push_notification(Notification::info("The link was copied."), cx);
    }

    fn toggle_unread(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_notification1::<Waiting>(SharedString::from(id.to_owned()), cx);
        let model = self.model.read(cx);
        if let Some(session) = model.session(id) {
            model.to(id, Do::Unread(!session.meta.unread));
        }
    }

    pub fn toggle_done(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let done = self.model.update(cx, |model, _| {
            let done = !model.session(id)?.meta.archived;
            model.to(id, Do::Done(done));
            Some(done)
        });
        if done == Some(true) {
            let ids = vec![id.to_owned()];
            (self.model).update(cx, |_, cx| cx.emit(ModelEvent::Done(ids)));
            if self.shown().iter().any(|i| i == id) {
                self.close_pane(id, window, cx);
            }
        }
    }

    fn bring(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (model, id) = (self.model.clone(), id.to_owned());
        agree(
            "Bring the changes into the original folder?",
            "Everything this session changed in its worktree is changed there too, without a commit. If the same lines were changed there, nothing happens.",
            "Bring changes",
            window,
            cx,
            move |_, cx| model.update(cx, |model, cx| model.bring(&id, cx)),
        );
    }

    fn remove_worktree(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (model, id) = (self.model.clone(), id.to_owned());
        ask_removal(window, cx, move |_, cx| {
            let model = model.read(cx);
            let tree = model.session(&id).and_then(|s| s.meta.worktree.clone());
            if let Some(tree) = tree {
                model.tell(Ask::TakeWorktree(tree, None, false));
            }
        });
    }

    fn delete(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_all(vec![id.to_owned()], window, cx);
    }

    pub fn delete_all(&mut self, ids: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        let what = if ids.len() == 1 {
            "The conversation is"
        } else {
            "These conversations are"
        };
        let model = self.model.read(cx);
        let chosen = ids.iter().filter_map(|id| model.session(id));
        let (mut running, mut plans) = (0, false);
        for session in chosen {
            running += usize::from(session.is_running());
            plans |= session.meta.plan_file.is_some();
        }
        let at_work = match running {
            0 => "",
            _ if ids.len() == 1 => " The agent is still working and is stopped.",
            _ => " Agents that are still working are stopped.",
        };
        let kept = match plans {
            true => " Plans are kept, and @plan in a message finds them.",
            false => "",
        };
        let views = ids.iter().filter_map(|id| self.sessions.get(id));
        let unsaved: usize = views.map(|view| view.read(cx).unsaved(cx)).sum();
        let lost = match unsaved {
            0 => String::new(),
            1 => " One file open there has edits that are not saved, and they are lost.".into(),
            n => format!(" {n} files open there have edits that are not saved, and they are lost."),
        };
        let trees = ids.iter().filter_map(|id| self.model.read(cx).session(id));
        let trees = trees.filter(|s| s.meta.worktree.is_some()).count();
        let trees = match trees {
            0 => "",
            1 => {
                " A worktree stays on disk with its branch. “Remove worktree…” in the menu removes it first."
            }
            _ => {
                " Their worktrees stay on disk with their branches. “Remove worktree…” in the menu removes one first."
            }
        };
        let first = ids.first().and_then(|id| self.model.read(cx).session(id));
        let title = match (first, ids.len()) {
            (Some(session), 1) => {
                let name: String = session.title().chars().take(60).collect();
                format!("Delete “{}”?", visible(&name))
            }
            (_, n) => format!("Delete {n} sessions?"),
        };
        confirm(
            title,
            format!(
                "{what} deleted from this app. Files the agent changed stay as they are.{at_work}{lost}{kept}{trees}"
            ),
            "Delete",
            window,
            cx,
            move |window, cx| {
                let _ = shell.update(cx, |this, cx| {
                    for id in &ids {
                        this.model.read(cx).to(id, Do::Delete);
                    }
                    this.leave(&ids, window, cx);
                });
            },
        );
    }

    /// These sessions are no longer in the list.
    fn leave(&mut self, ids: &[String], window: &mut Window, cx: &mut Context<Self>) {
        for id in ids {
            self.sessions.remove(id);
        }
        // Earlier pages may still point at them.
        for page in self.tabs.iter_mut().flat_map(|t| &mut t.history) {
            if let Page::Sessions(shown) = page {
                shown.retain(|i| !ids.contains(i));
                if shown.is_empty() {
                    *page = Page::Home;
                }
            }
        }
        self.show(window, cx);
    }

    /// The sessions on this computer leave the list and go on there.
    pub fn forget_server(&mut self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let there = |id: &String| model.link_of(id).is_some_and(|(at, _)| at == *host);
        let ids = model.sessions.iter().map(|s| s.meta.id.clone()).filter(there);
        let ids: Vec<_> = ids.collect();
        model.forget_server(host);
        self.leave(&ids, window, cx);
    }

    pub fn open_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.update(cx, |view, cx| view.show(section, cx));
        self.open(Page::Settings, window, cx);
    }

    /// The folder of the session in front, or the one for the next session.
    fn front_dir(&self, cx: &App) -> Option<PathBuf> {
        let model = self.model.read(cx);
        match self.front_id().and_then(|id| model.session(&id)) {
            Some(session) => Some(session.meta.cwd.clone()),
            None => model.draft.dir.clone(),
        }
    }

    /// Opens or rebuilds the dev container that belongs to the folder in front.
    pub fn dev_container(&mut self, how: Build, window: &mut Window, cx: &mut Context<Self>) {
        let (here, view) = (self.front_dir(cx), cx.weak_entity());
        let host = here.as_deref().and_then(host::of);
        let pick: Pick<PathBuf> = Rc::new(move |dir, window, cx| {
            let same = host.is_some() && host == host::of(&dir);
            let _ = view.update(cx, |this, cx| match same {
                // The container has the same name as before, so its sessions go on in it.
                true => this.model.update(cx, |model, cx| {
                    model.message(Level::Info, "The dev container is ready.", cx)
                }),
                false => this.new_in(dir, window, cx),
            });
        });
        crate::remote::dev_container(here, how, self.model.clone(), pick, window, cx);
    }

    /// Goes from a dev container to the folder it was made for.
    pub fn leave_container(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.front_dir(cx).as_deref().and_then(host::of);
        let work = cx.background_spawn(async move {
            let host = host.filter(|host| host.is_container())?;
            container::origin(&host)
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = work.await;
            let _ = this.update_in(cx, |this, window, cx| match found {
                Some((project, _)) => this.new_in(project, window, cx),
                None => this.model.update(cx, |model, cx| {
                    let text = "This is not a dev container of a folder on this computer.";
                    model.message(Level::Warning, text, cx)
                }),
            });
        })
        .detach();
    }

    pub fn new_in(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.home.update(cx, |home, cx| home.set_dir(&dir, cx));
        self.open(Page::Home, window, cx);
    }

    // ---- Title bar ----

    fn title_of(&self, page: &Page, cx: &App) -> String {
        match page {
            Page::Home => "New session".into(),
            Page::All => "Sessions".into(),
            Page::Automations => "Automations".into(),
            Page::Wiki => "Wiki".into(),
            Page::Codemaps => "Codemaps".into(),
            Page::Customize => "Customize".into(),
            Page::Settings => "Settings".into(),
            Page::Sessions(ids) => {
                let titles = ids.iter().filter_map(|id| {
                    let session = self.model.read(cx).session(id)?;
                    Some(visible(&session.title()))
                });
                titles.collect::<Vec<_>>().join(" + ")
            }
        }
    }

    fn window_tabs(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = colors(cx);
        if self.tabs.len() < 2 {
            return vec![];
        }
        let mut list: Vec<AnyElement> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(n, tab)| {
                let on = n == self.tab;
                let title = self.title_of(tab.page(), cx);
                let (id, shell) = (tab.id, cx.weak_entity());
                let link = match tab.page() {
                    Page::Sessions(ids) if ids.len() == 1 => ids.first().cloned(),
                    _ => None,
                };
                h_flex()
                    .id(("window-tab", n))
                    .role(Role::Tab)
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .aria_label(title.clone())
                    .aria_selected(on)
                    .h(px(24.))
                    .flex_shrink(1.)
                    .min_w(px(110.))
                    .max_w(px(200.))
                    .pl_3()
                    .pr_1()
                    .gap_1()
                    .rounded(px(4.))
                    .text_size(crate::theme::scaled(13.))
                    .map(|this| {
                        if on {
                            this.bg(p.fill_hover)
                        } else {
                            this.text_color(p.soft)
                                .hover(|style| style.bg(p.fill_hover))
                        }
                    })
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(
                        quiet(("close-window-tab", n), cx)
                            .xsmall()
                            .icon(IconName::X)
                            .tooltip("Close tab")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(n, window, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.tab = n;
                        this.show(window, cx);
                    }))
                    .context_menu(move |menu, _, _| {
                        type Run = Box<dyn Fn(&mut Shell, usize, &mut Window, &mut Context<Shell>)>;
                        let item = |label: &'static str, icon, run: Run| {
                            let shell = shell.clone();
                            PopupMenuItem::new(label)
                                .icon(icon)
                                .on_click(move |_, window, cx| {
                                    let _ = shell.update(cx, |this, cx| {
                                        // Others may have been closed in the meantime.
                                        if let Some(at) = this.tabs.iter().position(|t| t.id == id)
                                        {
                                            run(this, at, window, cx);
                                        }
                                    });
                                })
                        };
                        let new: Run = Box::new(|this, at, window, cx| {
                            this.add_tab(at + 1, Page::Home);
                            this.show(window, cx);
                        });
                        let copy = link.clone().map(|session| -> Run {
                            Box::new(move |this, _, window, cx| {
                                this.copy_link(&session, window, cx)
                            })
                        });
                        menu.item(item("New tab to the right", IconName::Plus, new))
                            .when_some(copy, |menu, copy| {
                                menu.item(item("Copy link", IconName::Link, copy))
                            })
                            .separator()
                            .item(item("Close tab", IconName::X, Box::new(Self::close_tab)))
                    })
                    .into_any_element()
            })
            .collect();
        list.push(
            quiet("new-window-tab", cx)
                .xsmall()
                .icon(IconName::Plus)
                .tooltip_with_action("New tab", &NewTab, None)
                .on_click(cx.listener(|this, _, window, cx| this.new_tab(Page::Home, window, cx)))
                .into_any_element(),
        );
        list
    }

    /// Search for commands, sessions and files, in the middle of the title bar.
    fn search_field(&self, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = colors(cx);
        h_flex()
            .id("search")
            .role(Role::Button)
            .aria_label("Search")
            .w(px(if narrow { 200. } else { 380. }))
            .flex_shrink(1.)
            .min_w(px(90.))
            .h(px(24.))
            .px(px(8.))
            .gap(px(7.))
            .rounded(px(5.))
            .border_1()
            .border_color(p.line)
            .bg(p.bar)
            .text_size(crate::theme::scaled(12.5))
            .text_color(p.faint)
            .hover(|style| style.bg(p.card).text_color(p.soft))
            .child(Icon::new(IconName::Search).xsmall())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child("Search or run a command"),
            )
            .child(cap(crate::keys::shown("debil::OpenPalette", cx), cx))
            // The title bar would take it for a drag of the window.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenPalette), cx))
            .test_support()
    }

    fn show_side(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ide {
            self.set_ide(true, window, cx);
        }
        self.editor
            .update(cx, |editor, cx| editor.show_side(side, window, cx));
    }

    fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = colors(cx);
        let tab = &self.tabs[self.tab];
        let (first, last) = (tab.position == 0, tab.position + 1 == tab.history.len());
        let narrow = window.viewport_size().width < px(1100.) || self.tabs.len() > 1;
        let agents = self.place() == Place::Agents;
        let bar = TitleBar::new().h(TITLE_BAR).bg(p.chrome);
        // Its own cross would close the window without asking.
        #[cfg(not(target_os = "macos"))]
        let bar = bar.on_close_window(|_, window, cx| window.dispatch_action(Box::new(Quit), cx));
        // Out of the flow, or many tabs would make the bar wider than the window.
        let row = h_flex()
                .absolute()
                .inset_0()
                .pr_2()
                .gap(px(2.))
                .when(!cfg!(target_os = "macos"), |this| {
                    // The bar takes all it gets, so its width follows the size of the text.
                    let width = cx.theme().font_size * (196. / 16.);
                    this.child(div().flex_none().w(width).child(self.menu_bar.clone()))
                })
                .when(agents, |this| {
                    this.child(
                        quiet("sidebar", cx)
                            .icon(IconName::PanelLeft)
                            .tooltip_with_action("List of sessions", &ToggleSidebar, None)
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(ToggleSidebar), cx)
                            }),
                    )
                })
                .child(
                    quiet("back", cx)
                        .icon(IconName::ArrowLeft)
                        .tooltip_with_action("Back", &GoBack, None)
                        .disabled(first)
                        .on_click(cx.listener(|this, _, window, cx| this.travel(-1, window, cx))),
                )
                .child(
                    quiet("forward", cx)
                        .icon(IconName::ArrowRight)
                        .tooltip_with_action("Forward", &GoForward, None)
                        .disabled(last)
                        .on_click(cx.listener(|this, _, window, cx| this.travel(1, window, cx))),
                )
                .child(
                    h_flex()
                        .id("window-tabs")
                        .role(Role::TabList)
                        .flex_1()
                        .min_w_0()
                        .pl_2()
                        .gap_1()
                        .overflow_x_scroll()
                        .track_scroll(&self.tabs_scroll)
                        .children(self.window_tabs(cx)),
                )
                .child(self.search_field(narrow, cx))
                // Tabs need the room; a rest stays to take hold of the window.
                .child(div().map(|this| match self.tabs.len() {
                    1 => this.flex_1(),
                    _ => this.flex_none().w(px(48.)),
                }));
        bar.child(div().relative().size_full().child(row))
    }

    #[cfg(unix)]
    pub fn install_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bin = debil_core::config::home().join(".local/bin");
        // The program of an AppImage is only there while it runs.
        let program = std::env::var_os("APPIMAGE").map(PathBuf::from);
        let done = program
            .map_or_else(std::env::current_exe, Ok)
            .map_err(anyhow::Error::from)
            .and_then(|program| link_command(&program, &bin));
        let note = match done {
            Ok(link) => {
                let path = std::env::var_os("PATH").unwrap_or_default();
                let found = std::env::split_paths(&path).any(|dir| dir == bin);
                let hint = match found {
                    true => "Now “debil FOLDER” opens a folder.".to_owned(),
                    false => format!("Add {} to PATH in your shell to use it.", bin.display()),
                };
                Notification::info(format!("{} was made. {hint}", link.display()))
            }
            Err(error) => Notification::error(format!("{error:#}")),
        };
        window.push_notification(note.autohide(false), cx);
    }

    pub fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dark = cx.theme().mode.is_dark();
        self.model.update(cx, |model, cx| {
            model.settings.appearance = if dark {
                Appearance::Light
            } else {
                Appearance::Dark
            };
            model.save_settings(cx);
        });
        self.apply_theme(window, cx);
    }

    fn panes(&self, ids: &[String], cx: &mut Context<Self>) -> AnyElement {
        let views: Vec<_> = ids
            .iter()
            .filter_map(|id| self.sessions.get(id).cloned())
            .collect();
        match views.as_slice() {
            [] => blank(
                IconName::Trash,
                "Session deleted",
                "This session is no longer there.",
                cx,
            )
            .into_any_element(),
            [one] => one.clone().into_any_element(),
            many => {
                let line = colors(cx).line;
                // Up to four fit next to each other; more go into a second row.
                let row = |views: &[Entity<SessionView>], n: usize| {
                    views.iter().enumerate().fold(
                        h_resizable(SharedString::from(format!("panes-{n}-{}", views.len()))),
                        |group, (i, view)| {
                            group.child(
                                resizable_panel().size_range(px(280.)..px(4000.)).child(
                                    div()
                                        .size_full()
                                        .when(i > 0, |this| this.border_l_1().border_color(line))
                                        .child(view.clone()),
                                ),
                            )
                        },
                    )
                };
                let half = if many.len() > 4 {
                    many.len().div_ceil(2)
                } else {
                    many.len()
                };
                v_flex()
                    .size_full()
                    .children(many.chunks(half).enumerate().map(|(n, views)| {
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .when(n > 0, |this| this.border_t_1().border_color(line))
                            .child(row(views, n))
                    }))
                    .into_any_element()
            }
        }
    }

    fn content(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = colors(cx);
        if self.ide {
            // Next to the editor there is room for one session, the one whose files are shown.
            let session = match self.front_id() {
                Some(id) => self.panes(&[id], cx),
                None => self.home.clone().into_any_element(),
            };
            // Panels keep their size when the window gets smaller, so a small one has its own.
            let (split, beside) = match is_small(window) {
                true => ("ide-split-small", 320.),
                false => ("ide-split", 460.),
            };
            return h_resizable(split)
                .child(
                    resizable_panel()
                        .size_range(px(320.)..px(4000.))
                        .child(self.editor.clone()),
                )
                .child(
                    resizable_panel()
                        .size(px(beside))
                        .size_range(px(320.)..px(1200.))
                        .fixed()
                        .child(
                            div()
                                .size_full()
                                .border_l_1()
                                .border_color(p.line)
                                .child(session),
                        ),
                )
                .into_any_element();
        }
        let view = |view: Option<AnyElement>| view.unwrap_or_else(|| div().into_any_element());
        match self.page() {
            Page::Home => self.home.clone().into_any_element(),
            Page::Settings => self.settings.clone().into_any_element(),
            Page::Sessions(ids) => self.panes(ids, cx),
            Page::All => view(self.all.clone().map(IntoElement::into_any_element)),
            Page::Automations => view(self.automations.clone().map(IntoElement::into_any_element)),
            Page::Wiki => view(self.wiki.clone().map(IntoElement::into_any_element)),
            Page::Codemaps => view(self.codemaps.clone().map(IntoElement::into_any_element)),
            Page::Customize => view(self.customize.clone().map(IntoElement::into_any_element)),
        }
    }

    /// Typing anywhere on a page with a message box goes into that box.
    fn typed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = event.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        let pane = self.front().map(|view| view.read(cx).root.clone());
        if !self.focus.is_focused(window) && !pane.is_some_and(|pane| pane.is_focused(window)) {
            return;
        }
        let Some(text) = event
            .keystroke
            .key_char
            .clone()
            .filter(|t| !t.trim().is_empty() && !t.chars().any(char::is_control))
        else {
            return;
        };
        let composer = match self.page() {
            Page::Home => Some(self.home.read(cx).composer.clone()),
            Page::Sessions(_) => self.front().map(|v| v.read(cx).composer.clone()),
            _ => None,
        };
        if let Some(composer) = composer {
            composer.update(cx, |composer, cx| {
                composer.focus(window, cx);
                composer
                    .input
                    .update(cx, |input, cx| input.insert(text, window, cx));
            });
            cx.stop_propagation();
        }
    }

    fn on_front(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut SessionView, &mut Window, &mut Context<SessionView>),
    ) {
        if let Some(view) = self.front() {
            view.update(cx, |view, cx| run(view, window, cx));
        }
    }
}

/// Puts a link to the program into a folder of PATH.
#[cfg(unix)]
fn link_command(program: &std::path::Path, bin: &std::path::Path) -> anyhow::Result<PathBuf> {
    use anyhow::Context as _;
    let link = bin.join("debil");
    // A link of an earlier version may be replaced, a file of somebody else not.
    match std::fs::symlink_metadata(&link) {
        Ok(old) if old.is_symlink() => std::fs::remove_file(&link)
            .with_context(|| format!("could not replace {}", link.display()))?,
        Ok(_) => anyhow::bail!(
            "{} is already there and is not a link. Move it away first.",
            link.display()
        ),
        Err(_) => std::fs::create_dir_all(bin)
            .with_context(|| format!("could not make {}", bin.display()))?,
    }
    std::os::unix::fs::symlink(program, &link)
        .with_context(|| format!("could not make {}", link.display()))?;
    Ok(link)
}

/// Asks before something is lost.
pub fn confirm(
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    ok: &'static str,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(&mut Window, &mut App) + 'static,
) {
    let red = ButtonVariant::Danger;
    question(red, title.into(), text.into(), ok, window, cx, done);
}

/// Asks before a worktree is removed.
pub fn ask_removal(
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(&mut Window, &mut App) + 'static,
) {
    confirm(
        "Remove worktree?",
        "The worktree's folder is deleted if everything in it is committed. The branch stays, and sessions in it go on in the original folder. Files that git ignores, such as .env, are copied into the repository's .git folder first, but not what tools make again, such as node_modules.",
        "Remove worktree",
        window,
        cx,
        done,
    );
}

/// Asks before work would be lost that can be saved. Enter saves it.
pub fn save_or_lose(
    (title, text): (String, String),
    (keep, lose): (&'static str, &'static str),
    window: &mut Window,
    cx: &mut App,
    save: impl Fn(&mut Window, &mut App) + 'static,
    go: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (save, go) = (Rc::new(save), Rc::new(go));
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (click, enter, go) = (save.clone(), save.clone(), go.clone());
        let lose = Button::new("lose")
            .with_variant(ButtonVariant::Danger)
            .label(lose)
            .tab_index(1)
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                go(window, cx);
            });
        let cancel = Button::new("cancel")
            .label("Cancel")
            .tab_index(2)
            .on_click(|_, window, cx| window.close_dialog(cx));
        let keep = Button::new("ok")
            .with_variant(ButtonVariant::Primary)
            .label(keep)
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                click(window, cx);
            });
        dialog
            .title(title.clone())
            .description(text.clone())
            .footer(
                DialogFooter::new()
                    .child(lose)
                    .child(div().flex_1())
                    .child(cancel)
                    .child(keep),
            )
            .on_ok(move |_, window, cx| {
                enter(window, cx);
                true
            })
    });
}

/// Asks before something that matters but loses nothing, so its button is not red.
pub fn agree(
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    ok: &'static str,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(&mut Window, &mut App) + 'static,
) {
    let plain = ButtonVariant::Primary;
    question(plain, title.into(), text.into(), ok, window, cx, done);
}

fn question(
    button: ButtonVariant,
    title: SharedString,
    text: SharedString,
    ok: &'static str,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(&mut Window, &mut App) + 'static,
) {
    let done = Rc::new(done);
    // Enter takes the button that comes first: Cancel if something would be lost.
    let first = isize::from(button != ButtonVariant::Danger);
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (click, enter) = (done.clone(), done.clone());
        let cancel = Button::new("cancel")
            .label("Cancel")
            .tab_index(first)
            .on_click(|_, window, cx| window.close_dialog(cx));
        let go = Button::new("ok")
            .with_variant(button)
            .label(ok)
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                click(window, cx);
            });
        dialog
            .title(title.clone())
            .description(text.clone())
            .footer(DialogFooter::new().child(cancel).child(go))
            .on_ok(move |_, window, cx| {
                enter(window, cx);
                true
            })
    });
}

/// Adds a workspace by its path.
pub fn add_space(model: Entity<Model>, window: &mut Window, cx: &mut App) {
    Question::new("Add workspace", "Folder, such as ~/projects/app", "Add")
        .check(no_folder)
        .ask(window, cx, move |text, _, cx| {
            model.update(cx, |model, cx| {
                if let Ok(dir) = typed_path(&text).canonicalize() {
                    model.tell(Ask::AddSpace(dir.clone()));
                    cx.notify();
                }
            })
        });
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = colors(cx);
        let ids = self.shown();
        let used = ids.iter().find(|id| {
            let view = self.sessions.get(*id);
            view.is_some_and(|view| view.read(cx).root.contains_focused(window, cx))
        });
        if let Some(id) = used.cloned() {
            self.lead = Some((ids, id));
        }
        let name = match self.ide {
            true => "Editor".to_owned(),
            false => self.title_of(self.page(), cx),
        };
        if self.named != name {
            window.set_window_title(&format!("{} — debil", visible(&name)));
            self.named = name;
        }
        let content = self.content(window, cx);
        let drop_here = matches!(self.page(), Page::Sessions(_)) && !self.ide;
        let main = div()
            .id("main")
            .size_full()
            .min_w_0()
            .bg(p.page)
            .when(drop_here, |this| {
                this.drag_over::<Dragged>(move |style, _, _, _| style.bg(p.blue.opacity(0.06)))
                    .on_drop(cx.listener(|this, dragged: &Dragged, window, cx| {
                        this.open_beside(&dragged.id, window, cx)
                    }))
            })
            .child(content);
        // The other places need the room for lists of their own.
        let sidebar = self.sidebar_open && self.place() == Place::Agents;
        let body = if sidebar {
            let width = self.model.read(cx).settings.sidebar.width;
            let model = self.model.clone();
            h_resizable("sidebar-split")
                .child(
                    resizable_panel()
                        .size(px(width.unwrap_or(288) as f32))
                        .size_range(px(220.)..px(480.))
                        .fixed()
                        .child(self.sidebar(cx)),
                )
                .child(resizable_panel().child(main))
                .on_resize(move |state, _, cx| {
                    let width = state.read(cx).sizes().first().map(|w| w.as_f32() as u32);
                    model.update(cx, |model, cx| {
                        model.settings.sidebar.width = width;
                        model.save_settings(cx);
                    });
                })
                .into_any_element()
        } else {
            main.into_any_element()
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Shell")
            .bg(p.page)
            .text_color(p.text)
            .font_family(cx.theme().font_family.clone())
            .text_sm()
            .line_height(relative(1.43))
            .on_key_down(cx.listener(Self::typed))
            .on_action(cx.listener(|this, _: &NewSessionAction, window, cx| {
                this.open(Page::Home, window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenFolder, window, cx| {
                this.open(Page::Home, window, cx);
                this.home.update(cx, |home, cx| home.browse(window, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenOnServer, window, cx| {
                this.open(Page::Home, window, cx);
                this.home
                    .update(cx, |home, cx| home.browse_server(window, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenInContainer, window, cx| {
                this.open(Page::Home, window, cx);
                this.home
                    .update(cx, |home, cx| home.browse_container(window, cx));
            }))
            .on_action(cx.listener(|this, _: &CloneRepository, window, cx| {
                this.open(Page::Home, window, cx);
                this.home
                    .update(cx, |home, cx| home.clone_repository(window, cx));
            }))
            .on_action(
                cx.listener(|this, _: &ShowSessions, window, cx| this.open(Page::All, window, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.open(Page::Settings, window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| {
                palette::open(cx.weak_entity(), &this.model.clone(), window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenFile, window, cx| this.find_file(window, cx)))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.travel(-1, window, cx)))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| this.travel(1, window, cx)))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.travel(-1, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.travel(1, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NewTab, window, cx| this.new_tab(Page::Home, window, cx)),
            )
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.cycle_tab(this.tabs.len() - 1, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &NextSession, window, cx| {
                    this.step_session(true, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &PreviousSession, window, cx| {
                this.step_session(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyLink, window, cx| {
                if let Some(id) = this.front_id() {
                    this.copy_link(&id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &MarkDone, window, cx| {
                if let Some(id) = this.front_id() {
                    this.toggle_done(&id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleSurface, window, cx| {
                this.set_ide(!this.ide, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleTerminal, window, cx| {
                if this.ide || this.front().is_none() {
                    if !this.ide {
                        this.set_ide(true, window, cx);
                    }
                    this.editor
                        .update(cx, |editor, cx| editor.toggle_terminal(window, cx));
                } else {
                    this.on_front(window, cx, |view, window, cx| {
                        view.toggle_tab(Kind::Terminal, window, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenBrowser, window, cx| {
                if this.ide {
                    let editor = this.editor.clone();
                    return editor.update(cx, |editor, cx| editor.toggle_pages(window, cx));
                }
                this.show_beside(Kind::Browser, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowExplorer, window, cx| {
                this.show_side(Side::Explorer, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowDebugger, window, cx| {
                let on = !this.ide || !this.editor.read(cx).debug_open;
                if !this.ide {
                    this.set_ide(true, window, cx);
                }
                this.editor.update(cx, |editor, cx| {
                    editor.show_debugger(on, cx)
                })
            }))
            .on_action(cx.listener(|this, _: &FindInFiles, window, cx| {
                this.show_side(Side::Search, window, cx)
            }))
            // The keyboard may be elsewhere, such as when these come from a menu.
            .on_action(cx.listener(|this, _: &GoToLine, window, cx| {
                if this.ide {
                    this.editor
                        .update(cx, |editor, cx| editor.go_to_line(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &GoToSymbol, window, cx| {
                if this.ide {
                    this.editor
                        .update(cx, |editor, cx| editor.go_to_symbol(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar_open = !this.sidebar_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| this.close_front(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleChanges, window, cx| {
                if this.ide {
                    return this
                        .editor
                        .update(cx, |editor, cx| editor.toggle_changes(window, cx));
                }
                this.on_front(window, cx, |view, window, cx| {
                    view.toggle_tab(Kind::Changes, window, cx)
                })
            }))
            .on_action(cx.listener(|this, _: &TogglePane, window, cx| {
                this.on_front(window, cx, |view, window, cx| view.toggle_pane(window, cx))
            }))
            .on_action(cx.listener(|this, _: &OpenModels, window, cx| {
                let composer = match this.page() {
                    Page::Home => Some(this.home.read(cx).composer.clone()),
                    _ => this.front().map(|v| v.read(cx).composer.clone()),
                };
                if let Some(composer) = composer {
                    composer.update(cx, |c, cx| c.open_picker(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &AddToChat, window, cx| {
                this.on_front(window, cx, |view, window, cx| view.quote(window, cx))
            }))
            .on_action(cx.listener(|this, _: &StopTurn, window, cx| {
                this.on_front(window, cx, |view, _, cx| view.stop(cx))
            }))
            .on_action(
                cx.listener(|this, _: &NextWaiting, window, cx| this.next_waiting(window, cx)),
            )
            .on_action(cx.listener(|this, to: &GoTo, window, cx| {
                if let Some(place) = Place::ALL.get(to.0) {
                    this.go(*place, window, cx);
                }
            }))
            .child(keeps_focus(self.title_bar(window, cx)))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_stretch()
                    .child(keeps_focus(self.rail(cx)).h_full())
                    .child(div().flex_1().min_w_0().h_full().child(body)),
            )
            .child(keeps_focus(self.status_bar(cx)))
    }
}

/// The frame of the window: a click there, or moving the window, leaves the keyboard where it is.
fn keeps_focus(part: impl IntoElement) -> Div {
    div()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .child(part)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn the_command_replaces_its_own_link_but_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, program) = (dir.path().join("bin"), dir.path().join("new"));
        let link = super::link_command(&dir.path().join("old"), &bin).unwrap();
        super::link_command(&program, &bin).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), program);
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "mine").unwrap();
        assert!(super::link_command(&program, &bin).is_err());
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "mine");
    }
}
