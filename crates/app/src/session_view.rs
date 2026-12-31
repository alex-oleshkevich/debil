//! One session: transcript, questions from the agent, tray, message box and the right pane.

use crate::composer::{Composer, ComposerEvent, Target};
use crate::editor::{Around, EditorView};
use crate::model::{Link, Model, ModelEvent, rule_text};
use crate::pane::{Kind, Pane};
use crate::picture::{Source, with_menu, with_menus};
use crate::question::prompt_text;
use crate::shell::{Shell, agree, confirm, with_button};
use crate::theme::{COLUMN, HEADER, palette};
use crate::ui::*;
use crate::{AddToChat, AllowAlways, AllowRequest, RejectRequest, TogglePane};
use debil_core::assist;
use debil_core::config::Backend;
use debil_core::diff;
use debil_core::event::Prompt;
use debil_core::event::*;
use debil_core::host;
use debil_core::provider;
use debil_core::rules::{Subject, can_remember, server_pattern};
use debil_core::server::Do;
use debil_core::session::{Remember, Session, When, workspace_name};
use gpui_kit::assets::IconName;
use gpui_kit::base::{ElementExt as _, TextSelection};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::text::{MarkdownNode, markdown_ast::Node};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// The code block a quick review lists its findings in.
const FINDINGS: &str = "findings";

/// A row of the transcript.
#[derive(Clone, Debug, PartialEq)]
enum Block {
    Item(usize),
    /// Neighbouring thoughts and tool calls, folded into "Worked for 12s". What a subagent does
    /// follows its card, also if other things happened in between.
    Work(Vec<usize>),
    Status,
}

impl Block {
    /// The same row, although it may have grown.
    fn same(&self, other: &Block) -> bool {
        match (self, other) {
            (Block::Work(a), Block::Work(b)) => a.first() == b.first(),
            (a, b) => a == b,
        }
    }

    fn holds(&self, index: usize) -> bool {
        match self {
            Block::Item(i) => *i == index,
            Block::Work(steps) => steps.contains(&index),
            Block::Status => false,
        }
    }
}

fn blocks(items: &[Item]) -> Vec<Block> {
    let cards: HashSet<&str> = items.iter().map(|item| item.id.as_str()).collect();
    let mut below: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut top = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item.parent.as_deref().filter(|id| cards.contains(id)) {
            Some(parent) => below.entry(parent).or_default().push(index),
            None => top.push(index),
        }
    }
    let mut list = Vec::new();
    for index in top {
        let item = &items[index];
        let alone = item.parent.is_none()
            && matches!(
                item.body,
                Body::User(_) | Body::Assistant { .. } | Body::Notice { .. }
            );
        match (&item.body, list.last_mut()) {
            (Body::Assistant { text } | Body::Thought { text }, _) if text.trim().is_empty() => {}
            _ if alone => list.push(Block::Item(index)),
            (_, Some(Block::Work(steps))) => steps.push(index),
            _ => list.push(Block::Work(vec![index])),
        }
        if let Some(Block::Work(steps)) = list.last_mut().filter(|block| block.holds(index)) {
            // Taken out, so that a card that says it is below itself ends nothing.
            let mut open = below.remove(item.id.as_str()).unwrap_or_default();
            open.reverse();
            while let Some(index) = open.pop() {
                steps.push(index);
                let more = below.remove(items[index].id.as_str());
                open.extend(more.into_iter().flatten().rev());
            }
        }
    }
    list.push(Block::Status);
    list
}

/// How often to look whether a server has said which files exist.
const LINKS: std::time::Duration = std::time::Duration::from_millis(100);

/// The least width for the conversation with the pane next to it.
const ROOM: Pixels = px(680.);
const LEFT_OUT: &str = "Not answered yet. Send again to leave it out.";

pub struct SessionView {
    pub id: String,
    model: Entity<Model>,
    shell: WeakEntity<Shell>,
    scroller: Entity<MessageScrollerState>,
    blocks: Vec<Block>,
    /// The last change of the session that this view knows about.
    seen: u64,
    /// Rows a person opened, or closed if they are open by themselves.
    toggled: HashSet<String>,
    pub composer: Entity<Composer>,
    /// Edited command for a permission card, by request id.
    command_edit: Option<(String, Entity<TextareaState>)>,
    rewriting: bool,
    /// Picked options and free text per question of the open question card.
    picks: HashMap<(String, usize), Vec<String>>,
    typed: HashMap<(String, usize), Entity<InputState>>,
    /// Files that go along with an answer.
    files: HashMap<(String, usize), Vec<PathBuf>>,
    /// The link under the pointer, for its menu.
    over_link: Option<SharedString>,
    /// Why answers were not sent.
    wrong: HashMap<(String, usize), &'static str>,
    pub pane: Option<Entity<Pane>>,
    /// How often the agent opened an emulator.
    devices: usize,
    /// Pages the agent has open in the browser.
    pages: usize,
    /// The run of the terminal app that was shown last.
    app: u64,
    pub pane_open: bool,
    /// It opened by itself, so it must not cover the conversation.
    pane_offered: bool,
    /// The pane covers the conversation.
    pub pane_full: bool,
    /// Has the focus in it while the person works with this session.
    pub root: FocusHandle,
    /// How wide it was drawn last.
    width: Rc<Cell<Pixels>>,
    /// In the narrow column of the IDE view, where the pane covers the conversation.
    /// Holds whether the pane was open before.
    narrow: Option<bool>,
    /// Where the pointer was let go after selecting text in the transcript.
    picked: Option<Point<Pixels>>,
    /// Shown inside another session, without a header and pane of its own.
    side: bool,
    /// Shows links once it is known which files exist on a server.
    _links: Task<()>,
    /// The row a search led to.
    marked: Option<usize>,
    _unmark: Task<()>,
    _subscriptions: Vec<Subscription>,
    _tick: Task<()>,
}

impl SessionView {
    pub fn new(
        id: String,
        side: bool,
        model: Entity<Model>,
        shell: WeakEntity<Shell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        model.read(cx).to(&id, Do::Open);
        model.read(cx).to(&id, Do::Count);
        let blocks = model
            .read(cx)
            .session(&id)
            .map_or(vec![Block::Status], |s| blocks(&s.items));
        let scroller = cx.new(|cx| MessageScrollerState::new(blocks.len(), cx));
        let composer =
            cx.new(|cx| Composer::new(Target::Session(id.clone()), model.clone(), window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&composer, window, Self::composed),
            cx.subscribe_in(&model, window, |this, _, event, window, cx| match event {
                ModelEvent::Browser => this.show_page(window, cx),
                ModelEvent::TerminalApp => {
                    this.show_app(window, cx);
                    this.sign_used(cx);
                }
                ModelEvent::Android => {
                    this.show_device(window, cx);
                    this.sign_used(cx);
                }
                ModelEvent::Transcript(id) if *id == this.id => this.sync(cx),
                ModelEvent::Files(id) if *id == this.id => {
                    this.composer.update(cx, |c, _| c.forget_files());
                }
                ModelEvent::Refused(id, prompt) if *id == this.id => {
                    this.composer.update(cx, |c, cx| {
                        if c.is_empty(cx) {
                            c.put(prompt.clone(), window, cx);
                        }
                    });
                }
                ModelEvent::Folders(id) if *id == this.id => {
                    if let Some(pane) = &this.pane {
                        pane.update(cx, |pane, cx| pane.point_files(cx));
                    }
                }
                _ => {}
            }),
            cx.observe(&model, |_, _, cx| cx.notify()),
        ];
        // Keeps the elapsed time moving while a turn runs.
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let alive = this.update(cx, |this: &mut Self, cx| {
                    if this.session(cx).is_some_and(Session::is_running) {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        Self {
            id,
            model,
            shell,
            scroller,
            blocks,
            seen: 0,
            toggled: HashSet::new(),
            composer,
            command_edit: None,
            rewriting: false,
            picks: HashMap::new(),
            typed: HashMap::new(),
            files: HashMap::new(),
            over_link: None,
            wrong: HashMap::new(),
            pane: None,
            pages: 0,
            app: 0,
            devices: 0,
            pane_open: false,
            pane_offered: false,
            pane_full: false,
            root: cx.focus_handle(),
            // A guess until it is measured: the panel beside keeps the size it begins with.
            width: Rc::new(Cell::new(
                (window.viewport_size().width - px(360.)).max(ROOM),
            )),
            narrow: None,
            picked: None,
            side,
            _links: Task::ready(()),
            marked: None,
            _unmark: Task::ready(()),
            _subscriptions: subscriptions,
            _tick: tick,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.composer
            .read(cx)
            .input
            .focus_handle(cx)
            .focus(window, cx);
    }

    /// Puts text into the message box, after what is already there.
    pub fn insert(
        &mut self,
        prompt: impl Into<Prompt>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = prompt.into();
        // The message box is behind a panel that takes the whole width.
        self.uncover(window, cx);
        self.composer
            .update(cx, |composer, cx| composer.insert(prompt, window, cx));
    }

    /// Whether the panels leave room for the conversation.
    pub fn chat_shown(&self) -> bool {
        let covered = self.pane_full || self.narrow.is_some() || self.tight();
        self.side || self.pane.is_none() || self.pane_hidden() || !covered
    }

    /// Whether this panel can be seen.
    pub fn shows(&self, kind: Kind, cx: &App) -> bool {
        let pane = self.pane.as_ref().filter(|_| !self.pane_hidden());
        pane.is_some_and(|pane| pane.read(cx).shows(kind, cx))
    }

    /// Beside other sessions there may be no room for the conversation and the pane.
    fn tight(&self) -> bool {
        self.width.get() < ROOM
    }

    pub fn set_narrow(&mut self, narrow: bool, cx: &mut Context<Self>) {
        match self.narrow {
            None if narrow => {
                self.narrow = Some(std::mem::replace(&mut self.pane_open, false));
            }
            Some(was_open) if !narrow => {
                self.narrow = None;
                self.pane_open |= was_open;
            }
            _ => return,
        }
        self.composer.update(cx, |c, _| c.narrow = narrow);
        cx.notify();
    }

    /// Quotes the selected text of the transcript in the message box.
    pub fn quote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picked = None;
        let text = TextSelection::selected_text(window, cx);
        if text.trim().is_empty() {
            return;
        }
        TextSelection::clear(window, cx);
        self.insert(quoted(&text), window, cx);
        self.focus(window, cx);
        cx.notify();
    }

    /// The button beside text that was just selected.
    fn quote_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.picked?;
        let p = palette(cx);
        let button = div()
            .keep_text_selection("quote-area")
            .occlude()
            .rounded(px(6.))
            .border_1()
            .border_color(p.line)
            .bg(p.page)
            .shadow_md()
            .child(
                quiet("quote", cx)
                    .small()
                    .icon(IconName::MessageSquarePlus)
                    .label("Add to chat")
                    .tooltip_with_action("Quote this in your message", &AddToChat, None)
                    .on_click(cx.listener(|this, _, window, cx| this.quote(window, cx))),
            );
        Some(
            deferred(
                anchored()
                    .position(at + point(px(4.), px(12.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(button),
            )
            .into_any_element(),
        )
    }

    fn session<'a>(&self, cx: &'a App) -> Option<&'a Session> {
        self.model.read(cx).session(&self.id)
    }

    fn composed(
        &mut self,
        _: &Entity<Composer>,
        event: &ComposerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComposerEvent::Send { prompt, when } => {
                let (id, when) = (self.id.clone(), *when);
                let sent = self.model.update(cx, |model, cx| {
                    model.submit_together(&id, prompt.clone(), when, cx)
                });
                if !sent {
                    return self.insert(prompt.clone(), window, cx);
                }
                self.scroller
                    .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
            }
            ComposerEvent::Stop => self.stop(cx),
            ComposerEvent::Rename(name) if name.is_empty() => {
                let id = self.id.clone();
                let _ = self
                    .shell
                    .update(cx, |shell, cx| shell.rename(&id, window, cx));
            }
            ComposerEvent::Rename(name) => {
                let (id, name) = (self.id.clone(), name.clone());
                self.model.read(cx).to(&id, Do::Rename(name));
            }
            ComposerEvent::Checkpoint(name) if name.is_empty() => {
                let id = self.id.clone();
                let _ = (self.shell).update(cx, |shell, cx| shell.checkpoint(&id, window, cx));
            }
            ComposerEvent::Checkpoint(name) => {
                let (id, name) = (self.id.clone(), name.clone());
                self.model.read(cx).to(&id, Do::Checkpoint(name));
            }
            ComposerEvent::SideChat(prompt) => {
                self.show(Kind::SideChat, window, cx);
                let asked = prompt.is_empty()
                    || self
                        .pane(cx)
                        .update(cx, |pane, cx| pane.ask_side(prompt.clone(), cx));
                if !asked {
                    self.insert(prompt.clone(), window, cx);
                }
            }
            ComposerEvent::SendQueue => {
                let (id, running) = (
                    self.id.clone(),
                    self.session(cx).is_some_and(Session::is_running),
                );
                let model = self.model.read(cx);
                match running {
                    true => model.send_now(&id, 0),
                    false => model.to(&id, Do::ResumeQueue),
                }
            }
            ComposerEvent::Run(command) => {
                let command = command.clone();
                self.run_beside(&command, window, cx);
            }
        }
    }

    /// Tells the list which rows are new and which grew.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let id = self.id.clone();
        let Some(session) = self.model.read(cx).session(&id) else {
            return;
        };
        // Each view keeps its own place, since a session can be shown more than once.
        let (seen, changed) = session.changes_since(self.seen);
        let new = blocks(&session.items);
        self.seen = seen;
        let old = std::mem::replace(&mut self.blocks, new);
        let new = &self.blocks;
        // The status line is always last, so rows are added in front of it.
        let (was, is) = (old.len() - 1, new.len() - 1);
        let same = (0..was.min(is))
            .take_while(|n| old[*n].same(&new[*n]))
            .count();
        self.scroller.update(cx, |scroller, cx| {
            if same < was || same < is {
                scroller.splice(same..was, is - same, cx);
            }
            for (n, block) in new[..same].iter().enumerate() {
                if changed.iter().any(|i| block.holds(*i)) || *block != old[n] {
                    scroller.remeasure_items(n..n + 1, cx);
                }
            }
            scroller.remeasure_items(is..is + 1, cx);
        });
        cx.notify();
    }

    /// Files open beside it with edits that are not saved.
    pub fn unsaved(&self, cx: &App) -> usize {
        self.pane
            .as_ref()
            .map_or(0, |pane| pane.read(cx).unsaved(cx))
    }

    pub fn files(&self, cx: &App) -> Option<Entity<EditorView>> {
        self.pane.as_ref()?.read(cx).files()
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.model.read(cx).to(&self.id, Do::Stop);
    }

    // ---- The right pane ----

    pub fn pane(&mut self, cx: &mut Context<Self>) -> Entity<Pane> {
        let (id, model, shell, view) = (
            self.id.clone(),
            self.model.clone(),
            self.shell.clone(),
            cx.weak_entity(),
        );
        self.pane
            .get_or_insert_with(|| cx.new(|cx| Pane::new(id, model, shell, view, cx)))
            .clone()
    }

    /// Opens the overview beside the conversation while there is room for both.
    pub fn offer_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pane.is_none() && self.model.read(cx).settings.details {
            self.pane_open = true;
            let pane = self.pane(cx);
            pane.update(cx, |pane, cx| pane.restore(window, cx));
            self.pane_offered = true;
        }
    }

