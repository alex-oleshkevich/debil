//! The panels of a session: its open files, browser, changes, progress, terminal and side chat.

use crate::android_view::AndroidView;
use crate::browser_view::BrowserView;
use crate::changes::Changes;
use crate::debugger::Apart;
use crate::editor::{Around, EditorView, short_name};
use crate::file_page::FilePage;
use crate::model::Model;
use crate::overview::Overview;
use crate::places::List;
use crate::progress::Progress;
use crate::pull_view::{PullEvent, PullView};
use crate::session_view::{SessionView, ask};
use crate::shell::Shell;
use crate::splits::{self, Layout, Look, Skin, Slot};
use crate::terminal::{self, Terminal, ToChat};
use crate::theme::{HEADER, palette};
use crate::tui_view::TuiView;
use crate::ui::*;
use crate::{CloseTab, TogglePane};
use debil_core::event::{Level, Prompt};
use debil_core::host;
use debil_core::server::Do;
use debil_core::store;
use gpui_kit::assets::IconName;
use gpui_kit::base::Placement;
use gpui_kit::base::dock::{
    DockArea, DockEvent, DockPlacement, InsertTarget, NodeId, PaneRef, PanelId,
};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// Changes of the layout come in groups. They are written down once.
const SETTLE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Overview,
    /// The list of files, which is in the column on the left and not a panel.
    Files,
    /// A file that is open. The pane knows which one has this number.
    File(u32),
    Browser,
    TerminalApp,
    Android,
    Changes,
    Pull,
    Progress,
    Terminal,
    Tests,
    Debugger,
    SideChat,
}

impl Kind {
    pub const ALL: [Kind; 12] = [
        Kind::Overview,
        Kind::Files,
        Kind::Browser,
        Kind::TerminalApp,
        Kind::Android,
        Kind::Changes,
        Kind::Pull,
        Kind::Progress,
        Kind::Terminal,
        Kind::Tests,
        Kind::Debugger,
        Kind::SideChat,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Overview => "Overview",
            Kind::Files => "Files",
            Kind::File(_) => "File",
            Kind::Browser => "Browser",
            Kind::TerminalApp => "Terminal app",
            Kind::Android => "Android",
            Kind::Changes => "Changes",
            Kind::Pull => "Pull request",
            Kind::Progress => "Progress",
            Kind::Terminal => "Terminal",
            Kind::Tests => "Tests",
            Kind::Debugger => "Debugger",
            Kind::SideChat => "Side chat",
        }
    }

    /// What tells its tab from the others.
    pub fn key(self) -> String {
        match self {
            Kind::File(number) => format!("File {number}"),
            _ => self.label().into(),
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Kind::Overview => "Tasks, changed files and use of this session",
            Kind::Files => "Browse and edit files in this workspace",
            Kind::File(_) => "A file of this workspace",
            Kind::Browser => "Browse any site in a tab on your machine",
            Kind::TerminalApp => "Try a terminal program together with the agent",
            Kind::Android => "Run apps in an emulator you share with the agent",
            Kind::Changes => "See the agent's file edits",
            Kind::Pull => "Checks and comments of the branch",
            Kind::Progress => "Understand the agent's history and actions",
            Kind::Terminal => "Open a terminal that belongs to this session",
            Kind::Tests => "Run the tests and let the agent fix what fails",
            Kind::Debugger => "Stop a program at a line and look into it",
            Kind::SideChat => "Ask questions without interrupting main agent",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Kind::Overview => IconName::LayoutList,
            Kind::Files => IconName::Folder,
            Kind::File(_) => IconName::FileCode,
            Kind::Browser => IconName::Globe,
            Kind::TerminalApp => IconName::AppWindow,
            Kind::Android => IconName::Smartphone,
            Kind::Changes => IconName::Diff,
            Kind::Pull => IconName::GitPullRequest,
            Kind::Progress => IconName::TextSearch,
            Kind::Terminal => IconName::SquareTerminal,
            Kind::Tests => IconName::FlaskConical,
            Kind::Debugger => IconName::Bug,
            Kind::SideChat => IconName::MessageCircle,
        }
    }

    /// Belongs below the others, over their whole width.
    pub fn is_low(self) -> bool {
        matches!(self, Kind::Terminal | Kind::Tests | Kind::Debugger)
    }
}

/// Of ten parts of the height, those of what is below.
const LOW: f32 = 3.6;

/// The tabs beside each session, for the next start.
#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
struct SavedPanes(BTreeMap<String, SavedPane>);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct SavedPane {
    tabs: Vec<Kind>,
    active: Option<Kind>,
    /// How they are split. Without it all are in one group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layout: Option<Layout>,
    /// Those out of sight, which keep their place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hidden: Vec<Kind>,
    /// The files of the tabs, by their numbers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    files: BTreeMap<u32, PathBuf>,
}

impl SavedPane {
    fn layout(self) -> Option<Layout> {
        // Earlier versions had one group only, also for the terminal.
        let one = low_apart(self.tabs, self.active);
        let layout = self.layout.unwrap_or(one);
        let mut seen = NOT_KEPT.to_vec();
        let lost = |kind: &Kind| matches!(kind, Kind::File(n) if !self.files.contains_key(n));
        seen.extend(layout.kinds().into_iter().filter(lost));
        layout.cleaned(&mut seen)
    }
}

/// A side chat is a conversation of its own, which would begin anew. The list of files was a
/// panel in earlier versions.
const NOT_KEPT: [Kind; 2] = [Kind::SideChat, Kind::Files];

