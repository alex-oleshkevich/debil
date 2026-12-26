//! The message box: text, pictures, `/` and `@` menus, mode, model and the send button.

use crate::explorer::DraggedFile;
use crate::model::{Fetch, Model, Place, slug_of, wants_long_plan};
use crate::theme::palette;
use crate::ui::*;
use crate::{
    CycleMode,
    model_picker::{ModelPicker, effort_name},
    voice,
};
use debil_core::config::Backend;
use debil_core::customize::{self, Trigger};
use debil_core::event::Prompt;
use debil_core::event::*;
use debil_core::price;
use debil_core::provider::{self, acp::allows_everything};
use debil_core::session::{Session, When, workspace_name};
use debil_core::store::{Team, Tuning};
use debil_core::tools;
use debil_core::{git, host};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{
    Escape, IndentInline, InputEvent, MoveDown, MoveUp, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::speech::{SpeechEvent, SpeechState, SpeechWaveform};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const MAX_FILES: usize = 20_000;
const IMAGES: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

#[derive(Clone, PartialEq)]
pub enum Target {
    /// Writes the first message of a new session.
    Home,
    Session(String),
}

pub enum ComposerEvent {
    Send {
        prompt: Prompt,
        when: When,
    },
    Stop,
    Rename(String),
    Checkpoint(String),
    SideChat(Prompt),
    /// Enter in an empty box: what is queued goes out now.
    SendQueue,
    /// A command for the terminal, written after `!`.
    Run(String),
}

impl EventEmitter<ComposerEvent> for Composer {}

/// What the buttons show, taken from the draft or from the session.
#[derive(Clone, Default)]
struct Setup {
    backend: Option<Backend>,
    dir: Option<PathBuf>,
    extra: Vec<PathBuf>,
    mode: Mode,
    team: Team,
    tuning: Tuning,
    model: Option<String>,
    models: Vec<ModelInfo>,
    agent_modes: Vec<ModelInfo>,
    agent_mode: Option<String>,
    agent_options: Vec<AgentOption>,
    agent_commands: Vec<ModelInfo>,
    running: bool,
    stopping: bool,
    usage: Usage,
}

#[derive(Clone)]
struct Suggestion {
    icon: IconName,
    label: String,
    detail: String,
    /// Takes the place of what was typed.
    insert: String,
    /// A command that needs nothing after it.
    run: bool,
}

pub struct Composer {
    target: Target,
    model: Entity<Model>,
    pub input: Entity<TextareaState>,
    images: Vec<PathBuf>,
    /// Files of the folder, read when `@` is first typed.
    files: (Vec<PathBuf>, Vec<PathBuf>),
    /// The folders those files are in.
    folders: Vec<PathBuf>,
    /// Latest commits with their subjects, if this is a repository.
    commits: Vec<(String, String)>,
    /// The folder, and the name, what to add to it and the description of each skill.
    skills: (PathBuf, Vec<(String, String, String)>),
    rules: Vec<(String, String)>,
    servers: Vec<String>,
    selected: usize,
    menu_scroll: ScrollHandle,
    /// The mode before a word such as `megaplan` changed it.
    before_plan: Option<Mode>,
    /// The text whose menu was closed with Escape.
    dismissed: Option<String>,
    /// In the narrow column of the IDE view.
    pub narrow: bool,
    /// Which earlier message was brought back, and its text to notice edits by.
    history: Option<(usize, String)>,
    /// The mode on the start page before a command like `/plan` in the message.
    pub mode_before: Option<Mode>,
    pub starting: bool,
    picker: Option<Entity<ModelPicker>>,
    voice: Entity<SpeechState>,
    /// The whole message box with its buttons.
    around: FocusHandle,
    _files: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// What is being typed at the cursor: `/` or `@` in front of a word.
fn trigger(text: &str, cursor: usize) -> Option<(char, usize, String)> {
    let before = text.get(..cursor)?;
    if let Some(rest) = before.strip_prefix('/')
        && !rest.contains(char::is_whitespace)
    {
        return Some(('/', 0, rest.to_lowercase()));
    }
    let start = before.rfind(char::is_whitespace).map_or(0, |i| {
        i + before[i..].chars().next().map_or(1, char::len_utf8)
    });
    let word = &before[start..];
    if let Some(word) = word.strip_prefix('/') {
        // Not a path.
        let named = !word.is_empty() && !word.contains('/');
        return named.then(|| ('/', start, word.to_lowercase()));
    }
    Some(('@', start, word.strip_prefix('@')?.to_lowercase()))
}

/// What belongs between the text around the cursor and new words.
fn spaced(before: &str, words: &str, after: &str) -> String {
    let touches = |c: Option<char>| c.is_some_and(|c| !c.is_whitespace());
    let left = if touches(before.chars().last()) && touches(words.chars().next()) {
        " "
    } else {
        ""
    };
    let right = if touches(after.chars().next()) && touches(words.chars().last()) {
        " "
    } else {
        ""
    };
    format!("{left}{words}{right}")
}

/// Files that were copied in a file manager arrive as a text of addresses on Linux.
fn listed_files(text: &str) -> Vec<PathBuf> {
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    let files = lines.map(|line| {
        let path = line.trim().starts_with("file://");
        path.then(|| debil_core::lsp::path_of(line.trim(), None))?
    });
    files.collect::<Option<_>>().unwrap_or_default()
}

fn skill(name: &str, about: &str) -> Suggestion {
    Suggestion {
        icon: IconName::Sparkles,
        label: format!("/{name}"),
        detail: visible(first_words(about)),
        insert: format!("/{name} "),
        run: false,
    }
}

/// Files whose name fits come before those where only the folder does.
pub fn matching_files(files: &[PathBuf], query: &str, max: usize) -> Vec<String> {
    let mut found: Vec<(u8, usize, String)> = files
        .iter()
        .filter_map(|file| {
            let path = file.to_string_lossy().into_owned();
            let lower = path.to_lowercase();
            let name = lower.rsplit('/').next().unwrap_or(&lower);
            let rank = if name.starts_with(query) {
                0
            } else if name.contains(query) {
                1
            } else if lower.contains(query) {
                2
            } else {
                return None;
            };
            Some((rank, path.len(), path))
        })
        .collect();
    found.sort();
    found.into_iter().take(max).map(|f| f.2).collect()
}

impl Composer {
    pub fn new(
        target: Target,
        model: Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rows = if target == Target::Home { 2 } else { 1 };
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(rows, 12)
                .submit_on_enter(true)
        });
        let voice = voice::listener(cx);
        let around = cx.focus_handle();
        let subscriptions =
            vec![
                cx.observe(&voice, |_, _, cx| cx.notify()),
                // A click beside the text means the text.
                cx.on_focus(&around, window, |this, window, cx| this.focus(window, cx)),
                cx.subscribe_in(&voice, window, Self::heard),
                cx.observe_in(&model, window, |this, _, window, cx| {
                    this.take_back(window, cx);
                    this.fill_picker(window, cx);
                    cx.notify();
                }),
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter {
                            shift: false,
                            secondary,
                        } => this.send(*secondary, window, cx),
                        InputEvent::Change => {
                            this.selected = 0;
                            this.menu_scroll.scroll_to_item(0);
                            this.load_files(cx);
                            this.follow_plan_word(cx);
                            cx.notify();
                        }
                        _ => {}
                    }
                }),
            ];
        // The first message of a session may have come back before this was here.
        cx.defer_in(window, |this, window, cx| this.take_back(window, cx));
        Self {
            target,
            model,
            input,
            images: vec![],
            files: Default::default(),
            folders: vec![],
            commits: vec![],
            skills: Default::default(),
            rules: vec![],
            servers: vec![],
            selected: 0,
            menu_scroll: ScrollHandle::new(),
            before_plan: None,
            dismissed: None,
            narrow: false,
            history: None,
            mode_before: None,
            starting: false,
            picker: None,
            voice,
            around,
            _files: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.focus_handle(cx).focus(window, cx);
    }

    fn heard(
        &mut self,
        voice: &Entity<SpeechState>,
        event: &SpeechEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SpeechEvent::Started => {
                voice::started(voice, cx);
                // For Enter, which ends it, and Escape, which throws it away.
                self.focus(window, cx);
            }
            // What was said goes to the cursor, to be read before it is sent.
            SpeechEvent::Final(said) if !said.is_empty() => {
                self.write(said, window, cx);
                // Not if the person went on to something else.
                if self.around.contains_focused(window, cx) {
                    self.focus(window, cx);
                }
            }
            SpeechEvent::Error(error) => {
                let text = voice::explain(error);
                self.model
                    .update(cx, |model, cx| model.message(Level::Error, text, cx));
            }
            _ => {}
        }
    }

    /// Puts words where the cursor is.
    fn write(&self, words: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            let text = input.value();
            let at = input.selected_range();
            let before = text.get(..at.start).unwrap_or_default();
            let after = text.get(at.end..).unwrap_or_default();
            input.replace(spaced(before, words, after), window, cx);
        });
    }

    pub fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.text(cx).trim().is_empty() && self.images.is_empty()
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.images.clear();
        self.before_plan = None;
        self.history = None;
        self.dismissed = None;
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    /// Puts text after what is already there.
    pub fn insert(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        self.put(prompt, window, cx);
        self.focus(window, cx);
    }

    /// The same without taking the focus from what the person does now.
    pub fn put(&mut self, mut prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(goal) = &prompt.goal {
            prompt.text = format!("/goal {goal}");
        }
        self.images.extend(prompt.images);
        self.input.update(cx, |input, cx| {
            let old = input.value();
            let joined = if old.trim().is_empty() {
                prompt.text
            } else {
                // A quote or a code block needs an empty line around it.
                let block = |text: &str| text.starts_with("> ") || text.contains('\n');
                let gap = if block(&old) || block(&prompt.text) {
                    "\n\n"
                } else {
                    "\n"
                };
                format!("{}{gap}{}", old.trim_end(), prompt.text)
            };
            let end = joined.len();
            input.set_value(joined, window, cx);
            input.set_selected_range(end..end, cx);
        });
        self.follow_plan_word(cx);
        cx.notify();
    }

    /// Plan mode for as long as the message has a word such as `megaplan` in it.
    fn follow_plan_word(&mut self, cx: &mut Context<Self>) {
        let wanted = wants_long_plan(&self.input.read(cx).value());
        let mode = self.setup(cx).mode;
        if wanted && self.before_plan.is_none() {
            if self.mode_command("/plan", cx).is_some() {
                self.before_plan = Some(mode);
                self.set_mode(Mode::Plan, cx);
            }
        } else if !wanted && let Some(before) = self.before_plan.take() {
            // Unless a person chose another one since.
            if mode == Mode::Plan {
                self.set_mode(before, cx);
            }
        }
    }

    /// The mode for the next session, if the one in use was only for this message.
    pub fn end_plan_word(&mut self) -> Option<Mode> {
        self.before_plan.take()
    }

    fn session<'a>(&self, cx: &'a App) -> Option<&'a Session> {
        match &self.target {
            Target::Home => None,
            Target::Session(id) => self.model.read(cx).session(id),
        }
    }

    fn setup(&self, cx: &App) -> Setup {
        let model = self.model.read(cx);
        match self.session(cx) {
            None => {
                let draft = &model.draft;
                let agent = model.agent(&draft.agent);
                let backend = agent.map(|a| a.backend);
                let modes = backend.map(provider::supported_modes).unwrap_or_default();
                Setup {
                    backend,
                    dir: draft.dir.clone(),
                    extra: draft.extra.clone(),
                    mode: Some(draft.mode)
                        .filter(|m| modes.contains(m))
                        .unwrap_or_default(),
                    team: draft.team.clone(),
                    tuning: draft.tuning.clone(),
                    model: draft
                        .model
                        .clone()
                        .or_else(|| agent.and_then(|a| a.model.clone())),
                    models: model.models_of(&draft.agent, draft.dir.as_deref()),
                    ..Setup::default()
                }
            }
            Some(session) => {
                let meta = &session.meta;
                Setup {
                    backend: model.agent(&meta.agent).map(|a| a.backend),
                    dir: Some(meta.cwd.clone()),
                    extra: meta.extra.iter().map(|e| e.dir.clone()).collect(),
                    mode: meta.mode,
                    team: meta.team.clone(),
                    tuning: meta.tuning.clone(),
                    model: meta
                        .model
                        .clone()
                        .or(session.current_model.clone())
                        .or_else(|| model.agent(&meta.agent)?.model.clone()),
                    models: if session.models.is_empty() {
                        model.models_of(&meta.agent, Some(&meta.cwd))
                    } else {
                        session.models.clone()
                    },
                    agent_modes: session.agent_modes.clone(),
                    agent_mode: meta.agent_mode.clone(),
                    agent_options: session.agent_options.clone(),
                    agent_commands: session.agent_commands.clone(),
                    running: session.is_running(),
                    stopping: session.is_stopping(),
                    usage: meta.usage,
                }
            }
        }
    }

    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let target = self.target.clone();
        self.model.update(cx, |model, cx| match target {
            Target::Home => {
                model.draft.mode = mode;
                cx.notify();
            }
            Target::Session(id) => {
                model.with(&id, cx, |s, store| s.set_mode(mode, store));
            }
        });
    }

    /// Asks first if the mode is dangerous.
    fn choose_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = self.setup(cx).backend else {
            return;
        };
        // This box is being changed right now, so nothing may come back to it from outside.
        if mode != Mode::Bypass {
            self.set_mode(mode, cx);
            return self.focus(window, cx);
        }
        let view = cx.weak_entity();
        let apply: Pick<Mode> = Rc::new(move |mode, window, cx| {
            let _ = view.update(cx, |this, cx| this.set_mode(mode, cx));
            refocus(&view, window, cx);
        });
        confirm_mode(mode, backend, apply, window, cx);
    }

    /// Bypass is left out, because it should never be switched on in passing.
    pub fn cycle_mode(&mut self, cx: &mut Context<Self>) {
        let setup = self.setup(cx);
        let modes: Vec<Mode> = setup
            .backend
            .map(provider::supported_modes)
            .unwrap_or_default()
            .iter()
            .copied()
            .filter(|m| *m != Mode::Bypass)
            .collect();
        if modes.is_empty() || !setup.agent_modes.is_empty() {
            return;
        }
        let next = modes
            .iter()
            .position(|m| *m == setup.mode)
            .map_or(0, |i| (i + 1) % modes.len());
        self.set_mode(modes[next], cx);
    }

    fn set_models(&mut self, model: Option<String>, team: Team, cx: &mut Context<Self>) {
        let target = self.target.clone();
        self.model.update(cx, |m, cx| match target {
            Target::Home => {
                if team == Team::Single {
                    m.draft.model = model;
                }
                m.draft.tuning = m.last_tuning(&m.draft.agent, m.draft.model.as_deref(), &team);
                m.draft.team = team;
                cx.notify();
            }
            Target::Session(id) => m.set_models(&id, model, team, cx),
        });
    }

    fn set_tuning(&mut self, tuning: Tuning, cx: &mut Context<Self>) {
        let target = self.target.clone();
        self.model.update(cx, |m, cx| match target {
            Target::Home => m.set_tuning(None, tuning, cx),
            Target::Session(id) => m.set_tuning(Some(&id), tuning, cx),
        });
    }

    // ---- Menus while typing ----

    fn load_files(&mut self, cx: &mut Context<Self>) {
        let setup = self.setup(cx);
        let Some(dir) = setup.dir.filter(|d| host::may_be_dir(d)) else {
            return;
        };
        let input = self.input.read(cx);
        let kind = trigger(&input.value(), input.cursor()).map(|t| t.0);
        if kind.is_some() && self.skills.0 != dir {
            self.skills.0 = dir.clone();
            let trusted = self.model.read(cx).store.is_trusted(&dir);
            let (dir, extra) = (dir.clone(), setup.extra.clone());
            let work = cx.background_spawn({
                let dir = dir.clone();
                async move { customize::load_all(&dir, &extra, trusted) }
            });
            cx.spawn(async move |this, cx| {
                let found = work.await;
                let _ = this.update(cx, |this, cx| {
                    let skills = found.skills.into_iter().filter(|s| !s.hidden);
                    let skills = skills.map(|s| (s.name, s.hint, s.description));
                    this.skills = (dir, skills.collect());
                    // One that always counts does not have to be named.
                    let rules = found.rules.into_iter();
                    let rules = rules.filter(|r| r.trigger != Trigger::AlwaysOn);
                    this.rules = rules.map(|r| (r.name, r.description)).collect();
                    let servers = found.servers.into_iter().filter(|s| !s.config.disabled);
                    this.servers = servers.map(|s| s.name).collect();
                    cx.notify();
                });
            })
            .detach();
        }
        if kind == Some('@') {
            let place = self.map_place(&dir, cx);
            self.model.update(cx, |model, _| {
                model.load_codemaps(&place);
            });
        }
        let folders: Vec<_> = std::iter::once(dir).chain(setup.extra).collect();
        if kind == Some('@') && self.files.0 != folders {
            self.files = (folders.clone(), vec![]);
            let work = cx.background_spawn(async move {
                let files = tools::files_in(&folders, MAX_FILES);
                let above = files.iter().flat_map(|f| f.ancestors().skip(1));
                let above = above.filter(|dir| !dir.as_os_str().is_empty());
                let above: BTreeSet<PathBuf> = above.map(Path::to_owned).collect();
                let commits = git::recent_commits(&folders[0]);
                (files, above.into_iter().collect(), commits)
            });
            self._files = cx.spawn(async move |this, cx| {
                let (files, folders, commits) = work.await;
                let _ = this.update(cx, |this, cx| {
                    (this.files.1, this.folders, this.commits) = (files, folders, commits);
                    cx.notify();
                });
            });
        }
    }

    /// Codemaps belong to the project, whichever worktree the session is in.
    fn map_place(&self, dir: &Path, cx: &App) -> PathBuf {
        let session = self.session(cx);
        session.map_or(dir, |s| s.meta.project()).to_owned()
    }

    /// Files change while an agent works, so the list is read again next time.
    pub fn forget_files(&mut self) {
        self.files.0.clear();
        self.skills.0 = PathBuf::new();
    }

    fn suggestions(&self, cx: &App) -> Vec<Suggestion> {
        let input = self.input.read(cx);
        let text = input.value().to_string();
        if self.dismissed.as_ref() == Some(&text) {
            return vec![];
        }
        let Some((kind, start, query)) = trigger(&text, input.cursor()) else {
            return vec![];
        };
        if kind == '/' && start == 0 {
            return self.commands(&query, cx);
        }
        if kind == '/' {
            // In the middle only skills mean something.
            let begins = |name: &str| {
                let mut parts = name.split(':');
                parts.any(|part| part.to_lowercase().starts_with(&query))
            };
            let skills = self.skills.1.iter().filter(|s| begins(&s.0)).take(12);
            return skills.map(|(name, _, about)| skill(name, about)).collect();
        }
        let model = self.model.read(cx);
        let mut list: Vec<Suggestion> = Vec::new();
        // What follows the colon, and what it is called.
        let mut named = |icon, kind: &str, items: Vec<(String, String)>| {
            let items = items.into_iter().filter_map(|(name, title)| {
                let word = format!("{kind}:{name}");
                (word.contains(&query) || title.to_lowercase().contains(&query)).then(|| {
                    Suggestion {
                        icon,
                        label: visible(&title),
                        detail: kind.into(),
                        insert: format!("@{word} "),
                        run: false,
                    }
                })
            });
            list.extend(items.take(4));
        };
        let titled = |title: &String| (slug_of(title), title.clone());
        let own = match &self.target {
            Target::Session(id) => id.as_str(),
            Target::Home => "",
        };
        let sessions = model.session_names(own).into_iter();
        named(
            IconName::MessageSquare,
            "session",
            sessions.map(|(name, s)| (name, s.title())).collect(),
        );
        let plans = model.plans().into_iter();
        named(
            IconName::ListTodo,
            "plan",
            plans.map(|(name, _)| titled(&name)).collect(),
        );
        let dir = self.setup(cx).dir.unwrap_or_default();
        let place = self.map_place(&dir, cx);
        let maps = model.codemaps.get(&place).into_iter().flatten();
        named(
            IconName::Waypoints,
            "codemap",
            maps.map(|m| titled(&m.title)).collect(),
        );
        named(
            IconName::ScrollText,
            "rule",
            self.rules.iter().map(|r| titled(&r.0)).collect(),
        );
        named(
            IconName::Plug,
            "mcp",
            self.servers.iter().map(titled).collect(),
        );
        named(
            IconName::GitCommitHorizontal,
            "commit",
            self.commits.clone(),
        );
        let word = |icon, word: &str, detail: &str| Suggestion {
            icon,
            label: word.into(),
            detail: detail.into(),
            insert: format!("@{word} "),
            run: false,
        };
        let has_diff = "diff".starts_with(&query) && !self.commits.is_empty();
        let has_terminal =
            "terminal".starts_with(&query) && model.terminal_text(own, &dir, cx).is_some();
        let words = [
            has_diff.then(|| word(IconName::Diff, "diff", "What is not committed yet")),
            has_terminal.then(|| {
                word(
                    IconName::SquareTerminal,
                    "terminal",
                    "What the terminal shows",
                )
            }),
        ];
        let path = |icon, path: String, end: &str| Suggestion {
            icon,
            label: visible(&workspace_name(Path::new(&path))),
            detail: visible(&path),
            insert: format!("@{path}{end} "),
            run: false,
        };
        // Without a word to go by, there should be some of everything.
        let (some, few) = if query.is_empty() { (4, 0) } else { (10, 4) };
        let files = matching_files(&self.files.1, &query, some).into_iter();
        let files = files.map(|file| path(IconName::File, file, ""));
        let folders = matching_files(&self.folders, query.trim_end_matches('/'), few).into_iter();
        let folders = folders.map(|dir| path(IconName::Folder, dir, "/"));
        let all = files
            .chain(folders)
            .chain(words.into_iter().flatten())
            .chain(list);
        let mut all: Vec<Suggestion> = all.take(24).collect();
        // A rule or a session of exactly this name goes before files that contain it.
        all.sort_by_key(|s| query.is_empty() || s.label.to_lowercase() != query);
        all
    }

    fn commands(&self, query: &str, cx: &App) -> Vec<Suggestion> {
        let setup = self.setup(cx);
        let command = |icon, name: &str, detail: &str, run| Suggestion {
            icon,
            label: format!("/{name}"),
            detail: detail.into(),
            insert: format!("/{name} "),
            run,
        };
        let mut list: Vec<Suggestion> = Vec::new();
        if setup.agent_modes.is_empty() {
            for mode in setup
                .backend
                .map(provider::supported_modes)
                .unwrap_or_default()
            {
                let name = mode.command();
                list.push(command(mode_icon(*mode), name, mode.description(), true));
            }
        }
        list.push(command(
            IconName::Target,
            "goal",
            "Keep working until this holds",
            false,
        ));
        if self.target != Target::Home {
            list.push(command(
                IconName::MessageCircle,
                "btw",
                "Ask in a side chat without interrupting",
                false,
            ));
            list.push(command(
                IconName::Pencil,
                "rename",
                "Rename this session",
                false,
            ));
            list.push(command(
                IconName::Bookmark,
                "checkpoint",
                "Remember how the files are now, to go back to it",
                false,
            ));
            if setup.backend.is_some_and(provider::can_compact) {
                list.push(command(
                    IconName::Minimize2,
                    "compact",
                    "Summarize the conversation to free up context",
                    true,
                ));
            }
        }
        for own in &setup.agent_commands {
            let detail = visible(first_words(&own.description));
            list.push(command(IconName::Terminal, &own.name, &detail, false));
        }
        let known = |name: &String| setup.agent_commands.iter().any(|own| own.name == *name);
        for (name, hint, detail) in self.skills.1.iter().filter(|s| !known(&s.0)) {
            let detail = visible(first_words(detail));
            let mut skill = command(IconName::Sparkles, name, &detail, false);
            skill.label = visible(format!("/{name} {hint}").trim_end());
            list.push(skill);
        }
        list.retain(|s| s.label[1..].to_lowercase().contains(query));
        // `/greet` should find `/plugin:greet` before anything with "greet" in the middle.
        let begins = |label: &str| label.split(':').any(|part| part.starts_with(query));
        list.sort_by_key(|s| !begins(&s.label[1..].to_lowercase()));
        list.truncate(12);
        list
    }

    fn accept(&mut self, item: Suggestion, window: &mut Window, cx: &mut Context<Self>) {
        if item.run {
            // Only the command goes, not what was written after it.
            let (text, cursor) = (self.text(cx), self.input.read(cx).cursor());
            let rest = text.get(cursor..).unwrap_or_default().trim_start();
            self.set_text(rest, window, cx);
            match self.mode_command(&item.insert, cx) {
                Some((mode, _)) => self.choose_mode(mode, window, cx),
                None => drop(self.run_command(&item.insert, cx)),
            }
            return self.focus(window, cx);
        }
        self.input.update(cx, |input, cx| {
            let text = input.value().to_string();
            let cursor = input.cursor();
            let Some((_, start, _)) = trigger(&text, cursor) else {
                return;
            };
            let after = text[cursor..].trim_start_matches(' ');
            let new = format!("{}{}{after}", &text[..start], item.insert);
            let end = start + item.insert.len();
            input.set_value(new, window, cx);
            input.set_selected_range(end..end, cx);
        });
        self.focus(window, cx);
        cx.notify();
    }

    /// The mode a message asks for with `/plan` and the like, and what follows it.
    fn mode_command(&self, text: &str, cx: &App) -> Option<(Mode, String)> {
        let setup = self.setup(cx);
        let (mode, rest) = Mode::asked_for(text)?;
        let known = provider::supported_modes(setup.backend?).contains(&mode);
        (known && setup.agent_modes.is_empty()).then(|| (mode, rest.to_owned()))
    }

    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        cx.notify();
    }

    /// True if the text was a command of the app itself.
    fn run_command(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(rest) = text.trim().strip_prefix('/') else {
            return false;
        };
        let (name, rest) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let rest = rest.trim().to_owned();
        let compacts = self.setup(cx).backend.is_some_and(provider::can_compact);
        match name {
            "rename" if self.target != Target::Home => cx.emit(ComposerEvent::Rename(rest)),
            "btw" if self.target != Target::Home => cx.emit(ComposerEvent::SideChat(Prompt {
                text: rest,
                images: std::mem::take(&mut self.images),
                ..Prompt::default()
            })),
            "checkpoint" if self.target != Target::Home => cx.emit(ComposerEvent::Checkpoint(rest)),
            "compact" if self.target != Target::Home && compacts => cx.emit(ComposerEvent::Send {
                prompt: "/compact".into(),
                when: When::Next,
            }),
            _ => return false,
        }
        true
    }

    /// Shows a message again that could not be sent.
    fn take_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Target::Session(id) = &self.target else {
            return;
        };
        if self.model.read(cx).unsent.contains_key(id) && self.text(cx).trim().is_empty() {
            let prompt = self.model.update(cx, |model, _| model.unsent.remove(id));
            let prompt = prompt.unwrap_or_default();
            self.set_text(&prompt.text, window, cx);
            self.images = prompt.images;
        }
    }

    /// Ctrl+Enter queues; Enter joins the running turn.
    fn send(&mut self, queue: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.input.read(cx).is_composing() {
            return;
        }
        if self.voice.read(cx).status().is_active() {
            return self.voice.update(cx, |voice, cx| voice.stop(cx));
        }
        let list = self.suggestions(cx);
        if !queue && let Some(item) = list.get(self.selected).cloned() {
            // What is written out in full needs no second Enter.
            let whole = item.insert.starts_with('/') && !item.run;
            if !(whole && item.insert.trim() == self.text(cx).trim()) {
                return self.accept(item, window, cx);
            }
        }
        let mut prompt = Prompt {
            text: self.text(cx).trim().to_owned(),
            images: self.images.clone(),
            ..Prompt::default()
        };
        if prompt.is_empty() && self.session(cx).is_some_and(|s| !s.meta.queue.is_empty()) {
            return cx.emit(ComposerEvent::SendQueue);
        }
        if prompt.is_empty() || self.starting {
            return;
        }
        let command = prompt.text.strip_prefix('!').map(str::trim);
        if let Some(command) = command.filter(|c| !c.is_empty() && self.target != Target::Home) {
            cx.emit(ComposerEvent::Run(command.into()));
            return self.set_text("", window, cx);
        }
        let when = match self.session(cx).and_then(Session::editing) {
            Some(place) => When::Place(place),
            None if queue => When::Next,
            None => When::Now,
        };
        // What a command chose for one message does not hold for the session after it.
        let before = self.model.read(cx).draft.mode;
        let waits = when != When::Now && self.setup(cx).running;
        let command = self.mode_command(&prompt.text, cx);
        // In the queue it stays part of the message, since the agent is at work in the mode it has.
        let now =
            |(mode, rest): &(Mode, String)| !waits || *mode == Mode::Bypass || rest.is_empty();
        if let Some((mode, rest)) = command.filter(now) {
            self.choose_mode(mode, window, cx);
            if self.target == Target::Home && !rest.is_empty() && mode != Mode::Bypass {
                self.mode_before = Some(before);
            }
            // Bypass has to be confirmed first, so the message waits in the box.
            if rest.is_empty() || mode == Mode::Bypass {
                return self.set_text(&rest, window, cx);
            }
            prompt.text = rest;
        }
        if self.run_command(&prompt.text, cx) {
            // Pictures were not part of it.
            return self.set_text("", window, cx);
        }
        if self.target != Target::Home {
            self.clear(window, cx);
        }
        cx.emit(ComposerEvent::Send { prompt, when });
    }

    fn recall(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.text(cx);
        let at = match &self.history {
            Some((n, recalled)) if *recalled == text => Some(*n),
            _ => None,
        };
        // Whatever was typed or changed by hand stays.
        if at.is_none() && !text.is_empty() {
            return false;
        }
        // In a message of several lines the arrows first move between them.
        let cursor = self.input.read(cx).cursor().min(text.len());
        let (above, below) = text.split_at(cursor);
        if (if back { above } else { below }).contains('\n') {
            return false;
        }
        // What waits in the queue is nearer than what was sent.
        if back
            && at.is_none()
            && let Target::Session(id) = self.target.clone()
            && let Some(last) = self.session(cx).map(|s| s.meta.queue.len())
            && last > 0
        {
            let model = self.model.clone();
            let prompt = model.update(cx, |m, cx| m.edit_queued(&id, Some(last - 1), cx));
            if let Some(prompt) = prompt {
                self.insert(prompt, window, cx);
            }
            return true;
        }
        let earlier: Vec<String> = match self.session(cx) {
            None => return false,
            Some(session) => session
                .items
                .iter()
                .rev()
                .filter_map(|i| match &i.body {
                    Body::User(prompt) => Some(prompt.text.clone()),
                    _ => None,
                })
                .collect(),
        };
        let next = match (at, back) {
            (None, true) => Some(0),
            (Some(n), true) => Some((n + 1).min(earlier.len().saturating_sub(1))),
            (Some(0), false) => None,
            (Some(n), false) => Some(n - 1),
            (None, false) => return false,
        };
        let value = match next {
            Some(n) => match earlier.get(n) {
                Some(text) => text.clone(),
                None => return false,
            },
            None => String::new(),
        };
        self.history = next.map(|n| (n, value.clone()));
        let end = value.len();
        self.input.update(cx, |input, cx| {
            input.set_value(value, window, cx);
            input.set_selected_range(end..end, cx);
        });
        true
    }

    // ---- Pictures ----

    fn attach(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let mut names = String::new();
        for path in paths {
            let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
            if IMAGES.contains(&extension.to_str().unwrap_or_default()) {
                self.images.push(path.clone());
            } else {
                let dir = self.setup(cx).dir.unwrap_or_default();
                let name = path.strip_prefix(&dir).unwrap_or(path).display();
                names.push_str(&format!("@{name} "));
            }
        }
        if !names.is_empty() {
            self.write(&names, window, cx);
        }
        cx.notify();
    }

    fn paste(&mut self, item: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let images = item.entries().iter().filter_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(image.clone()),
            _ => None,
        });
        let files = item.entries().iter().filter_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(files) => Some(files.paths().to_vec()),
            _ => None,
        });
        let mut files: Vec<PathBuf> = files.flatten().collect();
        if files.is_empty() {
            files = listed_files(&item.text().unwrap_or_default());
        }
        let mut any = !files.is_empty();
        self.attach(&files, window, cx);
        let dir = self.model.read(cx).store.root.join("attachments");
        for image in images {
            let extension = match image.format {
                ImageFormat::Jpeg => "jpg",
                ImageFormat::Webp => "webp",
                ImageFormat::Gif => "gif",
                _ => "png",
            };
            let path = dir.join(format!("{}.{extension}", crate::model::uuid()));
            let saved =
                std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &image.bytes));
            match saved {
                Ok(()) => self.images.push(path),
                Err(error) => self.model.update(cx, |model, cx| {
                    let text = format!("The picture could not be kept: {error}");
                    model.message(Level::Error, text, cx)
                }),
            }
            any = true;
        }
        cx.notify();
        any
    }

    fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => this.attach(&paths, window, cx),
                Ok(Err(error)) => this.model.update(cx, |model, cx| {
                    let text = format!(
                        "The file dialog could not be opened: {error:#}. Drop the file here or paste the picture instead."
                    );
                    model.message(Level::Error, text, cx)
                }),
                _ => {}
            });
        })
        .detach();
    }

    fn session_id(&self) -> Option<String> {
        match &self.target {
            Target::Home => None,
            Target::Session(id) => Some(id.clone()),
        }
    }

    fn add_folder(&mut self, dir: &Path, cx: &mut Context<Self>) {
        let id = self.session_id();
        self.model
            .update(cx, |model, cx| model.add_folder(id.as_deref(), dir, cx));
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    for dir in &paths {
                        this.add_folder(dir, cx);
                    }
                }
                // Without a dialog service a path can be typed.
                Ok(Err(_)) => {
                    let view = cx.weak_entity();
                    crate::question::Question::new(
                        "Work in another folder too",
                        "Folder, such as ~/projects/app",
                        "Add",
                    )
                    .check(crate::question::no_folder)
                    .ask(window, cx, move |text, _, cx| {
                        let dir = crate::home::typed_path(&text);
                        let _ = view.update(cx, |this, cx| this.add_folder(&dir, cx));
                    });
                }
                _ => {}
            });
        })
        .detach();
    }

    // ---- Drawing ----

    fn menu(&self, list: Vec<Suggestion>, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let rows = list.into_iter().enumerate().map(|(n, item)| {
            let picked = item.clone();
            h_flex()
                .id(("suggestion", n))
                .role(Role::ListBoxOption)
                .aria_label(item.label.clone())
                .aria_selected(n == self.selected)
                .h(px(32.))
                .px_2()
                .gap_2()
                .rounded(px(8.))
                .when(n == self.selected, |this| this.bg(p.fill))
                .hover(|style| style.bg(p.fill))
                .child(Icon::new(item.icon).small().text_color(p.soft))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(260.))
                        .truncate()
                        .child(item.label),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::scaled(13.))
                        .text_color(p.faint)
                        .child(item.detail),
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.accept(picked.clone(), window, cx)),
                )
        });
        deferred(
            div()
                .absolute()
                .bottom_full()
                .left_0()
                .w_full()
                .pb_2()
                .child(
                    v_flex()
                        .id("suggestions")
                        .role(Role::ListBox)
                        .occlude()
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .track_scroll(&self.menu_scroll)
                        .p_1()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(p.line)
                        .bg(p.card)
                        .shadow_lg()
                        .children(rows),
                ),
        )
        .with_priority(1)
        .into_any_element()
    }

    fn pictures(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        (!self.images.is_empty()).then(|| {
            h_flex()
                .px_3()
                .pt_3()
                .gap_2()
                .flex_wrap()
                .children(self.images.iter().enumerate().map(|(n, path)| {
                    div()
                        .relative()
                        .child(
                            // A tall picture would otherwise grow over the text.
                            div()
                                .size(px(56.))
                                .overflow_hidden()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(p.line)
                                .child(img(path.clone()).size_full().object_fit(ObjectFit::Contain)),
                        )
                        .child(
                            div().absolute().top(px(-6.)).right(px(-6.)).child(
                                solid(("remove-image", n), cx)
                                    .xsmall()
                                    .size(px(20.))
                                    .rounded(px(10.))
                                    .icon(IconName::X)
                                    .tooltip("Remove")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.images.remove(n);
                                        cx.notify();
                                    })),
                            ),
                        )
                }))
                .when(self.images.len() > 1, |this| {
                    this.child(
                        quiet("remove-images", cx)
                            .xsmall()
                            .label("Remove all")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.images.clear();
                                cx.notify();
                            })),
                    )
                })
                .into_any_element()
        })
    }

    fn placeholder(&self, setup: &Setup, cx: &App) -> Div {
        let p = palette(cx);
        let row = h_flex()
            .absolute()
            .top(px(17.))
            .left(px(17.))
            .right(px(17.))
            .overflow_hidden()
            .whitespace_nowrap()
            .gap_1()
            .text_color(p.soft);
        let command = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        match &self.target {
            Target::Home => row
                .child("Type")
                .child(cap("@", cx))
                .child("for files,")
                .child(cap("/", cx))
                .child("for commands"),
            Target::Session(_) if self.narrow => row.child(if setup.running {
                "Write the next message"
            } else {
                "Ask for changes"
            }),
            Target::Session(_) if setup.running => {
                let steer = setup.backend.is_some_and(provider::can_steer);
                if steer {
                    row.child("Guide the agent while it works, or press")
                        .child(cap(command, cx))
                        .child(cap("⏎", cx))
                        .child("to queue")
                } else {
                    row.child("Write the next message. It is sent when this turn ends")
                }
            }
            Target::Session(_) => row
                .child("Ask for changes. Type")
                .child(cap("@", cx))
                .child("or")
                .child(cap("/", cx))
                .child("for more"),
        }
    }

    fn mode_button(&self, setup: &Setup, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let view = cx.weak_entity();
        if !setup.agent_modes.is_empty() {
            let (list, current) = (setup.agent_modes.clone(), setup.agent_mode.clone());
            let now = list.iter().find(|m| Some(&m.id) == current.as_ref());
            let risky = now.is_some_and(allows_everything);
            let label = now.map_or("Mode".into(), |m| m.name.clone());
            return Some(
                quiet("agent-mode", cx)
                    .icon(if risky {
                        Icon::new(IconName::TriangleAlert).text_color(p.orange)
                    } else {
                        Icon::new(IconName::Code)
                    })
                    .label(label)
                    .tooltip(if risky {
                        "This mode runs everything without asking"
                    } else {
                        "The agent's own mode"
                    })
                    .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                        let view = view.clone();
                        let all = list.clone();
                        let pick: Pick<Option<String>> = Rc::new(move |mode, window, cx| {
                            let mode = mode.unwrap_or_default();
                            let risky = all.iter().any(|m| m.id == mode && allows_everything(m));
                            let (view, id) = (view.clone(), mode);
                            let apply: Pick<Mode> = Rc::new(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    let Target::Session(session) = this.target.clone() else {
                                        return;
                                    };
                                    let mode = id.clone();
                                    this.model.update(cx, |m, cx| {
                                        m.with(&session, cx, |s, store| {
                                            s.set_agent_mode(mode, store)
                                        })
                                    });
                                });
                            });
                            let ours = if risky { Mode::Bypass } else { Mode::Code };
                            confirm_mode(ours, Backend::Acp, apply, window, cx);
                        });
                        info_menu(menu, &list, current.as_deref(), &pick)
                    })
                    .into_any_element(),
            );
        }
        let backend = setup.backend.filter(|b| *b != Backend::Acp)?;
        let mode = setup.mode;
        Some(
            quiet("mode", cx)
                .icon(if mode == Mode::Bypass {
                    Icon::new(mode_icon(mode)).text_color(p.orange)
                } else {
                    Icon::new(mode_icon(mode))
                })
                .label(mode.label())
                .tooltip_with_action("Mode", &CycleMode, None)
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                    let view = view.clone();
                    let pick: Pick<Mode> = Rc::new(move |mode, window, cx| {
                        let _ = view.update(cx, |this, cx| this.choose_mode(mode, window, cx));
                    });
                    mode_menu(menu, backend, mode, &pick)
                })
                .into_any_element(),
        )
    }

    /// Whether there is anything to choose from, and it may be shown.
    fn can_pick(&self, setup: &Setup, cx: &App) -> bool {
        let arena = self.session(cx).and_then(|s| s.meta.arena.as_ref());
        let known = !setup.models.is_empty() || setup.model.is_some();
        !arena.is_some_and(|a| a.blind)
            && setup
                .backend
                .is_some_and(|b| known || provider::can_fuse(b))
    }

    /// Whatever else an ACP agent lets a person set.
    fn options_button(&self, setup: &Setup, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Target::Session(session) = self.target.clone() else {
            return None;
        };
        let options = setup.agent_options.clone();
        if options.is_empty() {
            return None;
        }
        let model = self.model.clone();
        Some(
            quiet("agent-options", cx)
                .icon(IconName::SlidersHorizontal)
                .tooltip("Options of the agent")
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                    for option in &options {
                        let set = |value: String| {
                            let (model, session) = (model.clone(), session.clone());
                            let id = option.id.clone();
                            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                                let (id, value) = (id.clone(), value.clone());
                                model.update(cx, |m, cx| {
                                    m.with(&session, cx, |s, store| {
                                        s.set_agent_option(id, value, store)
                                    })
                                });
                            }
                        };
                        let name = visible(&option.name);
                        if option.is_switch() {
                            let on = option.value == "true";
                            menu = menu.item(
                                two_lines(None, name, visible(&option.description))
                                    .checked(on)
                                    .on_click(set((!on).to_string())),
                            );
                            continue;
                        }
                        menu = menu.label(name);
                        for value in &option.values {
                            menu = menu.item(
                                two_lines(None, visible(&value.name), visible(&value.description))
                                    .checked(value.id == option.value)
                                    .on_click(set(value.id.clone())),
                            );
                        }
                    }
                    menu.scrollable(true).max_h(px(420.))
                })
                .into_any_element(),
        )
    }

    fn model_button(&self, setup: &Setup, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.can_pick(setup, cx) {
            return None;
        }
        let mut label = match &setup.team {
            Team::Single => model_label(&setup.models, setup.model.as_deref()),
            Team::Fusion { .. } => "Fusion".into(),
            Team::Adaptive => "Adaptive".into(),
        };
        if let Some(effort) = &setup.tuning.effort {
            label.push_str(&format!(" · {}", effort_name(effort)));
        }
        if setup.tuning.fast {
            label.push_str(" · Fast");
        }
        let open = self.picker.is_some();
        let picker = self.picker.clone();
        let search = picker.as_ref().map(|p| p.read(cx).focus_handle(cx));
        let button = quiet("model", cx)
            .label(label)
            .tooltip("Model")
            .selected(open);
        Some(
            Popover::new("model-picker")
                .anchor(Anchor::BottomRight)
                .appearance(false)
                .open(open)
                // Opened by a key it would otherwise take the focus from the search box.
                .when_some(search, |this, search| this.track_focus(&search))
                .trigger(button)
                .on_open_change(cx.listener(|this, open: &bool, window, cx| {
                    if *open {
                        this.open_picker(window, cx);
                    } else {
                        this.picker = None;
                        refocus(&cx.weak_entity(), window, cx);
                    }
                    cx.notify();
                }))
                .content(move |_, _, _| div().children(picker.clone()))
                .into_any_element(),
        )
    }

    pub fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let setup = self.setup(cx);
        if !self.can_pick(&setup, cx) {
            return;
        }
        let Some(backend) = setup.backend else { return };
        let view = cx.weak_entity();
        let tuned = view.clone();
        let tune: Pick<Tuning> = Rc::new(move |tuning, _, cx| {
            let _ = tuned.update(cx, |this, cx| this.set_tuning(tuning, cx));
        });
        let agent = self.model.read(cx).agent(&self.agent_id(cx));
        let helper = agent.and_then(provider::fast_model);
        // Without a small model there is nothing to choose between.
        let adapts = provider::can_adapt(backend) && helper.is_some();
        let pick: Pick<(Option<String>, Team)> = Rc::new(move |(model, team), window, cx| {
            let _ = view.update(cx, |this, cx| {
                this.set_models(model, team, cx);
                this.picker = None;
                cx.notify();
            });
            refocus(&view, window, cx);
        });
        let picker = cx.new(|cx| {
            ModelPicker::new(
                setup.models,
                (setup.model, setup.team, setup.tuning),
                helper,
                (adapts, provider::can_fuse(backend)),
                (pick, tune),
                window,
                cx,
            )
        });
        self.picker = Some(picker);
        // After a restart nobody has asked the agent of an older session for its models yet.
        let setup = self.setup(cx);
        if setup.models.is_empty() {
            let agent = self.agent_id(cx);
            self.model.update(cx, |model, cx| {
                model.load_models(&agent, setup.dir.as_deref(), cx);
            });
        }
        self.fill_picker(window, cx);
        cx.notify();
    }

    fn agent_id(&self, cx: &App) -> String {
        match self.session(cx) {
            Some(session) => session.meta.agent.clone(),
            None => self.model.read(cx).draft.agent.clone(),
        }
    }

    /// Models may arrive while the list is open.
    fn fill_picker(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.clone() else {
            return;
        };
        let Setup { models, dir, .. } = self.setup(cx);
        let model = self.model.read(cx);
        let note = match model.models_at(&self.agent_id(cx), dir.as_deref()) {
            _ if !models.is_empty() => None,
            Some(Fetch::Failed(error)) => Some(error.clone()),
            Some(Fetch::Loading) => Some("Loading models…".into()),
            _ => None,
        };
        let agent = model.agent(&self.agent_id(cx)).cloned();
        let price = |m: &ModelInfo| {
            let about = format!("{} {}", m.name, m.description);
            Some((m.id.clone(), price::of(agent.as_ref()?, &m.id, &about)?))
        };
        let prices = models.iter().filter_map(price).collect();
        picker.update(cx, |picker, cx| {
            picker.fill(models, prices, note, window, cx)
        });
    }

    fn ring(&self, usage: Usage, cx: &App) -> Option<AnyElement> {
        if usage.context == 0 {
            return None;
        }
        let share = match usage.window {
            0 => 0.,
            window => usage.context as f32 / window as f32 * 100.,
        };
        let mut text = match usage.window {
            0 => format!("{} tokens in context", tokens(usage.context)),
            window => format!(
                "{} of {} tokens in context ({share:.0}%)",
                tokens(usage.context),
                tokens(window)
            ),
        };
        if let Some(cost) = cost_or_blind(&usage) {
            text.push_str(&format!(", {cost}"));
        }
        let text = SharedString::from(text);
        let p = palette(cx);
        Some(
            div()
                .id("context")
                .role(Role::Meter)
                .aria_label(text.clone())
                .px(px(6.))
                .child(
                    ProgressCircle::new("context-ring")
                        .value(share.max(2.))
                        .color(if share > 85. { p.orange } else { p.soft })
                        .size(px(16.)),
                )
                .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
                .into_any_element(),
        )
    }

    fn place_label(&self, cx: &App) -> Option<(IconName, String)> {
        let meta = &self.session(cx)?.meta;
        let (icon, mut name) = match &meta.worktree {
            Some(tree) => (
                IconName::GitBranch,
                tree.branch
                    .clone()
                    .unwrap_or_else(|| workspace_name(&tree.path)),
            ),
            None => (IconName::FolderOpen, workspace_name(&meta.cwd)),
        };
        for extra in &meta.extra {
            name.push_str(&format!(" + {}", workspace_name(&extra.dir)));
        }
        Some((icon, name))
    }
}