    fn pane_hidden(&self) -> bool {
        !self.pane_open || self.pane_offered && (self.tight() || self.narrow.is_some())
    }

    pub fn toggle_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pane_open = self.pane_hidden();
        self.pane_offered = false;
        self.pane_full = false;
        let pane = self.pane(cx);
        if self.pane_open {
            pane.update(cx, |pane, cx| pane.restore(window, cx));
        }
        let open = self.pane_open;
        self.model.update(cx, |model, cx| {
            if model.settings.details != open {
                model.settings.details = open;
                model.save_settings(cx);
            }
        });
        cx.notify();
    }

    /// Makes room for the conversation again.
    fn uncover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.pane_full) {
            return;
        }
        if let Some(pane) = self.pane.clone() {
            // This may come from a panel.
            window.defer(cx, move |window, cx| {
                pane.update(cx, |pane, cx| pane.unzoom(window, cx));
            });
        }
        cx.notify();
    }

    /// Gives the panels the room of the conversation, or takes it back.
    pub fn toggle_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat_shown() {
            let pane = self.pane(cx);
            pane.update(cx, |pane, cx| pane.restore(window, cx));
            (self.pane_open, self.pane_offered) = (true, false);
            self.pane_full = true;
            pane.update(cx, |pane, cx| pane.focus(window, cx));
        } else {
            self.uncover(window, cx);
            // There is only room for one of them.
            self.pane_open = self.chat_shown();
            self.focus(window, cx);
        }
        cx.notify();
    }

    pub fn split_right(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pane_hidden() {
            return self.toggle_pane(window, cx);
        }
        self.pane(cx)
            .update(cx, |pane, cx| pane.split_front(window, cx));
    }

    pub fn reset_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pane(cx).update(cx, |pane, cx| pane.reset(window, cx));
        self.pane_full = false;
        cx.notify();
    }

    /// Opens the browser when the agent opened a page there, without taking the place of
    /// another tab or the keyboard.
    fn show_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = self.model.read(cx).hub.tabs(&self.id);
        let pages = tabs.iter().filter(|t| t.agent).count();
        let more = pages > std::mem::replace(&mut self.pages, pages);
        if more {
            self.offer(Kind::Browser, window, cx);
        }
    }

    /// The same for an emulator.
    fn show_device(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opened = self.model.read(cx).android.offered(&self.id);
        if opened > std::mem::replace(&mut self.devices, opened) {
            self.offer(Kind::Android, window, cx);
        }
    }

    fn sign_used(&self, cx: &mut Context<Self>) {
        if let Some(pane) = &self.pane {
            pane.update(cx, |pane, cx| pane.sign_used(cx));
        }
    }

    fn offer(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.side {
            return;
        }
        let front = !self.pane_open && !self.tight() && self.narrow.is_none();
        self.pane(cx)
            .update(cx, |pane, cx| pane.offer(kind, front, window, cx));
        self.pane_open |= front;
        cx.notify();
    }

    /// The same for a terminal app that the agent started.
    fn show_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = self.model.read(cx).tui.look(&self.id).filter(|look| look.agent);
        let Some(number) = look.map(|look| look.number) else { return };
        if number == std::mem::replace(&mut self.app, number) || self.side {
            return;
        }
        self.offer(Kind::TerminalApp, window, cx);
    }

    pub fn show(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if kind == Kind::Files {
            // A list on the left, not a panel.
            return self
                .pane(cx)
                .update(cx, |pane, cx| pane.open(kind, window, cx));
        }
        self.pane_open = true;
        self.pane_offered = false;
        self.pane(cx)
            .update(cx, |pane, cx| pane.open(kind, window, cx));
        cx.notify();
    }

    /// Shows the tab, or hides it if it is in front already: only its group if there are more.
    pub fn toggle_tab(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.pane_open
            && self
                .pane
                .as_ref()
                .is_some_and(|p| p.read(cx).shows(kind, cx));
        if front {
            let hidden = self
                .pane(cx)
                .update(cx, |pane, cx| pane.hide(kind, window, cx));
            self.pane_open = hidden;
            if self.chat_shown() {
                self.focus(window, cx);
            }
            cx.notify();
        } else {
            self.show(kind, window, cx);
        }
    }

    pub fn open_file(
        &mut self,
        path: &Path,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.narrow.is_some() {
            // The IDE view has its own editor beside this column.
            let (shell, path) = (self.shell.clone(), path.to_owned());
            return window.defer(cx, move |window, cx| {
                let _ = shell.update(cx, |shell, cx| shell.open_in_ide(path, line, window, cx));
            });
        }
        self.pane(cx)
            .update(cx, |pane, cx| pane.open_file(path, line, window, cx));
    }

    /// What the files ask of the panels around them.
    pub fn around(&mut self, what: Around, window: &mut Window, cx: &mut Context<Self>) {
        match what {
            Around::Open(kind) => self.show(kind, window, cx),
            Around::Offer(kind) => self.offer(kind, window, cx),
            Around::File(path) => {
                (self.pane_open, self.pane_offered) = (true, false);
                self.pane(cx)
                    .update(cx, |pane, cx| pane.show_file(path, true, window, cx));
                cx.notify();
            }
            Around::Stands(path) => {
                // Whoever looks at the debugger wants to see the line, too.
                let front = self.shows(Kind::Debugger, cx);
                self.pane(cx)
                    .update(cx, |pane, cx| pane.show_file(path, front, window, cx));
            }
            Around::Run(command) => self.run_beside(&command, window, cx),
            Around::Read(_) | Around::Closed(_) | Around::Moved(..) => {
                self.pane(cx)
                    .update(cx, |pane, cx| pane.file_changed(what, window, cx));
            }
            Around::Found => {}
        }
    }

    /// Runs the sign-in of the agent's program in the terminal beside the conversation.
    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let agent = model.session(&self.id).map(|s| s.meta.agent.clone());
        let agent = agent.and_then(|id| model.settings.agents.iter().find(|a| a.id == id));
        let Some(command) = agent.and_then(provider::sign_in) else {
            return;
        };
        self.run_beside(&command, window, cx);
    }

    /// Runs a command in the terminal beside the conversation.
    fn run_beside(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show(Kind::Terminal, window, cx);
        self.pane(cx)
            .update(cx, |pane, cx| pane.run_in_terminal(command, cx));
    }

    fn open_page(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.pane_open = true;
        let url = url.to_owned();
        self.pane(cx)
            .update(cx, |pane, cx| pane.open_page(url, window, cx));
        cx.notify();
    }

    // ---- Answers ----

    fn answer(
        &mut self,
        request: &str,
        answer: Answer,
        remember: Remember,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.id.clone();
        self.command_edit = None;
        self.rewriting = false;
        // The card goes away, and a focused field in it would take the keyboard along.
        self.composer.update(cx, |c, cx| c.focus(window, cx));
        self.model.update(cx, |model, _| {
            model.answer(&id, request, answer, remember)
        });
    }

    /// Declines, passing along what is in the message box.
    fn deny(&mut self, request: &str, window: &mut Window, cx: &mut Context<Self>) {
        // A queued message that is being changed is not about this.
        let text = self.composer.read(cx).text(cx);
        let editing = self.session(cx).is_some_and(|s| s.editing().is_some());
        let feedback = (!text.trim().is_empty() && !editing).then_some(text);
        if feedback.is_some() {
            self.composer.update(cx, |c, cx| c.set_text("", window, cx));
        }
        self.answer(
            request,
            Answer::Deny { feedback },
            Remember::Once,
            window,
            cx,
        );
    }

    fn allow(
        &mut self,
        request: &str,
        remember: Remember,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut open = self.session(cx).into_iter().flat_map(|s| &s.requests);
        if let Some(RequestKind::Link { url }) =
            open.find(|r| r.id == request).map(|r| r.kind.clone())
        {
            if !is_web_link(&url) {
                return;
            }
            cx.open_url(&url);
        }
        let edited = self.command_edit.as_ref().filter(|(r, _)| r == request);
        let command = match edited {
            Some((_, input)) => Some(input.read(cx).value().to_string()),
            // A plan goes back as its file has it, with any edits.
            None => self.session(cx).and_then(|s| {
                let open = s.requests.iter().find(|r| r.id == request)?;
                matches!(open.kind, RequestKind::Plan { .. })
                    .then(|| s.plan_text())
                    .flatten()
            }),
        };
        if self.command_edit.is_some() && command.as_ref().is_some_and(|c| c.trim().is_empty()) {
            return window.push_notification(
                Notification::warning("The command is empty. Write one, or reject it."),
                cx,
            );
        }
        self.answer(request, Answer::Allow { command }, remember, window, cx);
    }

    /// The first open request, if it is a plain yes or no.
    fn simple_request(&self, cx: &App) -> Option<String> {
        let request = self.session(cx)?.requests.first()?;
        let simple =
            request.options.is_empty() && !matches!(request.kind, RequestKind::Questions { .. });
        simple.then(|| request.id.clone())
    }

    /// The first request if its buttons offer to allow it from now on.
    fn lasting_request(&self, cx: &App) -> Option<String> {
        let (id, session) = (self.simple_request(cx)?, self.session(cx)?);
        let read_only = matches!(session.meta.mode, Mode::Plan | Mode::Ask);
        let offered = self.lasting(session.requests.first()?, cx).is_some();
        (offered && !read_only && self.command_edit.as_ref().is_none_or(|e| e.0 != id))
            .then_some(id)
    }

    /// What could be allowed from now on. Nothing if a rule or a hook asks about it every time.
    fn lasting(&self, request: &Request, cx: &App) -> Option<Subject> {
        if request.must_ask {
            return None;
        }
        let meta = &self.session(cx)?.meta;
        let rules = self.model.read(cx).rules.for_project(meta.project());
        let subject = Subject::of(request)?;
        can_remember(&rules, &subject, &meta.folders(), meta.project()).then_some(subject)
    }

    fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.toggled.remove(key) {
            self.toggled.insert(key.into());
        }
        let rows = self.blocks.len();
        self.scroller
            .update(cx, |scroller, cx| scroller.remeasure_items(0..rows, cx));
        cx.notify();
    }

    // ---- Transcript ----

    /// Shows a message that was searched for, and marks it for a moment.
    pub fn go_to(&mut self, item: &str, cx: &mut Context<Self>) {
        let items = self.session(cx).map(|s| &s.items);
        let index = items.and_then(|items| items.iter().position(|i| i.id == item));
        let row = index.and_then(|index| self.blocks.iter().position(|b| b.holds(index)));
        let Some(row) = row else { return };
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_item(row, cx));
        self.marked = Some(row);
        self._unmark = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                this.marked = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    fn row(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.blocks.get(index).cloned() {
            Some(Block::Item(item)) if self.marked == Some(index) => div()
                .w_full()
                .rounded(px(6.))
                .bg(palette(cx).blue.opacity(0.12))
                .child(self.message(item, cx))
                .into_any_element(),
            Some(Block::Item(item)) => self.message(item, cx),
            Some(Block::Work(steps)) => {
                let last = self.blocks.get(index + 1) == Some(&Block::Status);
                self.work(&steps, last, cx)
            }
            Some(Block::Status) => self.status_row(cx),
            None => div().into_any_element(),
        }
    }

    fn message(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(session) = self.session(cx) else {
            return div().into_any_element();
        };
        let Some(item) = session.items.get(index).cloned() else {
            return div().into_any_element();
        };
        let cwd = session.meta.cwd.clone();
        let live = session.is_running() && index + 1 == session.items.len();
        let snapshot = !session.meta.before(&item.id).is_empty();
        let failed = index + 1 == session.items.len()
            && !session.is_running()
            && matches!(session.meta.last_end, Some(TurnEnd::Failed(_)));
        let p = palette(cx);
        let id = SharedString::from(item.id.clone());
        let time = moment(item.started);
        match item.body {
            Body::User(prompt) => self.bubble(item.id, prompt, time, snapshot, cx),
            Body::Assistant { text } => {
                let text = if live { text } else { link_files(&text, &cwd) };
                if host::is_asking() {
                    self._links = cx.spawn(async move |this, cx| {
                        while host::is_asking() {
                            cx.background_executor().timer(LINKS).await;
                        }
                        let _ = this.update(cx, |_, cx| cx.notify());
                    });
                }
                let (view, side) = (cx.weak_entity(), self.side);
                let (hover, menu_of) = (view.clone(), view.clone());
                let group = SharedString::from(format!("answer-{id}"));
                frame()
                    .id(group.clone())
                    .group(group.clone())
                    .relative()
                    .context_menu(move |menu, _, cx| link_menu(menu, &menu_of, cx))
                    .child(
                        // In the space between two rows.
                        div()
                            .absolute()
                            .right_6()
                            .bottom(px(-6.))
                            .text_size(crate::theme::scaled(11.))
                            .line_height(px(12.))
                            .text_color(p.faint)
                            .opacity(0.)
                            .group_hover(group, |style| style.opacity(1.))
                            .child(time),
                    )
                    .child(
                        with_menus(markdown(id, text), cwd.clone())
                            .image_source(move |url| match local_picture(url, &cwd) {
                                Some(path) => ImageSource::from(path),
                                None => ImageSource::from("icons/image-off.svg"),
                            })
                            .on_link_click(move |url, click, window, cx| {
                                if !click.is_right_click() {
                                    let mut keys = click.modifiers();
                                    if click.is_middle_click() {
                                        keys = Modifiers::secondary_key(cx);
                                    }
                                    follow(&view, url, keys, window, cx);
                                }
                            })
                            .on_link_hover(move |url, _, cx| {
                                let url = url.cloned();
                                let _ = hover.update(cx, |this, _| this.over_link = url);
                            })
                            .markdown_block_parser(|node, cx| {
                                let Node::Code(code) = node else { return None };
                                if code.lang.as_deref() != Some(FINDINGS) {
                                    return None;
                                }
                                let source = cx.node_source(node)?.trim_end();
                                let complete =
                                    source.lines().count() > 1 && source.ends_with("```");
                                assist::findings(&code.value, complete)?;
                                let node = MarkdownNode::new(FINDINGS, ())
                                    .text(code.value.clone())
                                    .markdown(source.to_owned());
                                Some(node.accessibility_label("Findings of the review"))
                            })
                            .markdown_block_renderer(FINDINGS, {
                                let view = cx.weak_entity();
                                move |node, _, cx| findings(&view, node.as_text(), cx)
                            })
                            .code_block_actions({
                                let view = cx.weak_entity();
                                move |block, _, cx| code_actions(&view, side, block.code(), cx)
                            }),
                    )
                    .into_any_element()
            }
            Body::Notice { level, text } => {
                let (icon, color) = match level {
                    Level::Info => (IconName::Info, p.faint),
                    Level::Warning => (IconName::TriangleAlert, p.orange),
                    Level::Error => (IconName::CircleX, p.red),
                };
                frame()
                    .child(
                        h_flex()
                            .items_start()
                            .gap_2()
                            .text_color(p.soft)
                            .child(Icon::new(icon).small().text_color(color).mt(px(2.)))
                            .child(div().flex_1().min_w_0().child(visible(&text)))
                            .when(failed && text == provider::SIGN_IN, |this| {
                                this.child(
                                    Button::new("sign-in")
                                        .primary()
                                        .xsmall()
                                        .label("Sign in")
                                        .tooltip("Runs the agent's own sign-in in the terminal")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.sign_in(window, cx)
                                        })),
                                )
                            })
                            .when(failed && matches!(level, Level::Error), |this| {
                                this.child(
                                    Button::new("try-again")
                                        .outline()
                                        .xsmall()
                                        .icon(IconName::RotateCw)
                                        .label("Try again")
                                        .on_click(cx.listener(|this, _, _, cx| this.try_again(cx))),
                                )
                            }),
                    )
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }

    fn bubble(
        &self,
        id: String,
        prompt: Prompt,
        time: String,
        snapshot: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let group = SharedString::from(format!("bubble-{id}"));
        let (copy, again, back) = (prompt.text.clone(), prompt.clone(), id.clone());
        let small = |name: &str, icon, tip: &'static str, cx: &App| {
            quiet(SharedString::from(format!("{name}-{id}")), cx)
                .xsmall()
                .icon(icon)
                .tooltip(tip)
        };
        frame()
            .group(group.clone())
            .child(
                v_flex()
                    .items_end()
                    .gap_1()
                    .children((!prompt.images.is_empty()).then(|| {
                        h_flex().gap_2().flex_wrap().justify_end().children(
                            prompt.images.iter().enumerate().map(|(index, path)| {
                                let image = img(crate::picture::file(path))
                                    .max_w(px(220.))
                                    .max_h(px(160.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(p.line);
                                let id = SharedString::from(format!("picture-{index}-{id}"));
                                with_menu(id, image, Source::File(path.clone()), cx)
                            }),
                        )
                    }))
                    .when(!prompt.text.is_empty(), |this| {
                        this.child(
                            div()
                                .max_w(relative(0.82))
                                .px(px(14.))
                                .py(px(8.))
                                .rounded(px(6.))
                                .bg(p.fill)
                                .child(SharedString::from(visible(&prompt.text))),
                        )
                    })
                    .child(
                        // Mostly in the space between two rows: no hole is left while it does not show.
                        h_flex()
                            .mb(px(-12.))
                            .opacity(0.)
                            .group_hover(group, |style| style.opacity(1.))
                            .child(
                                div()
                                    .pr_1()
                                    .text_size(crate::theme::scaled(11.))
                                    .text_color(p.faint)
                                    .child(time),
                            )
                            .child(small("copy", IconName::Copy, "Copy", cx).on_click(
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                },
                            ))
                            .child(
                                small("again", IconName::Pencil, "Edit and send again", cx)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.insert(again.clone(), window, cx)
                                    })),
                            )
                            .when(snapshot, |this| {
                                this.child(
                                    small(
                                        "revert",
                                        IconName::Undo2,
                                        "Put files back to before this message",
                                        cx,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| this.revert(&back, window, cx),
                                    )),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    /// Sends the last message once more. An agent that ended meanwhile may not know it.
    fn try_again(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session(cx) else {
            return;
        };
        let last = session
            .items
            .iter()
            .rev()
            .find_map(|item| match &item.body {
                Body::User(prompt) => Some(prompt.clone()),
                _ => None,
            });
        if let Some(prompt) = last {
            let id = self.id.clone();
            self.model
                .update(cx, |model, cx| model.submit(&id, prompt, When::Now, cx));
        }
    }

    /// Files as they were before a message was sent. The agent still remembers the conversation.
    fn revert(&mut self, item: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(meta) = self.session(cx).map(|s| &s.meta) else {
            return;
        };
        let before: Vec<(PathBuf, String)> = (meta.before(item).into_iter())
            .filter_map(|(dir, tree)| Some((dir, tree?)))
            .collect();
        go_back(
            &self.model,
            &self.id,
            before,
            "before this message",
            window,
            cx,
        );
    }

    fn work(&mut self, steps: &[usize], last: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(session) = self.session(cx) else {
            return div().into_any_element();
        };
        let items = steps.iter().filter_map(|index| session.items.get(*index));
        let items: Vec<Item> = items.cloned().collect();
        let Some(first) = items.first() else {
            return div().into_any_element();
        };
        let live = session.is_running() && last;
        let end = if live {
            debil_core::session::millis()
        } else {
            items.iter().map(|i| i.updated).max().unwrap_or_default()
        };
        // The time until the first step was work as well.
        let asked = steps[0].checked_sub(1).map(|at| &session.items[at]);
        let asked = asked.filter(|i| matches!(i.body, Body::User(_)) && i.started > 0);
        let began = asked.map_or(first.started, |i| i.started.min(first.started));
        let waited = session.waited(steps.iter().copied(), live);
        let seconds = end.saturating_sub(began + waited) / 1000;
        let label = match (live, first.started) {
            (true, _) if !session.requests.is_empty() => {
                format!("Worked for {}, now waits for you", duration(seconds.max(1)))
            }
            (true, _) => format!("Working for {}", duration(seconds.max(1))),
            (false, 0) => "Worked".into(),
            (false, _) => format!("Worked for {}", duration(seconds.max(1))),
        };
        let (mut added, mut removed, mut failed, mut refused) = (0, 0, 0, 0);
        for item in &items {
            let Body::Tool(tool) = &item.body else {
                continue;
            };
            if tool.status == ToolStatus::Done {
                let stats = diff::stats(&tool.diff);
                added += stats.0;
                removed += stats.1;
            }
            failed += usize::from(tool.status == ToolStatus::Failed);
            refused += usize::from(tool.status == ToolStatus::Declined);
        }
        let mut label = label;
        for (n, what) in [(failed, "failed"), (refused, "not allowed")] {
            if n > 0 {
                label.push_str(&format!(", {n} {what}"));
            }
        }
        let key = format!("work-{}", first.id);
        let open = live != self.toggled.contains(&key);
        let p = palette(cx);
        let rows: Vec<AnyElement> = if open {
            // How deep each step is, for those whose cards are open all the way up.
            let cards: HashSet<&str> = items.iter().map(|item| item.id.as_str()).collect();
            let mut shown: HashMap<&str, usize> = HashMap::new();
            let mut rows = Vec::new();
            for item in &items {
                let inside = item.parent.as_deref().filter(|id| cards.contains(id));
                let depth = match inside {
                    None => 0,
                    Some(parent) => match shown.get(parent) {
                        Some(depth) if self.toggled.contains(parent) => depth + 1,
                        _ => continue,
                    },
                };
                shown.insert(&item.id, depth);
                rows.push(self.step(item, depth, cx));
            }
            rows
        } else {
            vec![]
        };
        frame()
            .child(
                h_flex()
                    .id(SharedString::from(key.clone()))
                    .role(Role::Button)
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .aria_label(label.clone())
                    .test_support()
                    .aria_expanded(open)
                    .min_h(px(26.))
                    .gap(px(8.))
                    .text_color(p.soft)
                    .hover(|style| style.text_color(p.text))
                    .child(
                        Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .small()
                        .flex_none(),
                    )
                    .child(div().min_w_0().child(label))
                    .child(counts(added, removed, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx))),
            )
            .when(open, |this| {
                this.child(
                    v_flex()
                        .ml(px(7.))
                        .pl(px(16.))
                        .border_l_1()
                        .border_color(p.line)
                        .children(rows),
                )
            })
            .into_any_element()
    }

    /// One line of work, which opens to show the details.
    fn step(&self, item: &Item, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let indent = px(16. * depth as f32);
        let p = palette(cx);
        let open = self.toggled.contains(&item.id);
        let id = item.id.clone();
        let seconds = item.updated.saturating_sub(item.started) / 1000;
        let (text, trailing, details): (String, Option<AnyElement>, Option<AnyElement>) =
            match &item.body {
                Body::Thought { text } => (
                    if seconds > 0 {
                        format!("Thought for {}", duration(seconds))
                    } else {
                        "Thoughts".into()
                    },
                    None,
                    open.then(|| {
                        markdown(SharedString::from(id.clone()), text.clone()).into_any_element()
                    }),
                ),
                Body::Assistant { text } => {
                    // What a subagent says.
                    return div()
                        .py_1()
                        .pl(indent.max(px(16.)))
                        .text_color(p.soft)
                        .child(markdown(SharedString::from(id), text.clone()))
                        .into_any_element();
                }
                Body::User(prompt) => (visible(&prompt.text), None, None),
                Body::Notice { text, .. } => (visible(text), None, None),
                Body::Tool(tool) => {
                    let asks = self.session(cx).is_some_and(|session| {
                        let mut about = session.requests.iter().filter_map(|r| r.item.as_ref());
                        tool.status == ToolStatus::Running && about.any(|about| *about == id)
                    });
                    let status = match tool.status {
                        ToolStatus::Running if asks => Some(tag("Waits for you", p.orange)),
                        ToolStatus::Running => Some(busy(px(12.), p.soft).into_any_element()),
                        ToolStatus::Declined => Some(tag("Rejected", p.faint)),
                        ToolStatus::Stopped => Some(tag("Stopped", p.faint)),
                        ToolStatus::Failed => Some(tag(
                            &tool
                                .exit_code
                                .map_or("Failed".into(), |c| format!("Exit {c}")),
                            p.red,
                        )),
                        ToolStatus::Done if !tool.diff.is_empty() => {
                            let (added, removed) = diff::stats(&tool.diff);
                            Some(counts(added, removed, cx).into_any_element())
                        }
                        ToolStatus::Done => None,
                    };
                    (
                        // It does not run before it is allowed.
                        match asks {
                            true => sentence(&Tool {
                                status: ToolStatus::Declined,
                                ..tool.clone()
                            }),
                            false => sentence(tool),
                        },
                        status,
                        open.then(|| self.tool_details(&id, tool, cx)),
                    )
                }
            };
        let foldable = !matches!(item.body, Body::Notice { .. } | Body::User(_));
        let thought = matches!(item.body, Body::Thought { .. });
        let key = id.clone();
        v_flex()
            .pl(indent)
            .child(
                h_flex()
                    .id(SharedString::from(format!("step-{id}")))
                    .role(Role::Button)
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .aria_label(text.clone())
                    .test_support()
                    .aria_expanded(open)
                    .h(px(26.))
                    .gap_2()
                    .text_color(if open { p.text } else { p.soft })
                    .hover(|style| style.text_color(p.text))
                    .child(div().min_w_0().truncate().child(text))
                    .when(thought || open, |this| {
                        this.child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall(),
                        )
                    })
                    .children(trailing.map(|t| div().flex_none().child(t)))
                    .when(foldable, |this| {
                        this.on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx)))
                    }),
            )
            .children(details.map(|d| {
                div()
                    .pt_1()
                    .pb_3()
                    .text_size(crate::theme::scaled(13.))
                    .text_color(p.soft)
                    .child(d)
            }))
            .into_any_element()
    }

    fn tool_details(&self, id: &str, tool: &Tool, cx: &App) -> AnyElement {
        let p = palette(cx);
        let block = |name: &str, child: AnyElement| {
            div()
                .id(SharedString::from(format!("{name}-{id}")))
                .w_full()
                .max_h(px(360.))
                .overflow_scroll()
                .py_2()
                .child(child)
                .into_any_element()
        };
        let mono = |text: &str, color| {
            div()
                .px_3()
                .text_color(color)
                .child(SharedString::from(visible(text)))
                .into_any_element()
        };
        let mut parts = Vec::new();
        if tool.tool == ToolKind::Execute {
            parts.push(block("command", mono(&format!("$ {}", tool.title), p.text)));
        } else if tool.diff.is_empty() && !tool.input.is_null() {
            let text = serde_json::to_string_pretty(&tool.input).unwrap_or_default();
            parts.push(block("input", mono(&text, p.soft)));
        }
        if !tool.diff.is_empty() {
            parts.push(block(
                "diff",
                diff_lines(&tool.diff, 300, cx).into_any_element(),
            ));
        }
        if !tool.output.trim().is_empty() {
            parts.push(block(
                "output",
                mono(&cut_middle(&tool.output, 20_000), p.soft),
            ));
        }
        if parts.is_empty() {
            parts.push(block("none", mono("No output", p.faint)));
        }
        let line = p.line;
        v_flex()
            .w_full()
            .rounded(px(6.))
            .border_1()
            .border_color(line)
            .bg(p.card)
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(crate::theme::scaled(12.))
            .children(parts.into_iter().enumerate().map(|(n, part)| {
                div()
                    .w_full()
                    .when(n > 0, |this| this.border_t_1().border_color(line))
                    .child(part)
            }))
            .into_any_element()
    }

    /// What can be done with the last answer.
    fn answer_actions(&self, session: &Session, cx: &App) -> Vec<Button> {
        let answer = session
            .items
            .iter()
            .rev()
            .take_while(|item| !matches!(item.body, Body::User(_)))
            .find_map(|item| match &item.body {
                Body::Assistant { text } if item.parent.is_none() && !text.trim().is_empty() => {
                    Some(text.clone())
                }
                _ => None,
            });
        let backend = self.model.read(cx).agent(&session.meta.agent);
        let mut list: Vec<Button> = Vec::new();
        list.extend(answer.map(|text| {
            quiet("copy-answer", cx)
                .xsmall()
                .icon(IconName::Copy)
                .tooltip("Copy the answer")
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                })
        }));
        // The protocol gives ACP clients no way to copy a conversation.
        if !self.side && backend.is_some_and(|a| a.backend != Backend::Acp) {
            let (shell, id) = (self.shell.clone(), self.id.clone());
            list.push(
                quiet("duplicate", cx)
                    .xsmall()
                    .icon(IconName::CopyPlus)
                    .tooltip("Duplicate this session to try something else")
                    .on_click(move |_, window, cx| {
                        let _ = shell.update(cx, |shell, cx| shell.duplicate(&id, window, cx));
                    }),
            );
        }
        list
    }

    fn status_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(session) = self.session(cx) else {
            return div().into_any_element();
        };
        let p = palette(cx);
        let line = frame().pt(px(10.)).pb_4();
        if !session.requests.is_empty() || session.items.is_empty() {
            return div().h_2().into_any_element();
        }
        if !session.is_running() {
            let last = session.items.last().map(|i| &i.body);
            let silent = matches!(last, Some(Body::User(_)))
                && session.meta.last_end == Some(TurnEnd::Completed);
            return line
                .when(silent, |this| {
                    let text = "The agent ended without an answer.";
                    this.child(div().pb_1().text_color(p.soft).child(text))
                })
                .child(
                    h_flex()
                        .pb_2()
                        .children(self.answer_actions(session, cx))
                        .children(session.spent().map(|(seconds, usage)| {
                            div()
                                .pl_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::theme::scaled(12.))
                                .text_color(p.faint)
                                .child(turn_numbers(seconds, &usage))
                        })),
                )
                .when(!session.tasks.is_empty(), |this| {
                    let worker = self.model.read(cx).worker(&session.meta);
                    let what = match session.tasks.iter().any(|t| !t.agent) {
                        true => "a background command",
                        false => "a subagent",
                    };
                    this.child(
                        h_flex()
                            .gap(px(8.))
                            .text_color(p.soft)
                            .child(busy(px(12.), p.faint))
                            .child(format!("{worker} is waiting for {what}")),
                    )
                })
                .into_any_element();
        }
        let word = if session.is_stopping() {
            "Stopping".into()
        } else if session.status_line.is_empty() {
            // The block above names the step.
            doing(current(session)).into()
        } else {
            doing_now(session)
        };
        line.child(
            h_flex()
                .gap(px(9.))
                .text_color(p.soft)
                .child(busy(px(13.), p.blue))
                .child(word),
        )
        .into_any_element()
    }

    // ---- Questions from the agent ----

    fn request_card(
        &mut self,
        request: Request,
        more: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = request.id.clone();
        let p = palette(cx);
        let mono_font = cx.theme().mono_font_family.clone();
        let boxed = |name: &str| {
            div()
                .id(SharedString::from(format!("{name}-{id}")))
                .w_full()
                .max_h(px(260.))
                .overflow_scroll()
                .rounded(px(6.))
                .bg(p.fill)
                .py_2()
                .font_family(mono_font.clone())
                .text_size(crate::theme::scaled(12.5))
        };
        let editing = self
            .command_edit
            .as_ref()
            .filter(|(r, _)| *r == request.id)
            .map(|(_, input)| input.clone());
        // The usual folder needs only its name, any other its whole path.
        let own = self.session(cx).map(|s| s.meta.cwd.clone());
        let place = |cwd: &str| {
            if let Some(own) = own.as_ref().filter(|d| d.as_os_str() == cwd) {
                debil_core::session::workspace_name(own)
            } else {
                cwd.to_owned()
            }
        };
        let shown = |path: &str| match &own {
            Some(own) => visible(&diff::display_path(path, own)),
            None => visible(path),
        };
        let permission = match request.is_sign_in() {
            true => "Sign-in required",
            false => "Permission required",
        };
        let (heading, body) = match &request.kind {
            RequestKind::Command { command, cwd, .. } | RequestKind::Outside { command, cwd } => (
                permission,
                v_flex()
                    .gap_1()
                    .map(|this| match &editing {
                        Some(input) => this.child(
                            Textarea::new(input)
                                .font_family(mono_font.clone())
                                .aria_label("Command to run"),
                        ),
                        None => this.child(
                            boxed("ask-command")
                                .child(div().px_3().child(SharedString::from(visible(command)))),
                        ),
                    })
                    .child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(p.faint)
                            .child(format!("in {}", visible(&place(cwd)))),
                    )
                    .into_any_element(),
            ),
            RequestKind::Edit { diff, paths, .. } => (
                "Permission required",
                v_flex()
                    .gap_1()
                    .children(
                        paths
                            .iter()
                            .map(|path| shown(path))
                            .filter(|path| !request.title.contains(path.as_str()))
                            .map(|path| div().child(path)),
                    )
                    .when(!diff.is_empty(), |this| {
                        this.child(boxed("ask-diff").child(diff_lines(diff, 400, cx)))
                    })
                    .into_any_element(),
            ),
            RequestKind::Read { path } if request.title.contains(&shown(path)) => {
                (permission, div().into_any_element())
            }
            RequestKind::Read { path } => (
                "Permission required",
                boxed("ask-read")
                    .child(div().px_3().child(shown(path)))
                    .into_any_element(),
            ),
            RequestKind::Plan { text } => ("Plan ready", self.plan_preview(&id, text, cx)),
            RequestKind::Questions { questions } => (
                "Question",
                self.questions(&request.id, questions, window, cx),
            ),
            RequestKind::Link { url } => (
                "Permission required",
                boxed("ask-link")
                    .child(div().px_3().child(visible(url)))
                    .into_any_element(),
            ),
            RequestKind::Other { detail, .. } if detail.is_empty() => {
                (permission, div().into_any_element())
            }
            RequestKind::Other { detail, .. } => (
                "Permission required",
                boxed("ask-detail")
                    .child(div().px_3().child(SharedString::from(visible(detail))))
                    .into_any_element(),
            ),
        };
        let mut buttons = self.request_buttons(&request, editing.is_some(), cx);
        let answers = h_flex().flex_wrap().gap_2();
        let answers = if request.options.is_empty() {
            answers.children(buttons)
        } else {
            // However many and long they are, the one that refuses stays in sight.
            let at = request.options.iter().rposition(|choice| !choice.allows);
            let refusal = at.map(|n| buttons.remove(buttons.len() - request.options.len() + n));
            let (before, after) = match at {
                Some(0) => (refusal, None),
                _ => (None, refusal),
            };
            let list = h_flex().id("answers").flex_wrap().gap_2().max_w_full();
            let list = list.max_h(px(220.)).overflow_y_scroll().children(buttons);
            answers.children(before).child(list).children(after)
        };
        card(cx)
            .id("request")
            .role(Role::Group)
            .aria_label(request.title.clone())
            .rounded(px(6.))
            .border_color(p.orange.opacity(0.55))
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(dot(p.orange))
                    .child(div().flex_none().font_medium().child(heading))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(p.soft)
                            .child(visible(&request.title)),
                    )
                    .child(div().flex_1())
                    .when(more > 0, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .text_size(crate::theme::scaled(13.))
                                .text_color(p.faint)
                                .child(format!("{more} more")),
                        )
                    }),
            )
            .when(!request.reason.is_empty(), |this| {
                this.child(div().text_color(p.soft).child(visible(&request.reason)))
            })
            .child(body)
            .child(answers)
            .into_any_element()
    }

    fn plan_preview(&self, id: &str, text: &str, cx: &mut Context<Self>) -> AnyElement {
        let text = self
            .session(cx)
            .and_then(Session::plan_text)
            .unwrap_or_else(|| text.to_owned());
        div()
            .id("ask-plan")
            .w_full()
            .max_h(px(380.))
            .overflow_y_scroll()
            .child(markdown(SharedString::from(format!("plan-{id}")), text))
            .into_any_element()
    }

    fn request_buttons(
        &self,
        request: &Request,
        editing: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = request.id.clone();
        let p = palette(cx);
        let session = self.session(cx);
        let mode = session.map(|s| s.meta.mode).unwrap_or_default();
        let backend = session
            .and_then(|s| self.model.read(cx).agent(&s.meta.agent))
            .map(|a| a.backend);
        let composing = !self.composer.read(cx).text(cx).trim().is_empty();
        let mut buttons: Vec<AnyElement> = Vec::new();
        // It has to run first, and only then there is something to agree to.
        let first = match &request.kind {
            RequestKind::Command { command, .. } if request.is_sign_in() => Some(command.clone()),
            _ => None,
        };
        let runs = first.is_some();
        buttons.extend(first.map(|command| {
            solid("run-sign-in", cx)
                .label("Run in the terminal")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_beside(&command, window, cx);
                }))
                .into_any_element()
        }));
        for (n, choice) in request.options.iter().enumerate() {
            let (id, option) = (id.clone(), choice.id.clone());
            let name = SharedString::from(format!("option-{n}"));
            let button = if choice.allows && n == 0 && !runs {
                solid(name, cx)
            } else {
                Button::new(name).small().outline()
            };
            // The agent words these, and in a narrow chat all of it has to be read.
            let label = visible(&choice.label);
            buttons.push(
                button
                    .h_auto()
                    .min_h(px(24.))
                    .max_w_full()
                    .py_0p5()
                    .accessibility_label(label.clone())
                    .child(div().min_w_0().whitespace_normal().child(label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let answer = Answer::Option(option.clone());
                        this.answer(&id, answer, Remember::Once, window, cx)
                    }))
                    .into_any_element(),
            );
        }
        if !buttons.is_empty() {
            return buttons;
        }
        let deny = |label: &str, cx: &mut Context<Self>| {
            let id = id.clone();
            Button::new("deny")
                .small()
                .outline()
                .label(if composing {
                    format!("{label} with message")
                } else {
                    label.to_owned()
                })
                .tooltip_with_action(
                    "Text in the message box is sent along as the reason",
                    &RejectRequest,
                    None,
                )
                .on_click(cx.listener(move |this, _, window, cx| this.deny(&id, window, cx)))
                .into_any_element()
        };
        let allow = |label: &'static str, cx: &mut Context<Self>| {
            let id = id.clone();
            solid("allow", cx)
                .label(label)
                .tooltip_with_action("", &AllowRequest, None)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.allow(&id, Remember::Once, window, cx)
                }))
        };
        match &request.kind {
            RequestKind::Plan { .. } => {
                buttons.push(allow("Implement", cx).into_any_element());
                buttons.push(
                    Button::new("edit-plan")
                        .small()
                        .outline()
                        .label("Edit plan")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let file = this.session(cx).and_then(|s| s.meta.plan_file.clone());
                            if let Some(file) = file {
                                this.open_file(&file, None, window, cx);
                            }
                        }))
                        .into_any_element(),
                );
                buttons.push(deny("Keep planning", cx));
            }
            RequestKind::Link { url } => {
                let id = id.clone();
                buttons.push(
                    solid("open-link", cx)
                        .label("Open page")
                        .disabled(!is_web_link(url))
                        .tooltip_with_action("", &AllowRequest, None)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.allow(&id, Remember::Once, window, cx)
                        }))
                        .into_any_element(),
                );
                buttons.push(deny("Reject", cx));
            }
            RequestKind::Questions { questions } => {
                let (id, questions) = (id.clone(), questions.clone());
                buttons.push(
                    solid("reply", cx)
                        .label("Send answers")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.reply(&id, &questions, window, cx)
                        }))
                        .into_any_element(),
                );
                buttons.push(deny("Skip", cx));
            }
            kind => {
                let read_only = matches!(mode, Mode::Plan | Mode::Ask);
                let subject = self.lasting(request, cx).filter(|_| !read_only && !editing);
                let main = allow("Allow", cx);
                if let Some(subject) = subject {
                    let server = match &subject {
                        Subject::Tool(name) => server_pattern(name),
                        _ => None,
                    };
                    let what = rule_text(request);
                    // A path means another file elsewhere.
                    let everywhere = !matches!(subject, Subject::Edit(_) | Subject::Change { .. } | Subject::Read(_));
                    let page = matches!(subject, Subject::Fetch(_));
                    let (view, menu_id) = (cx.weak_entity(), id.clone());
                    let more = solid("allow-more", cx)
                        .icon(IconName::ChevronDown)
                        .rounded(px(6.))
                        .accessibility_label("More ways to allow")
                        .dropdown_menu(move |mut menu, _, _| {
                            let item = |label: String, remember| {
                                let (view, id) = (view.clone(), menu_id.clone());
                                let item = PopupMenuItem::new(label);
                                let item = if remember == Remember::Always {
                                    item.action(Box::new(AllowAlways))
                                } else {
                                    item
                                };
                                item.on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.allow(&id, remember, window, cx)
                                    });
                                })
                            };
                            menu = menu
                                .item(item("Allow once".into(), Remember::Once))
                                .item(item(
                                    format!("Allow {what} for this session"),
                                    Remember::Session,
                                ))
                                .item(item(
                                    format!("Always allow {what} in this folder"),
                                    Remember::Always,
                                ));
                            if everywhere {
                                menu = menu.item(item(
                                    format!("Always allow {what} in every folder"),
                                    Remember::Everywhere,
                                ));
                            }
                            if page {
                                menu = menu.item(item(
                                    "Always allow all web pages in this folder".into(),
                                    Remember::AllPages,
                                ));
                            }
                            if server.is_some() {
                                menu = menu
                                    .separator()
                                    .item(item(
                                        "Allow all tools of this server for this session".into(),
                                        Remember::ServerSession,
                                    ))
                                    .item(item(
                                        "Always allow all tools of this server".into(),
                                        Remember::ServerAlways,
                                    ));
                            }
                            if let Some(backend) = backend {
                                let (view, id) = (view.clone(), menu_id.clone());
                                menu = menu.separator().item(
                                    PopupMenuItem::new("Bypass permissions from now on…").on_click(
                                        move |_, window, cx| {
                                            let (view, id) = (view.clone(), id.clone());
                                            let apply: Pick<Mode> =
                                                std::rc::Rc::new(move |mode, window, cx| {
                                                    let _ = view.update(cx, |this, cx| {
                                                        this.composer.update(cx, |c, cx| {
                                                            c.set_mode(mode, cx)
                                                        });
                                                        this.allow(&id, Remember::Once, window, cx);
                                                    });
                                                });
                                            confirm_mode(Mode::Bypass, backend, apply, window, cx);
                                        },
                                    ),
                                );
                            }
                            menu
                        });
                    buttons.push(h_flex().gap_px().child(main).child(more).into_any_element());
                } else {
                    buttons.push(main.into_any_element());
                }
                buttons.push(deny("Reject", cx));
                if let RequestKind::Command {
                    command,
                    editable: true,
                    ..
                }
                | RequestKind::Outside { command, .. } = kind
                {
                    if !editing {
                        let (id, command) = (id.clone(), command.clone());
                        buttons.push(
                            quiet("edit-command", cx)
                                .icon(IconName::Pencil)
                                .tooltip("Edit command")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.edit_command(&id, command.clone(), window, cx)
                                }))
                                .into_any_element(),
                        );
                    }
                    let (id, command) = (id.clone(), command.clone());
                    buttons.push(
                        quiet("rewrite-command", cx)
                            .icon(IconName::WandSparkles)
                            .loading(self.rewriting)
                            .tooltip("Describe a change to this command")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.rewrite_command(&id, &command, window, cx)
                            }))
                            .into_any_element(),
                    );
                }
                if request.id.is_empty() {
                    buttons.push(tag("", p.faint));
                }
            }
        }
        buttons
    }

    fn edit_command(
        &mut self,
        request: &str,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 12)
                .default_value(command)
        });
        input.focus_handle(cx).focus(window, cx);
        self.command_edit = Some((request.into(), input));
        cx.notify();
    }

    /// Lets a model change the command as described. The result still waits for a yes.
    fn rewrite_command(
        &mut self,
        request: &str,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .command_edit
            .as_ref()
            .filter(|(r, _)| r == request)
            .map_or(command.to_owned(), |(_, i)| i.read(cx).value().to_string());
        let (view, request) = (cx.weak_entity(), request.to_owned());
        prompt_text(
            "Change command",
            "What should be different, such as “only the unit tests”",
            "Change",
            String::new(),
            window,
            cx,
            move |wish, window, cx| {
                let prompt = assist::change_command(&current, &wish);
                let request = request.clone();
                let _ = view.update(cx, |this, cx| {
                    let Some(meta) = this.session(cx).map(|s| s.meta.clone()) else {
                        return;
                    };
                    this.rewriting = true;
                    cx.notify();
                    let answer = this.model.update(cx, |model, cx| {
                        model.assist(&meta.cwd, Some(&meta.agent), prompt, cx)
                    });
                    cx.spawn_in(window, async move |this, cx| {
                        let answer = answer.await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.rewriting = false;
                            let open = this
                                .session(cx)
                                .is_some_and(|s| s.requests.iter().any(|r| r.id == request));
                            match answer {
                                Ok(text) if open => {
                                    this.edit_command(&request, assist::unfence(&text), window, cx)
                                }
                                Ok(_) => {}
                                Err(error) => this.model.update(cx, |model, cx| {
                                    let text = format!("The command was not changed: {error}");
                                    model.message(Level::Error, text, cx)
                                }),
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                });
            },
        );
    }

    fn questions(
        &mut self,
        id: &str,
        questions: &[Question],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let mut list = v_flex()
            .id("questions")
            .w_full()
            .max_h(px(420.))
            .overflow_y_scroll()
            .gap_4();
        for (n, question) in questions.iter().enumerate() {
            let key = (id.to_owned(), n);
            let picked = self.picks.get(&key).cloned().unwrap_or_default();
            let input = self
                .typed
                .entry(key.clone())
                .or_insert_with(|| {
                    let placeholder = if question.options.is_empty() {
                        "Your answer"
                    } else {
                        "Something else"
                    };
                    cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(placeholder)
                            .masked(question.secret)
                    })
                })
                .clone();
            let multiple = question.multiple;
            // The hint goes once there is an answer.
            let open = self.wrong.get(&key).is_none_or(|w| *w != LEFT_OUT)
                || picked.is_empty() && input.read(cx).value().trim().is_empty();
            let options = question
                .options
                .iter()
                .enumerate()
                .map(|(o, (label, detail))| {
                    let (key, value) = (key.clone(), label.clone());
                    let on = picked.contains(label);
                    let change = cx.listener(move |this, on: &bool, _, cx| {
                        let picks = this.picks.entry(key.clone()).or_default();
                        if !multiple {
                            picks.clear();
                        }
                        picks.retain(|p| *p != value);
                        if *on {
                            picks.push(value.clone());
                        }
                        cx.notify();
                    });
                    let id = SharedString::from(format!("q{n}-{o}"));
                    let choice = if multiple {
                        let choice = Checkbox::new(id).label(label.clone()).checked(on);
                        choice.on_change(change).into_any_element()
                    } else {
                        let choice = Radio::new(id).label(label.clone()).checked(on);
                        choice.on_change(change).into_any_element()
                    };
                    v_flex().child(choice).when(!detail.is_empty(), |this| {
                        this.child(
                            div()
                                .pl_6()
                                .text_size(crate::theme::scaled(13.))
                                .text_color(p.soft)
                                .child(detail.clone()),
                        )
                    })
                });
            list = list.child(
                v_flex()
                    .gap_2()
                    .child(div().font_medium().child(visible(&question.text)))
                    .children(options)
                    .when(question.expect != Expect::Choice, |this| {
                        this.child(Input::new(&input).small().aria_label(question.text.clone()))
                    })
                    .when(
                        question.expect == Expect::Anything && !question.secret,
                        |this| this.child(self.answer_files(&key, n, cx)),
                    )
                    .children(self.wrong.get(&key).filter(|_| open).map(|text| {
                        div()
                            .id(("wrong", n))
                            .role(Role::Alert)
                            .text_size(crate::theme::scaled(13.))
                            .text_color(p.red)
                            .child(*text)
                    })),
            );
        }
        list.into_any_element()
    }

    /// The files that go along with an answer, and a button for more.
    fn answer_files(
        &self,
        key: &(String, usize),
        n: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let files = self.files.get(key).cloned().unwrap_or_default();
        let chips = files.into_iter().enumerate().map(|(f, path)| {
            let (key, name) = (key.clone(), path.file_name().unwrap_or(path.as_os_str()));
            quiet(SharedString::from(format!("answer-file-{n}-{f}")), cx)
                .xsmall()
                .icon(IconName::X)
                .label(visible(&name.to_string_lossy()))
                .tooltip("Leave this file out")
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(files) = this.files.get_mut(&key) {
                        files.retain(|p| *p != path);
                    }
                    cx.notify();
                }))
        });
        let chips: Vec<_> = chips.collect();
        let (add, dropped) = (key.clone(), key.clone());
        h_flex()
            .id(("answer-files", n))
            .flex_wrap()
            .gap_1()
            .children(chips)
            .child(
                quiet(("answer-attach", n), cx)
                    .xsmall()
                    .icon(IconName::Paperclip)
                    .label("Attach files")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_answer_files(add.clone(), window, cx)
                    })),
            )
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                this.add_answer_files(&dropped, paths.paths(), cx)
            }))
    }

    fn add_answer_files(
        &mut self,
        key: &(String, usize),
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        let files = self.files.entry(key.clone()).or_default();
        for path in paths {
            if !files.contains(path) {
                files.push(path.clone());
            }
        }
        cx.notify();
    }

    fn choose_answer_files(
        &mut self,
        key: (String, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(paths))) => this.add_answer_files(&key, &paths, cx),
                Ok(Err(error)) => this.model.update(cx, |model, cx| {
                    let text = format!(
                        "The file dialog could not be opened: {error:#}. Drop the file here or type its path into the answer."
                    );
                    model.message(Level::Error, text, cx)
                }),
                _ => {}
            });
        })
        .detach();
    }

    fn reply(
        &mut self,
        id: &str,
        questions: &[Question],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut answers = Vec::new();
        let warned = !self.wrong.is_empty() && self.wrong.values().all(|w| *w == LEFT_OUT);
        self.wrong.clear();
        for (n, question) in questions.iter().enumerate() {
            let key = (id.to_owned(), n);
            let mut answer = self.picks.get(&key).cloned().unwrap_or_default();
            if let Some(input) = self.typed.get(&key) {
                let text = input.read(cx).value().trim().to_owned();
                if !text.is_empty() {
                    // Words of one's own take the place of the only choice.
                    if !question.multiple {
                        answer.clear();
                    }
                    answer.push(text);
                }
            }
            if let Some(files) = self.files.get(&key).filter(|f| !f.is_empty()) {
                let files: Vec<_> = files.iter().map(|p| p.display().to_string()).collect();
                let files = format!("Attached files:\n{}", files.join("\n"));
                match answer.last_mut() {
                    Some(last) => last.push_str(&format!("\n\n{files}")),
                    None => answer.push(files),
                }
            }
            if let Some(problem) = question.problem(&answer) {
                self.wrong.insert(key, problem);
            } else if answer.is_empty() && !warned && question.expect == Expect::Anything {
                // A form says by itself what may stay empty.
                self.wrong.insert(key, LEFT_OUT);
            }
            answers.push(answer);
        }
        if !self.wrong.is_empty() {
            return cx.notify();
        }
        self.picks.retain(|key, _| key.0 != id);
        self.typed.retain(|key, _| key.0 != id);
        self.files.retain(|key, _| key.0 != id);
        self.answer(id, Answer::Questions(answers), Remember::Once, window, cx);
    }

    // ---- Tray: tasks, queue, goal and changes above the message box ----

    fn tasks(&self, plan: &[PlanEntry], cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let done = plan.iter().filter(|e| e.status == PlanStatus::Done).count();
        let open = self.toggled.contains("tasks");
        let current = plan
            .iter()
            .find(|e| e.status == PlanStatus::Active)
            .map(|e| visible(&e.text));
        v_flex()
            .child(
                tray_row("tasks", cx)
                    .aria_label("Task list")
                    .aria_expanded(open)
                    .hover(|style| style.text_color(p.text))
                    .child(Icon::new(IconName::ListTodo).small())
                    .child(format!("{done} of {} tasks done", plan.len()))
                    .children(
                        current
                            .filter(|_| !open)
                            .map(|t| div().min_w_0().truncate().text_color(p.faint).child(t)),
                    )
                    .child(div().flex_1())
                    .child(
                        Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronUp
                        })
                        .xsmall(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle("tasks", cx))),
            )
            .when(open, |this| {
                this.child(
                    v_flex()
                        .id("task-list")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .px_3()
                        .pb_2()
                        .gap_1()
                        .children(plan.iter().map(|entry| {
                            let (icon, color) = match entry.status {
                                PlanStatus::Done => (IconName::CircleCheck, p.green),
                                PlanStatus::Active => (IconName::CircleDot, p.blue),
                                PlanStatus::Pending => (IconName::Circle, p.faint),
                            };
                            h_flex()
                                .items_start()
                                .gap_2()
                                .child(Icon::new(icon).small().text_color(color).mt(px(2.)))
                                .child(div().flex_1().min_w_0().child(visible(&entry.text)))
                        })),
                )
            })
            .into_any_element()
    }

    /// The computer with the session cannot be reached now.
    fn away(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (host, link) = self.model.read(cx).link_of(&self.id)?;
        let name = visible(host.name());
        let icon = Icon::new(crate::remote::host_icon(&host)).small();
        let row = |text: String| {
            tray_row("server-away", cx)
                .child(icon)
                .child(div().flex_1().min_w_0().py_1().child(text))
        };
        let why = match link {
            Link::Connected => return None,
            Link::Connecting => {
                return Some(row(format!("Connecting to {name}…")).into_any_element());
            }
            Link::Away(why) => why,
        };
        let row = row(format!("No connection to {name}. Its agents go on there."));
        let button = quiet("connect-server", cx)
            .xsmall()
            .label("Connect")
            .when(!why.is_empty(), |this| this.tooltip(visible(&why)))
            .on_click(cx.listener(move |this, _, _, cx| this.model.read(cx).connect(&host)));
        Some(row.child(button).into_any_element())
    }

    /// The session has cost as much as it may, and what can be done about that.
    fn over_limit(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.session(cx).filter(|s| s.is_over())?;
        let limit = session.meta.limit?;
        let cost = session.meta.usage.cost.unwrap_or(0.);
        // A small limit would be reached again at once.
        let step = limit.max(1.);
        let higher = (cost / step).floor() * step + step;
        let button = |name: &'static str, label: String, limit: Option<f64>| {
            quiet(name, cx).xsmall().label(label).on_click(cx.listener(
                move |this: &mut Self, _, _, cx| {
                    let id = this.id.clone();
                    this.model.read(cx).to(&id, Do::Limit(limit));
                },
            ))
        };
        let text = format!("Stopped at its limit: {} of ${limit}", dollars(cost));
        Some(
            tray_row("over-limit", cx)
                .child(Icon::new(IconName::CirclePause).small())
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(button("raise-limit", format!("Go on up to ${higher}"), Some(higher)))
                .child(button("no-limit", "No limit".into(), None))
                .into_any_element(),
        )
    }

    fn queue(
        &self,
        queue: &[Prompt],
        paused: bool,
        running: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        v_flex()
            .when(paused, |this| {
                this.child(
                    tray_row("queue-paused", cx)
                        .child(Icon::new(IconName::CirclePause).small())
                        .child("Queue paused")
                        .child(div().flex_1())
                        .child(quiet("resume-queue", cx).xsmall().label("Resume").on_click(
                            cx.listener(|this, _, _, cx| {
                                let id = this.id.clone();
                                this.model.read(cx).to(&id, Do::ResumeQueue);
                            }),
                        )),
                )
            })
            .children(queue.iter().enumerate().map(|(n, prompt)| {
                let name = |what: &str| SharedString::from(format!("queue-{what}-{n}"));
                if self.session(cx).and_then(Session::editing) == Some(n) {
                    return tray_row(("queue", n), cx)
                        .child(Icon::new(IconName::Pencil).small())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child("In the message box. It waits here until you send it again"),
                        )
                        .child(
                            quiet(name("leave"), cx)
                                .xsmall()
                                .label("Leave as it was")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.composer.update(cx, |c, cx| c.clear(window, cx));
                                    let id = this.id.clone();
                                    this.model.read(cx).edit_queued(&id, None);
                                })),
                        );
                }
                tray_row(("queue", n), cx)
                    .child(Icon::new(IconName::CornerDownRight).small())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.text)
                            .child(visible(prompt.text.lines().next().unwrap_or("Picture"))),
                    )
                    .child(
                        quiet(name("now"), cx)
                            .xsmall()
                            .label("Send now")
                            .when(running, |b| b.tooltip("Stops the current turn first"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = this.id.clone();
                                this.model.read(cx).send_now(&id, n);
                            })),
                    )
                    .child(
                        quiet(name("edit"), cx)
                            .xsmall()
                            .icon(IconName::Pencil)
                            .tooltip("Change it in the message box")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let id = this.id.clone();
                                let prompt = this
                                    .model.read(cx).edit_queued(&id, Some(n));
                                if let Some(prompt) = prompt {
                                    this.insert(prompt, window, cx);
                                }
                            })),
                    )
                    .child(
                        quiet(name("remove"), cx)
                            .xsmall()
                            .icon(IconName::X)
                            .tooltip("Remove from the queue")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = this.id.clone();
                                let model = this.model.read(cx);
                                if let Some(queued) = model.queued(&id, Some(n)) {
                                    model.to(&id, Do::Unqueue(queued));
                                }
                            })),
                    )
            }))
            .into_any_element()
    }

    fn goal(&self, goal: &str, cx: &mut Context<Self>) -> AnyElement {
        tray_row("goal", cx)
            .child(Icon::new(IconName::Target).small())
            .child("Goal")
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(palette(cx).text)
                    .child(visible(goal)),
            )
            .child(
                quiet("end-goal", cx)
                    .xsmall()
                    .label("Give up goal")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.read(cx).to(&this.id, Do::DropGoal);
                    })),
            )
            .into_any_element()
    }

    /// Who else works on this task, and the choice between them.
    fn arena(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let meta = &self.session(cx)?.meta;
        let arena = meta.arena.clone()?;
        let name = self.model.read(cx).worker(meta);
        let others = self.model.read(cx).sessions.rivals(&self.id);
        let text = match others.len() {
            1 => format!("{name}, against 1 other"),
            n => format!("{name}, against {n} others"),
        };
        let group: Vec<String> = others.into_iter().chain([self.id.clone()]).collect();
        Some(
            tray_row("arena", cx)
                .flex_wrap()
                .child(Icon::new(IconName::Swords).small())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(palette(cx).text)
                        .child(visible(&text)),
                )
                .child(
                    Checkbox::new("together")
                        .small()
                        .label("Write to all")
                        .checked(arena.together)
                        .on_change(cx.listener(|this, on: &bool, _, cx| {
                            let (id, on) = (this.id.clone(), *on);
                            this.model
                                .read(cx)
                                .to(&id, Do::Together(on));
                        })),
                )
                .child(
                    Button::new("keep")
                        .xsmall()
                        .outline()
                        .label("Keep this one")
                        .on_click(cx.listener(|this, _, window, cx| this.keep(window, cx))),
                )
                .child(
                    quiet("arena-menu", cx)
                        .xsmall()
                        .icon(IconName::Ellipsis)
                        .accessibility_label("Arena actions")
                        .dropdown_menu_with_anchor(Anchor::BottomRight, {
                            let view = cx.weak_entity();
                            move |menu, _, _| {
                                let (beside, all) = (view.clone(), view.clone());
                                let mut group = group.clone();
                                group.sort();
                                menu.item(
                                    PopupMenuItem::new("Show all next to each other")
                                        .icon(IconName::Columns2)
                                        .on_click(move |_, window, cx| {
                                            let page = crate::shell::Page::Sessions(group.clone());
                                            let _ = beside.update(cx, |this, cx| {
                                                let _ = this.shell.update(cx, |shell, cx| {
                                                    shell.open(page, window, cx)
                                                });
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("Keep all as separate sessions")
                                        .icon(IconName::Split)
                                        .on_click(move |_, _, cx| {
                                            let _ = all.update(cx, |this, cx| {
                                                let id = this.id.clone();
                                                this.model.read(cx).end_arena(&id);
                                            });
                                        }),
                                )
                            }
                        }),
                )
                .into_any_element(),
        )
    }

    fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (model, shell, id) = (self.model.clone(), self.shell.clone(), self.id.clone());
        agree(
            "Keep this result?",
            "The other agents stop and their sessions are marked as done. What they wrote is committed on their branches, and their worktrees are removed.",
            "Keep this one",
            window,
            cx,
            move |window, cx| {
                model.update(cx, |model, cx| model.keep(&id, cx));
                let page = crate::shell::Page::Sessions(vec![id.clone()]);
                let _ = shell.update(cx, |shell, cx| shell.open(page, window, cx));
            },
        );
    }

    /// Subagents and background commands, each with a button that ends only this one.
    fn at_work(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tasks = &self.session(cx)?.tasks;
        if tasks.is_empty() {
            return None;
        }
        let p = palette(cx);
        let agents = tasks.iter().filter(|t| t.agent).count();
        let count = |n: usize, one: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {one}s")),
        };
        let parts = [
            count(agents, "subagent"),
            count(tasks.len() - agents, "background command"),
        ];
        let summary = parts
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" and ");
        let verb = if tasks.len() == 1 { "runs" } else { "run" };
        let session = self.model.read(cx).session(&self.id);
        let several = tasks.len() > 1 || session.is_some_and(|s| s.is_running());
        let all = several.then(|| {
            let (model, session) = (self.model.clone(), self.id.clone());
            quiet("stop-all", cx)
                .xsmall()
                .label("Stop all")
                .tooltip("Stop the agent and everything that runs beside it")
                .on_click(move |_, _, cx| {
                    model.read(cx).to(&session, Do::StopAll);
                })
        });
        let rows = tasks.iter().enumerate().map(|(n, task)| {
            let (id, model) = (task.id.clone(), self.model.clone());
            let session = self.id.clone();
            let (icon, usual) = match task.agent {
                true => (IconName::Bot, "Subagent"),
                false => (IconName::SquareTerminal, "Command"),
            };
            let title = visible(&task.title);
            h_flex()
                .flex_none()
                .h(px(28.))
                .gap_2()
                .child(Icon::new(icon).small())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(if title.is_empty() {
                            usual.into()
                        } else {
                            title
                        }),
                )
                .when(task.movable, |this| {
                    let (id, model) = (task.id.clone(), self.model.clone());
                    let session = self.id.clone();
                    this.child(
                        quiet(("move-task", n), cx)
                            .xsmall()
                            .label("To the background")
                            .tooltip("The agent goes on and hears of the result later")
                            .on_click(move |_, _, cx| {
                                let id = id.clone();
                                model.update(cx, |m, _| {
                                    m.to(&session, Do::MoveTask(id))
                                });
                            }),
                    )
                })
                .child(
                    quiet(("stop-task", n), cx)
                        .xsmall()
                        .icon(IconName::Square)
                        .tooltip("Stop only this one")
                        .on_click(move |_, _, cx| {
                            let id = id.clone();
                            model.read(cx).to(&session, Do::StopTask(id));
                        }),
                )
        });
        Some(
            v_flex()
                .id("tasks-at-work")
                .px_3()
                .py_1()
                .max_h(px(150.))
                .overflow_y_scroll()
                .text_size(crate::theme::scaled(13.))
                .text_color(p.soft)
                .child(
                    h_flex()
                        .flex_none()
                        .justify_between()
                        .text_color(p.text)
                        .child(format!("{summary} {verb}"))
                        .children(all),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    /// "3 files changed" with links to them, as long as nobody looked.
    fn changed(&self, running: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let tally = *self.model.read(cx).tallies.get(&self.id)?;
        if tally.files == 0 && !tally.failed || self.side {
            return None;
        }
        let text = match tally.files {
            _ if tally.failed => "Some changes could not be read".to_owned(),
            1 => "1 file changed".into(),
            n => format!("{n} files changed"),
        };
        let meta = &self.session(cx)?.meta;
        let (agent, dir) = (meta.agent.clone(), meta.cwd.clone());
        let wanted = agent.clone();
        let at = dir.clone();
        Some(
            tray_row("changed", cx)
                .flex_wrap()
                .child(Icon::new(IconName::Pencil).small())
                .child(div().flex_none().text_color(p.text).child(text))
                .child(counts(tally.added, tally.removed, cx).flex_none())
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_wrap()
                        .justify_end()
                        .ml_auto()
                        .gap_1()
                        .child(
                            div()
                                .id("quick-review-area") // The list should be there by the time of the click.
                                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                                    if *over {
                                        this.model.update(cx, |m, cx| {
                                            m.load_models(&wanted, Some(&at), cx)
                                        });
                                    }
                                }))
                                .child(self.review_button(running, &agent, &dir, cx)),
                        )
                        .child(link("view-changes", "View changes", cx).on_click(
                            cx.listener(|this, _, window, cx| this.show(Kind::Changes, window, cx)),
                        ))
                        // While the agent writes, more changes than those counted would be marked.
                        .when(!running, |this| {
                            this.child(link("accept-all", "Mark as seen", cx).on_click(
                                cx.listener(|this, _, _, cx| {
                                    let id = this.id.clone();
                                    this.model.read(cx).to(&id, Do::Accept);
                                }),
                            ))
                        }),
                )
                .into_any_element(),
        )
    }

    /// Reviews at once with the model for that, or with another one behind the arrow.
    fn review_button(
        &self,
        running: bool,
        agent: &str,
        dir: &Path,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (model, view) = (self.model.clone(), cx.weak_entity());
        let (agent, dir) = (agent.to_owned(), dir.to_owned());
        let review = |this: &mut Self, with: Option<String>, cx: &mut Context<Self>| {
            let id = this.id.clone();
            this.model.read(cx).to(&id, Do::Review(with));
        };
        h_flex()
            .child(
                quiet("quick-review", cx)
                    .xsmall()
                    .icon(IconName::ScanSearch)
                    .map(|this| match self.narrow {
                        Some(_) => this.accessibility_label("Quick review"),
                        None => this.label("Quick review"),
                    })
                    .tooltip("Look for mistakes in the changes")
                    .disabled(running)
                    .on_click(cx.listener(move |this, _, _, cx| review(this, None, cx))),
            )
            .child(
                quiet("review-with", cx)
                    .xsmall()
                    .icon(IconName::ChevronDown)
                    .tooltip("Review with another model")
                    .disabled(running)
                    .dropdown_menu_with_anchor(Anchor::BottomRight, move |menu, _, cx| {
                        let models = model.read(cx).models_of(&agent, Some(&dir));
                        let items = models.into_iter().map(|model| {
                            let view = view.clone();
                            PopupMenuItem::new(visible(&model.name)).on_click(move |_, _, cx| {
                                let with = Some(model.id.clone());
                                let _ = view.update(cx, |this, cx| review(this, with, cx));
                            })
                        });
                        let menu = menu.label("Review with");
                        let menu = items.fold(menu, |menu, item| menu.item(item));
                        menu.scrollable(true).max_h(px(420.))
                    }),
            )
    }

    // ---- Header ----

    fn outline(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entries: Vec<(usize, String)> = self
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(row, block)| {
                let Block::Item(index) = block else {
                    return None;
                };
                match &self.session(cx)?.items.get(*index)?.body {
                    Body::User(p) => Some((row, debil_core::session::first_line(&p.text, 60))),
                    _ => None,
                }
            })
            .collect();
        let scroller = self.scroller.clone();
        quiet("outline", cx)
            .icon(IconName::TableOfContents)
            .tooltip("Messages in this session")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                if entries.is_empty() {
                    menu = menu.label("No messages yet");
                }
                for (row, text) in &entries {
                    let (scroller, row) = (scroller.clone(), *row);
                    menu =
                        menu.item(PopupMenuItem::new(visible(text)).on_click(move |_, _, cx| {
                            scroller.update(cx, |s, cx| s.scroll_to_item(row, cx));
                        }));
                }
                menu.scrollable(true).max_h(px(420.))
            })
    }

    /// Opens the list of MCP servers, once the agent has said how they are.
    fn servers(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let servers = &self.session(cx)?.servers;
        if servers.is_empty() {
            return None;
        }
        let bad = servers.iter().any(|s| s.on && !s.error.is_empty());
        let p = palette(cx);
        let icon = Icon::new(IconName::Plug).when(bad, |this| this.text_color(p.orange));
        let (model, id, shell) = (self.model.clone(), self.id.clone(), self.shell.clone());
        let button = quiet("session-servers", cx)
            .icon(icon)
            .tooltip(match bad {
                true => "An MCP server does not work",
                false => "MCP servers of this session",
            })
            .on_click(move |_, window, cx| {
                let (model, id, shell) = (model.clone(), id.clone(), shell.clone());
                window.open_dialog(cx, move |dialog, _, cx| {
                    let shell = shell.clone();
                    let servers = model.read(cx).session(&id).map(|s| s.servers.clone());
                    let servers = servers.unwrap_or_default().into_iter().enumerate();
                    let rows = servers.map(|(n, s)| server_row(n, s, &model, &id, cx));
                    dialog
                        .title("MCP servers of this session")
                        .w(px(560.))
                        .child(
                            v_flex()
                                .id("servers")
                                .max_h(px(480.))
                                .overflow_y_scroll()
                                .children(rows.collect::<Vec<_>>()),
                        )
                        .footer(
                            h_flex().justify_end().child(
                                Button::new("server-setup")
                                    .label("Set up servers…")
                                    .on_click(move |_, window, cx| {
                                        window.close_dialog(cx);
                                        let _ = shell.update(cx, |shell, cx| {
                                            shell.open(crate::shell::Page::Customize, window, cx);
                                            shell.show_servers(cx);
                                        });
                                    }),
                            ),
                        )
                });
            });
        Some(button.into_any_element())
    }

    fn header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let Some(session) = model.session(&self.id) else {
            return div().into_any_element();
        };
        let backend = model.shown_backend(&session.meta);
        let agent = model.worker(&session.meta);
        let left = model.settings.agent_left;
        let place = workspace_name(session.meta.project());
        let beside = self.pane_open && !self.tight() && self.narrow.is_none();
        let parent = session.meta.parent.clone();
        let p = palette(cx);
        let (shell, id) = (self.shell.clone(), self.id.clone());
        let (rename, title) = (self.id.clone(), visible(&session.title()));
        h_flex()
            .w_full()
            .flex_none()
            .h(HEADER)
            .border_b_1()
            .border_color(p.line)
            .pl_4()
            .pr_2()
            .gap_2()
            .child(
                div()
                    .id("agent-name")
                    .flex_none()
                    .child(Icon::new(agent_icon(backend)).small().text_color(p.soft))
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(agent.clone()).build(window, cx)
                    }),
            )
            .when_some(parent, |this, parent| {
                this.child(
                    quiet("parent", cx)
                        .xsmall()
                        .icon(IconName::CornerLeftUp)
                        .tooltip("Open the session this one belongs to")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let page = crate::shell::Page::Sessions(vec![parent.clone()]);
                            let _ = this
                                .shell
                                .update(cx, |shell, cx| shell.open(page, window, cx));
                        })),
                )
            })
            .child(
                div()
                    .id("title")
                    .min_w_0()
                    .truncate()
                    .child(title)
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.click_count() == 2 {
                            let _ = this
                                .shell
                                .update(cx, |shell, cx| shell.rename(&rename, window, cx));
                        }
                    })),
            )
            // Beside panels the title needs the room, and the folder is at the top of the window.
            .when(!beside, |this| {
                this.child(
                    h_flex()
                        .flex_none()
                        .pl_1()
                        .gap(px(6.))
                        .text_color(p.soft)
                        .child(Icon::new(IconName::Folder).small())
                        .child(visible(&place)),
                )
            })
            .child(div().flex_1())
            .children(self.servers(cx))
            .child(self.outline(cx))
            .child(
                quiet("session-menu", cx)
                    .icon(IconName::Ellipsis)
                    .accessibility_label("Session actions")
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                        Shell::session_menu(menu, shell.clone(), &id, window, cx)
                    }),
            )
            .child(
                quiet("open-pane", cx)
                    .icon(match left {
                        true => IconName::PanelRight,
                        false => IconName::PanelLeft,
                    })
                    .tooltip_with_action("Panels", &TogglePane, None)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_pane(window, cx))),
            )
            .into_any_element()
    }
}