/// All of them in one group, except for those that belong below it.
fn low_apart(tabs: Vec<Kind>, active: Option<Kind>) -> Layout {
    let (low, high): (Vec<_>, Vec<_>) = tabs.into_iter().partition(|kind| kind.is_low());
    let group = |tabs: Vec<Kind>| {
        let active = active.filter(|kind| tabs.contains(kind));
        Layout::Tabs { tabs, active }
    };
    if low.is_empty() || high.is_empty() {
        return group([high, low].concat());
    }
    Layout::Split {
        down: true,
        sizes: vec![1000. - LOW * 100., LOW * 100.],
        parts: vec![group(high), group(low)],
    }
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
    /// Where the panels are. Made with the first one.
    dock: Option<Entity<DockArea>>,
    slots: Vec<Entity<Slot>>,
    /// The group that had the keyboard last.
    last: Rc<Cell<Option<NodeId>>>,
    /// The group somebody chose for the panel that is being opened.
    chosen: Option<NodeId>,
    /// The tab that is being dragged, and where it was.
    dragged: Rc<Cell<Option<(Kind, NodeId, usize)>>>,
    /// The panel that was just opened, and so is up to date.
    fresh: Option<Kind>,
    overview: Option<Entity<Overview>>,
    files: Option<Entity<EditorView>>,
    /// The files that have a tab, and what is in the tabs that were seen.
    paths: BTreeMap<u32, PathBuf>,
    pages: BTreeMap<u32, Entity<FilePage>>,
    browser: Option<Entity<BrowserView>>,
    app: Option<Entity<TuiView>>,
    android: Option<Entity<AndroidView>>,
    /// Whether an agent used the terminal app and the emulator when the tabs were told last.
    used: [bool; 2],
    changes: Option<Entity<Changes>>,
    pull: Option<Entity<PullView>>,
    progress: Option<Entity<Progress>>,
    terminal: Option<Entity<Terminal>>,
    tests: Option<Entity<Apart>>,
    debugger: Option<Entity<Apart>>,
    side: Option<Entity<SessionView>>,
    /// The server makes a side chat. These questions wait for it.
    coming: Option<Vec<Prompt>>,
    _save: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Pane {
    pub fn new(
        id: String,
        model: Entity<Model>,
        shell: WeakEntity<Shell>,
        session: WeakEntity<SessionView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.on_app_quit(|this, cx| {
                this.save(cx);
                async {}
            }),
            cx.on_release(|this, cx| this.save(cx)),
        ];
        Self {
            id,
            model,
            shell,
            session,
            dock: None,
            slots: vec![],
            last: Rc::default(),
            chosen: None,
            dragged: Rc::default(),
            fresh: None,
            overview: None,
            files: None,
            paths: BTreeMap::new(),
            pages: BTreeMap::new(),
            browser: None,
            app: None,
            android: None,
            used: [false; 2],
            changes: None,
            pull: None,
            progress: None,
            terminal: None,
            tests: None,
            debugger: None,
            side: None,
            coming: None,
            _save: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    // ---- Where the panels are ----

    fn slot(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) -> Entity<Slot> {
        if let Some(slot) = self.slot_of(kind, cx) {
            return slot;
        }
        let (pane, model) = (cx.weak_entity(), self.model.clone());
        let slot = cx.new(|cx| Slot::new(kind, pane, &model, window, cx));
        self.slots.push(slot.clone());
        slot
    }

    fn slot_of(&self, kind: Kind, cx: &App) -> Option<Entity<Slot>> {
        let found = self.slots.iter().find(|slot| slot.read(cx).kind == kind);
        found.cloned()
    }

    pub fn kind_of(&self, id: PanelId, cx: &App) -> Option<Kind> {
        let slot = self.slots.iter().find(|slot| panel(slot) == id);
        slot.map(|slot| slot.read(cx).kind)
    }

    pub fn area(&self) -> Option<Entity<DockArea>> {
        self.dock.clone()
    }

    /// The panels as they were at the last end, unless they are here already.
    fn dock(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<DockArea> {
        if let Some(dock) = &self.dock {
            return dock.clone();
        }
        let look = Look(Rc::new(Skin {
            pane: cx.weak_entity(),
            session: self.session.clone(),
            last: self.last.clone(),
            dragged: self.dragged.clone(),
            scrolls: Rc::default(),
        }));
        let dock = cx.new(|cx| {
            let mut dock = DockArea::new("panels", None, window, cx).with_renderer(Rc::new(look));
            dock.set_center_emptiable(true, window, cx);
            dock
        });
        self.dock = Some(dock.clone());
        let file = self.model.read(cx).store.root.join("panes.json");
        let saved: SavedPanes = store::read_json(&file).unwrap_or_default();
        let saved = saved.0.get(&self.id).cloned().unwrap_or_default();
        let hidden = saved.hidden.clone();
        self.paths.extend(saved.files.clone());
        if let Some(layout) = saved.layout() {
            self.arrange(&layout, window, cx);
            for slot in &self.slots {
                let hide = hidden.contains(&slot.read(cx).kind);
                slot.update(cx, |slot, _| slot.hidden = hide);
            }
            self.show_some(cx);
        }
        let there = |n: &u32| self.slots.iter().any(|slot| slot.read(cx).kind == Kind::File(*n));
        self.paths.retain(|n, _| there(n));
        let changed = cx.subscribe_in(&dock, window, |this, _, event, window, cx| {
            if matches!(event, DockEvent::LayoutChanged) {
                this.save_soon(window, cx);
                this.dropped(window, cx);
                cx.notify();
            }
        });
        self._subscriptions.push(changed);
        dock
    }

    fn arrange(&mut self, layout: &Layout, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dock) = self.dock.clone() else {
            return;
        };
        let layout = layout.build(&mut |kind| self.slot(kind, window, cx));
        dock.update(cx, |dock, cx| dock.set_center(layout, window, cx));
    }

    /// If everything is out of sight, there would be nothing to click on.
    fn show_some(&self, cx: &mut Context<Self>) {
        if self.is_empty(cx) {
            for slot in &self.slots {
                slot.update(cx, |slot, _| slot.hidden = false);
            }
        }
    }

    fn groups(&self, cx: &App) -> Vec<splits::Group> {
        let dock = self.dock.as_ref();
        dock.map_or(vec![], |dock| splits::groups(dock.read(cx), cx))
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.groups(cx).is_empty()
    }

    fn only_overview(&self, cx: &App) -> bool {
        let mut panels = self.groups(cx).into_iter().flat_map(|group| group.panels);
        panels.all(|id| self.kind_of(id, cx) == Some(Kind::Overview))
    }

    /// Whether the panel is in front in its group, and not behind one that fills the window.
    pub fn shows(&self, kind: Kind, cx: &App) -> bool {
        let Some(id) = self.slot_of(kind, cx).map(|slot| panel(&slot)) else {
            return false;
        };
        let filled = self.dock.as_ref().and_then(|d| d.read(cx).zoomed_group());
        self.groups(cx)
            .iter()
            .any(|group| group.front == id && filled.is_none_or(|node| node == group.node))
    }

    /// Whether this panel is in front and there is no other group.
    pub fn alone(&self, kind: Kind, cx: &App) -> bool {
        self.groups(cx).len() == 1 && self.shows(kind, cx)
    }

    /// The group for new tabs: the one that had the keyboard last.
    fn target(&self, cx: &App) -> Option<splits::Group> {
        let mut groups = self.groups(cx);
        let last = self.last.get();
        let at = groups.iter().position(|group| Some(group.node) == last);
        (!groups.is_empty()).then(|| groups.swap_remove(at.unwrap_or(0)))
    }

    /// The panel that has the keyboard, or had it last.
    fn front(&self, cx: &App) -> Option<Kind> {
        self.kind_of(self.target(cx)?.front, cx)
    }

    /// Where a new panel goes if nobody chose a place: below the others, or among those above.
    fn home_of(&self, kind: Kind, cx: &App) -> Option<InsertTarget> {
        let dock = self.dock.as_ref()?.read(cx);
        let root = dock.layout(DockPlacement::Center)?.root().id();
        let groups = self.groups(cx);
        let fits = |group: &&splits::Group| {
            let mut kinds = group.panels.iter().filter_map(|id| self.kind_of(*id, cx));
            kinds.all(Kind::is_low) == kind.is_low()
        };
        let last = self.target(cx)?;
        let found = Some(&last).filter(fits).or(groups.iter().find(fits));
        if let Some(group) = found {
            return Some(InsertTarget::Tabs {
                node: group.node,
                ix: None,
                activate: true,
            });
        }
        let height = match dock.bounds().size.height {
            // Not drawn yet.
            height if height < px(200.) => px(700.),
            height => height,
        };
        let (placement, share) = match kind.is_low() {
            true => (Placement::Bottom, LOW),
            false => (Placement::Top, 10. - LOW),
        };
        Some(InsertTarget::Split {
            node: root,
            placement,
            size: Some(height * (share / 10.)),
        })
    }

    /// Puts a panel into a group unless it has a place. The others stay as they are.
    fn place(
        &mut self,
        kind: Kind,
        front: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dragged.set(None);
        let dock = self.dock(window, cx);
        let to = match self.chosen.take() {
            Some(node) => Some(InsertTarget::Tabs {
                node,
                ix: None,
                activate: true,
            }),
            None => self.home_of(kind, cx),
        };
        let before = self.groups(cx);
        let (known, slot) = (self.slot_of(kind, cx), self.slot(kind, window, cx));
        let id = panel(&slot);
        slot.update(cx, |slot, cx| {
            if std::mem::take(&mut slot.hidden) {
                cx.notify();
            }
        });
        dock.update(cx, |dock, cx| {
            let node = |dock: &DockArea| {
                let tree = dock.layout(DockPlacement::Center)?;
                tree.find_panel_node(id)
            };
            if known.is_none() {
                dock.add_panel(slot, DockPlacement::Center, None, window, cx);
                // The library has put it into some group, which may be the right one.
                let there = |to: &InsertTarget| match to {
                    InsertTarget::Tabs { node: to, .. } => node(dock) == Some(*to),
                    InsertTarget::Split { .. } => false,
                };
                if let Some(to) = to.filter(|to| !there(to)) {
                    dock.move_panel(id, to, window, cx);
                }
            }
            let own = node(dock);
            for group in before.iter().filter(|g| !front || Some(g.node) != own) {
                dock.select_panel(group.front, window, cx);
            }
            if front {
                dock.select_panel(id, window, cx);
                if dock.zoomed_group().is_some_and(|node| Some(node) != own) {
                    dock.set_zoomed_out(window, cx);
                }
            }
            cx.notify();
        });
        self.save_soon(window, cx);
    }

    /// The next tab goes to this group.
    pub fn aim(&mut self, node: Option<NodeId>) {
        self.last.set(node.or(self.last.get()));
    }

    /// Opens a panel as a tab of this group.
    pub fn open_in(
        &mut self,
        kind: Kind,
        node: NodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last.set(Some(node));
        self.chosen = Some(node);
        self.pick(kind, window, cx);
        self.chosen = None;
    }

    /// Opens a panel to the right of this group, or brings it there.
    pub fn open_beside(
        &mut self,
        kind: Kind,
        node: NodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last.set(Some(node));
        let before = self.groups(cx).into_iter().find(|g| g.node == node);
        self.open(kind, window, cx);
        let (Some(dock), Some(slot)) = (self.dock.clone(), self.slot_of(kind, cx)) else {
            return;
        };
        let id = panel(&slot);
        if let Some(before) = before.filter(|group| group.panels != [id]) {
            dock.update(cx, |dock, cx| {
                dock.split_at(node, id, Placement::Right, window, cx);
                if before.front != id {
                    dock.select_panel(before.front, window, cx);
                }
            });
        }
        self.follow(kind, window, cx);
    }

    /// Takes a tab out of its group, into one of its own next to it.
    pub fn split(
        &mut self,
        kind: Kind,
        to: Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(dock), Some(slot)) = (self.dock.clone(), self.slot_of(kind, cx)) else {
            return;
        };
        let id = panel(&slot);
        let groups = self.groups(cx);
        let Some(group) = groups.iter().find(|group| group.panels.contains(&id)) else {
            return;
        };
        if group.panels.len() < 2 {
            let text = "This tab is alone. Open another one, or use the button to the right.";
            return self
                .model
                .update(cx, |model, cx| model.message(Level::Info, text, cx));
        }
        dock.update(cx, |dock, cx| {
            dock.set_zoomed_out(window, cx);
            dock.split_at(group.node, id, to, window, cx);
        });
        self.follow(kind, window, cx);
    }

    /// The same for the tab in front.
    pub fn split_front(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(kind) = self.front(cx) {
            self.split(kind, Placement::Right, window, cx);
        }
    }

    /// The keyboard and new tabs go where this panel is now.
    fn follow(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.dragged.set(None);
        let Some(slot) = self.slot_of(kind, cx) else {
            return;
        };
        let id = panel(&slot);
        let groups = self.groups(cx);
        let group = groups.iter().find(|group| group.panels.contains(&id));
        self.last.set(group.map(|group| group.node));
        slot.read(cx).focus.clone().focus(window, cx);
        self.enter(kind, window, cx);
        cx.notify();
    }

    /// The keyboard goes with a tab that was dragged somewhere else.
    fn dropped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, node, ix)) = self.dragged.get() else {
            return;
        };
        let Some((dock, slot)) = self.dock.as_ref().zip(self.slot_of(kind, cx)) else {
            return;
        };
        let id = panel(&slot);
        let mut now = None;
        if let Some(tree) = dock.read(cx).layout(DockPlacement::Center) {
            tree.root().walk(&mut |place| {
                if let PaneRef::Tabs { panels, .. } = place.kind() {
                    let at = panels.iter().position(|other| *other == id);
                    now = now.or(at.map(|at| (place.id(), at)));
                }
            });
        }
        // Not yet, if something else changed.
        if now.is_some_and(|now| now != (node, ix)) {
            self.follow(kind, window, cx);
        }
    }

    /// All panels in one group again, and the terminal below.
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.front(cx);
        let Some(dock) = self.dock.clone() else {
            return;
        };
        let mut tabs: Vec<_> = Vec::new();
        if let Some(tree) = dock.read(cx).layout(DockPlacement::Center) {
            tabs.extend(tree.panels().filter_map(|id| self.kind_of(id, cx)));
        }
        for slot in &self.slots {
            slot.update(cx, |slot, _| slot.hidden = false);
        }
        dock.update(cx, |dock, cx| dock.set_zoomed_out(window, cx));
        let layout = low_apart(tabs, front);
        self.arrange(&layout, window, cx);
        self.last.set(None);
        cx.notify();
    }

    /// One group instead of all of them, and of the conversation.
    pub fn fill(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dock) = self.dock.clone() else {
            return;
        };
        self.pick(kind, window, cx);
        let id = self.slot_of(kind, cx).map(|slot| panel(&slot));
        let groups = self.groups(cx);
        let group = groups.iter().find(|group| Some(group.front) == id);
        if let Some(group) = group {
            dock.update(cx, |dock, cx| dock.set_zoomed_in(group.node, window, cx));
        }
        self.cover(true, cx);
    }

    pub fn unfill(&mut self, _: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.unzoom(window, cx);
        self.cover(false, cx);
    }

    pub fn unzoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dock) = &self.dock {
            dock.update(cx, |dock, cx| dock.set_zoomed_out(window, cx));
        }
    }

    fn cover(&self, on: bool, cx: &mut Context<Self>) {
        let _ = self.session.update(cx, |session, cx| {
            session.pane_full = on;
            cx.notify();
        });
    }

    /// Takes a panel out of sight if there are others to see. Returns whether it did.
    pub fn hide(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(slot) = self.slot_of(kind, cx).filter(|_| self.groups(cx).len() > 1) else {
            return false;
        };
        self.unzoom(window, cx);
        slot.update(cx, |slot, cx| {
            slot.hidden = true;
            cx.notify();
        });
        if let Some(dock) = &self.dock {
            dock.update(cx, |_, cx| cx.notify());
        }
        // Another tab of the group may be in front now, which was not open yet.
        for id in self.groups(cx).iter().map(|group| group.front) {
            if let Some(kind) = self.kind_of(id, cx) {
                self.build(kind, window, cx);
            }
        }
        self.save_soon(window, cx);
        cx.notify();
        true
    }

    /// Gives the keyboard to the panel that had it last.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(kind) = self.front(cx) {
            self.follow(kind, window, cx);
        }
    }

    /// Whether the keyboard is on a panel itself, not on something in it.
    pub fn is_idle(&self, window: &Window, cx: &App) -> bool {
        let mut slots = self.slots.iter();
        slots.any(|slot| slot.read(cx).focus.is_focused(window))
    }

    /// Opens the panels that were beside this session before. The keyboard stays where it is.
    pub fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock(window, cx);
        if self.is_empty(cx) {
            let focused = window.focused(cx);
            self.open(Kind::Overview, window, cx);
            if let Some(focused) = focused {
                focused.focus(window, cx);
            }
        }
        cx.notify();
    }

    fn save_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._save = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |this, cx| this.save(cx));
        });
    }

    fn save(&self, cx: &App) {
        let Some(dock) = &self.dock else { return };
        let file = self.model.read(cx).store.root.join("panes.json");
        let mut saved: SavedPanes = store::read_json(&file).unwrap_or_default();
        let layout = Layout::of(&dock.read(cx).dump(cx).center);
        let layout = layout.cleaned(&mut NOT_KEPT.to_vec());
        let slots = self.slots.iter().map(|slot| slot.read(cx));
        let now = SavedPane {
            tabs: layout.as_ref().map(Layout::kinds).unwrap_or_default(),
            active: self.front(cx),
            hidden: slots.filter(|s| s.hidden).map(|s| s.kind).collect(),
            // One group needs no more than its tabs, unless it would come back as two.
            layout: layout.filter(|layout| match layout {
                Layout::Split { .. } => true,
                Layout::Tabs { tabs, .. } => tabs.iter().any(|kind| kind.is_low()),
            }),
            // A name that is not text would keep all of it from being written.
            files: (self.paths.iter())
                .filter(|(_, path)| path.to_str().is_some())
                .map(|(n, path)| (*n, path.clone()))
                .collect(),
        };
        if saved.0.get(&self.id) == Some(&now) {
            return;
        }
        // Those of deleted sessions are of no use.
        let model = self.model.read(cx);
        saved.0.retain(|id, _| model.session(id).is_some());
        saved.0.insert(self.id.clone(), now);
        if let Err(error) = store::write_json(&file, &saved) {
            log::warn!("the panels were not saved: {error:#}");
        }
    }

    // ---- What they show ----

    /// Files of this session with edits that are not saved.
    pub fn unsaved(&self, cx: &App) -> usize {
        self.files.as_ref().map_or(0, |f| f.read(cx).unsaved())
    }

    pub fn files(&self) -> Option<Entity<EditorView>> {
        self.files.clone()
    }

    /// Brings a panel to the front, and the keyboard to it if there is something to type into.
    pub fn open(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if kind == Kind::Files {
            let shell = self.shell.clone();
            // The window looks into this pane.
            return window.defer(cx, move |window, cx| {
                let _ = shell.update(cx, |shell, cx| shell.show_list(List::Files, window, cx));
            });
        }
        if kind.is_low() && self.chosen.is_none() {
            self.dock(window, cx);
            // Alone it would have the whole height.
            if self.slots.is_empty() {
                self.open(Kind::Overview, window, cx);
            }
        }
        self.build(kind, window, cx);
        self.place(kind, true, window, cx);
        self.fresh = Some(kind);
        self.refresh(kind, window, cx);
        match kind {
            Kind::Browser | Kind::TerminalApp | Kind::Android | Kind::Terminal => {
                self.enter(kind, window, cx)
            }
            _ => {}
        }
        cx.notify();
    }

    /// The same by hand: the keyboard goes there in any case.
    pub fn pick(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.open(kind, window, cx);
        self.follow(kind, window, cx);
    }

    /// Gives the keyboard to what a panel shows.
    pub fn enter(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            Kind::Browser => {
                if let Some(view) = self.browser.clone() {
                    view.update(cx, |view, cx| view.focus(window, cx));
                }
            }
            Kind::TerminalApp => {
                if let Some(view) = self.app.clone() {
                    view.update(cx, |view, cx| view.focus(window, cx));
                }
            }
            Kind::Android => {
                if let Some(view) = self.android.clone() {
                    view.update(cx, |view, cx| view.focus(window, cx));
                }
            }
            Kind::Terminal => {
                if let Some(terminal) = self.terminal.clone() {
                    terminal.update(cx, |terminal, cx| terminal.focus(window, cx));
                }
            }
            Kind::SideChat => {
                if let Some(side) = self.side.clone() {
                    side.update(cx, |side, cx| side.focus(window, cx));
                }
            }
            Kind::File(n) => {
                if let Some((files, path)) = self.files.clone().zip(self.paths.get(&n)) {
                    files.update(cx, |files, cx| files.enter_file(path, window, cx));
                }
            }
            _ => {}
        }
    }

    /// A panel came to the front, such as when the one before it was closed.
    pub fn wake(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.build(kind, window, cx);
        if self.fresh.take() != Some(kind) {
            self.refresh(kind, window, cx);
        }
        cx.notify();
    }

    fn refresh(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            Kind::Changes => {
                if let Some(changes) = &self.changes {
                    changes.update(cx, |changes, cx| changes.refresh(cx));
                }
            }
            Kind::Pull => {
                if let Some(view) = &self.pull {
                    view.update(cx, |view, cx| view.look(window, cx));
                }
            }
            Kind::SideChat => {
                if let Some(id) = self.side.as_ref().map(|side| side.read(cx).id.clone()) {
                    self.model.read(cx).mark_read(&id);
                }
            }
            _ => {}
        }
    }

    /// Makes what a panel shows, unless it is there.
    fn build(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let (id, model, session) = (self.id.clone(), self.model.clone(), self.session.clone());
        match kind {
            Kind::Overview => {
                self.overview
                    .get_or_insert_with(|| cx.new(|cx| Overview::new(id, model, session, cx)));
            }
            Kind::Files => {}
            Kind::File(n) => {
                let Some(path) = self.paths.get(&n).cloned() else {
                    return;
                };
                let files = self.editor(window, cx);
                files.update(cx, |files, cx| files.bring_back(&path, window, cx));
                self.pages
                    .entry(n)
                    .or_insert_with(|| cx.new(|cx| FilePage::new(files, path, cx)));
            }
            Kind::Browser => drop(self.browser(window, cx)),
            Kind::TerminalApp => drop(self.app(window, cx)),
            Kind::Android => drop(self.android(window, cx)),
            Kind::Changes => {
                self.changes.get_or_insert_with(|| {
                    cx.new(|cx| Changes::new(id, model, session, window, cx))
                });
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
            }
            Kind::Progress => {
                self.progress
                    .get_or_insert_with(|| cx.new(|cx| Progress::new(id, model, cx)));
            }
            Kind::Terminal => drop(self.terminal(cx)),
            Kind::Tests | Kind::Debugger => {
                let files = self.editor(window, cx);
                files.update(cx, |files, cx| files.show_debugger(true, cx));
                let tests = kind == Kind::Tests;
                let place = match tests {
                    true => &mut self.tests,
                    false => &mut self.debugger,
                };
                place.get_or_insert_with(|| cx.new(|cx| Apart::new(files, tests, cx)));
            }
            Kind::SideChat => self.open_side(false, window, cx),
        }
        if let Some(slot) = self.slot_of(kind, cx) {
            slot.update(cx, |_, cx| cx.notify());
        }
    }

    pub fn content(&self, kind: Kind) -> Option<AnyElement> {
        fn drawn<V: Render>(view: &Option<Entity<V>>) -> Option<AnyElement> {
            Some(view.clone()?.into_any_element())
        }
        match kind {
            Kind::Overview => drawn(&self.overview),
            Kind::Files => None,
            Kind::File(n) => drawn(&self.pages.get(&n).cloned()),
            Kind::Browser => drawn(&self.browser),
            Kind::TerminalApp => drawn(&self.app),
            Kind::Android => drawn(&self.android),
            Kind::Changes => drawn(&self.changes),
            Kind::Pull => drawn(&self.pull),
            Kind::Progress => drawn(&self.progress),
            Kind::Terminal => {
                let terminal = drawn(&self.terminal)?;
                Some(div().size_full().p_2().child(terminal).into_any_element())
            }
            Kind::Tests => drawn(&self.tests),
            Kind::Debugger => drawn(&self.debugger),
            Kind::SideChat => drawn(&self.side),
        }
    }

    /// Whether the agent has its hands on what the panel shows.
    pub fn is_used(&self, kind: Kind, cx: &App) -> bool {
        let model = self.model.read(cx);
        match kind {
            Kind::TerminalApp => {
                let works = || model.session(&self.id).is_some_and(|s| s.is_working());
                let look = model.tui.look(&self.id);
                look.is_some_and(|look| look.used && !look.taken && look.end.is_none()) && works()
            }
            Kind::Android => {
                let screen = model.android.screen(&self.id);
                screen.is_some_and(|screen| screen.used && !screen.taken)
            }
            _ => false,
        }
    }

    /// Draws the tabs again if an agent began to use something or is done with it. The screens
    /// change many times in a second, and mostly in nothing that the tabs show.
    pub fn sign_used(&mut self, cx: &mut Context<Self>) {
        let now = [Kind::TerminalApp, Kind::Android].map(|kind| self.is_used(kind, cx));
        if std::mem::replace(&mut self.used, now) != now {
            cx.notify();
        }
    }

    /// The files of the session. They are also behind the column on the left, the tests and the
    /// debugger, so they stay when the last tab of a file is closed.
    pub fn editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<EditorView> {
        if let Some(files) = &self.files {
            return files.clone();
        }
        let (id, model, session) = (self.id.clone(), self.model.clone(), self.session.clone());
        let files = cx.new(|cx| {
            let mut view = EditorView::new(model, Some(session), true, window, cx);
            view.watch_changes(Some(id), cx);
            view
        });
        let asked = cx.subscribe_in(&files, window, |this, _, what: &Around, window, cx| {
            let (session, shell, what) = (this.session.clone(), this.shell.clone(), what.clone());
            // The session looks into this pane, and the window into the session.
            window.defer(cx, move |window, cx| {
                let _ = match what {
                    Around::Found => {
                        shell.update(cx, |shell, cx| shell.show_list(List::Search, window, cx))
                    }
                    what => session.update(cx, |session, cx| session.around(what, window, cx)),
                };
            });
        });
        asked.detach();
        // Tabs that are not in front change, too, such as when a file is gone.
        cx.observe(&files, |_, _, cx| cx.notify()).detach();
        self.files = Some(files.clone());
        self.point_files(cx);
        files
    }

    fn app(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TuiView> {
        let (id, model, session) = (self.id.clone(), self.model.clone(), self.session.clone());
        let new = || cx.new(|cx| TuiView::new(id, model, into_message(session), window, cx));
        self.app.get_or_insert_with(new).clone()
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

    /// Adds the tab of something an agent began to use. In front only if the pane was not in use,
    /// or if nothing but the overview is there and it is a screen to watch.
    pub fn offer(&mut self, kind: Kind, front: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.build(kind, window, cx);
        self.dock(window, cx);
        let screen = matches!(kind, Kind::Browser | Kind::TerminalApp | Kind::Android);
        let front = front || self.is_empty(cx) || screen && self.only_overview(cx);
        self.place(kind, front, window, cx);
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

    pub fn close(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.dragged.set(None);
        match kind {
            Kind::Overview => self.overview = None,
            Kind::Files => return,
            Kind::File(n) => {
                if let Some((files, path)) = self.files.clone().zip(self.paths.get(&n)) {
                    // Changes that are not saved are asked about first. The tab goes after that.
                    if files.update(cx, |files, cx| files.close_tab(path, window, cx)) {
                        return;
                    }
                }
            }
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
                self.model.read(cx).tui.close(&self.id);
            }
            Kind::Android => {
                self.android = None;
                self.model.read(cx).android.leave(&self.id);
            }
            Kind::Changes => self.changes = None,
            Kind::Pull => self.pull = None,
            Kind::Progress => self.progress = None,
            Kind::Terminal => self.terminal = None,
            Kind::Tests | Kind::Debugger => {
                match kind {
                    Kind::Tests => self.tests = None,
                    _ => self.debugger = None,
                }
                let left = self.tests.is_some() || self.debugger.is_some();
                if let Some(files) = self.files.clone().filter(|_| !left) {
                    files.update(cx, |files, cx| files.show_debugger(false, cx));
                }
            }
            Kind::SideChat => self.side = None,
        }
        self.take_away(kind, window, cx);
    }

    /// Takes the tab itself away, and gives the keyboard to what comes next.
    fn take_away(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if let Kind::File(n) = kind {
            self.paths.remove(&n);
            self.pages.remove(&n);
        }
        let slot = self.slot_of(kind, cx);
        let had = (slot.as_ref())
            .is_some_and(|slot| slot.read(cx).focus.contains_focused(window, cx));
        if let (Some(slot), Some(dock)) = (slot, self.dock.clone()) {
            let filled = dock.read(cx).is_zoomed();
            // The library hands the keyboard on to the next panel.
            dock.update(cx, |dock, cx| {
                dock.remove_panel(slot.clone(), window, cx);
                cx.notify();
            });
            self.slots.retain(|other| *other != slot);
            self.show_some(cx);
            if filled && !dock.read(cx).is_zoomed() {
                self.cover(false, cx);
            }
        }
        if had && self.is_empty(cx) {
            let session = self.session.clone();
            window.defer(cx, move |window, cx| {
                let _ = session.update(cx, |session, cx| session.focus(window, cx));
            });
        }
        self.save_soon(window, cx);
        cx.notify();
    }

    /// Closes the panel with the keyboard.
    fn close_front(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut slots = self.slots.iter().map(|slot| slot.read(cx));
        let front = slots.find(|slot| slot.focus.contains_focused(window, cx));
        let Some(kind) = front.map(|slot| slot.kind) else {
            return cx.propagate();
        };
        self.close(kind, window, cx);
    }

    // ---- The tabs of files ----

    fn file_kind(&self, path: &Path) -> Option<Kind> {
        let (n, _) = self.paths.iter().find(|(_, other)| *other == path)?;
        Some(Kind::File(*n))
    }

    pub fn path(&self, kind: Kind) -> Option<&Path> {
        match kind {
            Kind::File(n) => self.paths.get(&n).map(PathBuf::as_path),
            _ => None,
        }
    }

    /// Gives a file its tab, unless it has one.
    pub fn show_file(
        &mut self,
        path: PathBuf,
        front: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The numbers of the last start have to be known first.
        self.dock(window, cx);
        let kind = self.file_kind(&path).unwrap_or_else(|| {
            let last = self.paths.last_key_value().map_or(0, |(n, _)| *n);
            self.paths.insert(last + 1, path);
            Kind::File(last + 1)
        });
        match front {
            true => self.open(kind, window, cx),
            false => self.offer(kind, false, window, cx),
        }
    }

    /// Keeps the tab of a file up to date with the file.
    pub fn file_changed(&mut self, what: Around, window: &mut Window, cx: &mut Context<Self>) {
        match what {
            Around::Read(path) => {
                let Some(kind) = self.file_kind(&path) else {
                    return;
                };
                // Someone went to the tab while there was nothing to write in.
                let slot = self.slot_of(kind, cx);
                if slot.is_some_and(|slot| slot.read(cx).focus.is_focused(window)) {
                    self.enter(kind, window, cx);
                }
            }
            Around::Closed(path) => {
                if let Some(kind) = self.file_kind(&path) {
                    self.take_away(kind, window, cx);
                }
            }
            Around::Moved(from, to) => {
                let Some(Kind::File(n)) = self.file_kind(&from) else {
                    return;
                };
                if let Some(page) = self.pages.get(&n) {
                    page.update(cx, |page, _| page.path = to.clone());
                }
                self.paths.insert(n, to);
                self.save_soon(window, cx);
                cx.notify();
            }
            _ => {}
        }
    }

    /// The name of a tab, what more there is to say about it, and whether it has changes that
    /// are not saved or something is wrong with it.
    pub fn title(&self, kind: Kind, cx: &App) -> Title {
        let Some(path) = self.path(kind) else {
            return Title {
                name: kind.label().into(),
                ..Default::default()
            };
        };
        let files = self.files.as_ref().map(|files| files.read(cx));
        let file = files.and_then(|files| files.open.iter().find(|f| f.path == path));
        let wrong = file.and_then(|file| file.hint());
        Title {
            name: visible(&short_name(path, self.paths.values().map(PathBuf::as_path))).into(),
            unsaved: file.is_some_and(|file| file.dirty),
            wrong: wrong.is_some(),
            hint: Some(wrong.unwrap_or_else(|| host::shown(path)).into()),
        }
    }

    /// Closes other files in the group of this one: all of them, or those to the right. Files
    /// with changes that are not saved stay.
    pub fn close_files(
        &mut self,
        kind: Kind,
        right: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.slot_of(kind, cx).map(|slot| panel(&slot));
        let groups = self.groups(cx);
        let group = groups.iter().find(|g| g.panels.iter().any(|p| Some(*p) == id));
        let Some((group, files)) = group.zip(self.files.clone()) else {
            return;
        };
        let kinds = group.panels.iter().filter_map(|id| self.kind_of(*id, cx));
        let mut kinds: Vec<_> = kinds.collect();
        let own = kinds.iter().position(|other| *other == kind);
        kinds.drain(..own.filter(|_| right).map_or(0, |at| at + 1));
        kinds.retain(|other| {
            let path = self.path(*other).filter(|_| *other != kind);
            path.is_some_and(|path| files.read(cx).is_saved(path))
        });
        self.pick(kind, window, cx);
        for kind in kinds {
            self.close(kind, window, cx);
        }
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
        let files = self.editor(window, cx);
        files.update(cx, |files, cx| {
            files.open_file(path.into(), line, window, cx)
        });
    }

    pub fn open_side(&mut self, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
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
        if self.front(cx) == Some(Kind::SideChat) {
            side.update(cx, |side, cx| side.focus(window, cx));
        }
        self.side = Some(side);
        cx.notify();
    }

    /// The side chat, while it can be seen.
    pub fn side_id(&self, cx: &App) -> Option<String> {
        let side = self.side.as_ref()?;
        (self.shows(Kind::SideChat, cx)).then(|| side.read(cx).id.clone())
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
                    .on_click(cx.listener(move |this, _, window, cx| this.pick(kind, window, cx)))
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

    /// What is above the list of panels while none is open.
    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let session = self.session.clone();
        let view = cx.weak_entity();
        h_flex()
            .flex_none()
            .w_full()
            .h(HEADER)
            .border_b_1()
            .border_color(p.line)
            .bg(p.chrome)
            .px(px(6.))
            .gap_1()
            .child(
                quiet("add-tab", cx)
                    .icon(IconName::Plus)
                    .tooltip("Open a tab")
                    .dropdown_menu(move |menu, _, _| {
                        let view = view.clone();
                        let menu = splits::find_file(menu, view.clone(), None);
                        splits::kinds(menu, move |kind, window, cx| {
                            let _ = view.update(cx, |this, cx| this.pick(kind, window, cx));
                        })
                    }),
            )
            .child(div().flex_1())
            .child(splits::whole_width(&self.session, cx))
            .child(
                quiet("close-pane", cx)
                    .icon(IconName::X)
                    .tooltip_with_action("Close the panels", &TogglePane, None)
                    .on_click(move |_, window, cx| {
                        let _ = session.update(cx, |session, cx| session.toggle_pane(window, cx));
                    }),
            )
            .into_any_element()
    }
}

/// What the tab of a panel says.
#[derive(Default)]
pub struct Title {
    pub name: SharedString,
    pub hint: Option<SharedString>,
    pub unsaved: bool,
    pub wrong: bool,
}

/// How the library calls a panel.
fn panel(slot: &Entity<Slot>) -> PanelId {
    slot.entity_id().into()
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dock = self.dock.clone().filter(|_| !self.is_empty(cx));
        let content = match dock {
            Some(dock) => dock.into_any_element(),
            None => v_flex()
                .size_full()
                .child(self.header(cx))
                .child(div().flex_1().min_h_0().w_full().child(self.launcher(cx)))
                .into_any_element(),
        };
        div()
            .size_full()
            .bg(palette(cx).page)
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| this.close_front(window, cx)))
            .child(content)
    }
}