/// Back to the message box once the menu or dialog that was used is gone.
pub fn refocus(view: &WeakEntity<Composer>, window: &mut Window, cx: &mut App) {
    let view = view.clone();
    window.defer(cx, move |window, cx| {
        let _ = view.update(cx, |this, cx| this.focus(window, cx));
    });
}

fn first_words(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let setup = self.setup(cx);
        let p = palette(cx);
        let home = self.target == Target::Home;
        let text = self.text(cx);
        let ready = !text.trim().is_empty() || !self.images.is_empty();
        // While an input method composes a word, its own keys and text come first.
        let composing = self.input.read(cx).is_composing();
        let list = if composing {
            vec![]
        } else {
            self.suggestions(cx)
        };
        self.selected = self.selected.min(list.len().saturating_sub(1));
        let (open, count) = (!list.is_empty(), list.len());
        let view = cx.weak_entity();
        let place = self.place_label(cx);

        let plus = {
            let (view, extra) = (view.clone(), setup.extra.clone());
            let has_folder = setup.dir.is_some();
            quiet("add", cx)
                .icon(IconName::Plus)
                .tooltip("Add context")
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                    let (files, mention, folder) = (view.clone(), view.clone(), view.clone());
                    let mut menu = menu
                        .item(
                            PopupMenuItem::new("Attach files or pictures…")
                                .icon(IconName::Paperclip)
                                .on_click(move |_, window, cx| {
                                    let _ =
                                        files.update(cx, |this, cx| this.choose_files(window, cx));
                                }),
                        )
                        .item(
                            PopupMenuItem::new("Mention a file, session, MCP server…")
                                .icon(IconName::AtSign)
                                .on_click(move |_, window, cx| {
                                    let _ = mention
                                        .update(cx, |this, cx| this.start_word("@", window, cx));
                                }),
                        );
                    if !has_folder {
                        return menu;
                    }
                    menu = menu.separator().item(
                        PopupMenuItem::new("Work in another folder too…")
                            .icon(IconName::FolderPlus)
                            .on_click(move |_, window, cx| {
                                let _ =
                                    folder.update(cx, |this, cx| this.choose_folder(window, cx));
                            }),
                    );
                    for dir in &extra {
                        let (view, dir) = (view.clone(), dir.clone());
                        let label = format!("Leave out {}", workspace_name(&dir));
                        menu = menu.item(
                            PopupMenuItem::new(visible(&label))
                                .icon(IconName::FolderMinus)
                                .on_click(move |_, _, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        let id = this.session_id();
                                        this.model.update(cx, |model, cx| {
                                            model.drop_folder(id.as_deref(), &dir, cx)
                                        })
                                    });
                                }),
                        );
                    }
                    menu
                })
        };
        let slash = quiet("commands", cx)
            .icon(IconName::SquareSlash)
            .tooltip("Commands and skills")
            .on_click(cx.listener(|this, _, window, cx| this.start_word("/", window, cx)));
        let hearing = self.voice.read(cx).status();
        let sendable = hearing.is_capturing() || ready && !hearing.is_active();
        let action = if setup.running && !ready && !hearing.is_active() {
            solid("stop", cx)
                .rounded(px(6.))
                .size(px(28.))
                .child(div().size(px(10.)).rounded(px(2.)).bg(p.page))
                .tooltip(if setup.stopping { "Stopping" } else { "Stop" })
                .accessibility_label("Stop")
                .disabled(setup.stopping)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::Stop)))
        } else {
            solid("send", cx)
                .rounded(px(6.))
                .size(px(28.))
                .icon(IconName::ArrowUp)
                .accessibility_label(if hearing.is_active() {
                    "Finish speaking"
                } else {
                    "Send"
                })
                .loading(self.starting)
                .disabled(!sendable || self.starting)
                .on_click(cx.listener(|this, _, window, cx| this.send(false, window, cx)))
        };
        let bar = h_flex()
            .px(px(8.))
            .pb(px(8.))
            .gap(px(2.))
            .child(plus)
            .child(slash)
            .children(self.mode_button(&setup, cx))
            .children(self.options_button(&setup, cx))
            .children(place.filter(|_| !self.narrow).map(|(icon, name)| {
                let place = h_flex()
                    .px_2()
                    .gap(px(6.))
                    .text_color(p.soft)
                    .child(Icon::new(icon).small())
                    .child(div().min_w_0().truncate().child(visible(&name)));
                // It goes before the name of the model gets too short to read.
                let mut place = div().min_w_0().overflow_hidden().child(place);
                place.style().flex_shrink = Some(100.);
                place
            }))
            .child(h_flex().flex_1().min_w_0().px_2().justify_end().when(
                hearing.is_capturing(),
                |this| {
                    this.child(
                        SpeechWaveform::new(&self.voice)
                            .small()
                            .w_full()
                            .max_w(px(240.))
                            .text_color(p.soft),
                    )
                },
            ))
            // The one that gives way, or the button to send would go over the edge.
            .children(
                self.model_button(&setup, cx)
                    .map(|button| div().min_w_0().overflow_hidden().child(button)),
            )
            .children(self.ring(setup.usage, cx))
            .child(voice::button(&self.voice, &self.model, cx))
            .child(div().flex_none().pl_1().child(action));
        let key_view = view.clone();
        let card = v_flex()
            .relative()
            .w_full()
            .rounded(px(10.))
            .bg(p.card)
            .border_1()
            .border_color(p.line)
            .when(home, |this| {
                this.shadow(vec![BoxShadow {
                    color: black().opacity(0.06),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(4.),
                    spread_radius: px(0.),
                    inset: false,
                }])
            })
            .children(self.pictures(cx))
            .child(
                div()
                    .relative()
                    .px(px(5.))
                    .pt(px(10.))
                    .pb(px(15.))
                    .child(
                        Textarea::new(&self.input)
                            .appearance(false)
                            .aria_label(if home { "First message" } else { "Message" })
                            .on_paste(move |item, window, cx| {
                                key_view
                                    .update(cx, |this, cx| this.paste(item, window, cx))
                                    .unwrap_or(false)
                            }),
                    )
                    .when(text.is_empty() && !composing, |this| {
                        this.child(self.placeholder(&setup, cx))
                    }),
            )
            .child(bar);
        div()
            .id("composer")
            .track_focus(&self.around)
            .relative()
            .w_full()
            .capture_action(cx.listener(move |this, _: &MoveUp, window, cx| {
                if this.is_elsewhere(window, cx) {
                    return;
                }
                if open {
                    this.selected = (this.selected + count - 1) % count;
                    this.menu_scroll.scroll_to_item(this.selected);
                    cx.stop_propagation();
                    cx.notify();
                } else if !composing && this.recall(true, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, _: &MoveDown, window, cx| {
                if this.is_elsewhere(window, cx) {
                    return;
                }
                if open {
                    this.selected = (this.selected + 1) % count;
                    this.menu_scroll.scroll_to_item(this.selected);
                    cx.stop_propagation();
                    cx.notify();
                } else if !composing && this.recall(false, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, _: &IndentInline, window, cx| {
                if this.is_elsewhere(window, cx) {
                    return;
                }
                if open && let Some(item) = this.suggestions(cx).get(this.selected).cloned() {
                    cx.stop_propagation();
                    this.accept(item, window, cx);
                }
            }))
            .capture_action(cx.listener(move |this, _: &Escape, window, cx| {
                if this.is_elsewhere(window, cx) {
                    return;
                }
                if this.voice.read(cx).status().is_active() {
                    this.voice.update(cx, |voice, cx| voice.cancel(cx));
                    cx.stop_propagation();
                } else if open {
                    this.dismissed = Some(this.text(cx));
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.attach(paths.paths(), window, cx)
            }))
            .on_drop(cx.listener(|this, file: &DraggedFile, window, cx| {
                this.attach(std::slice::from_ref(&file.0), window, cx)
            }))
            .on_action(cx.listener(|this, _: &CycleMode, _, cx| this.cycle_mode(cx)))
            .text_sm()
            .font_family(cx.theme().font_family.clone())
            .when(open, |this| this.child(self.menu(list, cx)))
            .child(card)
    }
}

impl Composer {
    /// Whether the keys belong to something above the box, such as the list of models.
    fn is_elsewhere(&self, window: &Window, cx: &App) -> bool {
        !self.input.focus_handle(cx).is_focused(window)
    }

    fn start_word(&mut self, mark: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.dismissed = None;
        self.input.update(cx, |input, cx| {
            let text = input.value().to_string();
            let (new, end) = if mark == "/" {
                (format!("/{text}"), 1)
            } else {
                let space = if text.is_empty() || text.ends_with(char::is_whitespace) {
                    ""
                } else {
                    " "
                };
                let new = format!("{text}{space}{mark}");
                let end = new.len();
                (new, end)
            };
            input.set_value(new, window, cx);
            input.set_selected_range(end..end, cx);
        });
        self.load_files(cx);
        self.focus(window, cx);
        cx.notify();
    }
}

/// The folder, worktree and agent chips below the box on the home page.
pub fn place_text(place: &Place) -> (IconName, String) {
    match place {
        Place::Local => (IconName::Laptop, "Local".into()),
        Place::NewWorktree => (IconName::GitBranchPlus, "New worktree".into()),
        Place::Worktree(tree) => (
            IconName::GitBranch,
            tree.branch
                .clone()
                .unwrap_or_else(|| workspace_name(&tree.path)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn menus_open_where_a_word_starts() {
        assert_eq!(trigger("/pl", 3), Some(('/', 0, "pl".into())));
        assert_eq!(trigger("/plan do", 8), None);
        assert_eq!(trigger("see @Src/m", 10), Some(('@', 4, "src/m".into())));
        assert_eq!(trigger("mail a@b", 8), None);
        assert_eq!(trigger("ä @x", 5), Some(('@', 3, "x".into())));
        assert_eq!(trigger("use /gre", 8), Some(('/', 4, "gre".into())));
        assert_eq!(trigger("see /home/me", 12), None);
        assert_eq!(trigger("1 /", 3), None);
    }

    #[::core::prelude::v1::test]
    fn new_words_do_not_stick_to_the_old_ones() {
        assert_eq!(spaced("", "Hi.", ""), "Hi.");
        assert_eq!(spaced("Fix", "this", "now"), " this ");
        assert_eq!(spaced("Fix ", "this", "\nnow"), "this");
        assert_eq!(spaced("see", "@a.py ", "now"), " @a.py ");
    }

    #[::core::prelude::v1::test]
    fn copied_files_are_told_from_text() {
        let files = listed_files("file:///tmp/my%20file.py\r\nfile:///b.py\r\n");
        assert_eq!(files, ["/tmp/my file.py", "/b.py"].map(PathBuf::from));
        assert!(listed_files("see file:///b.py").is_empty());
        assert!(listed_files("").is_empty());
    }

    #[::core::prelude::v1::test]
    fn file_names_win_over_folders() {
        let files = ["model/a.rs", "src/model.rs", "src/data_model.rs"].map(PathBuf::from);
        let found = matching_files(&files, "model", 5);
        assert_eq!(found, ["src/model.rs", "src/data_model.rs", "model/a.rs"]);
    }
}