/// A line in the grey area above the message box.
fn tray_row(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    h_flex()
        .id(id)
        .min_h(px(32.))
        .px_3()
        .gap_2()
        .text_size(crate::theme::scaled(13.))
        .text_color(palette(cx).soft)
}

fn quoted(text: &str) -> String {
    let lines = text
        .trim()
        .lines()
        .map(|l| format!("> {l}").trim_end().to_owned());
    format!("{}\n\n", lines.collect::<Vec<_>>().join("\n"))
}

fn frame() -> Div {
    div().w_full().max_w(COLUMN).mx_auto().px_6().py(px(6.))
}

fn tag(text: &str, color: Hsla) -> AnyElement {
    div()
        .text_size(crate::theme::scaled(12.))
        .text_color(color)
        .child(text.to_owned())
        .into_any_element()
}

/// What the agent does right now, as one line.
pub fn doing_now(session: &Session) -> String {
    if !session.is_running()
        && let Some(work) = session.tasks.iter().find(|t| t.agent)
    {
        return format!("Subagent: {}", visible(&work.title));
    }
    if !session.status_line.is_empty() {
        return visible(&session.status_line);
    }
    match current(session).map(|i| &i.body) {
        Some(Body::Tool(tool)) if tool.status == ToolStatus::Running => sentence(tool),
        _ => doing(current(session)).into(),
    }
}