/// The panels in a window without a screen. Run with `cargo test -p debil --features driver`.
#[cfg(all(test, feature = "driver"))]
mod tests {
    use super::*;
    use crate::shell::{Page, Shell};
    use crate::{GoTo, SplitRight, ToggleAgentSide, ToggleChanges, ToggleConversation, ToggleSidebar};
    use debil_core::store::{SessionMeta, Store};
    // Of the kit there is one, too, which would find itself.
    use ::core::prelude::v1::test;
    use gpui_kit::component::Root;

    struct Bench<'a> {
        shell: Entity<Shell>,
        view: Entity<SessionView>,
        pane: Entity<Pane>,
        file: std::path::PathBuf,
        cx: &'a mut VisualTestContext,
        _folder: tempfile::TempDir,
    }

    /// A window of the usual size with one session, and what was saved about its panels.
    fn bench<'a>(saved: &str, cx: &'a mut TestAppContext) -> Bench<'a> {
        cx.executor().allow_parking();
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().canonicalize().unwrap().join("project");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "one").unwrap();
        std::fs::write(dir.join("b.txt"), "two").unwrap();
        let store = Store::open(folder.path().join("data")).unwrap();
        let file = store.root.join("panes.json");
        if !saved.is_empty() {
            std::fs::write(&file, format!("{{\"one\": {saved}}}")).unwrap();
        }
        // The server inside the app finds it when it starts.
        let meta = SessionMeta {
            id: "one".into(),
            cwd: dir,
            ..Default::default()
        };
        store.save_meta(&meta).unwrap();
        let config = folder.path().join("config");
        let model = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::keys::bind(&Default::default(), cx);
            cx.new(|cx| Model::new(store, config, cx))
        });
        let mut shell = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let made = cx.new(|cx| Shell::new(model, None, window, cx));
            shell = Some(made.clone());
            Root::new(made, window, cx)
        });
        let shell = shell.unwrap();
        cx.simulate_resize(size(px(1440.), px(900.)));
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.open(Page::Sessions(vec!["one".into()]), window, cx)
            });
        });
        cx.run_until_parked();
        let view = cx.read(|cx| shell.read(cx).sessions["one"].clone());
        let pane = view.update(cx, |view, cx| view.pane(cx));
        Bench {
            shell,
            view,
            pane,
            file,
            cx,
            _folder: folder,
        }
    }

    impl Bench<'_> {
        fn act<R>(&mut self, f: impl FnOnce(&mut Pane, &mut Window, &mut Context<Pane>) -> R) -> R {
            let done = self.pane.update_in(self.cx, f);
            self.settle();
            done
        }

        fn settle(&mut self) {
            self.cx.run_until_parked();
            self.cx.executor().advance_clock(SETTLE * 2);
            self.cx.run_until_parked();
        }

        fn keys(&mut self, keys: &str) {
            self.cx.simulate_keystrokes(&crate::keys::pressed(keys));
            self.settle();
        }

        fn path(&self, name: &str) -> PathBuf {
            let folder = self._folder.path().canonicalize().unwrap();
            folder.join("project").join(name)
        }

        /// Opens a file as a click on its name in the conversation does.
        fn edit(&mut self, name: &str) {
            let path = self.path(name);
            self.view.update_in(self.cx, |view, window, cx| {
                view.open_file(&path, None, window, cx)
            });
            self.settle();
        }

        fn send(&mut self, action: impl Action) {
            self.cx.dispatch_action(action);
            self.settle();
        }

        /// The tabs of every group, with the one in front first.
        fn groups(&mut self) -> Vec<Vec<Kind>> {
            self.cx.read(|cx| {
                let pane = self.pane.read(cx);
                let kinds = |group: &splits::Group| {
                    let front = std::iter::once(&group.front);
                    let others = group.panels.iter().filter(|id| **id != group.front);
                    let all = front.chain(others);
                    all.map(|id| pane.kind_of(*id, cx).unwrap()).collect()
                };
                pane.groups(cx).iter().map(kinds).collect()
            })
        }

        fn writing(&mut self) -> bool {
            let composer = self.cx.read(|cx| self.view.read(cx).composer.clone());
            self.cx
                .update(|window, cx| composer.read(cx).is_focused(window, cx))
        }

        fn shown(&mut self) -> (bool, bool) {
            self.cx.read(|cx| {
                let view = self.view.read(cx);
                (view.chat_shown(), view.pane_open)
            })
        }

        fn saved(&self) -> SavedPane {
            let saved: SavedPanes = store::read_json(&self.file).unwrap();
            saved.0["one"].clone()
        }
    }

    use Kind::*;

    #[gpui_kit::test]
    fn tabs_of_an_earlier_version_are_one_group(cx: &mut TestAppContext) {
        let saved = r#"{"tabs": ["Overview", "Changes", "SideChat"], "active": "Changes"}"#;
        let mut bench = bench(saved, cx);
        assert_eq!(bench.groups(), [[Changes, Overview]]);
        // What is behind another tab is not made yet.
        bench.act(|pane, _, _| {
            assert!(pane.changes.is_some());
            assert!(pane.overview.is_none() && pane.side.is_none());
        });
        assert!(bench.writing());
    }

    #[gpui_kit::test]
    fn the_first_time_there_is_an_overview(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        assert_eq!(bench.groups(), [[Overview]]);
        assert!(bench.act(|pane, _, cx| pane.alone(Overview, cx)));
        assert!(bench.writing());
    }

    #[gpui_kit::test]
    fn a_split_comes_back_at_the_next_start(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.act(|pane, window, cx| {
            pane.pick(Changes, window, cx);
            pane.pick(Progress, window, cx);
            pane.split(Progress, Placement::Right, window, cx);
            pane.pick(Pull, window, cx);
            pane.split(Pull, Placement::Bottom, window, cx);
        });
        let now = [vec![Changes, Overview], vec![Progress], vec![Pull]];
        assert_eq!(bench.groups(), now);
        let saved = bench.saved();
        assert_eq!(saved.tabs, [Overview, Changes, Progress, Pull]);
        assert_eq!(saved.active, Some(Pull));
        let Some(Layout::Split { down, sizes, parts }) = &saved.layout else {
            panic!("{saved:?}");
        };
        assert!(!down && sizes.iter().all(|size| *size > 100.));
        assert!(matches!(&parts[1], Layout::Split { down: true, .. }));
        // Written down and read again, it is the same.
        bench.act(|pane, window, cx| {
            pane.dock = None;
            pane.slots.clear();
            pane.restore(window, cx);
        });
        assert_eq!(bench.groups(), now);
        assert_eq!(bench.saved().layout.unwrap().kinds(), saved.tabs);
    }

    #[gpui_kit::test]
    fn a_panel_that_is_moved_stays_the_same(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.act(|pane, window, cx| pane.pick(Changes, window, cx));
        let before = bench.act(|pane, _, _| pane.changes.clone().unwrap().entity_id());
        bench.act(|pane, window, cx| pane.split(Changes, Placement::Left, window, cx));
        assert_eq!(bench.groups(), [[Changes], [Overview]]);
        bench.act(|pane, window, cx| pane.reset(window, cx));
        assert_eq!(bench.groups(), [[Changes, Overview]]);
        let after = bench.act(|pane, _, _| pane.changes.clone().unwrap().entity_id());
        assert_eq!(before, after);
    }

    #[gpui_kit::test]
    fn what_an_agent_opens_waits_behind(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.act(|pane, window, cx| {
            pane.pick(Changes, window, cx);
            pane.split(Changes, Placement::Right, window, cx);
        });
        bench
            .view
            .update_in(bench.cx, |view, window, cx| view.focus(window, cx));
        bench.act(|pane, window, cx| pane.offer(Android, false, window, cx));
        assert_eq!(bench.groups(), [vec![Overview], vec![Changes, Android]]);
        assert!(bench.writing());
    }

    #[gpui_kit::test]
    fn what_an_agent_opens_is_seen_beside_the_overview_alone(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.act(|pane, window, cx| pane.pick(Overview, window, cx));
        assert_eq!(bench.groups(), [[Overview]]);
        bench
            .view
            .update_in(bench.cx, |view, window, cx| view.focus(window, cx));
        bench.act(|pane, window, cx| pane.offer(Android, false, window, cx));
        assert_eq!(bench.groups(), [[Android, Overview]]);
        assert!(bench.writing());
        // Now there is something to look at, which stays in front.
        bench.act(|pane, window, cx| pane.offer(TerminalApp, false, window, cx));
        assert_eq!(bench.groups(), [[Android, Overview, TerminalApp]]);
    }

    #[gpui_kit::test]
    fn a_key_hides_one_group_and_brings_it_back(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        // As the only group, all of the panels go away.
        bench.send(ToggleChanges);
        assert_eq!(bench.shown(), (true, true));
        bench.send(ToggleChanges);
        assert_eq!(bench.shown(), (true, false));
        bench.send(ToggleChanges);
        bench.act(|pane, window, cx| pane.split(Changes, Placement::Bottom, window, cx));
        assert_eq!(bench.groups(), [[Overview], [Changes]]);
        bench.send(ToggleChanges);
        assert_eq!(bench.groups(), [[Overview]]);
        assert_eq!(bench.shown(), (true, true));
        assert!(bench.writing());
        assert_eq!(bench.saved().hidden, [Changes]);
        bench.send(ToggleChanges);
        assert_eq!(bench.groups(), [[Overview], [Changes]]);
    }

    #[gpui_kit::test]
    fn ctrl_w_closes_the_panel_and_not_the_session(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.act(|pane, window, cx| pane.pick(Progress, window, cx));
        bench.keys("ctrl-w");
        assert_eq!(bench.groups(), [[Overview]]);
        bench.keys("ctrl-w");
        assert!(bench.groups().is_empty());
        let page = bench.cx.read(|cx| bench.shell.read(cx).page().clone());
        assert_eq!(page, Page::Sessions(vec!["one".into()]));
        assert!(bench.writing());
    }

    #[gpui_kit::test]
    fn a_split_needs_two_tabs(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.act(|pane, window, cx| pane.pick(Overview, window, cx));
        bench.send(SplitRight);
        assert_eq!(bench.groups(), [[Overview]]);
        bench.act(|pane, window, cx| pane.pick(Progress, window, cx));
        bench.keys("ctrl-\\");
        assert_eq!(bench.groups(), [[Overview], [Progress]]);
        // With the button the panel comes from wherever it is, and the tab in front stays.
        bench.act(|pane, window, cx| {
            let node = pane.groups(cx)[0].node;
            pane.open_beside(Changes, node, window, cx);
        });
        assert_eq!(bench.groups(), [[Overview], [Changes], [Progress]]);
    }

    #[gpui_kit::test]
    fn one_group_fills_the_window_until_something_goes_to_the_chat(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.act(|pane, window, cx| {
            pane.pick(Progress, window, cx);
            pane.split(Progress, Placement::Right, window, cx);
            pane.fill(Progress, window, cx);
        });
        assert_eq!(bench.shown(), (false, true));
        assert!(!bench.act(|pane, _, cx| pane.shows(Overview, cx)));
        bench
            .view
            .update_in(bench.cx, |view, window, cx| view.insert("look", window, cx));
        bench.settle();
        assert_eq!(bench.shown(), (true, true));
        assert!(bench.act(|pane, _, cx| pane.shows(Overview, cx)));
        // The conversation alone can go, too.
        bench.send(ToggleConversation);
        assert_eq!(bench.shown(), (false, true));
        bench.send(ToggleConversation);
        assert_eq!(bench.shown(), (true, true));
        assert!(bench.writing());
    }

    #[gpui_kit::test]
    fn the_terminal_is_below_the_others(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.act(|pane, window, cx| {
            pane.pick(Changes, window, cx);
            pane.split(Changes, Placement::Right, window, cx);
            pane.open(Terminal, window, cx);
        });
        assert_eq!(bench.groups(), [[Overview], [Changes], [Terminal]]);
        let saved = bench.saved().layout;
        let Some(Layout::Split { down, sizes, parts }) = &saved else {
            panic!("{saved:?}");
        };
        // Over the whole width, and lower than what is above.
        assert!(*down && parts.len() == 2 && sizes[0] > sizes[1], "{saved:?}");
        // With the keyboard in it, other panels still open above.
        bench.act(|pane, window, cx| {
            pane.focus(window, cx);
            pane.pick(Terminal, window, cx);
            pane.pick(Progress, window, cx);
        });
        assert_eq!(
            bench.groups(),
            [vec![Progress, Overview], vec![Changes], vec![Terminal]]
        );
        // Unless someone chooses its group.
        bench.act(|pane, window, cx| {
            let node = pane.groups(cx)[2].node;
            pane.open_in(Pull, node, window, cx);
        });
        assert_eq!(bench.groups()[2], [Pull, Terminal]);
        bench.act(|pane, window, cx| pane.reset(window, cx));
        assert_eq!(bench.groups()[1], [Terminal]);
        assert_eq!(bench.groups().len(), 2);
    }

    #[gpui_kit::test]
    fn tests_and_debugger_are_panels_below(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.act(|pane, window, cx| pane.pick(Kind::Tests, window, cx));
        assert_eq!(bench.groups(), [[Overview], [Kind::Tests]]);
        bench.send(crate::ShowDebugger);
        assert_eq!(
            bench.groups(),
            [vec![Overview], vec![Debugger, Kind::Tests]]
        );
        // Both work with the files of the session, which are not on screen.
        let files = bench.act(|pane, _, _| pane.files().unwrap());
        assert!(bench.cx.read(|cx| files.read(cx).debug_open));
        bench.act(|pane, window, cx| {
            pane.close(Debugger, window, cx);
        });
        assert!(bench.cx.read(|cx| files.read(cx).debug_open));
        assert_eq!(bench.act(|pane, _, _| pane.files()), Some(files.clone()));
        bench.act(|pane, window, cx| pane.close(Kind::Tests, window, cx));
        assert!(!bench.cx.read(|cx| files.read(cx).debug_open));
        assert_eq!(bench.groups(), [[Overview]]);
    }

    #[gpui_kit::test]
    fn the_column_lists_the_files_of_the_session(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        let column = |bench: &mut Bench| bench.cx.read(|cx| bench.shell.read(cx).column());
        assert_eq!(column(&mut bench), Some(List::Sessions));
        bench.send(crate::ShowExplorer);
        assert_eq!(column(&mut bench), Some(List::Files));
        assert_eq!(bench.groups(), [[Overview]]);
        let files = bench.act(|pane, _, _| pane.files().unwrap());
        // A file from there gets a tab, and the keyboard.
        let file = bench.path("a.txt");
        files.update_in(bench.cx, |files, window, cx| {
            files.open_file(file, None, window, cx)
        });
        bench.settle();
        assert_eq!(bench.groups(), [[File(1), Overview]]);
        bench.keys("x");
        assert_eq!(bench.act(|pane, _, cx| pane.unsaved(cx)), 1);
        bench.send(crate::FindInFiles);
        assert_eq!(column(&mut bench), Some(List::Search));
        assert!(!bench.writing());
        // The key closes the column that has the keyboard, not the session.
        bench.keys("ctrl-w");
        assert_eq!(column(&mut bench), None);
        assert!(bench.writing());
        // Without a session in front there is only the list of sessions.
        bench.send(ToggleSidebar);
        bench.keys("ctrl-n");
        assert_eq!(column(&mut bench), Some(List::Sessions));
    }

    #[gpui_kit::test]
    fn a_terminal_that_was_dragged_up_stays_there(cx: &mut TestAppContext) {
        let old = r#"{"tabs": ["Overview", "Terminal"], "active": "Overview"}"#;
        let mut bench = bench(old, cx);
        assert_eq!(bench.groups(), [[Overview], [Terminal]]);
        bench.act(|pane, window, cx| {
            let (node, slot) = (pane.groups(cx)[0].node, pane.slot_of(Terminal, cx).unwrap());
            let to = InsertTarget::Tabs {
                node,
                ix: None,
                activate: true,
            };
            let dock = pane.dock.clone().unwrap();
            dock.update(cx, |dock, cx| dock.move_panel(panel(&slot), to, window, cx));
        });
        assert_eq!(bench.groups(), [[Terminal, Overview]]);
        bench.act(|pane, window, cx| {
            pane.dock = None;
            pane.slots.clear();
            pane.restore(window, cx);
        });
        assert_eq!(bench.groups(), [[Terminal, Overview]]);
    }

    #[gpui_kit::test]
    fn unsaved_files_are_not_closed(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.edit("a.txt");
        bench.keys("x");
        assert_eq!(bench.act(|pane, _, cx| pane.unsaved(cx)), 1);
        assert!(bench.act(|pane, _, cx| pane.title(File(1), cx).unsaved));
        bench.keys("ctrl-w");
        assert_eq!(bench.groups(), [[File(1), Overview]]);
        // Neither with those around it.
        bench.edit("b.txt");
        bench.act(|pane, window, cx| pane.close_files(File(2), false, window, cx));
        assert_eq!(bench.groups(), [[File(2), Overview, File(1)]]);
    }

    #[gpui_kit::test]
    fn every_file_is_a_tab(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.edit("a.txt");
        bench.edit("b.txt");
        assert_eq!(bench.groups(), [[File(2), Overview, File(1)]]);
        let name = bench.act(|pane, _, cx| pane.title(File(2), cx).name);
        assert_eq!(name, "b.txt");
        // One that is open comes to the front, it does not get another tab.
        bench.edit("a.txt");
        assert_eq!(bench.groups(), [[File(1), Overview, File(2)]]);
        // Two files side by side, and the keys are for the one with the keyboard.
        bench.keys("ctrl-\\");
        assert_eq!(bench.groups(), [vec![File(2), Overview], vec![File(1)]]);
        bench.keys("x ctrl-s");
        assert_eq!(std::fs::read_to_string(bench.path("a.txt")).unwrap(), "xone");
        bench.act(|pane, window, cx| pane.pick(File(2), window, cx));
        bench.keys("y ctrl-s");
        assert_eq!(std::fs::read_to_string(bench.path("b.txt")).unwrap(), "ytwo");
        assert_eq!(std::fs::read_to_string(bench.path("a.txt")).unwrap(), "xone");
        assert_eq!(bench.act(|pane, _, cx| pane.unsaved(cx)), 0);
        // The next tab gets the keyboard when one is closed.
        bench.keys("ctrl-w");
        assert_eq!(bench.groups(), [[Overview], [File(1)]]);
        let open = bench.act(|pane, _, cx| pane.files().unwrap().read(cx).open.len());
        assert_eq!(open, 1);
    }

    #[gpui_kit::test]
    fn a_file_that_is_open_elsewhere_gets_no_second_tab(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.edit("a.txt");
        bench.act(|pane, window, cx| pane.split(File(1), Placement::Right, window, cx));
        bench.edit("a.txt");
        assert_eq!(bench.groups(), [[Overview], [File(1)]]);
    }

    #[gpui_kit::test]
    fn files_come_back_at_the_next_start(cx: &mut TestAppContext) {
        let mut bench = bench("", cx);
        bench.edit("a.txt");
        bench.edit("b.txt");
        bench.act(|pane, window, cx| pane.split(File(2), Placement::Right, window, cx));
        let saved = bench.saved();
        let (a, b) = (bench.path("a.txt"), bench.path("b.txt"));
        assert_eq!(saved.files, BTreeMap::from([(1, a.clone()), (2, b)]));
        bench.act(|pane, window, cx| {
            (pane.dock, pane.files) = (None, None);
            pane.slots.clear();
            pane.paths.clear();
            pane.pages.clear();
            pane.restore(window, cx);
        });
        assert_eq!(bench.groups(), [vec![File(1), Overview], vec![File(2)]]);
        let open = |bench: &mut Bench| {
            bench.act(|pane, _, cx| pane.files().unwrap().read(cx).open.len())
        };
        assert_eq!(open(&mut bench), 2);
        // A file that was renamed keeps its tab.
        let to = bench.path("c.txt");
        let files = bench.act(|pane, _, _| pane.files().unwrap());
        files.update_in(bench.cx, |files, window, cx| {
            files.move_file(a, to.clone(), window, cx)
        });
        bench.settle();
        assert_eq!(bench.groups(), [vec![File(1), Overview], vec![File(2)]]);
        let name = bench.act(|pane, _, cx| pane.title(File(1), cx).name);
        assert_eq!(name, "c.txt");
        assert_eq!(open(&mut bench), 2);
        assert_eq!(bench.saved().files[&1], to);
    }

    #[gpui_kit::test]
    fn tabs_without_their_file_do_no_harm(cx: &mut TestAppContext) {
        let saved = r#"{"tabs": ["Files", "Overview", {"File": 1}, {"File": 7}], "active": {"File": 1},
            "files": {"1": "/nowhere/gone.txt"}}"#;
        let mut bench = bench(saved, cx);
        assert_eq!(bench.groups(), [[File(1), Overview]]);
        let why = bench.act(|pane, _, cx| pane.files().unwrap().read(cx).failed.len());
        assert_eq!(why, 1);
        bench.act(|pane, window, cx| pane.close(File(1), window, cx));
        assert_eq!(bench.groups(), [[Overview]]);
        // Nor does one that cannot be opened.
        let gone = bench.path("gone.txt");
        bench.view.update_in(bench.cx, |view, window, cx| {
            view.open_file(&gone, None, window, cx)
        });
        bench.settle();
        assert_eq!(bench.groups(), [[Overview]]);
    }

    #[gpui_kit::test]
    fn every_place_has_its_key(cx: &mut TestAppContext) {
        let bench = bench("", cx);
        for (n, place) in crate::places::Place::ALL.into_iter().enumerate() {
            bench.cx.simulate_keystrokes(&crate::keys::pressed(&format!("ctrl-{}", n + 1)));
            bench.cx.run_until_parked();
            let at = bench.cx.read(|cx| bench.shell.read(cx).place());
            assert_eq!(at, place);
        }
        bench.cx.dispatch_action(GoTo(0));
        bench.cx.dispatch_action(ToggleAgentSide);
        bench.cx.run_until_parked();
        let model = bench.cx.read(|cx| bench.shell.read(cx).model.clone());
        assert!(bench.cx.read(|cx| model.read(cx).settings.agent_left));
    }

    #[test]
    fn a_strange_layout_does_no_harm() {
        let tabs = |tabs: &[Kind], active| Layout::Tabs {
            tabs: tabs.to_vec(),
            active,
        };
        let layout = Layout::Split {
            down: true,
            sizes: vec![200.],
            parts: vec![
                tabs(&[SideChat], Some(SideChat)),
                tabs(&[Pull, Pull], Some(Browser)),
                tabs(&[Pull], None),
            ],
        };
        let clean = layout.cleaned(&mut vec![SideChat]);
        assert_eq!(clean, Some(tabs(&[Pull], None)));
        assert_eq!(tabs(&[], None).cleaned(&mut vec![]), None);
    }
}