/// The step the agent is at: a tool that still runs, also when a message sent meanwhile follows it.
fn current(session: &Session) -> Option<&Item> {
    let last = session.items.last();
    if !matches!(last.map(|i| &i.body), Some(Body::User(_))) {
        return last;
    }
    let running = |i: &&Item| matches!(&i.body, Body::Tool(t) if t.status == ToolStatus::Running);
    session.items.iter().rev().take(20).find(running).or(last)
}

/// The same in a word or two.
fn doing(item: Option<&Item>) -> &'static str {
    match item.map(|i| &i.body) {
        Some(Body::Thought { .. }) => "Thinking",
        Some(Body::Assistant { .. }) => "Writing",
        Some(Body::Tool(tool))
            if tool.status == ToolStatus::Running
                && matches!(tool.name.as_str(), "TaskOutput" | "BashOutput") =>
        {
            "Waiting for a background command"
        }
        Some(Body::Tool(tool)) if tool.status == ToolStatus::Running => match tool.tool {
            ToolKind::Read => "Reading",
            ToolKind::Edit => "Editing",
            ToolKind::Search => "Searching",
            ToolKind::Execute => "Running command",
            ToolKind::Fetch => "Fetching",
            ToolKind::Agent => "Waiting for subagent",
            ToolKind::Other => "Working",
        },
        Some(Body::Tool(_)) => "Deciding action",
        _ => "Analyzing",
    }
}

fn android_sentence(tool: &Tool, say: impl Fn(&str, &str, &str) -> String) -> String {
    let word = |key: &str| {
        visible(
            tool.input[key]
                .as_str()
                .unwrap_or_default()
                .lines()
                .next()
                .unwrap_or_default(),
        )
    };
    let aim = match (word("name"), tool.input["element"].as_u64()) {
        (name, _) if !name.is_empty() => format!("“{name}”"),
        (_, Some(element)) => format!("element {element}"),
        _ => "a place on the screen".into(),
    };
    let (verb, what) = match tool.input["action"].as_str().unwrap_or_default() {
        "list" => (say("Listing", "Listed", "List"), "the emulators".into()),
        "open" => (
            say("Opening", "Opened", "Open"),
            format!("the emulator {}", word("device")),
        ),
        "look" => (say("Looking", "Looked", "Look"), "at the emulator".into()),
        "screenshot" => (
            say("Taking", "Took", "Take"),
            "a picture of the emulator".into(),
        ),
        "press" => (say("Pressing", "Pressed", "Press"), aim),
        "type" => (
            say("Typing", "Typed", "Type"),
            format!("“{}”", word("text")),
        ),
        "swipe" => (say("Swiping", "Swiped", "Swipe"), word("direction")),
        "key" => (say("Pressing", "Pressed", "Press"), word("key")),
        "wait" => (say("Waiting", "Waited", "Wait"), "for the emulator".into()),
        "logs" => (
            say("Reading", "Read", "Read"),
            "the log of the emulator".into(),
        ),
        "install" => (say("Installing", "Installed", "Install"), word("path")),
        "start" => (say("Starting", "Started", "Start"), word("app")),
        other => (
            say("Using", "Used", "Use"),
            format!("the emulator: {other}"),
        ),
    };
    format!("{verb} {what}")
}

/// `Ran cargo test`, `Read src/main.rs`: a tool call as a person would tell it. What did not
/// happen is named without claiming that it did: `Edit src/main.rs`, with the mark behind it.
pub fn sentence(tool: &Tool) -> String {
    let title = visible(tool.title.lines().next().unwrap_or_default());
    let running = tool.status == ToolStatus::Running;
    let say = |now: &str, done: &str, not: &str| {
        // A command that ends with an error did run.
        let ran = tool.status == ToolStatus::Done || tool.exit_code.is_some();
        let verb = match (running, ran) {
            (true, _) => now,
            (_, true) => done,
            _ => not,
        };
        verb.to_owned()
    };
    if tool.name == "Browser" {
        let word = |key: &str| {
            let text = tool.input[key].as_str().unwrap_or_default();
            visible(text.lines().next().unwrap_or_default())
        };
        let (verb, what) = match tool.input["action"].as_str().unwrap_or_default() {
            "open" => (say("Opening", "Opened", "Open"), word("url")),
            "read" => (say("Reading", "Read", "Read"), "the page".into()),
            "click" => (say("Clicking", "Clicked", "Click"), "on the page".into()),
            "type" => (
                say("Typing", "Typed", "Type"),
                format!("“{}”", word("text")),
            ),
            "press" => (say("Pressing", "Pressed", "Press"), word("key")),
            "scroll" => (say("Scrolling", "Scrolled", "Scroll"), "the page".into()),
            "screenshot" => (
                say("Taking", "Took", "Take"),
                "a picture of the page".into(),
            ),
            "console" => (
                say("Reading", "Read", "Read"),
                "the console of the page".into(),
            ),
            "network" => (
                say("Looking", "Looked", "Look"),
                "at what the page loaded".into(),
            ),
            "back" => (say("Going", "Went", "Go"), "back a page".into()),
            "close" => (say("Closing", "Closed", "Close"), "the page".into()),
            "run" => (
                say("Running", "Ran", "Run"),
                format!("in the page: {}", word("script")),
            ),
            "dialog" => (
                say("Answering", "Answered", "Answer"),
                "the question of the page".into(),
            ),
            "list" => (say("Listing", "Listed", "List"), "the open pages".into()),
            other => (say("Using", "Used", "Use"), format!("the browser: {other}")),
        };
        return format!("{verb} {what}");
    }
    if tool.name == "Android" {
        return android_sentence(tool, say);
    }
    match tool.name.as_str() {
        "ExitPlanMode" => {
            return say(
                "Showing you the plan",
                "Showed you the plan",
                "Show the plan",
            );
        }
        "AskUserQuestion" => return say("Asking you", "Asked you", "Ask you"),
        "ToolSearch" => return say("Looking for a tool", "Looked for a tool", "Look for a tool"),
        _ => {}
    }
    // Some agents say what a command is for. The command itself is in the details.
    let purpose = tool.input["description"]
        .as_str()
        .unwrap_or_default()
        .trim();
    if tool.tool == ToolKind::Execute && !purpose.is_empty() {
        return visible(purpose);
    }
    let verb = match tool.tool {
        ToolKind::Read => say("Reading", "Read", "Read"),
        ToolKind::Edit => say("Editing", "Edited", "Edit"),
        ToolKind::Search => say("Searching for", "Searched for", "Search for"),
        ToolKind::Execute => say("Running", "Ran", "Run"),
        ToolKind::Fetch => say("Fetching", "Fetched", "Fetch"),
        ToolKind::Agent => "Subagent:".into(),
        ToolKind::Other => {
            let name = visible(&tool.name);
            return if title.is_empty() || title == name {
                name
            } else {
                format!("{name}: {title}")
            };
        }
    };
    // Some titles are only the verb again, or nothing.
    let bare = |text: &str| ["", "Fetch", "Read", "Edit", "Search"].contains(&text);
    let key = |key: &&str| tool.input[key].as_str();
    let title = match ["url", "path", "file_path", "query"].iter().find_map(key) {
        _ if !bare(&title) => title,
        Some(what) => visible(what),
        None if bare(&tool.name) => "something".into(),
        None => visible(&tool.name),
    };
    // A file elsewhere, such as a plan. The way to the person's own folder says nothing.
    let title = match Path::new(&title).is_absolute() {
        true => host::short(Path::new(&title)),
        false => title,
    };
    format!("{verb} {title}")
}

/// Asks, and puts the files of a session back to how they were at some moment.
pub fn go_back(
    model: &Entity<Model>,
    id: &str,
    trees: Vec<(PathBuf, String)>,
    moment: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(session) = model.read(cx).session(id) else {
        return;
    };
    let names = |dirs: Vec<PathBuf>| {
        let names = dirs.iter().map(|dir| host::shown(dir).to_string());
        names.collect::<Vec<_>>().join(", ")
    };
    let missing: Vec<PathBuf> = (session.meta.folders().into_iter())
        .filter(|dir| !trees.iter().any(|(d, _)| d == dir))
        .collect();
    if trees.is_empty() {
        return;
    }
    let place = names(trees.iter().map(|(dir, _)| dir.clone()).collect());
    let left = match missing.is_empty() {
        true => String::new(),
        false => format!(
            " Nothing changes in {}, which was not noted then.",
            names(missing)
        ),
    };
    let (model, id) = (model.clone(), id.to_owned());
    confirm(
        "Put files back?",
        format!(
            "Every file in {place} goes back to how it was {moment}, including changes made by you or other sessions since. New files are deleted.{left} The conversation stays as it is. You can undo this."
        ),
        "Put files back",
        window,
        cx,
        move |_, cx| model.read(cx).to(&id, Do::Revert(trees.clone())),
    );
}

/// Turns `src/main.rs:12` in agent text into a link if that file exists.
pub fn link_files(text: &str, cwd: &Path) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if fenced || line.matches('`').count() < 2 {
            out.push_str(line);
            continue;
        }
        let mut parts = line.split('`').peekable();
        let mut code = false;
        while let Some(part) = parts.next() {
            let last = parts.peek().is_none();
            // A link's own label may hold code, which must not become a second link.
            let linked = out.ends_with('[');
            if code && !last && !linked && file_place(part, cwd).is_some() {
                out.push_str(&format!("[`{part}`](file:{})", part.replace(' ', "%20")));
            } else if code && !last {
                out.push_str(&format!("`{part}`"));
            } else if code {
                out.push('`');
                out.push_str(part);
            } else {
                out.push_str(part);
            }
            code = !code;
        }
    }
    out
}

/// The file and line that `src/main.rs:12` means, if it exists.
pub fn file_place(text: &str, cwd: &Path) -> Option<(std::path::PathBuf, Option<u32>)> {
    meant_place(text, cwd).filter(|(path, _)| host::is_file_by_now(path))
}

/// The same without a look at whether there is such a file.
fn meant_place(text: &str, cwd: &Path) -> Option<(std::path::PathBuf, Option<u32>)> {
    if text.len() > 300 || !text.contains(['.', '/']) || text.starts_with('-') {
        return None;
    }
    let (path, line) = match text.split_once(':') {
        Some((path, rest)) => {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            (path, Some(digits.parse().ok()?))
        }
        None => (text, None),
    };
    let mut path = cwd.join(path);
    // An agent on a server calls its files as they are called there.
    if let Some(host) = host::of(cwd).filter(|_| host::of(&path).is_none()) {
        path = host.join(path);
    }
    Some((path, line))
}

/// The file and line behind a link that `link_files` made or the agent wrote.
pub fn linked_place(url: &str, cwd: &Path) -> Option<(std::path::PathBuf, Option<u32>)> {
    file_place(&link_text(url), cwd)
}

fn link_text(url: &str) -> String {
    let path = url.strip_prefix("file:").unwrap_or(url);
    path.replace("%20", " ")
}

/// Says once that links can open beside the conversation.
fn offer_links(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    let settings = &model.read(cx).settings;
    if settings.links_in_app || settings.links_offered || !model.read(cx).hub.available() {
        return;
    }
    model.update(cx, |model, cx| {
        model.settings.links_offered = true;
        model.save_settings(cx);
    });
    let model = model.clone();
    let text = "Links can also open in the Browser tab, next to the conversation.";
    let note = with_button(Notification::info(text), text, move |_, cx| {
        let model = model.clone();
        Button::new("links-in-app")
            .small()
            .label("Open them there")
            .on_click(cx.listener(move |note, _, window, cx| {
                note.dismiss(window, cx);
                model.update(cx, |model, cx| {
                    model.settings.links_in_app = true;
                    model.save_settings(cx);
                });
            }))
    });
    window.push_notification(note, cx);
}

/// What can be done with the link under the pointer. An empty menu does not open.
fn link_menu(menu: PopupMenu, view: &WeakEntity<SessionView>, cx: &mut App) -> PopupMenu {
    let Some(this) = view.upgrade() else {
        return menu;
    };
    let Some(url) = this.read(cx).over_link.clone() else {
        return menu;
    };
    let open = |label: &'static str, icon, keys: Modifiers| {
        let (view, url) = (view.clone(), url.clone());
        PopupMenuItem::new(label)
            .icon(icon)
            .on_click(move |_, window, cx| follow(&view, &url, keys, window, cx))
    };
    let copy = |label: &'static str, text: String| {
        PopupMenuItem::new(label)
            .icon(IconName::Copy)
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
            })
    };
    let session = this.read(cx);
    if url.starts_with(SESSION_LINK) {
        let (tab, beside) = (Modifiers::secondary_key(cx), Modifiers::alt());
        return menu
            .item(open("Open", IconName::ArrowRight, Modifiers::none()))
            .item(open("Open in new tab", IconName::AppWindow, tab))
            .item(open("Open beside", IconName::Columns2, beside))
            .item(copy("Copy link", url.to_string()));
    }
    if is_web_link(&url) {
        let (page, outside) = (url.clone(), url.clone());
        return menu
            .when(session.model.read(cx).hub.available(), |menu| {
                let view = view.clone();
                menu.item(
                    PopupMenuItem::new("Open in the browser tab")
                        .icon(IconName::PanelRight)
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.open_page(&page, window, cx));
                        }),
                )
            })
            .item(
                PopupMenuItem::new("Open in the web browser")
                    .icon(IconName::ExternalLink)
                    .on_click(move |_, _, cx| cx.open_url(&outside)),
            )
            .item(copy("Copy link", url.to_string()));
    }
    let cwd = session.session(cx).map(|s| s.meta.cwd.clone());
    let Some((path, line)) = cwd.and_then(|cwd| linked_place(&url, &cwd)) else {
        return menu;
    };
    let (shell, file) = (session.shell.clone(), path.clone());
    menu.item(open("Open", IconName::File, Modifiers::none()))
        .item(
            PopupMenuItem::new("Open in IDE view")
                .icon(IconName::FileCode)
                .on_click(move |_, window, cx| {
                    let _ = shell.update(cx, |shell, cx| {
                        shell.open_in_ide(file.clone(), line, window, cx)
                    });
                }),
        )
        .item(copy("Copy path", path.display().to_string()))
}

fn follow(
    view: &WeakEntity<SessionView>,
    url: &str,
    keys: Modifiers,
    window: &mut Window,
    cx: &mut App,
) {
    if is_web_link(url) {
        let inside = view.update(cx, |this, cx| {
            let model = this.model.read(cx);
            let inside = model.settings.links_in_app && model.hub.available();
            if inside {
                this.open_page(url, window, cx);
            }
            inside
        });
        if !inside.unwrap_or(false) {
            cx.open_url(url);
            let _ = view.update(cx, |this, cx| offer_links(&this.model, window, cx));
        }
        return;
    }
    if let Some(id) = url.strip_prefix(SESSION_LINK) {
        let Ok(shell) = view.read_with(cx, |this, _| this.shell.clone()) else {
            return;
        };
        let _ = shell.update(cx, |shell, cx| shell.open_session(id, keys, window, cx));
        return;
    }
    let _ = view.update(cx, |this, cx| {
        let Some(cwd) = this.session(cx).map(|s| s.meta.cwd.clone()) else {
            return;
        };
        if let Some((path, line)) = linked_place(url, &cwd) {
            return this.open_file(&path, line, window, cx);
        }
        // The other computer may not have been asked about this file yet.
        let Some((path, line)) = meant_place(&link_text(url), &cwd) else {
            return;
        };
        if host::of(&path).is_none() {
            return;
        }
        let asked = path.clone();
        let found = cx.background_spawn(async move { host::is_file(&asked) });
        cx.spawn_in(window, async move |this, cx| {
            if found.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.open_file(&path, line, window, cx)
                });
            }
        })
        .detach();
    });
}

/// What a quick review found, each with a button to have it fixed.
fn findings(view: &WeakEntity<SessionView>, text: &str, cx: &App) -> AnyElement {
    let p = palette(cx);
    let list = assist::findings(text, false).unwrap_or_default();
    let ask = |list: &[assist::Finding]| {
        let lines = list.iter().map(|f| match f.fix.is_empty() {
            true => format!("- {}: {}", f.place, f.title),
            false => format!("- {}: {} ({})", f.place, f.title, f.fix),
        });
        format!("Fix this:\n{}", lines.collect::<Vec<_>>().join("\n"))
    };
    let fix = |id: SharedString, label: &'static str, text: String| {
        let view = view.clone();
        quiet(id, cx)
            .xsmall()
            .label(label)
            .tooltip("Put into the message box")
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.insert(text.clone(), window, cx);
                    this.focus(window, cx);
                });
            })
    };
    let rows = list.iter().enumerate().map(|(n, finding)| {
        let color = match finding.level.to_lowercase().as_str() {
            "high" | "critical" => p.red,
            "medium" => p.orange,
            _ => p.faint,
        };
        let (view, place) = (view.clone(), finding.place.clone());
        h_flex()
            .items_start()
            .gap_2()
            .px_3()
            .py_2()
            .when(n > 0, |this| this.border_t_1().border_color(p.line))
            .child(div().pt(px(7.)).child(dot(color)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().child(visible(&finding.title)))
                    .when(!finding.fix.is_empty(), |this| {
                        this.child(div().text_color(p.soft).child(visible(&finding.fix)))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(p.faint)
                            .child(visible(&finding.level))
                            .child(
                                div()
                                    .id(SharedString::from(format!("finding-{n}")))
                                    .role(Role::Link)
                                    .tab_index(0)
                                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                                    .cursor_pointer()
                                    .text_color(p.blue)
                                    .child(visible(&place))
                                    .on_click(move |_, window, cx| {
                                        let keys = window.modifiers();
                                        follow(&view, &place, keys, window, cx)
                                    }),
                            ),
                    ),
            )
            .child(fix(
                format!("fix-{n}").into(),
                "Fix",
                ask(std::slice::from_ref(finding)),
            ))
    });
    v_flex()
        .w_full()
        .rounded(px(6.))
        .border_1()
        .border_color(p.line)
        .children(rows)
        .when(list.len() > 1, |this| {
            this.child(
                h_flex()
                    .justify_end()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(p.line)
                    .child(fix("fix-all".into(), "Fix all", ask(&list))),
            )
        })
        .into_any_element()
}

/// Copy, and put into the terminal, on every code block.
fn code_actions(
    view: &WeakEntity<SessionView>,
    side: bool,
    code: SharedString,
    cx: &App,
) -> AnyElement {
    let (view, copy, insert) = (view.clone(), code.to_string(), code.to_string());
    h_flex()
        // A side chat is itself in the panel where the terminal would open.
        .when(!side, |this| {
            this.child(
                quiet("code-terminal", cx)
                    .xsmall()
                    .icon(IconName::SquareTerminal)
                    .tooltip("Put into the terminal without running it")
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.show(Kind::Terminal, window, cx);
                            let pane = this.pane(cx);
                            pane.update(cx, |pane, cx| pane.type_into_terminal(&insert, cx));
                        });
                    }),
            )
        })
        .child(
            quiet("code-copy", cx)
                .xsmall()
                .icon(IconName::Copy)
                .tooltip("Copy")
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                }),
        )
        .into_any_element()
}

/// Keeps the start and the end, where the interesting parts of long output are.
pub fn cut_middle(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let (mut head, mut tail) = (max / 2, text.len() - max / 2);
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    format!(
        "{}\n\n[{} bytes not shown]\n\n{}",
        &text[..head],
        tail - head,
        &text[tail..]
    )
}

impl Render for SessionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(session) = self.session(cx) else {
            return blank(
                IconName::Trash,
                "Session deleted",
                "This session is no longer there.",
                cx,
            )
            .into_any_element();
        };
        let request = session.requests.first().cloned();
        let more = session.requests.len().saturating_sub(1);
        let (plan, queue, paused, running, goal) = (
            session.plan.clone(),
            session.meta.queue.clone(),
            session.meta.queue_paused,
            session.is_running(),
            session.meta.goal.clone(),
        );
        let backend = self
            .model
            .read(cx)
            .agent(&session.meta.agent)
            .map(|a| a.backend);
        let implement = backend.is_some_and(|b: Backend| session.can_implement(b));
        let plan_file = session.meta.plan_file.clone();
        let empty = session.items.is_empty();
        let missing = (self.model.read(cx).link_of(&self.id))
            .filter(|(_, link)| empty && *link != Link::Connected)
            .map(|(host, _)| visible(host.name()));
        let p = palette(cx);

        let transcript = MessageScroller::new(
            "transcript",
            self.scroller.clone(),
            cx.processor(|this, index: usize, window, cx| this.row(index, window, cx)),
        )
        // The rows bring their own spacing.
        .with_row_style(StyleRefinement::default().p_0())
        .with_bottom_fade(p.page);
        let mut tray: Vec<AnyElement> = Vec::new();
        // The overview beside the conversation has these already.
        let overview = !self.pane_hidden()
            && !self.tight()
            && (self.pane.as_ref()).is_some_and(|p| p.read(cx).alone(Kind::Overview, cx));
        if !plan.is_empty() && !overview {
            tray.push(self.tasks(&plan, cx));
        }
        tray.extend(goal.map(|goal| self.goal(&goal, cx)));
        tray.extend(self.away(cx));
        tray.extend(self.over_limit(cx));
        if !queue.is_empty() {
            tray.push(self.queue(&queue, paused, running, cx));
        }
        tray.extend(self.arena(cx));
        tray.extend(self.at_work(cx));
        tray.extend(self.changed(running, cx));
        let dock = v_flex()
            .w_full()
            .max_w(COLUMN + px(16.))
            .mx_auto()
            .px_4()
            .pb(px(10.))
            .gap_2()
            .children(request.map(|request| self.request_card(request, more, window, cx)))
            .when(implement, |this| {
                this.child(
                    h_flex()
                        .gap_2()
                        .child(
                            solid("implement", cx)
                                .label("Implement")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let id = this.id.clone();
                                    this.model.read(cx).to(&id, Do::Implement);
                                })),
                        )
                        .children(plan_file.map(|file| {
                            Button::new("open-plan")
                                .small()
                                .outline()
                                .label("Edit plan")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_file(&file, None, window, cx)
                                }))
                        })),
                )
            })
            .child(if tray.is_empty() {
                self.composer.clone().into_any_element()
            } else {
                v_flex()
                    .rounded(px(6.))
                    .bg(p.fill)
                    .p_px()
                    .child(v_flex().py(px(3.)).children(tray))
                    .child(self.composer.clone())
                    .into_any_element()
            });
        let main = v_flex()
            .size_full()
            .min_w_0()
            .bg(p.page)
            .on_action(cx.listener(|this, _: &AllowRequest, window, cx| {
                if let Some(id) = this.simple_request(cx) {
                    this.allow(&id, Remember::Once, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &AllowAlways, window, cx| {
                if let Some(id) = this.lasting_request(cx) {
                    this.allow(&id, Remember::Always, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RejectRequest, window, cx| {
                // In shells the key deletes a word, so nobody who writes means to reject.
                let composer = this.composer.read(cx);
                if !composer.is_empty(cx) && composer.is_focused(window, cx) {
                    return;
                }
                if let Some(id) = this.simple_request(cx) {
                    this.deny(&id, window, cx);
                }
            }))
            .when(!self.side, |this| this.child(self.header(cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                        if this.picked.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|_, event: &MouseUpEvent, window, cx| {
                            let at = event.position;
                            // The selection is complete only after this event.
                            cx.defer_in(window, move |this, window, cx| {
                                let text = TextSelection::selected_text(window, cx);
                                this.picked = (!text.trim().is_empty()).then_some(at);
                                cx.notify();
                            });
                        }),
                    )
                    .on_scroll(cx.listener(|this, _, _, cx| {
                        if this.picked.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .when(!empty, |this| this.child(transcript.size_full()))
                    .children(missing.map(|name| {
                        blank(
                            IconName::Server,
                            "The conversation is not here",
                            format!("It is on {name} and shows up with the connection."),
                            cx,
                        )
                    }))
                    .children(self.quote_button(cx)),
            )
            .child(dock);
        let pane = self
            .pane
            .clone()
            .filter(|_| !self.pane_hidden() && !self.side);
        let left = self.model.read(cx).settings.agent_left;
        let all = match pane {
            None => main.into_any_element(),
            Some(pane) if !self.chat_shown() => pane.into_any_element(),
            Some(pane) => {
                // Files and pages need more room than the overview, so then it is the
                // conversation that keeps its width.
                let chat = (f32::from(self.width.get()) * 0.3).clamp(380., 560.);
                let chat = resizable_panel()
                    .size_range(px(340.)..px(4000.))
                    .when(!overview, |this| this.size(px(chat)).fixed());
                let beside = resizable_panel()
                    .size_range(px(280.)..px(4000.))
                    .when(overview, |this| this.size(px(320.)).fixed());
                let line = |part: AnyElement| {
                    let edge = div().size_full().border_l_1().border_color(p.line);
                    edge.child(part)
                };
                // Each arrangement remembers its own widths.
                let id = match (overview, left) {
                    (true, true) => "session-overview",
                    (true, false) => "session-overview-right",
                    (false, true) => "session-split",
                    (false, false) => "session-split-right",
                };
                let group = h_resizable(id);
                match left {
                    true => group
                        .child(chat.child(main))
                        .child(beside.child(line(pane.into_any_element()))),
                    false => group
                        .child(beside.child(pane))
                        .child(chat.child(line(main.into_any_element()))),
                }
                .into_any_element()
            }
        };
        let (view, width) = (cx.weak_entity(), self.width.clone());
        let measure = canvas(
            move |bounds, window, _| {
                let before = width.replace(bounds.size.width);
                if (before < ROOM) != (bounds.size.width < ROOM) {
                    window.on_next_frame(move |_, cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        );
        let root = div().size_full().relative().track_focus(&self.root);
        root.child(measure.absolute().size_full())
            .child(all)
            .into_any_element()
    }
}

/// A question typed into the side chat of a session.
pub fn ask(view: &Entity<SessionView>, prompt: Prompt, cx: &mut App) -> bool {
    view.update(cx, |this, cx| {
        let id = this.id.clone();
        this.model
            .update(cx, |model, cx| model.submit(&id, prompt, When::Now, cx))
    })
}

/// How one MCP server of a session is, its tools, its log and a switch.
fn server_row(
    n: usize,
    server: ServerState,
    model: &Entity<Model>,
    id: &str,
    cx: &App,
) -> AnyElement {
    let p = palette(cx);
    let (model, id, name) = (model.clone(), id.to_owned(), server.name.clone());
    let state = match (&*server.error, server.on, server.tools.as_slice()) {
        (_, false, _) => "Off".into(),
        ("", _, []) => "Starts with your next message".into(),
        ("", _, tools) => tools.join(", "),
        (error, ..) => format!("Does not work: {error}"),
    };
    v_flex()
        .py_3()
        .gap_1()
        .when(n > 0, |this| this.border_t_1().border_color(p.line))
        .child(
            h_flex()
                .gap_3()
                .child(div().flex_1().font_medium().child(visible(&server.name)))
                .child(
                    Switch::new(("session-server", n))
                        .checked(server.on)
                        .accessibility_label(format!("Use {} in this session", server.name))
                        .on_change(move |on, _, cx| {
                            model.read(cx).to(&id, Do::Server(name.clone(), *on));
                        }),
                ),
        )
        .child(
            div()
                .text_size(crate::theme::scaled(13.))
                .text_color(if server.error.is_empty() {
                    p.soft
                } else {
                    p.orange
                })
                .child(visible(&state)),
        )
        .when(!server.log.trim().is_empty(), |this| {
            this.child(
                div()
                    .id(("server-log", n))
                    .max_h(px(140.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded(px(6.))
                    .bg(p.fill)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(crate::theme::scaled(12.))
                    .child(visible(server.log.trim())),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, body: Body) -> Item {
        Item::new(id, None, body)
    }

    #[::core::prelude::v1::test]
    fn work_between_messages_is_one_row() {
        let tool = || Body::Tool(Tool::default());
        let say = |t: &str| Body::Assistant { text: t.into() };
        let mut nested = item("6", say("from a subagent"));
        nested.parent = Some("5".into());
        let items = [
            item("1", Body::User("hi".into())),
            item("2", tool()),
            item("3", say("")),
            item("4", tool()),
            item("5", tool()),
            nested,
            item("7", say("done")),
        ];
        assert_eq!(
            blocks(&items),
            [
                Block::Item(0),
                Block::Work(vec![1, 3, 4, 5]),
                Block::Item(6),
                Block::Status
            ]
        );
        assert!(Block::Work(vec![1]).same(&Block::Work(vec![1, 2])));
    }

    #[::core::prelude::v1::test]
    fn what_a_subagent_does_stays_below_its_card() {
        let tool = || Body::Tool(Tool::default());
        let below = |id: &str, parent: &str| Item::new(id, Some(parent.into()), tool());
        let items = [
            item("a", tool()),
            item("b", tool()),
            below("b1", "b"),
            below("a1", "a"),
            item("answer", Body::Assistant { text: "I wait".into() }),
            below("a1x", "a1"),
            below("a2", "a"),
            below("lost", "nowhere"),
        ];
        assert_eq!(
            blocks(&items),
            [
                Block::Work(vec![0, 3, 5, 6, 1, 2]),
                Block::Item(4),
                Block::Work(vec![7]),
                Block::Status
            ]
        );
    }

    #[::core::prelude::v1::test]
    fn existing_files_become_links() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "x").unwrap();
        let link = |text: &str| link_files(text, dir.path());
        assert_eq!(link("see `a.rs:3`."), "see [`a.rs:3`](file:a.rs:3).");
        assert_eq!(link("see `b.rs` or `x"), "see `b.rs` or `x");
        assert_eq!(link("[`a.rs`](x)"), "[`a.rs`](x)");
        assert_eq!(link("```\n`a.rs`\n```\n"), "```\n`a.rs`\n```\n");
        assert_eq!(file_place("a.rs:7", dir.path()).unwrap().1, Some(7));
        assert!(file_place("a.rs:x", dir.path()).is_none());
        assert_eq!(linked_place("file:a.rs:3", dir.path()).unwrap().1, Some(3));
        // One on a server is known by its name before the server was asked.
        let there = Path::new("/ssh:box/work");
        let meant = meant_place(&link_text("src/my%20a.rs:3"), there).unwrap();
        assert_eq!(meant, ("/ssh:box/work/src/my a.rs".into(), Some(3)));
        assert!(linked_place("src/my%20a.rs:3", there).is_none());
    }

    #[::core::prelude::v1::test]
    fn tool_calls_read_as_sentences() {
        let tool = |tool, status| Tool {
            name: "Shell".into(),
            title: "ls -la\nmore".into(),
            tool,
            status,
            ..Tool::default()
        };
        assert_eq!(
            sentence(&tool(ToolKind::Execute, ToolStatus::Done)),
            "Ran ls -la"
        );
        let page = Tool {
            title: "Fetch".into(),
            input: serde_json::json!({ "url": "https://example.com/a" }),
            ..tool(ToolKind::Fetch, ToolStatus::Done)
        };
        assert_eq!(sentence(&page), "Fetched https://example.com/a");
        assert_eq!(
            sentence(&tool(ToolKind::Execute, ToolStatus::Running)),
            "Running ls -la"
        );
        // It did not happen, so it does not say so.
        assert_eq!(
            sentence(&tool(ToolKind::Execute, ToolStatus::Declined)),
            "Run ls -la"
        );
        assert_eq!(
            sentence(&tool(ToolKind::Other, ToolStatus::Done)),
            "Shell: ls -la"
        );
    }
}
