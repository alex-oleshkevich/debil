//! App state shared by all views: sessions, spaces, settings and the agent runtime.

use crate::arena::Rival;
use crate::desktop::{Question, Screen};
use crate::language::Languages;
use crate::terminal::Terminal;
use debil_core::assist::{self, Codemap, Wiki};
use debil_core::automation::Automation;
use debil_core::browser::Hub;
use debil_core::computer::Computer;
use debil_core::config::{self, Agent, Backend, Settings};
use debil_core::customize::{self, Customizations, McpServer};
use debil_core::doings::Doings;
use debil_core::event::{Answer, Body, Event, Level, Mode, ModelInfo, Prompt, RequestKind};
use debil_core::host::{self, Host};
use debil_core::oauth::{self, Login};
use debil_core::provider;
use debil_core::pull::{self, Pull};
use debil_core::review::{Reviews, Saved};
use debil_core::rules::{RuleStore, Subject};
use debil_core::runtime::Runtime;
use debil_core::session::{Remember, Session, When, first_line, slug, workspace_name};
use debil_core::speech::{self, SpeechModel};
use debil_core::store::{
    Arena, Checkpoint, Extra, SessionMeta, Space, Spans, Store, Team, Tuning, WorktreeInfo, broken,
    delete_session, now, read_json, read_or_keep, write_json,
};
use debil_core::undo::{Put, Undo};
use debil_core::{diff, event, git};
use gpui_kit::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc::UnboundedReceiver, oneshot};

/// Agent events are applied at most this often, so fast streams do not flood the window.
const AUTOMATION_TICK: Duration = Duration::from_secs(20);
/// Seconds after which an agent without work is ended.
const IDLE: u64 = 2 * 60 * 60;
const COALESCE: Duration = Duration::from_millis(33);

/// What files say about the words of a message.
#[derive(Default)]
struct Known {
    custom: Customizations,
    /// The instructions of the skill it starts with, or why they cannot be read.
    skill: Option<Result<String, String>>,
}

impl Known {
    fn read(cwd: &Path, extra: &[PathBuf], trusted: bool, backend: Backend, text: &str) -> Self {
        let custom = customize::load_all(cwd, extra, trusted);
        let skill = text.strip_prefix('/').and_then(|rest| {
            // The other computer cannot be reached.
            if host::of(cwd).is_some() && custom.skills.is_empty() && custom.rules.is_empty() {
                let problem = custom.problems.first()?;
                return Some(Err(format!("{problem}.")));
            }
            let (name, arguments) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            // Claude Code finds the skills in its own folders by itself.
            let own = |path: &Path| {
                backend == Backend::Claude && path.components().any(|c| c.as_os_str() == ".claude")
            };
            let skill = custom.skill(name).filter(|s| !own(&s.path))?;
            let text = skill.load(arguments);
            Some(text.map_err(|e| format!("The skill {name} could not be read: {e:#}.")))
        });
        Self { custom, skill }
    }
}

/// A message with the words that were searched for.
#[derive(Clone)]
pub struct Hit {
    pub session: String,
    pub item: String,
    pub line: String,
}

pub enum ModelEvent {
    /// The transcript of this session changed.
    Transcript(String),
    /// A turn ended or a question came up.
    Attention(String),
    /// The person has stopped the agent of this session.
    Halted(String),
    /// The files of this session changed on disk, or how much of them was looked at.
    Files(String),
    /// This session works in other folders now.
    Folders(String),
    /// A language server found other problems in this file.
    Problems(PathBuf),
    /// The language servers of this folder know nothing about open files yet.
    LanguageStarted(PathBuf),
    /// A language server wants to change files.
    Edits,
    /// The next session will work in another folder.
    Draft,
    /// The person wants to see this folder, with the session that works in it if there is one.
    Visit(PathBuf),
    /// A browser tab drew something.
    Browser,
    /// A terminal app started, ended or was handed over.
    TerminalApp,
    /// An emulator did something.
    Android,
    Message(Level, String),
    /// The agent of this session did nothing with its first message.
    Refused(String, Prompt),
    /// Files of a session were put back, which can be undone.
    PutBack(String, Level, String, Vec<(PathBuf, Undo)>),
    /// These sessions left the list, which can be undone.
    Done(Vec<String>),
    /// A page was opened in the browser, or should have been: what to say, and its address.
    Page(String, String),
    /// An agent uses the computer and there is no window to stop it, or it is done.
    Using(bool),
}

impl EventEmitter<ModelEvent> for Model {}

#[derive(Clone, Default)]
pub enum Fetch<T> {
    #[default]
    Idle,
    Loading,
    Done(T),
    Failed(String),
}

const LONG_PLAN: &str = "\n\nThe user wants an extensive plan. Explore widely, compare different ways to do it, and ask \
    at least one question that matters for the plan before you write it.";

/// Words that ask for a plan, and for more than the usual one.
pub fn wants_long_plan(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric()).any(|word| {
        let known = ["megaplan", "ultraplan", "masterplan"];
        known.iter().any(|k| word.eq_ignore_ascii_case(k))
    })
}

struct SpeechLoad {
    done: u64,
    size: u64,
    /// The download ends with it.
    _task: Task<()>,
}

/// What a new session starts with.
#[derive(Clone, Default, PartialEq)]
pub struct Draft {
    pub dir: Option<PathBuf>,
    /// Other folders to work in as well.
    pub extra: Vec<PathBuf>,
    pub agent: String,
    pub mode: Mode,
    pub model: Option<String>,
    pub team: Team,
    pub tuning: Tuning,
    pub place: Place,
    /// The session the new one belongs to.
    pub parent: Option<String>,
    /// Others that get the same task, each in a worktree of its own.
    pub rivals: Vec<Rival>,
    /// Keep their names secret until one is chosen.
    pub blind: bool,
    pub arena: Option<Arena>,
}

/// What later changes in a folder are compared with, and go back to: everything as it is now,
/// also what is not committed yet. Nothing for a folder without git.
fn begin(dir: &Path, owner: &str) -> anyhow::Result<Option<String>> {
    match git::root(dir) {
        Some(_) => git::snapshot(dir, owner).map(Some),
        None => Ok(None),
    }
}

/// Says that changes cannot be told from what was there before.
fn no_base(dir: &Path, error: &anyhow::Error) -> String {
    let dir = host::shown(dir);
    format!("The files in {dir} could not be noted, so changes cannot be rejected there: {error:#}")
}

/// A folder as it is when a session starts to work in it, and what went wrong.
fn extra(dir: PathBuf, owner: &str) -> (Extra, Option<String>) {
    let base = begin(&dir, owner);
    let problem = base.as_ref().err().map(|error| no_base(&dir, error));
    let extra = Extra {
        base: base.unwrap_or_default(),
        dir,
        ..Extra::default()
    };
    (extra, problem)
}

/// The model that does most of the work, with its agent.
fn tuned(agent: &str, model: Option<&str>, team: &Team) -> String {
    let model = match team {
        Team::Fusion { lead, .. } => Some(lead.as_str()),
        Team::Adaptive => None,
        Team::Single => model,
    };
    format!("{agent}/{}", model.unwrap_or_default())
}

/// Where a new session works.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Place {
    #[default]
    Local,
    NewWorktree,
    Worktree(git::Worktree),
}

/// What a session changed that nobody has looked at yet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tally {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
    /// Some could not be read. The Changes tab says why.
    pub failed: bool,
}

/// What to count as looked at.
#[derive(Clone)]
pub enum Taken {
    Part(diff::Part),
    /// Some files as they are in a tree.
    Files(String, Vec<String>),
}

/// What goes back to how it was.
#[derive(Clone)]
pub enum Back {
    /// An agent's changes to some files, as they were shown.
    Files {
        dir: PathBuf,
        base: Option<String>,
        others: Vec<(String, Option<String>)>,
        shown: String,
        paths: Vec<String>,
    },
    Part(PathBuf, diff::Part),
    /// Everything in some folders to how it was at a tree.
    Folders(Vec<(PathBuf, String)>),
    /// What was put back before.
    Undo(Vec<(PathBuf, Undo)>),
}

impl Back {
    fn folders(&self) -> Vec<PathBuf> {
        match self {
            Back::Files { dir, .. } | Back::Part(dir, _) => vec![dir.clone()],
            Back::Folders(all) => all.iter().map(|(dir, _)| dir.clone()).collect(),
            Back::Undo(all) => all.iter().map(|(dir, _)| dir.clone()).collect(),
        }
    }

    fn run(self) -> Vec<(PathBuf, anyhow::Result<Put>)> {
        match self {
            Back::Files {
                dir,
                base,
                others,
                shown,
                paths,
            } => {
                let put = git::differ(&dir, &shown, &paths).and_then(|new| match new.first() {
                    Some(path) => {
                        anyhow::bail!(
                            "{path} has changed since the list was read. Look at it again"
                        )
                    }
                    None => git::reject(&dir, base.as_deref(), &others, &paths),
                });
                vec![(dir, put)]
            }
            Back::Part(dir, part) => {
                let put = git::undo_part(&dir, &part);
                vec![(dir, put)]
            }
            Back::Folders(all) => all
                .into_iter()
                .map(|(dir, tree)| {
                    let put = git::restore(&dir, Some(&tree), None);
                    (dir, put)
                })
                .collect(),
            Back::Undo(all) => all
                .into_iter()
                .map(|(dir, undo)| {
                    let put = git::undo(&dir, &undo);
                    (dir, put)
                })
                .collect(),
        }
    }
}

pub struct Model {
    /// The pull request of a session's branch, once somebody looked for it.
    pub pulls: HashMap<String, Fetch<Option<Pull>>>,
    /// Comments that are not sent, by session. Every window shows the same.
    pub reviews: HashMap<String, Reviews>,
    pub pulls_loading: HashSet<String>,
    /// Why what is known of a pull request may be old.
    pub pulls_failed: HashMap<String, String>,
    /// Something about these is being changed on the server.
    /// How many changes are on their way, by session.
    pub pulls_busy: HashMap<String, usize>,
    /// Where the pull requests are that could not be read.
    pub pull_sites: HashMap<String, pull::Site>,
    /// MCP servers whose sign-in page is open. Dropping the sender ends the wait for it.
    pub signing_in: HashMap<String, oneshot::Sender<()>>,
    /// Messages that could not be sent, for the message box of their session.
    pub unsent: HashMap<String, Prompt>,
    pub store: Store,
    pub rules: Arc<RuleStore>,
    pub settings: Settings,
    pub config_dir: PathBuf,
    pub sessions: Vec<Session>,
    pub spaces: Vec<Space>,
    pub draft: Draft,
    /// Models per agent, from the backend itself.
    /// By agent and the computer it runs on, which may have another version or login.
    models: HashMap<(String, Option<Host>), Fetch<Vec<ModelInfo>>>,
    pub registry: Fetch<Vec<Agent>>,
    pub tallies: HashMap<String, Tally>,
    /// The files behind the tally: folder, path, lines added and removed.
    pub touched: HashMap<String, Vec<(PathBuf, String, usize, usize)>>,
    /// The git branch each session was on when it was looked at last.
    pub branches: HashMap<String, String>,
    pub automations: Vec<Automation>,
    pub codemaps: HashMap<PathBuf, Vec<Codemap>>,
    pub wikis: HashMap<PathBuf, Fetch<Wiki>>,
    /// Codemaps being made, by project, with their topic. Dropping the task stops the agent.
    pub mapping: HashMap<PathBuf, (String, Task<()>)>,
    /// What no codemap could be made of, and why.
    pub unmapped: HashMap<PathBuf, (String, String)>,
    /// Topics someone may want a codemap of, by project.
    pub topics: HashMap<PathBuf, Fetch<Vec<String>>>,
    /// Wikis being written, and what was there before.
    writing: HashMap<PathBuf, (Option<Fetch<Wiki>>, Task<()>)>,
    pub hub: Arc<Hub>,
    pub android: Arc<debil_core::android::Hub>,
    /// What the last reject or "put files back" of a session took away.
    pub undos: HashMap<String, Vec<(PathBuf, Undo)>>,
    /// Copies of sessions whose agent does not know the conversation yet.
    copying: HashSet<String>,
    pub computer: Arc<Computer>,
    screen: Arc<Screen>,
    /// Programs that tell what is in their windows, for the choice of one.
    pub programs: Vec<String>,
    /// Breakpoints, and the programs that are debugged.
    pub debugger: Arc<debil_core::debug::Hub>,
    pub tests: Arc<debil_core::testing::Hub>,
    pub tui: Arc<debil_core::tui::Hub>,
    /// What voice input works with, once somebody wanted it.
    pub speech: Option<&'static SpeechModel>,
    speech_load: Option<SpeechLoad>,
    /// Asks whether the window is where the mouse or the keys would go.
    pub looking: Option<UnboundedReceiver<Question>>,
    /// Sessions whose changes are being read for a quick review.
    reviewing: HashSet<String>,
    /// Sessions on screen right now.
    pub visible: HashMap<WindowId, HashSet<String>>,
    /// Files that were opened in an editor, the last one at the end.
    pub recent_files: Vec<PathBuf>,
    /// Files with unsaved changes, by editor.
    pub unsaved: HashMap<EntityId, HashSet<PathBuf>>,
    /// Agents whose key is known, and where it came from.
    pub key_source: BTreeMap<String, &'static str>,
    keys: HashMap<String, String>,
    pumps: HashMap<String, Task<()>>,
    /// Open terminals, by session or folder.
    pub terminals: HashMap<String, WeakEntity<Terminal>>,
    /// The last suggestion for Tab failed, and the person knows.
    pub tab_broken: Option<String>,
    /// Files that could not be read at the start, and where they were put.
    pub broken: Vec<PathBuf>,
    /// Folders of sessions that could not be read.
    pub lost: Vec<PathBuf>,
    tab_until: Option<Instant>,
    tab_wake: Task<()>,
    pub languages: Languages,
    pub doings: Doings,
    /// Errors that were there before a turn, until the agent hears of new ones.
    pub(crate) known_errors: HashMap<String, HashSet<(PathBuf, String)>>,
    pub(crate) checks: HashMap<String, Task<()>>,
    pub(crate) runtime: Runtime,
}

/// Where a list is kept if it cannot be read, since the app goes on without it.
fn unreadable<T: serde::de::DeserializeOwned>(file: PathBuf) -> Option<PathBuf> {
    (file.exists() && read_json::<T>(&file).is_none()).then(|| broken(&file))
}

fn credential_url(agent: &str) -> String {
    format!("debil://agent/{agent}")
}

fn forge_url(host: &str) -> String {
    format!("debil://forge/{host}")
}

fn login_url(server: &str) -> String {
    format!("debil://mcp/{server}")
}

/// The folders of a session, each with the tree its changes count from and the agent's turns.
pub fn unseen(meta: &SessionMeta) -> Vec<(Option<String>, Option<Spans>, PathBuf)> {
    (meta.folders().into_iter())
        .map(|dir| {
            let base = meta.unseen_base(&dir);
            (base.clone(), meta.own(&dir, base.as_ref()), dir)
        })
        .collect()
}

impl Model {
    pub fn new(store: Store, config_dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let file = config_dir.join("settings.json");
        let root = store.root.clone();
        let broken = [
            unreadable::<Settings>(file.clone()),
            unreadable::<Vec<Space>>(root.join("spaces.json")),
            unreadable::<Vec<PathBuf>>(root.join("trusted.json")),
            unreadable::<Vec<Automation>>(root.join("automations.json")),
        ];
        let settings = Settings::load(&file);
        let rules = Arc::new(RuleStore::load(config_dir.join("rules.json")));
        let sessions = store.sessions();
        let lost = store.unreadable(&sessions);
        let sessions = sessions
            .into_iter()
            .map(|meta| Session::restore(meta, &store))
            .collect();
        let spaces = store.spaces();
        let first = tuned(&settings.default_agent, None, &Team::Single);
        let draft = Draft {
            tuning: settings.tunings.get(&first).cloned().unwrap_or_default(),
            dir: settings.last_dir.clone().filter(|d| host::may_be_dir(d)),
            agent: first_agent(&settings),
            ..Draft::default()
        };
        debil_core::container::use_program(&settings.container_program);
        host::log_to(store.root.join("connections.log"));
        host::forward_agent(settings.forward_ssh_agent);
        let program = Some(settings.browser.clone()).filter(|b| !b.is_empty());
        let hub = Hub::new(store.root.join("browser"), program.map(PathBuf::from));
        let mut runtime = Runtime::new();
        runtime.browser = Some(hub.clone());
        let android = debil_core::android::Hub::new(store.root.join("android"));
        runtime.android = Some(android.clone());
        let debugger = debil_core::debug::Hub::new(store.root.join("breakpoints.json"));
        runtime.debugger = Some(debugger.clone());
        let tui = debil_core::tui::Hub::new();
        runtime.terminal_app = Some(tui.clone());
        let (screen, looking) = Screen::new(store.root.join("remote-control.token"));
        screen.limit(&settings.computer_program);
        let screen = Arc::new(screen);
        let computer = Computer::new(screen.clone());
        computer.switch(settings.computer_use);
        runtime.computer = settings.computer_use.then(|| computer.clone());
        let automations = read_or_keep(&store.root.join("automations.json")).unwrap_or_default();
        let mut model = Self {
            store,
            rules,
            settings,
            config_dir,
            sessions,
            spaces,
            draft,
            models: HashMap::new(),
            registry: Fetch::Idle,
            tallies: HashMap::new(),
            automations,
            codemaps: HashMap::new(),
            wikis: HashMap::new(),
            mapping: HashMap::new(),
            unmapped: HashMap::new(),
            hub,
            undos: HashMap::new(),
            copying: HashSet::new(),
            computer,
            android: android.clone(),
            debugger,
            tests: debil_core::testing::Hub::new(),
            tui,
            speech: speech::installed(),
            speech_load: None,
            looking: Some(looking),
            screen,
            programs: Vec::new(),
            visible: HashMap::new(),
            reviewing: HashSet::new(),
            unsaved: HashMap::new(),
            touched: HashMap::new(),
            branches: HashMap::new(),
            recent_files: vec![],
            topics: HashMap::new(),
            writing: HashMap::new(),
            languages: Languages::default(),
            doings: Doings::default(),
            known_errors: HashMap::new(),
            checks: HashMap::new(),
            key_source: BTreeMap::new(),
            pulls: HashMap::new(),
            reviews: HashMap::new(),
            pulls_loading: HashSet::new(),
            pulls_failed: HashMap::new(),
            pulls_busy: HashMap::new(),
            pull_sites: HashMap::new(),
            signing_in: HashMap::new(),
            unsent: HashMap::new(),
            keys: HashMap::new(),
            pumps: HashMap::new(),
            terminals: HashMap::new(),
            tab_broken: None,
            broken: broken.into_iter().flatten().collect(),
            lost,
            tab_until: None,
            tab_wake: Task::ready(()),
            runtime,
        };
        model.load_keys(cx);
        model.load_logins(cx);
        model.load_forges(cx);
        model.watch_browser(cx);
        crate::tui_view::watch(&model.tui, cx);
        crate::android_view::watch(android, cx);
        model.count_recent(cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTOMATION_TICK).await;
                let tick = this.update(cx, |this: &mut Self, cx| {
                    this.run_due(cx);
                    this.rest(cx);
                });
                if tick.is_err() {
                    return;
                }
            }
        })
        .detach();
        model
    }

    pub fn message(&self, level: Level, text: impl Into<String>, cx: &mut Context<Self>) {
        cx.emit(ModelEvent::Message(level, sentence(&text.into())));
    }

    // ---- Agents, settings, keys ----

    pub fn save_settings(&self, cx: &mut Context<Self>) {
        if let Some(hub) = &self.runtime.browser {
            let program = Some(&self.settings.browser).filter(|b| !b.is_empty());
            hub.set_program(program.map(PathBuf::from));
        }
        if let Err(error) = self.settings.save(&self.config_dir.join("settings.json")) {
            self.message(
                Level::Error,
                format!("Settings could not be saved: {error:#}"),
                cx,
            );
        }
        cx.notify();
    }

    /// Lets agents use only this program, or all if the name is empty.
    pub fn limit_computer(&mut self, program: String, cx: &mut Context<Self>) {
        self.screen.limit(&program);
        self.settings.computer_program = program;
        self.save_settings(cx);
    }

    /// Asks which programs there are to choose from.
    pub fn look_for_programs(&mut self, cx: &mut Context<Self>) {
        let screen = self.screen.clone();
        let found = cx.background_spawn(async move { screen.programs() });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(programs) => this.programs = programs,
                    Err(error) => log::info!("programs: {error:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn let_use_computer(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.computer_use = on;
        self.save_settings(cx);
        self.computer.switch(on);
        if on {
            self.look_for_programs(cx);
        }
        self.runtime.computer = on.then(|| self.computer.clone());
        // An agent learns its tools when it starts, which it does again with the next message.
        let idle = self.sessions.iter().filter(|s| !s.is_needed());
        for id in idle.map(|s| s.meta.id.clone()).collect::<Vec<_>>() {
            self.with(&id, cx, |s, _| s.close());
        }
    }

    /// How much of the speech model is here while it is being downloaded, in percent.
    pub fn speech_share(&self) -> Option<f32> {
        let load = self.speech_load.as_ref()?;
        Some(load.done as f32 / load.size as f32 * 100.)
    }

    pub fn get_speech(&mut self, which: &'static SpeechModel, cx: &mut Context<Self>) {
        let (say, mut said) = tokio::sync::mpsc::unbounded_channel();
        let result = self.runtime.run(move || async move {
            let out = say.clone();
            let mut told = 0;
            let work = speech::download(which, move |done| {
                // The window needs no more than a step for each percent.
                if done - told > which.size / 100 {
                    told = done;
                    let _ = out.send(done);
                }
            });
            tokio::select! {
                done = work => done,
                // Cancelled in the window.
                () = say.closed() => Ok(()),
            }
        });
        let task = cx.spawn(async move |this, cx| {
            while let Some(done) = said.recv().await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(load) = &mut this.speech_load {
                        load.done = done;
                    }
                    cx.notify();
                });
            }
            let result = result.await;
            let _ = this.update(cx, |this, cx| {
                this.speech_load = None;
                this.speech = speech::installed();
                match result {
                    Ok(Ok(())) => {
                        let text = "Voice input is ready. Click the microphone and speak.";
                        this.message(Level::Info, text, cx);
                    }
                    Ok(Err(error)) => {
                        let text = format!("The speech model could not be downloaded: {error:#}");
                        this.message(Level::Error, text, cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        });
        self.speech_load = Some(SpeechLoad {
            done: 0,
            size: which.size,
            _task: task,
        });
        cx.notify();
    }

    pub fn stop_speech(&mut self, cx: &mut Context<Self>) {
        self.speech_load = None;
        cx.notify();
    }

    pub fn drop_speech(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = speech::remove() {
            self.message(Level::Error, format!("{error:#}"), cx);
        }
        self.speech = speech::installed();
        cx.notify();
    }

    pub fn agent(&self, id: &str) -> Option<&Agent> {
        self.settings.agents.iter().find(|a| a.id == id)
    }

    pub fn agent_name(&self, id: &str) -> String {
        self.agent(id)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| id.trim_start_matches("acp:").to_owned())
    }

    pub fn enabled_agents(&self) -> Vec<Agent> {
        self.settings
            .agents
            .iter()
            .filter(|a| a.enabled)
            .cloned()
            .collect()
    }

    pub fn put_agent(&mut self, agent: Agent, cx: &mut Context<Self>) {
        let (id, enabled) = (agent.id.clone(), agent.enabled);
        self.forget_models(&id);
        if self.agent(&id).is_some_and(|old| *old != agent) {
            self.renew(&id, &agent.name, cx);
        }
        match self.settings.agents.iter_mut().find(|a| a.id == id) {
            Some(old) => *old = agent,
            None => self.settings.agents.push(agent),
        }
        if !enabled {
            self.replace_choice(&id);
        }
        self.refresh_key(&id, cx);
        self.save_settings(cx);
    }

    /// Running agents of this kind start again with their next turn, so that they notice what
    /// has changed.
    fn renew(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        let own = self.sessions.iter_mut().filter(|s| s.meta.agent == id);
        let mut busy = false;
        for session in own {
            busy |= session.renew();
        }
        if busy {
            let text = format!("{name} is working. What you changed counts from its next turn.");
            self.message(Level::Info, text, cx);
        }
    }

    /// An agent that is gone or switched off is not what new sessions start with.
    fn replace_choice(&mut self, id: &str) {
        let mut others = self.settings.agents.iter().filter(|a| a.enabled);
        let next = others.find(|a| a.id != id).map(|a| a.id.clone());
        let next = next.unwrap_or_default();
        if self.settings.default_agent == id {
            self.settings.default_agent = next.clone();
        }
        if self.draft.agent == id {
            self.draft.agent = next;
            self.draft.model = None;
            self.draft.tuning = Tuning::default();
        }
        if self.settings.tab_agent == id {
            self.settings.tab_agent.clear();
        }
    }

    /// The agent with its key, ready to run.
    fn runnable(&self, id: &str) -> Option<Agent> {
        let mut agent = self.agent(id)?.clone();
        agent.api_key = self.keys.get(id).cloned();
        Some(agent)
    }

    fn load_keys(&mut self, cx: &mut Context<Self>) {
        let ids = self.settings.agents.iter().map(|a| a.id.clone());
        for id in ids.collect::<Vec<_>>() {
            self.refresh_key(&id, cx);
        }
    }

    /// Finds out where the key of an agent comes from, and gets it.
    fn refresh_key(&mut self, id: &str, cx: &mut Context<Self>) {
        let agent = self.agent(id).filter(|a| a.backend == Backend::OpenAi);
        let Some((env, stored)) = agent.map(|a| (a.key_env.clone(), a.stored_key)) else {
            return;
        };
        // The variable is what the agent takes first.
        if !env.is_empty() && std::env::var(&env).is_ok_and(|v| !v.is_empty()) {
            self.key_source.insert(id.into(), "environment");
            return;
        }
        if self.keys.contains_key(id) {
            let source = match stored {
                Some(true) => "keyring",
                _ => "this run only",
            };
            self.key_source.insert(id.into(), source);
            return;
        }
        self.key_source.remove(id);
        if stored == Some(false) {
            return;
        }
        let (id, read) = (id.to_owned(), cx.read_credentials(&credential_url(id)));
        cx.spawn(async move |this, cx| {
            let found = read.await.ok().flatten();
            let key = found.and_then(|(_, secret)| String::from_utf8(secret).ok());
            let _ = this.update(cx, |this, cx| {
                if stored.is_none() {
                    this.note_key(&id, key.is_some(), cx);
                }
                let Some(key) = key else { return };
                this.keys.insert(id.clone(), key);
                this.key_source.insert(id.clone(), "keyring");
                // The list was perhaps asked for before the key was there.
                let here = this.draft.dir.clone();
                if this.forget_models(&id) || this.draft.agent == id {
                    this.load_models(&id, here.as_deref(), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_logins(&mut self, cx: &mut Context<Self>) {
        for server in self.settings.signed_in.clone() {
            let read = cx.read_credentials(&login_url(&server));
            cx.spawn(async move |this, cx| {
                let found = read.await;
                let _ = this.update(cx, |this, cx| match found {
                    Ok(Some((_, secret))) => match serde_json::from_slice(&secret) {
                        Ok(login) => {
                            this.runtime.logins.set(&server, login);
                            cx.notify();
                        }
                        Err(error) => log::warn!("sign-in to {server}: {error}"),
                    },
                    Ok(None) => this.sign_out(&server, cx),
                    // It may only be locked, so nothing is thrown away.
                    Err(error) => {
                        let text = format!(
                            "The sign-in to {server} could not be read from the keyring: {error:#}. \
                             Unlock it and start debil again, or sign in again under Customize, MCPs."
                        );
                        this.message(Level::Warning, text, cx);
                    }
                });
            })
            .detach();
        }
        let Some(mut renewed) = self.runtime.renewed.take() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            while let Some((server, login)) = renewed.recv().await {
                let kept = this.update(cx, |this, cx| match login {
                    Some(login) => this.keep_login(&server, &login, cx),
                    None => this.sign_out(&server, cx),
                });
                if kept.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn keep_login(&mut self, server: &str, login: &Login, cx: &mut Context<Self>) {
        let Ok(secret) = serde_json::to_vec(login) else {
            return;
        };
        let write = cx.write_credentials(&login_url(server), "mcp", &secret);
        let server = server.to_owned();
        cx.spawn(async move |this, cx| {
            let result = write.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    if !this.settings.signed_in.contains(&server) {
                        this.settings.signed_in.push(server);
                        this.save_settings(cx);
                    }
                }
                Err(error) => {
                    log::warn!("keyring: {error:#}");
                    let text = "No system keyring is available. You are signed in until you quit.";
                    this.message(Level::Warning, text, cx);
                }
            });
        })
        .detach();
    }

    /// Signs in to an MCP server in the web browser. If that is going on already, it starts over.
    pub fn sign_in(&mut self, server: &McpServer, cx: &mut Context<Self>) {
        let (name, url) = (server.name.clone(), server.config.url.clone());
        let client = server.config.oauth.clone();
        let (stop, stopped) = oneshot::channel();
        let (open, opened) = oneshot::channel();
        self.signing_in.insert(url.clone(), stop);
        let result = self.runtime.run({
            let url = url.clone();
            move || async move { oauth::sign_in(&url, &client, open, stopped).await }
        });
        cx.spawn(async move |this, cx| {
            if let Ok(page) = opened.await {
                let _ = this.update(cx, |_, cx| {
                    cx.open_url(&page);
                    let text = format!("Sign in to {name} in your browser.");
                    cx.emit(ModelEvent::Page(text, page));
                });
            }
            // Nothing is left to do if it was started over.
            let Ok(Some(result)) = result.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.signing_in.remove(&url);
                match result {
                    Ok(login) => {
                        this.runtime.logins.set(&url, login.clone());
                        this.keep_login(&url, &login, cx);
                        let text = format!("Signed in to {name}. New sessions can use it.");
                        this.message(Level::Info, text, cx);
                    }
                    Err(error) => {
                        let text = format!("No sign-in to {name}: {error:#}");
                        this.message(Level::Error, text, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn sign_out(&mut self, server: &str, cx: &mut Context<Self>) {
        self.runtime.logins.forget(server);
        self.settings.signed_in.retain(|s| s != server);
        self.save_settings(cx);
        cx.delete_credentials(&login_url(server)).detach();
        cx.notify();
    }

    /// Whether there is a sign-in to an MCP server.
    pub fn signed_in(&self, server: &str) -> bool {
        self.runtime.logins.has(server)
    }

    fn note_key(&mut self, id: &str, stored: bool, cx: &mut Context<Self>) {
        if let Some(agent) = self.settings.agents.iter_mut().find(|a| a.id == id) {
            agent.stored_key = Some(stored);
            self.save_settings(cx);
        }
    }

    pub fn remove_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        self.settings.agents.retain(|a| a.id != id);
        if self.keys.contains_key(id) {
            self.set_key(id, String::new(), cx);
        }
        self.key_source.remove(id);
        self.replace_choice(id);
        self.save_settings(cx);
    }

    /// Keeps a key in the system keyring, or for this run only if there is none.
    pub fn set_key(&mut self, id: &str, key: String, cx: &mut Context<Self>) {
        let (id, url) = (id.to_owned(), credential_url(id));
        self.forget_models(&id);
        if key.is_empty() {
            self.keys.remove(&id);
            // Without a keyring there was nothing to delete.
            let kept = self.key_source.remove(&id) == Some("keyring")
                || self.agent(&id).is_some_and(|a| a.stored_key == Some(true));
            let gone = cx.delete_credentials(&url);
            cx.spawn(async move |this, cx| {
                if let Err(error) = gone.await
                    && kept
                {
                    let text = format!("The key is still in the system keyring: {error:#}");
                    let _ = this.update(cx, |this, cx| this.message(Level::Error, text, cx));
                }
            })
            .detach();
            self.note_key(&id, false, cx);
            self.refresh_key(&id, cx);
            cx.notify();
            return;
        }
        self.keys.insert(id.clone(), key.clone());
        self.key_source.insert(id.clone(), "this run only");
        self.refresh_key(&id, cx);
        let write = cx.write_credentials(&url, "api-key", key.as_bytes());
        cx.spawn(async move |this, cx| {
            let result = write.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.note_key(&id, true, cx);
                        this.refresh_key(&id, cx);
                    }
                    Err(error) => {
                        log::warn!("keyring: {error:#}");
                        this.message(
                            Level::Warning,
                            "No system keyring is available. The key is kept until you quit.",
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// A local server mostly offers one model, so there is nothing to choose.
    fn pick_only_model(&mut self) {
        if self.draft.model.is_none()
            && let [only] = &self.models_of(&self.draft.agent, self.draft.dir.as_deref())[..]
        {
            self.draft.model = Some(only.id.clone());
        }
    }

    /// Whether the program of an agent is known to be missing. Nobody looks on other computers.
    pub fn is_missing(&self, agent: &Agent) -> bool {
        let far = self.draft.dir.as_deref().and_then(host::of).is_some();
        !far && agent.installed() == Some(false)
    }

    /// What is known about the models of an agent on the computer that has this folder.
    pub fn models_at(&self, agent: &str, dir: Option<&Path>) -> Option<&Fetch<Vec<ModelInfo>>> {
        self.models.get(&(agent.into(), dir.and_then(host::of)))
    }

    pub fn models_of(&self, agent: &str, dir: Option<&Path>) -> Vec<ModelInfo> {
        match self.models_at(agent, dir) {
            Some(Fetch::Done(models)) => models.clone(),
            _ => vec![],
        }
    }

    fn forget_models(&mut self, agent: &str) -> bool {
        let before = self.models.len();
        self.models.retain(|(known, _), _| known != agent);
        self.models.len() < before
    }

    /// Asks the backend for its models once, on the computer that has this folder.
    pub fn load_models(&mut self, agent_id: &str, dir: Option<&Path>, cx: &mut Context<Self>) {
        match self.models_at(agent_id, dir) {
            Some(Fetch::Loading) => return,
            Some(Fetch::Done(_)) => return self.pick_only_model(),
            _ => {}
        }
        let Some(agent) = self.runnable(agent_id) else {
            return;
        };
        let cwd = dir.map_or_else(config::home, Path::to_owned);
        let key = (agent_id.to_owned(), host::of(&cwd));
        let spec = provider::SessionSpec {
            original: None,
            clean: agent.clean,
            short: true,
            agent,
            project: cwd.clone(),
            cwd,
            extra: vec![],
            mode: Mode::Ask,
            agent_mode: None,
            agent_options: Default::default(),
            model: None,
            resume: None,
            fork: false,
            context_file: PathBuf::new(),
            rules: self.rules.clone(),
            session: String::new(),
            trusted: false,
            team: Team::Single,
            tuning: Tuning::default(),
            memory_file: PathBuf::new(),
            browser: None,
            computer: None,
            debugger: None,
            terminal_app: None,
            android: None,
            logins: self.runtime.logins.clone(),
            bridge: None,
        };
        self.models.insert(key.clone(), Fetch::Loading);
        let result = self.runtime.run(move || async move {
            provider::probe_models(&spec)
                .await
                .map_err(|e| format!("{e:#}"))
        });
        cx.spawn(async move |this, cx| {
            let state = match result.await {
                Ok(Ok(models)) => Fetch::Done(models),
                Ok(Err(error)) => Fetch::Failed(error),
                Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| {
                this.models.insert(key, state);
                this.pick_only_model();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// What the user's own file says about an agent is how it is started, unless they changed it
    /// in the settings.
    fn follow_registry(&mut self, own: &[Agent], cx: &mut Context<Self>) {
        let mut changed = false;
        for new in own {
            let Some(old) = self.settings.agents.iter_mut().find(|a| a.id == new.id) else {
                continue;
            };
            changed |= old.follow(new);
        }
        if changed {
            self.save_settings(cx);
        }
    }

    /// Loads the registry again, and has ACP agents start anew with the next message.
    pub fn reload_agents(&mut self, cx: &mut Context<Self>) {
        let acp = |a: &&Agent| a.backend == Backend::Acp;
        let ids = self.settings.agents.iter().filter(acp).map(|a| &a.id);
        let ids: HashSet<String> = ids.cloned().collect();
        let mut busy = 0;
        for session in &mut self.sessions {
            if ids.contains(&session.meta.agent) {
                match session.is_running() {
                    true => busy += 1,
                    false => session.close(),
                }
            }
        }
        self.models.retain(|(agent, _), _| !ids.contains(agent));
        self.load_registry(cx);
        let text = match busy {
            0 => "ACP agents start again with the next message.".to_owned(),
            n => format!(
                "ACP agents start again with the next message, except in {n} sessions that work right now."
            ),
        };
        self.message(Level::Info, text, cx);
    }

    /// The list of prices, once a day.
    pub fn keep_prices(&mut self, cx: &mut Context<Self>) {
        let root = self.store.root.clone();
        debil_core::price::load(&root);
        cx.spawn(async move |this, cx| {
            loop {
                if !debil_core::price::is_fresh(&root) {
                    let root = root.clone();
                    let Ok(work) = this.update(cx, |this, _| {
                        this.runtime.run(move || async move {
                            debil_core::price::refresh(&root).await
                        })
                    }) else {
                        return;
                    };
                    if let Ok(Err(error)) = work.await {
                        // The older list does as well.
                        log::info!("The list of prices was not renewed: {error:#}");
                    }
                }
                cx.background_executor()
                    .timer(Duration::from_secs(60 * 60))
                    .await;
            }
        })
        .detach();
    }

    pub fn load_registry(&mut self, cx: &mut Context<Self>) {
        if matches!(self.registry, Fetch::Loading) {
            return;
        }
        // An earlier list stays on screen until there is a new one.
        if !matches!(self.registry, Fetch::Done(_)) {
            self.registry = Fetch::Loading;
        }
        let result = self.runtime.run(|| async {
            config::fetch_public_registry()
                .await
                .map_err(|e| format!("{e:#}"))
        });
        let local = config::load_local_registry(&self.config_dir);
        cx.spawn(async move |this, cx| {
            let Ok(public) = result.await else { return };
            let _ = this.update(cx, |this, cx| {
                let mut agents = match local {
                    Ok(agents) => agents,
                    Err(error) => {
                        this.message(Level::Error, format!("{error:#}"), cx);
                        vec![]
                    }
                };
                this.follow_registry(&agents, cx);
                this.registry = match public {
                    Ok(list) => {
                        // An entry in the user's own file wins over the public one.
                        let own: HashSet<String> = agents.iter().map(|a| a.id.clone()).collect();
                        agents.extend(list.into_iter().filter(|a| !own.contains(&a.id)));
                        Fetch::Done(agents)
                    }
                    Err(error) if agents.is_empty() => match &this.registry {
                        // Better than nothing.
                        Fetch::Done(old) => Fetch::Done(old.clone()),
                        _ => Fetch::Failed(error),
                    },
                    Err(error) => {
                        this.message(
                            Level::Warning,
                            format!("The public registry could not be loaded: {error}"),
                            cx,
                        );
                        Fetch::Done(agents)
                    }
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ---- Spaces ----

    pub fn space(&self, id: &str) -> Option<&Space> {
        self.spaces.iter().find(|s| s.id == id)
    }

    /// The space for a folder, created on first use.
    pub fn space_for(&mut self, dir: &Path) -> String {
        if let Some(space) = self.spaces.iter().find(|s| s.dir == dir) {
            return space.id.clone();
        }
        let id = uuid();
        self.spaces.push(Space {
            id: id.clone(),
            name: workspace_name(dir),
            dir: dir.into(),
            agent: None,
            collapsed: false,
        });
        self.save_spaces();
        id
    }

    pub fn save_spaces(&self) {
        if let Err(error) = self.store.save_spaces(&self.spaces) {
            log::error!("spaces: {error:#}");
        }
    }

    pub fn toggle_space(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(space) = self.spaces.iter_mut().find(|s| s.id == id) {
            space.collapsed = !space.collapsed;
        }
        self.save_spaces();
        cx.notify();
    }

    pub fn rename_space(&mut self, id: &str, name: String, cx: &mut Context<Self>) {
        if let Some(space) = self
            .spaces
            .iter_mut()
            .find(|s| s.id == id && !name.trim().is_empty())
        {
            space.name = name.trim().into();
        }
        self.save_spaces();
        cx.notify();
    }

    /// Only the grouping goes away; sessions and files stay.
    pub fn remove_space(&mut self, id: &str, cx: &mut Context<Self>) {
        self.spaces.retain(|s| s.id != id);
        self.save_spaces();
        if self.settings.sidebar.space.as_deref() == Some(id) {
            self.settings.sidebar.space = None;
            self.save_settings(cx);
        }
        for session in self
            .sessions
            .iter_mut()
            .filter(|s| s.meta.space.as_deref() == Some(id))
        {
            session.meta.space = None;
            session.save_meta(&self.store);
        }
        cx.notify();
    }

    // ---- Sessions ----

    /// On screen in one of the windows.
    fn is_visible(&self, id: &str) -> bool {
        self.visible.values().any(|ids| ids.contains(id))
    }

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.meta.id == id)
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.sessions.iter().position(|s| s.meta.id == id)
    }

    /// Runs `change` on a session together with the store it is saved to.
    pub fn with<R>(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Session, &Store) -> R,
    ) -> Option<R> {
        let index = self.index(id)?;
        let result = change(&mut self.sessions[index], &self.store);
        cx.emit(ModelEvent::Transcript(id.into()));
        cx.notify();
        Some(result)
    }

    /// Prepares a new session with the agent and the folder of another one.
    pub fn draft_child(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(meta) = self.session(id).map(|s| s.meta.clone()) else {
            return;
        };
        self.draft = Draft {
            dir: Some(meta.project().into()),
            extra: meta.extra.into_iter().map(|e| e.dir).collect(),
            place: meta.worktree.map_or(Place::Local, |tree| {
                Place::Worktree(git::Worktree {
                    path: tree.path,
                    branch: tree.branch,
                })
            }),
            agent: meta.agent,
            // Confirmed for another agent in another folder.
            mode: match self.draft.mode {
                Mode::Bypass => Mode::Code,
                mode => mode,
            },
            model: meta.model,
            team: meta.team,
            tuning: meta.tuning,
            parent: Some(id.into()),
            ..Draft::default()
        };
        cx.notify();
    }

    /// Starts a session from the draft, or several that compete. Resolves to their ids.
    /// `next` is the mode for the session after it, if this one's was only for its message.
    pub fn create(
        &mut self,
        prompt: Prompt,
        next: Option<Mode>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<String>, String>> {
        let draft = self.draft.clone();
        // Neither should carry over to the next session unnoticed, which may be set up while
        // this one still starts.
        self.draft.place = Place::Local;
        self.draft.parent = None;
        self.draft.extra.clear();
        self.draft.rivals.clear();
        self.draft.mode = match next.unwrap_or(draft.mode) {
            Mode::Bypass => Mode::Code,
            mode => mode,
        };
        let sent = Draft {
            mode: next.unwrap_or(draft.mode),
            ..draft.clone()
        };
        let next = self.draft.clone();
        self.settings.last_dir = draft.dir.clone();
        self.save_settings(cx);
        let created = if draft.rivals.is_empty() {
            let created = self.create_from(draft, prompt, cx);
            cx.spawn(async move |_, _| created.await.map(|id| vec![id]))
        } else {
            self.compete(draft, prompt, cx)
        };
        cx.spawn(async move |this, cx| {
            let created = created.await;
            if created.is_err() {
                // The next try is for the same thing.
                let _ = this.update(cx, |this, cx| {
                    if this.draft == next {
                        this.draft = sent;
                    }
                    cx.notify();
                });
            }
            created
        })
    }

    pub fn create_from(
        &mut self,
        draft: Draft,
        prompt: Prompt,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, String>> {
        let Some(dir) = draft.dir.clone() else {
            return Task::ready(Err("Choose a folder first.".into()));
        };
        if self.agent(&draft.agent).is_none() {
            return Task::ready(Err("Choose an agent first.".into()));
        }
        let worktrees = self.store.worktrees_dir();
        let trusted = self.store.is_trusted(&dir);
        let name = slug(prompt.text.trim_start_matches("/goal "));
        let folders = draft.extra.clone();
        // Its snapshots are kept under its name from the beginning.
        let id = uuid();
        let extra = cx.background_spawn({
            let id = id.clone();
            async move { folders.into_iter().map(|dir| extra(dir, &id)).collect() }
        });
        let owner = id.clone();
        let prepare = cx.background_spawn(async move {
            let dir =
                host::canonicalize(&dir).map_err(|e| format!("{}: {e:#}", host::shown(&dir)))?;
            match host::folder(&dir) {
                Ok(true) => {}
                Ok(false) => return Err(format!("{} is not a folder", host::shown(&dir))),
                Err(error) => return Err(format!("{}: {error:#}", host::shown(&dir))),
            }
            let (tree, dirty) = match draft.place {
                Place::Local => {
                    let base = begin(&dir, &owner);
                    return Ok((dir.clone(), dir, None, base));
                }
                Place::Worktree(tree) => (tree, 0),
                Place::NewWorktree => {
                    let dirty = git::dirty_files(&dir).unwrap_or(0);
                    let tree = git::create_worktree(&dir, &worktrees, &name)
                        .map_err(|e| format!("{e:#}"))?;
                    if let Err(error) = customize::after_worktree(&dir, &tree.path, trusted) {
                        let _ = git::drop_worktree(&dir, &tree);
                        return Err(error);
                    }
                    (tree, dirty)
                }
            };
            let base = begin(&tree.path, &owner);
            // Keep working in the same subfolder the person picked.
            let inner = git::root(&dir).and_then(|root| {
                dir.strip_prefix(host::canonicalize(&root).ok()?)
                    .ok()
                    .map(PathBuf::from)
            });
            let cwd = tree.path.join(inner.unwrap_or_default());
            let info = WorktreeInfo {
                path: tree.path,
                branch: tree.branch,
                origin: dir.clone(),
            };
            Ok((dir, cwd, Some((info, dirty)), base))
        });
        cx.spawn(async move |this, cx| {
            let (dir, cwd, worktree, base) = prepare.await?;
            let extra: Vec<(Extra, Option<String>)> = extra.await;
            this.update(cx, |this, cx| {
                // An agent with modes of its own knows nothing of ours, and nobody could change
                // it later.
                let backend = this.agent(&draft.agent).map(|a| a.backend);
                let known = backend.map(provider::supported_modes).unwrap_or_default();
                let mode = match known.contains(&draft.mode) {
                    true => draft.mode,
                    false => Mode::Code,
                };
                let (worktree, dirty) = worktree.map(|(w, d)| (Some(w), d)).unwrap_or_default();
                let problem = base.as_ref().err().map(|error| no_base(&cwd, error));
                let (extra, problems): (Vec<Extra>, Vec<_>) = extra.into_iter().unzip();
                let meta = SessionMeta {
                    id,
                    space: Some(this.space_for(&dir)),
                    agent: draft.agent,
                    cwd,
                    extra,
                    worktree,
                    base: base.unwrap_or_default(),
                    model: draft.model,
                    limit: this.settings.spend_limit,
                    mode,
                    team: draft.team,
                    tuning: draft.tuning,
                    parent: draft.parent,
                    arena: draft.arena,
                    ..SessionMeta::default()
                };
                let id = meta.id.clone();
                let mut session = Session::new(meta);
                if dirty > 0 {
                    let files = if dirty == 1 { "1 uncommitted change".into() } else { format!("{dirty} uncommitted changes") };
                    let text = format!("The worktree starts from the last commit, without {files} in the original folder.");
                    session.apply(Event::notice(Level::Warning, text), &this.store, &this.rules);
                }
                for text in problems.into_iter().chain([problem]).flatten() {
                    session.apply(Event::notice(Level::Warning, text), &this.store, &this.rules);
                }
                this.sessions.insert(0, session);
                this.submit(&id, prompt, When::Next, cx);
                id
            })
            .map_err(|e| e.to_string())
        })
    }

    /// Lets a session work in one more folder, or the next session if there is no `id`.
    pub fn add_folder(&mut self, id: Option<&str>, dir: &Path, cx: &mut Context<Self>) {
        let has = match id.and_then(|id| self.session(id)) {
            Some(session) => session.meta.folders(),
            None => {
                let draft = &self.draft;
                draft.dir.iter().chain(&draft.extra).cloned().collect()
            }
        };
        let (dir, id) = (dir.to_owned(), id.map(String::from));
        // The folder may be on a slow disk or on another computer.
        let work = cx.background_spawn(async move {
            let shown = host::shown(&dir);
            let found = host::canonicalize(&dir).and_then(|dir| Ok((host::folder(&dir)?, dir)));
            let dir = match found {
                Ok((true, dir)) => dir,
                Ok(_) => return Err(format!("{shown} is not a folder.")),
                Err(error) => return Err(format!("{shown} could not be added: {error:#}")),
            };
            if has.iter().any(|h| host::of(h) != host::of(&dir)) {
                return Err("All folders of a session have to be on the same computer.".into());
            }
            let part = has
                .iter()
                .find(|h| dir.starts_with(h) || h.starts_with(&dir));
            if let Some(has) = part {
                return Err(format!(
                    "{} and {} overlap.",
                    host::shown(&dir),
                    host::shown(has)
                ));
            }
            Ok(dir)
        });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                let running = |id: &str| this.session(id).is_some_and(|s| s.is_running());
                let dir = match found {
                    Err(problem) => return this.message(Level::Warning, problem, cx),
                    Ok(_) if id.as_deref().is_some_and(running) => {
                        let text = "Wait until the agent is done, then add the folder.";
                        return this.message(Level::Warning, text, cx);
                    }
                    Ok(dir) => dir,
                };
                match id {
                    Some(id) => return this.join_folder(id, dir, cx),
                    None if this.draft.extra.contains(&dir) => {}
                    None => this.draft.extra.push(dir),
                }
                this.folders_changed(None, cx);
            });
        })
        .detach();
    }

    /// Notes how a folder is, and then lets a session work in it.
    fn join_folder(&mut self, id: String, dir: PathBuf, cx: &mut Context<Self>) {
        let owner = id.clone();
        let work = cx.background_spawn(async move { extra(dir, &owner) });
        cx.spawn(async move |this, cx| {
            let (extra, problem) = work.await;
            let _ = this.update(cx, |this, cx| {
                let Some(session) = this.session(&id) else {
                    return;
                };
                if session.is_working() {
                    let text = "The agent began to work, so the folder was not added. Wait until it is done, then add it again.";
                    return this.message(Level::Warning, text, cx);
                }
                if session.meta.folders().contains(&extra.dir) {
                    return;
                }
                this.with(&id, cx, |s, store| {
                    s.meta.extra.push(extra);
                    // The agent learns its folders when it starts.
                    s.close();
                    s.save_meta(store);
                });
                if let Some(text) = problem {
                    this.message(Level::Warning, text, cx);
                }
                this.folders_changed(Some(&id), cx);
            });
        })
        .detach();
    }

    pub fn drop_folder(&mut self, id: Option<&str>, dir: &Path, cx: &mut Context<Self>) {
        match id {
            None => self.draft.extra.retain(|d| d != dir),
            Some(id) if self.session(id).is_some_and(|s| s.is_working()) => {
                let text = "Wait until the agent is done, then take the folder away.";
                return self.message(Level::Warning, text, cx);
            }
            Some(id) => drop(self.with(id, cx, |s, store| {
                s.meta.extra.retain(|e| e.dir != dir);
                s.close();
                s.save_meta(store);
            })),
        }
        self.folders_changed(id, cx);
    }

    fn folders_changed(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        if let Some(id) = id {
            self.count(id, cx);
            cx.emit(ModelEvent::Folders(id.into()));
        }
        cx.notify();
    }

    /// Returns whether the message was taken. If not, the person was told why.
    pub fn submit(&mut self, id: &str, prompt: Prompt, when: When, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.index(id) else {
            return false;
        };
        if self.copying.contains(id) {
            let text = "The conversation is still being copied. Send the message again in a moment.";
            self.message(Level::Info, text, cx);
            return false;
        }
        let agent_id = self.sessions[index].meta.agent.clone();
        let Some(agent) = self.runnable(&agent_id) else {
            self.message(
                Level::Error,
                format!(
                    "The agent “{}” is no longer set up. Add it in Settings.",
                    self.agent_name(&agent_id)
                ),
                cx,
            );
            return false;
        };
        let meta = &self.sessions[index].meta;
        let (dir, trusted) = (meta.cwd.clone(), self.store.is_trusted(&meta.cwd));
        let extra: Vec<_> = meta.extra.iter().map(|e| e.dir.clone()).collect();
        let text = prompt.text.clone();
        let read = move || Known::read(&dir, &extra, trusted, agent.backend, &text);
        let wanted = prompt.context.is_empty() && prompt.text.contains(['@', '/']);
        if !wanted {
            return self.submit_known(id, prompt, when, Known::default(), agent, cx);
        }
        if host::of(&self.sessions[index].meta.cwd).is_none() {
            return self.submit_known(id, prompt, when, read(), agent, cx);
        }
        // Another computer may take its time.
        let (id, known) = (id.to_owned(), cx.background_spawn(async move { read() }));
        cx.spawn(async move |this, cx| {
            let known = known.await;
            let _ = this.update(cx, |this, cx| {
                this.submit_known(&id, prompt, when, known, agent, cx)
            });
        })
        .detach();
        true
    }

    fn submit_known(
        &mut self,
        id: &str,
        prompt: Prompt,
        when: When,
        known: Known,
        agent: Agent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self.index(id) else {
            return false;
        };
        // The bare command would mean nothing to the agent.
        if let Some(Err(error)) = known.skill {
            let text = format!("{error} The message was not sent, it is in the field again.");
            self.message(Level::Error, text, cx);
            self.unsent.insert(id.into(), prompt);
            cx.notify();
            return true;
        }
        let dir = self.sessions[index].meta.cwd.clone();
        let typed = prompt.context.is_empty();
        let terminal = self.terminal_text(id, &dir, cx);
        let mut prompt = self.expand(id, &dir, known, terminal, prompt);
        if let When::Place(n) = when
            && let Some(old) = self.sessions[index].meta.queue.get(n)
            && typed
            && old.goal.is_none()
            && !refers(&old.text)
        {
            // It came with more than its text, such as the output of a failed check.
            prompt.context.insert_str(0, &old.context);
        }
        self.add_news(id, &mut prompt);
        if let Some(goal) = prompt.text.strip_prefix("/goal ") {
            let goal = Session::goal(goal.trim());
            prompt = Prompt {
                images: prompt.images,
                context: prompt.context + &goal.context,
                ..goal
            };
        }
        self.hub.new_turn(id);
        self.tui.set_light(!gpui_kit::component::ActiveTheme::theme(&**cx).is_dark());
        let events = self.sessions[index].submit(
            prompt,
            when,
            &agent,
            &self.store,
            &self.rules,
            &self.runtime,
        );
        if let Some(events) = events {
            self.pump(id, events, cx);
        }
        cx.emit(ModelEvent::Transcript(id.into()));
        cx.notify();
        true
    }

    /// Sends what was taken out of the queue, and puts it back if that is not possible.
    fn submit_queued(&mut self, id: &str, prompt: Prompt, cx: &mut Context<Self>) {
        if !self.submit(id, prompt.clone(), When::Next, cx) {
            self.with(id, cx, |s, store| s.put_back(prompt, store));
        }
    }

    fn pump(&mut self, id: &str, mut events: UnboundedReceiver<Event>, cx: &mut Context<Self>) {
        let key = id.to_owned();
        let task = cx.spawn(async move |this, cx| {
            while let Some(first) = events.recv().await {
                let mut batch = vec![first];
                while let Ok(event) = events.try_recv() {
                    batch.push(event);
                }
                if this
                    .update(cx, |this, cx| this.apply(&key, batch, cx))
                    .is_err()
                {
                    return;
                }
                cx.background_executor().timer(COALESCE).await;
            }
        });
        // Replacing the task drops what an earlier process of this session still had to say.
        self.pumps.insert(id.into(), task);
    }

    fn apply(&mut self, id: &str, events: Vec<Event>, cx: &mut Context<Self>) {
        let Some(index) = self.index(id) else { return };
        let visible = self.is_visible(id);
        let session = &mut self.sessions[index];
        let mut notable = false;
        let mut quiet = true;
        // Whoever stops an agent need not be told that it stopped.
        let by_hand = session.is_stopping();
        for event in events {
            quiet &= matches!(
                event,
                Event::Delta { .. } | Event::Item(_) | Event::Usage(_) | Event::Status { .. }
            );
            if let Event::Models { models, .. } = &event
                && !models.is_empty()
            {
                let key = (session.meta.agent.clone(), host::of(&session.meta.cwd));
                self.models.insert(key, Fetch::Done(models.clone()));
            }
            notable |= session.apply(event, &self.store, &self.rules);
        }
        let next = session.next_prompt(&self.store);
        let ended = notable && !session.is_running();
        if ended && next.is_none() && session.meta.archived && !session.is_working() {
            session.close();
        }
        if ended && by_hand && next.is_none() {
            cx.emit(ModelEvent::Halted(id.into()));
        } else if notable && next.is_none() {
            if !visible {
                session.meta.unread = true;
                session.save_meta(&self.store);
            }
            cx.emit(ModelEvent::Attention(id.into()));
        }
        cx.emit(ModelEvent::Transcript(id.into()));
        if !quiet {
            cx.notify();
        }
        if ended {
            if let Some(prompt) = self.sessions[index].refused() {
                cx.emit(ModelEvent::Refused(id.into(), prompt));
            }
            self.note_turn(id, cx);
            self.count(id, cx);
        }
        match next {
            Some(prompt) => self.submit_queued(id, prompt, cx),
            None if ended => self.check_later(id, cx),
            None => {}
        }
    }

    pub fn answer(
        &mut self,
        id: &str,
        request: &str,
        answer: Answer,
        remember: Remember,
        cx: &mut Context<Self>,
    ) {
        let rules = self.rules.clone();
        // Rules answer too, but only a person moves the mouse for it.
        self.computer.resume(id);
        let late = self.with(id, cx, |session, store| {
            session.answer(request, answer, remember, store, &rules)
        });
        if let Some(Some(prompt)) = late {
            self.submit(id, prompt, When::Next, cx);
        }
    }

    pub fn send_now(&mut self, id: &str, index: usize, cx: &mut Context<Self>) {
        if let Some(Some(prompt)) = self.with(id, cx, |s, store| s.send_now(index, store)) {
            self.submit_queued(id, prompt, cx);
        }
    }

    /// Hands out a queued message for the message box, or ends that without a change.
    pub fn edit_queued(
        &mut self,
        id: &str,
        index: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Option<Prompt> {
        let prompt = self.with(id, cx, |s, _| s.edit_queued(index))?;
        // The queue may have been held up by it.
        let next = self.with(id, cx, |s, store| {
            (index.is_none() && !s.meta.queue.is_empty() && !s.meta.queue_paused)
                .then(|| s.next_prompt(store))
        });
        if let Some(Some(Some(next))) = next {
            self.submit_queued(id, next, cx);
        }
        prompt
    }

    pub fn resume_queue(&mut self, id: &str, cx: &mut Context<Self>) {
        let next = self.with(id, cx, |s, store| {
            s.meta.queue_paused = false;
            s.save_meta(store);
            s.next_prompt(store)
        });
        if let Some(Some(prompt)) = next {
            self.submit_queued(id, prompt, cx);
        }
    }

    /// Allows a session that its limit stopped to cost more, and goes on with it.
    pub fn raise_limit(&mut self, id: &str, limit: Option<f64>, cx: &mut Context<Self>) {
        if !self.session(id).is_some_and(|s| s.meta.limit_hit) {
            self.with(id, cx, |s, store| s.set_limit(limit, store));
            return;
        }
        let cut = self.with(id, cx, |s, store| {
            s.set_limit(limit, store);
            let cut = s.meta.last_end == Some(debil_core::event::TurnEnd::Interrupted);
            cut && s.meta.queue.is_empty() && !s.is_running() && !s.is_over()
        });
        match cut {
            Some(true) => {
                let text = "Continue where you left off.";
                self.submit(id, text.into(), When::Next, cx);
            }
            Some(false) => self.resume_queue(id, cx),
            None => {}
        }
    }

    /// Leaves plan mode and asks for the plan to be carried out.
    pub fn implement(&mut self, id: &str, cx: &mut Context<Self>) {
        // The file may have been edited, so the agent gets it as it is now.
        let plan = self.with(id, cx, |s, store| {
            s.set_mode(Mode::Code, store);
            s.plan_text()
        });
        let text = match plan.flatten() {
            Some(plan) => format!("Implement this plan:\n\n{plan}"),
            None => "Implement the plan.".into(),
        };
        self.submit(id, text.into(), When::Next, cx);
    }

    /// Hooks and servers of the folder stay off from now on, also in sessions that go on.
    pub fn distrust(&mut self, dir: &Path, cx: &mut Context<Self>) {
        if let Err(error) = self.store.set_trusted(dir, false) {
            return self.message(Level::Error, format!("{error:#}"), cx);
        }
        let near = self.sessions.iter().filter(|s| s.meta.project() == dir);
        let (busy, idle): (Vec<_>, Vec<_>) = near.partition(|s| s.is_working());
        let busy = busy.len();
        // Their agents start again with the next message.
        for id in idle.iter().map(|s| s.meta.id.clone()).collect::<Vec<_>>() {
            self.with(&id, cx, |s, _| s.close());
        }
        if busy > 0 {
            let text =
                "An agent at work there keeps its hooks and servers. Stop it if it should not.";
            self.message(Level::Warning, text, cx);
        }
        cx.notify();
    }

    pub fn mark_read(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.session(id).is_some_and(|s| s.meta.unread) {
            self.with(id, cx, |s, store| {
                s.meta.unread = false;
                s.save_meta(store);
            });
        }
    }

    pub fn duplicate(&mut self, id: &str, cx: &mut Context<Self>) -> Option<String> {
        let copy = self.with(id, cx, |s, store| s.duplicate(store))?;
        match copy {
            Ok(session) => {
                let new = session.meta.id.clone();
                // The model's side of the conversation is where the agent runs.
                if let Some(host) = host::of(&session.meta.cwd) {
                    let names = (id.to_owned(), new.clone());
                    let work = cx.background_spawn(async move { host.call::<()>("session.copy", names) });
                    let id = new.clone();
                    self.copying.insert(id.clone());
                    cx.spawn(async move |this, cx| {
                        let copied = work.await;
                        let _ = this.update(cx, |this, cx| {
                            this.copying.remove(&id);
                            if let Err(error) = copied {
                                let text = format!("The agent of the copy does not know the conversation so far: {error:#}");
                                this.message(Level::Error, text, cx);
                            }
                        });
                    })
                    .detach();
                }
                let names = (id.to_owned(), new.clone());
                let folders = session.meta.folders();
                cx.background_spawn(async move {
                    for dir in folders.iter().filter(|dir| git::root(dir).is_some()) {
                        if let Err(error) = git::share(dir, &names.0, &names.1) {
                            log::warn!("snapshots are not kept for the copy: {error:#}");
                        }
                    }
                })
                .detach();
                let id = new;
                self.sessions.insert(0, session);
                cx.notify();
                Some(id)
            }
            Err(error) => {
                self.message(
                    Level::Error,
                    format!("The session could not be copied: {error:#}"),
                    cx,
                );
                None
            }
        }
    }

    /// The side chats of a session, which go with it.
    fn side_chats(&self, id: &str) -> Vec<String> {
        let own = |s: &&Session| s.meta.side && s.meta.parent.as_deref() == Some(id);
        let own = self.sessions.iter().filter(own);
        own.map(|s| s.meta.id.clone()).collect()
    }

    /// Deletes pasted pictures of a session that no other one shows.
    fn drop_pictures(&self, session: &Session, cx: &mut Context<Self>) {
        let dir = self.store.root.join("attachments");
        let sent = session.items.iter().filter_map(|item| match &item.body {
            Body::User(prompt) => Some(prompt),
            _ => None,
        });
        let all = sent
            .chain(&session.meta.queue)
            .flat_map(|prompt| &prompt.images);
        let mut pictures: Vec<PathBuf> =
            all.filter(|path| path.starts_with(&dir)).cloned().collect();
        if pictures.is_empty() {
            return;
        }
        let others = self
            .sessions
            .iter()
            .map(|s| self.store.session_dir(&s.meta.id));
        let others: Vec<PathBuf> = others.collect();
        cx.background_spawn(async move {
            for dir in others {
                for file in ["events.jsonl", "meta.json"] {
                    let text = std::fs::read_to_string(dir.join(file)).unwrap_or_default();
                    pictures.retain(|path| {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        !text.contains(&*name)
                    });
                }
            }
            for path in pictures {
                let _ = std::fs::remove_file(path);
            }
        })
        .detach();
    }

    pub fn delete(&mut self, id: &str, cx: &mut Context<Self>) {
        for side in self.side_chats(id) {
            self.delete(&side, cx);
        }
        let Some(index) = self.index(id) else { return };
        let mut session = self.sessions.remove(index);
        session.close();
        session.load(&self.store);
        self.drop_pictures(&session, cx);
        let far = host::of(&session.meta.cwd);
        let (folders, owner) = (session.meta.folders(), id.to_owned());
        cx.background_spawn(async move {
            for dir in folders.iter().filter(|dir| git::root(dir).is_some()) {
                let _ = git::forget(dir, &owner);
            }
        })
        .detach();
        let pump = self.pumps.remove(id);
        self.reviews.remove(id);
        self.close_pages(id);
        let (dir, own) = (self.store.session_dir(id), id.to_owned());
        let work = async move {
            let there = far.filter(Host::is_connected);
            let there = there.map(|host| host.call::<Vec<String>>("session.delete", (&own,)));
            let mut saved = delete_session(&dir)?;
            saved.extend(there.transpose()?.unwrap_or_default());
            anyhow::Ok(saved)
        };
        cx.spawn(async move |this, cx| {
            if let Some(pump) = pump {
                // It ends with the agent, which may still write.
                let mut left = 100;
                while !pump.is_ready() && left > 0 {
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    left -= 1;
                }
            }
            let work = cx.background_spawn(work);
            let (level, text) = match work.await {
                Ok(saved) if saved.is_empty() => return,
                Ok(saved) => (
                    Level::Warning,
                    format!("Subagents had unfinished work. It is in {}.", saved.join(", ")),
                ),
                Err(error) => (
                    Level::Error,
                    format!("The session's files could not be deleted: {error:#}"),
                ),
            };
            let _ = this.update(cx, |this, cx| this.message(level, text, cx));
        })
        .detach();
        cx.notify();
    }

    pub fn load_review(&mut self, id: &str) {
        let load = || Reviews::load(&self.store.session_dir(id));
        self.reviews.entry(id.to_owned()).or_insert_with(load);
    }

    pub fn change_review(
        &mut self,
        id: &str,
        about: &str,
        change: impl FnOnce(&mut Saved),
        cx: &mut Context<Self>,
    ) {
        if self.session(id).is_none() {
            return;
        }
        self.load_review(id);
        let Some(all) = self.reviews.get_mut(id) else { return };
        all.change(about, change);
        if let Err(error) = all.save(&self.store.session_dir(id)) {
            let text = format!("Your comments could not be saved: {error:#}");
            self.message(Level::Error, text, cx);
        }
        cx.notify();
    }

    /// Closes the browser pages of a session and its terminal app, and lets go of its emulator.
    fn close_pages(&self, id: &str) {
        self.tui.close(id);
        self.android.leave(id);
        let (hub, id) = (self.hub.clone(), id.to_owned());
        let work = move || async move { hub.close_session(&id).await };
        drop(self.runtime.run(work));
    }

    pub fn set_done(&mut self, id: &str, done: bool, cx: &mut Context<Self>) {
        for id in self.side_chats(id).into_iter().chain([id.to_owned()]) {
            self.with(&id, cx, |s, store| {
                s.meta.archived = done;
                // One that still works is ended when it is through.
                if done && !s.is_working() {
                    s.close();
                }
                s.save_meta(store);
            });
            if done {
                self.close_pages(&id);
            }
        }
    }

    /// Every session that works in a worktree, and whether one of them is at work.
    pub fn users_of(&self, tree: &WorktreeInfo) -> (Vec<String>, bool) {
        let uses = |s: &&Session| {
            let own = s
                .meta
                .worktree
                .as_ref()
                .is_some_and(|t| t.path == tree.path);
            own || s
                .meta
                .folders()
                .iter()
                .any(|dir| dir.starts_with(&tree.path))
        };
        let all: Vec<&Session> = self.sessions.iter().filter(uses).collect();
        let busy = all.iter().any(|s| s.is_working());
        (all.iter().map(|s| s.meta.id.clone()).collect(), busy)
    }

    /// Git refuses if anything in the worktree is not committed, and the branch stays.
    pub fn remove_worktree(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(tree) = self.session(id).and_then(|s| s.meta.worktree.clone()) else {
            return;
        };
        self.take_worktree(tree, None, false, cx);
    }

    /// Removes a worktree, and lets its sessions go on in the original folder. With
    /// `shelve`, what is not committed is committed first with this message.
    pub fn take_worktree(
        &mut self,
        tree: WorktreeInfo,
        shelve: Option<&'static str>,
        // The editor is in it and goes to where it came from.
        visit: bool,
        cx: &mut Context<Self>,
    ) {
        let (all, busy) = self.users_of(&tree);
        if busy {
            let text = "An agent is at work in this worktree. Stop it first.";
            return self.message(Level::Warning, text, cx);
        }
        for id in &all {
            self.with(id, cx, |s, _| s.close());
        }
        let work = cx.background_spawn({
            let all = all.clone();
            async move {
                if let Some(text) = shelve {
                    git::shelve(&tree.path, text)?;
                }
                let removed = git::remove_worktree(&tree.origin, &tree.path)?;
                let bases: Vec<_> = all.iter().map(|id| begin(&tree.origin, id)).collect();
                anyhow::Ok((bases, removed, tree))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok((bases, removed, tree)) => {
                    if visit {
                        cx.emit(ModelEvent::Visit(tree.origin.clone()));
                    }
                    for (id, base) in all.iter().zip(bases) {
                        if let Err(error) = &base {
                            this.message(Level::Warning, no_base(&tree.origin, error), cx);
                        }
                        this.with(id, cx, |s, store| {
                            s.meta.extra.retain(|e| !e.dir.starts_with(&tree.path));
                            if s.meta.cwd.starts_with(&tree.path) {
                                s.meta.leave_worktree(base.unwrap_or_default());
                                s.meta.cwd = tree.origin.clone();
                            }
                            s.save_meta(store);
                        });
                        this.count(id, cx);
                        cx.emit(ModelEvent::Folders(id.clone()));
                    }
                    let mut text = "Worktree removed.".to_owned();
                    if !removed.branch.is_empty() {
                        text += &format!(" Its commits are on {}.", removed.branch);
                    }
                    if let Some(place) = removed.copies {
                        let place = host::shown(&place);
                        text += &format!(
                            " Files that git ignores were copied to {place}, for 30 days."
                        );
                    }
                    this.message(Level::Info, text, cx);
                }
                Err(error) => {
                    let text = format!("The worktree was kept: {error:#}");
                    this.message(Level::Error, text, cx)
                }
            });
        })
        .detach();
    }

    /// Changes something about the pull request of a session on the server, then looks again.
    pub fn change_pull(
        &mut self,
        id: &str,
        work: impl FnOnce(&Path, &Pull) -> anyhow::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.try_pull(id, work, cx).detach();
    }

    /// The same, and tells whether it was done. The person has read why not.
    pub fn try_pull(
        &mut self,
        id: &str,
        work: impl FnOnce(&Path, &Pull) -> anyhow::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let dir = self.session(id).map(|s| s.meta.cwd.clone());
        let (Some(dir), Some(Fetch::Done(Some(pull)))) = (dir, self.pulls.get(id).cloned()) else {
            return Task::ready(false);
        };
        let id = id.to_owned();
        *self.pulls_busy.entry(id.clone()).or_default() += 1;
        cx.notify();
        let work = cx.background_spawn(async move { work(&dir, &pull) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let fine = result.is_ok();
            let _ = this.update(cx, |this, cx| {
                if let Some(count) = this.pulls_busy.get_mut(&id) {
                    *count -= 1;
                    if *count == 0 {
                        this.pulls_busy.remove(&id);
                    }
                }
                // A part may have been done, or there is something new.
                this.load_pull(&id, cx);
                if let Err(error) = result {
                    this.message(Level::Error, format!("{error:#}"), cx);
                }
                cx.notify();
            });
            fine
        })
    }

    /// Reads the tokens for GitLab, Gitea and Forgejo.
    fn load_forges(&mut self, cx: &mut Context<Self>) {
        for (host, login) in self.settings.forges.clone() {
            // The kind and the address help even without the token.
            pull::use_login(&host, Some(login.clone()));
            let read = cx.read_credentials(&forge_url(&host));
            cx.spawn(async move |this, cx| {
                let token = match read.await {
                    Ok(found) => found.and_then(|(_, secret)| String::from_utf8(secret).ok()),
                    Err(error) => {
                        let text = format!(
                            "The token for {host} could not be read from the keyring: {error:#}"
                        );
                        let _ = this.update(cx, |this, cx| this.message(Level::Warning, text, cx));
                        None
                    }
                };
                // The person may have signed out or in meanwhile.
                let _ = this.update(cx, |this, _| {
                    if this.settings.forges.get(&host) == Some(&login) {
                        pull::use_login(&host, Some(pull::Login { token, ..login }));
                    }
                });
            })
            .detach();
        }
    }

    /// Keeps a token for a service with pull requests, once that has accepted it.
    pub fn sign_in_forge(
        &mut self,
        host: String,
        login: pull::Login,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let asked = login.clone();
        let check = cx.background_spawn(async move { pull::check_login(&asked) });
        cx.spawn(async move |this, cx| {
            check.await.map_err(|error| format!("{error:#}"))?;
            pull::use_login(&host, Some(login.clone()));
            let token = login.token.clone().unwrap_or_default();
            let write = this.update(cx, |this, cx| {
                this.settings.forges.insert(host.clone(), login);
                this.save_settings(cx);
                cx.write_credentials(&forge_url(&host), "token", token.as_bytes())
            });
            if let Ok(write) = write
                && let Err(error) = write.await
            {
                log::warn!("keyring: {error:#}");
                let text = "No system keyring is available. You are signed in until you quit.";
                let _ = this.update(cx, |this, cx| this.message(Level::Warning, text, cx));
            }
            Ok(())
        })
    }

    pub fn sign_out_forge(&mut self, host: &str, cx: &mut Context<Self>) {
        self.settings.forges.remove(host);
        self.save_settings(cx);
        pull::use_login(host, None);
        cx.delete_credentials(&forge_url(host)).detach();
        // What was read with it is not to be seen any more.
        let read: Vec<String> = self.pulls.drain().map(|(id, _)| id).collect();
        for id in read {
            self.load_pull(&id, cx);
        }
        cx.notify();
    }

    /// Looks for the pull request of the branch a session works on.
    pub fn load_pull(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(dir) = self.session(id).map(|s| s.meta.cwd.clone()) else {
            return;
        };
        if !self.pulls_loading.insert(id.to_owned()) {
            return;
        }
        let id = id.to_owned();
        let work = cx.background_spawn(async move {
            let found = pull::find(&dir);
            // To offer a sign-in where that is what is missing.
            let site = found.is_err().then(|| pull::site(&dir).ok()).flatten();
            (found, site)
        });
        cx.spawn(async move |this, cx| {
            let (result, site) = work.await;
            let _ = this.update(cx, |this, cx| {
                match site {
                    Some(site) => this.pull_sites.insert(id.clone(), site),
                    None => this.pull_sites.remove(&id),
                };
                this.pulls_loading.remove(&id);
                this.pulls_failed.remove(&id);
                let old = this.pulls.get(&id);
                let found = match result {
                    Ok(pull) => {
                        let badge = pull.as_ref().map(Pull::badge);
                        this.with(&id, cx, |s, store| {
                            if s.meta.pull != badge {
                                s.meta.pull = badge;
                                s.save_meta(store);
                            }
                        });
                        Fetch::Done(pull)
                    }
                    // A lost connection does not make what is known wrong.
                    Err(error) if matches!(old, Some(Fetch::Done(Some(_)))) => {
                        let text = format!("This may be old: {error:#}");
                        this.pulls_failed.insert(id, text);
                        return cx.notify();
                    }
                    Err(error) => Fetch::Failed(format!("{error:#}")),
                };
                this.pulls.insert(id, found);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ---- Changes ----

    /// Notes how the agent left the files, so that what others do from now on is theirs.
    fn note_turn(&self, id: &str, cx: &mut Context<Self>) {
        let Some(session) = self.session(id) else {
            return;
        };
        let (id, folders) = (id.to_owned(), session.meta.folders());
        let turn = session.meta.turns.list.len();
        let owner = id.clone();
        let work = cx.background_spawn(async move {
            let note = |dir: PathBuf| Some((git::snapshot(&dir, &owner).ok()?, dir));
            folders.into_iter().filter_map(note).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let trees = work.await;
            let _ = this.update(cx, |this, cx| {
                // The next turn may have begun, and then its first changes are in there.
                let same = |s: &&Session| !s.is_running() && s.meta.turns.list.len() == turn;
                if this.session(&id).filter(same).is_none() {
                    return;
                }
                this.with(&id, cx, |s, store| {
                    for (tree, dir) in trees {
                        s.meta.end_turn(&dir, tree);
                    }
                    s.save_meta(store);
                });
                // A turn that began by itself was not a part of the work until now.
                this.count(&id, cx);
            });
        })
        .detach();
    }

    /// Another session with an agent at work in one of these folders, or in one around or
    /// inside it.
    /// The title of a session, other than this one, whose agent works in one of the folders now.
    pub fn at_work(&self, folders: &[PathBuf], id: &str) -> Option<String> {
        let shares = |dir: &PathBuf| {
            let near = |f: &PathBuf| f.starts_with(dir) || dir.starts_with(f);
            folders.iter().any(near)
        };
        self.sessions
            .iter()
            .filter(|s| s.meta.id != id && s.is_working())
            .find(|s| s.meta.folders().iter().any(shares))
            .map(Session::title)
    }

    /// Why nobody should change files in the folders of a session now.
    pub fn busy(&self, id: &str, folders: &[PathBuf]) -> Option<String> {
        if self.session(id).is_some_and(|s| s.is_working()) {
            return Some("The agent is at work. Wait until it is done, or stop it.".into());
        }
        let other = self.at_work(folders, id)?;
        Some(format!(
            "The agent of “{other}” is at work in the same folder. Wait until it is done, or stop it."
        ))
    }

    /// Counts for the sessions at the top of the list, one after the other, so that the list says
    /// what is new before any of them was opened. Those on a server wait until it is needed.
    fn count_recent(&self, cx: &mut Context<Self>) {
        let here = |s: &&Session| !s.meta.archived && host::split(&s.meta.cwd).is_none();
        let recent = self.sessions.iter().filter(here).take(12);
        let ids: Vec<_> = recent.map(|s| s.meta.id.clone()).collect();
        cx.spawn(async move |this, cx| {
            for id in ids {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let counted = this.update(cx, |this, cx| {
                    if !this.tallies.contains_key(&id) {
                        this.count(&id, cx);
                    }
                });
                if counted.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Counts what changed since a person last looked.
    pub fn count(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(session) = self.session(id) else {
            return;
        };
        let folders = unseen(&session.meta);
        let id = id.to_owned();
        let work = cx.background_spawn(async move {
            let branch = folders.first().and_then(|(_, _, dir)| git::branch(dir));
            let (mut files, mut failed) = (Vec::new(), false);
            for (base, own, dir) in folders.iter().filter(|(.., dir)| git::root(dir).is_some()) {
                let Ok(text) = git::changes(dir, base.as_deref()) else {
                    failed = true;
                    continue;
                };
                let text = git::only_own(dir, text, own.as_deref());
                files.extend(diff::split_files(&text).into_iter().map(|(path, text)| {
                    let (added, removed) = diff::stats(&text);
                    (dir.clone(), path, added, removed)
                }));
            }
            (branch, files, failed)
        });
        cx.spawn(async move |this, cx| {
            let (branch, files, failed) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.tallies.insert(
                    id.clone(),
                    Tally {
                        files: files.len(),
                        added: files.iter().map(|f| f.2).sum(),
                        removed: files.iter().map(|f| f.3).sum(),
                        failed,
                    },
                );
                this.touched.insert(id.clone(), files);
                match branch {
                    Some(branch) => this.branches.insert(id.clone(), branch),
                    None => this.branches.remove(&id),
                };
                cx.emit(ModelEvent::Files(id));
                cx.notify();
            });
        })
        .detach();
    }

    /// Everything as it is now counts as looked at, in all folders.
    pub fn accept(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(session) = self.session(id).filter(|s| !s.is_running()) else {
            return;
        };
        let (id, owner) = (id.to_owned(), id.to_owned());
        let folders = session.meta.folders();
        let turn = session.meta.turns.list.len();
        let work = cx.background_spawn(async move {
            // A folder without git has nothing to look at.
            let all = folders.into_iter().filter(|dir| git::root(dir).is_some());
            all.map(|dir| (git::snapshot(&dir, &owner), dir))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = work.await;
            let _ = this.update(cx, |this, cx| {
                let same = |s: &Session| !s.is_running() && s.meta.turns.list.len() == turn;
                if !this.session(&id).is_some_and(same) {
                    return;
                }
                for (result, dir) in results {
                    match result {
                        Ok(tree) => drop(this.with(&id, cx, |s, store| {
                            s.meta.seen_all(&dir, tree);
                            s.save_meta(store);
                        })),
                        Err(error) => this.message(Level::Error, format!("{error:#}"), cx),
                    }
                }
                this.count(&id, cx);
            });
        })
        .detach();
    }

    /// A folder counts as looked at as it is in a tree.
    pub fn accept_shown(&mut self, id: &str, dir: &Path, tree: String, cx: &mut Context<Self>) {
        self.with(id, cx, |s, store| {
            s.meta.seen_all(dir, tree.clone());
            s.save_meta(store);
        });
        let (id, dir) = (id.to_owned(), dir.to_owned());
        let owner = id.clone();
        let work = cx.background_spawn(async move { git::keep(&dir, &owner, &[&tree]) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.message(Level::Error, format!("{error:#}"), cx);
                }
                this.count(&id, cx);
            });
        })
        .detach();
    }

    /// One part of a change, or some files, count as looked at.
    pub fn accept_some(&mut self, id: &str, dir: &Path, what: Taken, cx: &mut Context<Self>) {
        let Some(session) = self.session(id) else {
            return;
        };
        let (dir, base) = (dir.to_owned(), session.meta.unseen_base(dir));
        let id = id.to_owned();
        let work = cx.background_spawn({
            let (dir, base, what) = (dir.clone(), base.clone(), what.clone());
            let owner = id.clone();
            async move {
                let tree = match &what {
                    Taken::Part(part) => git::take_part(&dir, base.as_deref(), part),
                    Taken::Files(from, paths) => {
                        git::take_files(&dir, base.as_deref(), from, paths)
                    }
                }?;
                git::keep(&dir, &owner, &[&tree])?;
                anyhow::Ok(tree)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let now = this.session(&id).and_then(|s| s.meta.unseen_base(&dir));
                match result {
                    // Something else was accepted meanwhile and must not be lost.
                    Ok(_) if now != base => return this.accept_some(&id, &dir, what, cx),
                    Ok(tree) => drop(this.with(&id, cx, |s, store| {
                        s.meta.set_seen(&dir, tree);
                        s.save_meta(store);
                    })),
                    Err(error) => this.message(Level::Error, format!("{error:#}"), cx),
                }
                this.count(&id, cx);
            });
        })
        .detach();
    }

    /// Remembers how the files are now, under a name.
    pub fn checkpoint(&mut self, id: &str, name: String, cx: &mut Context<Self>) {
        let Some(session) = self.session(id) else {
            return;
        };
        let (id, folders) = (id.to_owned(), session.meta.folders());
        let owner = id.clone();
        let work = cx.background_spawn(async move {
            let mut trees = Vec::new();
            for dir in folders {
                if let Some(tree) = begin(&dir, &owner)? {
                    trees.push((dir, tree));
                }
            }
            anyhow::ensure!(
                !trees.is_empty(),
                "this needs a folder that is in a git repository"
            );
            anyhow::Ok(trees)
        });
        cx.spawn(async move |this, cx| {
            let trees = work.await;
            let _ = this.update(cx, |this, cx| match trees {
                Ok(trees) => {
                    let text = format!("Checkpoint “{name}” saved. Find it in the session's menu.");
                    let checkpoint = Checkpoint {
                        name,
                        time: now(),
                        trees,
                    };
                    this.with(&id, cx, |s, store| {
                        s.meta.checkpoints.push(checkpoint);
                        s.save_meta(store);
                    });
                    this.message(Level::Info, text, cx);
                }
                Err(error) => {
                    let text = format!("The checkpoint was not saved: {error:#}");
                    this.message(Level::Error, text, cx);
                }
            });
        })
        .detach();
    }

    /// Stops the agent, and puts files back once it wrote its last one.
    pub fn revert(&mut self, id: &str, folders: Vec<(PathBuf, String)>, cx: &mut Context<Self>) {
        self.with(id, cx, |s, store| s.stop(store));
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            for _ in 0..200 {
                let busy = this.read_with(cx, |this, _| {
                    this.session(&id).is_some_and(|s| s.is_running())
                });
                if !busy.unwrap_or(false) {
                    break;
                }
                let moment = std::time::Duration::from_millis(100);
                cx.background_executor().timer(moment).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.put_back(&id, Back::Folders(folders), cx)
            });
        })
        .detach();
    }

    /// Puts files back, unless an agent is at work there. What they were is kept, and the
    /// message offers to take it back.
    pub fn put_back(&mut self, id: &str, what: Back, cx: &mut Context<Self>) {
        if let Some(text) = self.busy(id, &what.folders()) {
            let text = format!("Nothing was put back. {text}");
            return self.message(Level::Warning, text, cx);
        }
        let id = id.to_owned();
        let undoing = matches!(what, Back::Undo(_));
        let part = matches!(what, Back::Part(..));
        let work = cx.background_spawn(async move { what.run() });
        cx.spawn(async move |this, cx| {
            let results = work.await;
            let _ = this.update(cx, |this, cx| {
                let (mut count, mut lines, mut undo) = (0, Vec::new(), Vec::new());
                let mut level = Level::Info;
                for (dir, result) in results {
                    match result {
                        Ok(put) => {
                            count += put.count;
                            if !put.problems.is_empty() {
                                if level != Level::Error {
                                    level = Level::Warning;
                                }
                                // A folder that is in the way can have thousands of files.
                                let more = put.problems.len().saturating_sub(5);
                                lines.extend(put.problems.into_iter().take(5));
                                lines.extend(
                                    (more > 0)
                                        .then(|| format!("{more} more were left as they are.")),
                                );
                            }
                            if put.count > 0 {
                                undo.push((dir, put.undo));
                            }
                        }
                        Err(error) => {
                            level = Level::Error;
                            lines.push(format!("{error:#}"));
                        }
                    }
                }
                let what = match (undoing, count) {
                    (true, _) => "Undone.".to_owned(),
                    (_, 0) => "Nothing was put back.".into(),
                    _ if part => "The part was put back.".into(),
                    (_, 1) => "1 file was put back.".into(),
                    (_, n) => format!("{n} files were put back."),
                };
                lines.insert(0, what);
                // What was undone needs no second way back, the message has one.
                if undoing && level != Level::Error {
                    this.undos.remove(&id);
                } else if !undoing && !undo.is_empty() {
                    this.undos.insert(id.clone(), undo.clone());
                }
                cx.emit(ModelEvent::PutBack(
                    id.clone(),
                    level,
                    lines.join("\n"),
                    undo,
                ));
                this.count(&id, cx);
            });
        })
        .detach();
    }

    /// How this model was used last.
    pub fn last_tuning(&self, agent: &str, model: Option<&str>, team: &Team) -> Tuning {
        let known = self.settings.tunings.get(&tuned(agent, model, team));
        known.cloned().unwrap_or_default()
    }

    /// Changes how a session works, or the next one if there is no `id`.
    pub fn set_tuning(&mut self, id: Option<&str>, tuning: Tuning, cx: &mut Context<Self>) {
        let key = match id.map(|id| self.session(id)) {
            Some(Some(s)) => tuned(&s.meta.agent, s.meta.model.as_deref(), &s.meta.team),
            Some(None) => return,
            None => {
                let draft = &self.draft;
                tuned(&draft.agent, draft.model.as_deref(), &draft.team)
            }
        };
        self.settings.tunings.insert(key, tuning.clone());
        self.settings.tunings.retain(|_, t| *t != Tuning::default());
        self.save_settings(cx);
        match id {
            Some(id) => drop(self.with(id, cx, |s, store| s.set_tuning(tuning, store))),
            None => self.draft.tuning = tuning,
        }
        cx.notify();
    }

    pub fn set_models(
        &mut self,
        id: &str,
        model: Option<String>,
        team: Team,
        cx: &mut Context<Self>,
    ) {
        let agent = self.session(id).map(|s| s.meta.agent.clone());
        let tuning = self.last_tuning(&agent.unwrap_or_default(), model.as_deref(), &team);
        self.with(id, cx, |s, store| {
            s.set_tuning(tuning, store);
            if model.is_some() || team == Team::Single {
                s.set_model(model, store);
            }
            if team != Team::Single {
                s.set_team(team, store);
            }
        });
    }

    /// Reviews the changes in the session itself, with another model if one is given.
    pub fn quick_review(&mut self, id: &str, model: Option<String>, cx: &mut Context<Self>) {
        if self.reviewing.contains(id) {
            return;
        }
        let Some(session) = self.session(id).filter(|s| !s.is_running()) else {
            return;
        };
        let meta = &session.meta;
        let folders = unseen(meta);
        let agent = self.agent(&meta.agent);
        let can_ask =
            agent.is_some_and(|a| provider::supported_modes(a.backend).contains(&Mode::Ask));
        let model = model.or_else(|| agent?.review_model.clone());
        let model = model.filter(|m| !m.is_empty() && meta.model.as_ref() != Some(m));
        let id = id.to_owned();
        self.reviewing.insert(id.clone());
        // It may not run git itself while it can only read.
        let work = cx.background_spawn(async move {
            let mut all = String::new();
            for (base, own, dir) in folders {
                if git::root(&dir).is_none() {
                    continue;
                }
                let text = git::changes(&dir, base.as_deref()).map_err(|e| format!("{e:#}"))?;
                let text = git::only_own(&dir, text, own.as_deref());
                if !text.is_empty() {
                    all += &format!("In {}:\n{text}\n", host::shown(&dir));
                }
            }
            match all.is_empty() {
                true => Err("There are no changes to review.".to_owned()),
                false => Ok(all),
            }
        });
        cx.spawn(async move |this, cx| {
            let diff = work.await;
            let _ = this.update(cx, |this, cx| {
                this.reviewing.remove(&id);
                let diff = match diff {
                    Ok(diff) => diff,
                    Err(error) => {
                        let text = format!("The review was not started. {error}");
                        return this.message(Level::Warning, text, cx);
                    }
                };
                if this.session(&id).is_none_or(|s| s.is_running()) {
                    let text = "The review was not started, since the agent is at work.";
                    return this.message(Level::Warning, text, cx);
                }
                let prompt = Prompt {
                    text: "Quick review of the changes".into(),
                    context: format!("\n\n{}", assist::quick_review(&diff)),
                    ..Prompt::default()
                };
                this.with(&id, cx, |s, store| s.begin_review(model, can_ask, store));
                this.submit(&id, prompt, When::Next, cx);
            });
        })
        .detach();
    }

    // ---- Short jobs ----

    /// Asks an agent one question in a read-only session nobody sees.
    pub fn assist(
        &mut self,
        dir: &Path,
        agent: Option<&str>,
        prompt: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, String>> {
        let id = agent.unwrap_or(&self.draft.agent).to_owned();
        let own = self.draft.model.clone().filter(|_| id == self.draft.agent);
        self.assist_with(dir, id, own, None, prompt, cx)
    }

    /// For work that needs the agent's main model, not the one for small jobs.
    fn study(
        &mut self,
        dir: &Path,
        agent: String,
        prompt: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, String>> {
        let own = self.draft.model.clone();
        let own = own.filter(|_| agent == self.draft.agent);
        self.assist_with(dir, agent, own, Some(String::new()), prompt, cx)
    }

    /// The same with the model to fall back to if the agent has none for small jobs, and one
    /// that was chosen for this job.
    pub fn assist_with(
        &mut self,
        dir: &Path,
        id: String,
        model: Option<String>,
        chosen: Option<String>,
        prompt: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, String>> {
        let Some(agent) = self.runnable(&id) else {
            return Task::ready(Err("Choose an agent first.".into()));
        };
        let meta = SessionMeta {
            agent: id,
            cwd: dir.into(),
            model,
            ..SessionMeta::default()
        };
        let model = chosen.or_else(|| provider::fast_model(&agent));
        let spec = Session::new(meta).spec(&agent, &self.store, &self.rules, &self.runtime);
        let spec = assist::spec(spec, model);
        let folder = Folder(spec.context_file.parent().map(Path::to_owned));
        let handle = self.runtime.start(spec);
        // It ends when nobody waits for it any more, and the agent with it.
        let answer = self.runtime.ask(move || async move {
            let _folder = folder;
            let answer = assist::answer(handle, prompt).await;
            answer.map_err(|e| format!("{e:#}"))
        });
        cx.background_spawn(async move {
            let gone = |_| Err("It was stopped.".to_owned());
            answer.await.unwrap_or_else(gone)
        })
    }

    pub fn commit_message(
        &mut self,
        id: &str,
        place: PathBuf,
        diff: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, String>> {
        let Some(session) = self.session(id) else {
            return Task::ready(Err("The session is gone.".into()));
        };
        let (dir, agent) = (session.meta.cwd.clone(), session.meta.agent.clone());
        let model = session.meta.model.clone();
        cx.spawn(async move |this, cx| {
            let recent = cx.background_spawn({
                let place = place.clone();
                async move { git::recent_subjects(&place) }
            });
            let prompt = assist::commit_message(&diff, &recent.await);
            let answer = this.update(cx, |this, cx| {
                this.assist_with(&dir, agent, model, None, prompt, cx)
            });
            Ok(assist::unfence(&answer.map_err(|e| e.to_string())?.await?))
        })
    }

    pub fn load_codemaps(&mut self, dir: &Path) -> &[Codemap] {
        let file = self.store.project_dir(dir).join("codemaps.json");
        self.codemaps
            .entry(dir.into())
            .or_insert_with(|| read_json(&file).unwrap_or_default())
    }

    fn save_codemaps(&mut self, dir: &Path, cx: &mut Context<Self>) {
        let file = self.store.project_dir(dir).join("codemaps.json");
        let maps = self.codemaps.get(dir).cloned().unwrap_or_default();
        if let Err(error) = write_json(&file, &maps) {
            self.message(Level::Error, format!("{error:#}"), cx);
        }
        cx.notify();
    }

    /// A codemap of the project in `dir`. The code is read in `base`, which may be a worktree of it.
    pub fn make_codemap(
        &mut self,
        dir: PathBuf,
        base: &Path,
        topic: String,
        cx: &mut Context<Self>,
    ) {
        if self.mapping.contains_key(&dir) {
            return;
        }
        self.load_codemaps(&dir);
        self.unmapped.remove(&dir);
        let agent = self.settings.default_agent.clone();
        let answer = self.study(base, agent, assist::codemap(&topic), cx);
        let (key, about) = (dir.clone(), topic.clone());
        let task = cx.spawn(async move |this, cx| {
            let full = |map: &Codemap| map.groups.iter().any(|g| !g.nodes.is_empty());
            let result = answer
                .await
                .and_then(|text| assist::find_json(&text, full).map_err(|e| format!("{e:#}")));
            let _ = this.update(cx, |this, cx| {
                this.mapping.remove(&dir);
                match result {
                    Ok(mut map) => {
                        map.id = uuid();
                        map.created = now();
                        if map.title.is_empty() {
                            map.title = topic;
                        }
                        this.codemaps.entry(dir.clone()).or_default().insert(0, map);
                        this.save_codemaps(&dir, cx);
                    }
                    Err(error) => {
                        this.message(Level::Error, format!("No codemap was made: {error}"), cx);
                        this.unmapped.insert(dir.clone(), (topic, error));
                        cx.notify();
                    }
                }
            });
        });
        self.mapping.insert(key, (about, task));
        cx.notify();
    }

    pub fn stop_codemap(&mut self, dir: &Path, cx: &mut Context<Self>) {
        self.mapping.remove(dir);
        cx.notify();
    }

    /// Asks what a codemap could be about, going by what was worked on lately.
    pub fn suggest_topics(
        &mut self,
        dir: PathBuf,
        base: PathBuf,
        files: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.topics.get(&dir), Some(Fetch::Loading)) {
            return;
        }
        self.topics.insert(dir.clone(), Fetch::Loading);
        let place = base.clone();
        let work = cx.background_spawn(async move {
            let changed = git::touched(&place, &git::Seen::default()).0;
            let changed = changed.iter().map(|(path, _)| {
                let short = path.strip_prefix(&place).unwrap_or(path);
                short.display().to_string()
            });
            let files: Vec<String> = files.into_iter().chain(changed).collect();
            assist::topics(&files, &git::recent_subjects(&place))
        });
        cx.spawn(async move |this, cx| {
            let prompt = work.await;
            let answer = this.update(cx, |this, cx| {
                let agent = this.settings.default_agent.clone();
                this.assist(&base, Some(&agent), prompt, cx)
            });
            let Ok(answer) = answer else { return };
            let full = |topics: &assist::Topics| !topics.topics.is_empty();
            let found = answer
                .await
                .and_then(|text| assist::find_json(&text, full).map_err(|e| format!("{e:#}")));
            let state = match found {
                Ok(found) => Fetch::Done(found.topics.into_iter().take(4).collect()),
                Err(error) => Fetch::Failed(error),
            };
            let _ = this.update(cx, |this, cx| {
                this.topics.insert(dir, state);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn remove_codemap(&mut self, dir: &Path, id: &str, cx: &mut Context<Self>) {
        if let Some(maps) = self.codemaps.get_mut(dir) {
            maps.retain(|m| m.id != id);
        }
        self.save_codemaps(dir, cx);
    }

    pub fn looked_at(&mut self, path: &Path) {
        self.recent_files.retain(|known| known != path);
        self.recent_files.push(path.into());
        let more = self.recent_files.len().saturating_sub(40);
        self.recent_files.drain(..more);
    }

    pub fn load_wiki(&mut self, dir: &Path) {
        if !self.wikis.contains_key(dir) {
            let wiki = read_json(&self.store.project_dir(dir).join("wiki.json"));
            let state = wiki.map_or(Fetch::Idle, Fetch::Done);
            self.wikis.insert(dir.into(), state);
        }
    }

    pub fn make_wiki(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if self.writing.contains_key(&dir) {
            return;
        }
        let before = self.wikis.insert(dir.clone(), Fetch::Loading);
        let (key, old) = (dir.clone(), before.clone());
        let agent = self.settings.default_agent.clone();
        let answer = self.study(&dir, agent, assist::wiki(), cx);
        let file = self.store.project_dir(&dir).join("wiki.json");
        let place = dir.clone();
        let commit = cx.background_spawn(async move { git::head(&place).unwrap_or_default() });
        let task = cx.spawn(async move |this, cx| {
            let commit = commit.await;
            let full = |wiki: &Wiki| !wiki.pages.is_empty();
            let result = answer
                .await
                .and_then(|text| assist::find_json(&text, full).map_err(|e| format!("{e:#}")));
            let _ = this.update(cx, |this, cx| {
                let state = match result {
                    Ok(mut wiki) => {
                        wiki.created = now();
                        wiki.commit = commit;
                        if let Err(error) = write_json(&file, &wiki) {
                            this.message(Level::Error, format!("{error:#}"), cx);
                        }
                        Fetch::Done(wiki)
                    }
                    Err(error) => match old {
                        // What was written before is still worth reading.
                        Some(Fetch::Done(wiki)) => {
                            let text = format!("The wiki was not written again: {error}");
                            this.message(Level::Error, text, cx);
                            Fetch::Done(wiki)
                        }
                        _ => Fetch::Failed(error),
                    },
                };
                this.writing.remove(&dir);
                this.wikis.insert(dir, state);
                cx.notify();
            });
        });
        self.writing.insert(key, (before, task));
        cx.notify();
    }

    /// Stops the agent that writes a wiki. What was there before comes back.
    pub fn stop_wiki(&mut self, dir: &Path, cx: &mut Context<Self>) {
        if let Some((before, _)) = self.writing.remove(dir) {
            self.wikis.insert(dir.into(), before.unwrap_or_default());
            cx.notify();
        }
    }

    /// Text that follows the cursor in the editor. `None` if that is turned off.
    pub fn complete(
        &mut self,
        path: &str,
        before: &str,
        after: &str,
        context: &str,
    ) -> Option<tokio::sync::oneshot::Receiver<Result<String, String>>> {
        self.tab(assist::completion(path, before, after, context), 200)
    }

    /// The end of the last conversation about the folder of a file.
    fn chat_near(&self, path: &Path) -> String {
        let near = |s: &&Session| s.meta.folders().iter().any(|dir| path.starts_with(dir));
        let open = self.sessions.iter().filter(|s| !s.meta.archived && !s.meta.side);
        let Some(session) = open.filter(near).max_by_key(|s| s.meta.updated) else {
            return String::new();
        };
        let items = session.items.iter().filter(|item| item.parent.is_none());
        let said = items.filter_map(|item| match &item.body {
            Body::User(prompt) => Some((true, prompt.text.clone())),
            Body::Assistant { text } => Some((false, text.clone())),
            _ => None,
        });
        assist::chat_end(said)
    }

    /// What was said, what was copied last and what the terminal shows, if Tab may know.
    pub fn tab_context(&self, path: &Path, cx: &App) -> String {
        let chat = match self.settings.tab_chat {
            true => self.chat_near(path),
            false => String::new(),
        };
        if !self.settings.tab_clipboard {
            return assist::tab_context(&chat, "", "");
        }
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        let open = self.terminals.values().filter_map(WeakEntity::upgrade);
        let near = open.filter(|t| path.starts_with(&t.read(cx).dir));
        let last = near.max_by_key(|t| t.read(cx).used);
        let shown = last.map(|t| t.read(cx).recent());
        assist::tab_context(&chat, &copied.unwrap_or_default(), &shown.unwrap_or_default())
    }

    /// Whether Tab may suggest something now.
    pub fn tab_on(&self) -> bool {
        !self.settings.tab_agent.is_empty() && self.tab_snoozed().is_none()
    }

    /// Until when Tab is quiet.
    pub fn tab_snoozed(&self) -> Option<Instant> {
        self.tab_until.filter(|until| *until > Instant::now())
    }

    /// No suggestions for some minutes, or again at once.
    pub fn snooze_tab(&mut self, minutes: Option<u64>, cx: &mut Context<Self>) {
        self.tab_until = minutes.map(|m| Instant::now() + Duration::from_secs(m * 60));
        cx.notify();
        let Some(minutes) = minutes else { return };
        // The button says how long it lasts.
        self.tab_wake = cx.spawn(async move |this, cx| {
            for _ in 0..minutes {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        });
    }

    /// Says once why there are no suggestions, not after every key.
    pub fn tab_failed(&mut self, error: &str, cx: &mut Context<Self>) {
        log::warn!("tab: {error}");
        if self.tab_broken.replace(error.to_owned()).is_none() {
            let text = format!("Tab completion does not work: {error}");
            self.message(Level::Warning, text, cx);
        }
    }

    pub fn tab_worked(&mut self) {
        self.tab_broken = None;
    }

    /// A file was saved here, which the sessions in its folder count as a change.
    pub fn wrote(&mut self, path: &Path, cx: &mut Context<Self>) {
        let of = |s: &&Session| s.meta.folders().iter().any(|dir| path.starts_with(dir));
        let near = self
            .sessions
            .iter()
            .filter(|s| !s.is_running() && !s.meta.archived);
        let near: Vec<String> = near.filter(of).map(|s| s.meta.id.clone()).collect();
        // More would only be old conversations in the same folder.
        for id in near.iter().take(4) {
            self.count(id, cx);
        }
    }

    /// Asks the model that is chosen for Tab, for `max` tokens at most.
    pub fn tab(
        &mut self,
        prompt: String,
        max: u32,
    ) -> Option<tokio::sync::oneshot::Receiver<Result<String, String>>> {
        if !self.tab_on() {
            return None;
        }
        let agent = self
            .runnable(&self.settings.tab_agent)
            .filter(|a| a.enabled)?;
        Some(self.runtime.ask(move || async move {
            provider::openai::complete_once(&agent, &prompt, max)
                .await
                .map_err(|e| format!("{e:#}"))
        }))
    }

    // ---- Automations ----

    pub fn save_automations(&self, cx: &mut Context<Self>) {
        let file = self.store.root.join("automations.json");
        if let Err(error) = write_json(&file, &self.automations) {
            self.message(Level::Error, format!("{error:#}"), cx);
        }
        cx.notify();
    }

    /// Ends the processes of agents that have had nothing to do for long. The next message
    /// starts them again.
    fn rest(&mut self, cx: &mut Context<Self>) {
        let old = now().saturating_sub(IDLE);
        let idle = self.sessions.iter().filter(|s| {
            s.is_live() && !s.is_needed() && s.meta.updated < old && !self.is_visible(&s.meta.id)
        });
        for id in idle.map(|s| s.meta.id.clone()).collect::<Vec<_>>() {
            self.with(&id, cx, |s, _| s.close());
        }
    }

    fn run_due(&mut self, cx: &mut Context<Self>) {
        let now = now();
        // One at a time: what still works on the last run would only get in its way.
        let busy = |job: &Automation| {
            let last = job.last_session.as_ref().and_then(|id| self.session(id));
            last.is_some_and(Session::is_running)
        };
        let due: Vec<String> = self
            .automations
            .iter()
            .filter(|a| a.is_due(now) && !busy(a))
            .map(|a| a.id.clone())
            .collect();
        for id in due {
            self.run_automation(&id, cx);
        }
    }

    pub fn run_automation(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(job) = self.automations.iter_mut().find(|a| a.id == id) else {
            return;
        };
        job.last_run = now();
        let job = job.clone();
        self.save_automations(cx);
        let draft = Draft {
            dir: Some(job.dir),
            agent: job.agent,
            mode: job.mode,
            place: if job.worktree {
                Place::NewWorktree
            } else {
                Place::Local
            },
            ..Draft::default()
        };
        let created = self.create_from(draft, job.prompt.into(), cx);
        let (id, name) = (job.id, job.name);
        cx.spawn(async move |this, cx| {
            let result = created.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(session) => {
                    this.with(&session, cx, |s, store| s.rename(name, store));
                    if let Some(job) = this.automations.iter_mut().find(|a| a.id == id) {
                        (job.last_session, job.error) = (Some(session), None);
                    }
                    this.save_automations(cx);
                }
                Err(error) => {
                    let text = format!("The automation {name} did not start: {error}");
                    if let Some(job) = this.automations.iter_mut().find(|a| a.id == id) {
                        job.error = Some(error);
                    }
                    this.save_automations(cx);
                    this.message(Level::Error, text, cx)
                }
            });
        })
        .detach();
    }

    // ---- Browser ----

    fn watch_browser(&self, cx: &mut Context<Self>) {
        let mut changes = self.hub.watch();
        cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                let told = this.update(cx, |this, cx| {
                    for news in this.hub.news() {
                        match news {
                            Ok(text) => this.message(Level::Info, text, cx),
                            Err(text) => this.message(Level::Warning, text, cx),
                        }
                    }
                    cx.emit(ModelEvent::Browser)
                });
                if told.is_err() {
                    return;
                }
                cx.background_executor().timer(COALESCE).await;
            }
        })
        .detach();
    }

    /// Runs something in the browser and shows what went wrong, if anything.
    pub fn browse<T, F>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(Arc<Hub>) -> F + Send + 'static,
    ) -> Task<Option<T>>
    where
        T: Send + 'static,
        F: Future<Output = anyhow::Result<T>> + 'static,
    {
        let result = self.try_browse(cx, work);
        cx.spawn(async move |this, cx| match result.await {
            Ok(value) => Some(value),
            Err(error) => {
                let _ = this.update(cx, |this, cx| this.message(Level::Error, error, cx));
                None
            }
        })
    }

    /// The same for a caller that has its own place for what went wrong.
    pub fn try_browse<T, F>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(Arc<Hub>) -> F + Send + 'static,
    ) -> Task<Result<T, String>>
    where
        T: Send + 'static,
        F: Future<Output = anyhow::Result<T>> + 'static,
    {
        let hub = self.hub.clone();
        let result = self.runtime.run(move || work(hub));
        cx.spawn(async move |_, _| match result.await {
            Ok(result) => result.map_err(|error| format!("{error:#}")),
            Err(_) => Err("The browser stopped answering.".into()),
        })
    }

    // ---- What a message may refer to ----

    pub fn customizations(&self, dir: &Path) -> Customizations {
        customize::load(dir, self.store.is_trusted(dir))
    }

    /// What the terminal of a session shows, or the one of its folder in the IDE. The one that
    /// did something last is the one a person means.
    pub fn terminal_text(&self, id: &str, dir: &Path, cx: &App) -> Option<String> {
        let find = |key: &str| self.terminals.get(key)?.upgrade();
        let meta = self.session(id).map(|s| &s.meta);
        let near = [
            Some(id),
            // A side chat has no terminal of its own.
            meta.and_then(|m| m.parent.as_deref()),
            Some(&*dir.to_string_lossy()),
        ];
        let near = near.into_iter().flatten().filter_map(find);
        // A worktree may only have the one of its project.
        let origin = meta.map(|m| m.project().to_string_lossy());
        let terminal = near
            .max_by_key(|terminal| terminal.read(cx).used)
            .or_else(|| find(&origin?))?;
        Some(terminal.read(cx).recent()).filter(|t| !t.is_empty())
    }

    /// The plans agents wrote, newest first, by the names of their files.
    pub fn plans(&self) -> Vec<(String, PathBuf)> {
        let files = std::fs::read_dir(self.store.plans_dir()).into_iter();
        let mut files: Vec<_> = files
            .flatten()
            .flatten()
            .filter(|f| f.path().extension().is_some_and(|e| e == "md"))
            .map(|f| (f.metadata().and_then(|m| m.modified()).ok(), f.path()))
            .collect();
        files.sort_by(|a, b| b.cmp(a));
        let named = files.into_iter().filter_map(|(_, path)| {
            let name = path.file_stem()?.to_string_lossy().into_owned();
            Some((name, path))
        });
        named.collect()
    }

    /// The other sessions with what they are called after `@session:`.
    pub fn session_names(&self, own: &str) -> Vec<(String, &Session)> {
        let others = self.sessions.iter();
        let others: Vec<_> = others
            .filter(|s| s.meta.id != own && !s.meta.side)
            .map(|s| (slug_of(&s.title()), s))
            .collect();
        let same = |name: &str| others.iter().filter(|(n, _)| n == name).count() > 1;
        let named = others.iter().map(|(name, s)| match same(name) {
            true => (format!("{name}-{}", &s.meta.id[..4]), *s),
            false => (name.clone(), *s),
        });
        named.collect()
    }

    /// Adds what `@codemap:`, `@session:` and `@rule:` stand for, and a skill's instructions.
    fn expand(
        &mut self,
        own: &str,
        dir: &Path,
        known: Known,
        terminal: Option<String>,
        mut prompt: Prompt,
    ) -> Prompt {
        let words: Vec<String> = prompt.text.split_whitespace().map(String::from).collect();
        if !prompt.context.is_empty() {
            return prompt;
        }
        if wants_long_plan(&prompt.text) {
            prompt.context.push_str(LONG_PLAN);
        }
        if !refers(&prompt.text) {
            return prompt;
        }
        let custom = known.custom;
        let mut context = std::mem::take(&mut prompt.context);
        if let Some(Ok(text)) = known.skill {
            context.push_str(&format!("\n\n{text}"));
        }
        for (n, word) in words.iter().enumerate() {
            // The first one is a command, with everything after it as its arguments.
            if n > 0
                && let Some(skill) = word.strip_prefix('/').and_then(|name| custom.skill(name))
            {
                match skill.load("") {
                    Ok(text) => context.push_str(&format!("\n\n{word}:\n{text}")),
                    Err(error) => log::error!("skill {word}: {error}"),
                }
                continue;
            }
            // `(see @codemap:queue).`
            let word = word.trim_start_matches(['(', '[', '"', '\'', '“']);
            let word =
                word.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '"', '\'', '”']);
            if word == "@diff" {
                context.push_str("\n\n@diff: what is changed here and not committed yet. Look at it with `git status` and `git diff HEAD`.");
                continue;
            }
            if word == "@terminal" {
                if let Some(text) = &terminal {
                    context.push_str(&format!("\n\n@terminal shows:\n{text}"));
                }
                continue;
            }
            let Some((kind, name)) = word.strip_prefix('@').and_then(|w| w.split_once(':')) else {
                continue;
            };
            let same = |title: &str| slug_of(title) == name;
            let text = match kind {
                "mcp" => (custom.servers.iter())
                    .find(|s| !s.config.disabled && same(&s.name))
                    .map(|s| format!("Use the tools of the MCP server {} for this.", s.name)),
                "codemap" => {
                    let place = self.session(own).map_or(dir, |s| s.meta.project());
                    let place = place.to_owned();
                    let mut maps = self.load_codemaps(&place).iter();
                    maps.find(|m| same(&m.title)).map(Codemap::to_markdown)
                }
                "session" => {
                    let names = self.session_names(own);
                    let exact = names.iter().find(|(known, _)| known == name);
                    let near = || names.iter().find(|(_, s)| same(&s.title()));
                    let id = exact.or_else(near).map(|(_, s)| s.meta.id.clone());
                    id.and_then(|id| self.index(&id)).map(|index| {
                        self.sessions[index].load(&self.store);
                        summary(&self.sessions[index])
                    })
                }
                "plan" => {
                    let plan = self.plans().into_iter().find(|(known, _)| same(known));
                    plan.and_then(|(_, path)| std::fs::read_to_string(path).ok())
                }
                "commit" => Some(format!("The commit {name}, as `git show {name}` tells it.")),
                "rule" => {
                    let rule = custom.rules.iter().find(|r| same(&r.name));
                    rule.map(|r| r.text.clone())
                }
                _ => None,
            };
            if let Some(text) = text {
                context.push_str(&format!("\n\n{word}:\n{text}"));
            }
        }
        prompt.context = context;
        prompt
    }

    /// A conversation beside another one, which it knows but cannot disturb.
    pub fn side_chat(&mut self, id: &str, cx: &mut Context<Self>) -> Option<String> {
        let backend = self.agent(&self.session(id)?.meta.agent)?.backend;
        let text = summary(self.session(id)?);
        // Copying a conversation is not possible over ACP, so there it gets a summary.
        let copy = if backend == Backend::Acp || self.session(id)?.meta.provider_session.is_none() {
            let old = self.session(id)?.meta.clone();
            let meta = SessionMeta {
                space: old.space,
                agent: old.agent,
                cwd: old.cwd,
                worktree: old.worktree,
                base: old.base,
                model: old.model,
                limit: self.settings.spend_limit,
                ..SessionMeta::default()
            };
            let mut session = Session::new(meta);
            let text = format!("What the main session is about:\n\n{text}");
            session.meta.about = Some(text.clone());
            session.apply(Event::notice(Level::Info, text), &self.store, &self.rules);
            let copy = session.meta.id.clone();
            self.sessions.insert(0, session);
            copy
        } else {
            self.duplicate(id, cx)?
        };
        let title = self.session(id)?.title();
        self.with(&copy, cx, |s, store| {
            s.meta.parent = Some(id.into());
            s.meta.side = true;
            s.meta.title = format!("Side chat: {}", title);
            s.meta.renamed = true;
            s.meta.mode = Mode::Ask;
            s.save_meta(store);
        });
        Some(copy)
    }

    /// Sessions whose messages contain the text, with the place it was found.
    pub fn search(
        &self,
        text: &str,
        within: impl Fn(&SessionMeta) -> bool,
        cx: &mut Context<Self>,
    ) -> Task<Vec<Hit>> {
        let needle = text.to_lowercase();
        // As it is written in the file.
        let quoted = serde_json::to_string(&needle).unwrap_or_default();
        let quoted = quoted.trim_matches('"').to_owned();
        let files: Vec<(String, PathBuf)> = self
            .sessions
            .iter()
            .filter(|s| within(&s.meta))
            .map(|s| {
                let id = s.meta.id.clone();
                let file = self.store.session_dir(&id).join("events.jsonl");
                (id, file)
            })
            .collect();
        cx.background_spawn(async move {
            let mut found = Vec::new();
            for (id, file) in files {
                let Ok(text) = std::fs::read_to_string(&file) else {
                    continue;
                };
                // Most sessions are ruled out without reading them as JSON.
                if !text.to_lowercase().contains(&quoted) {
                    continue;
                }
                let hit = text.lines().rev().find_map(|line| {
                    let Ok(Event::Item(item)) = serde_json::from_str(line) else {
                        return None;
                    };
                    let (Body::User(Prompt { text, .. }) | Body::Assistant { text }) = item.body
                    else {
                        return None;
                    };
                    let line = text.lines().find(|l| l.to_lowercase().contains(&needle))?;
                    Some((item.id, first_line(line, 100)))
                });
                found.extend(hit.map(|(item, line)| Hit {
                    session: id,
                    item,
                    line,
                }));
                if found.len() >= 30 {
                    break;
                }
            }
            found
        })
    }

    pub fn running(&self) -> usize {
        self.sessions.iter().filter(|s| s.is_working()).count()
    }

    /// Stops what every agent is at. Their sessions can go on later.
    pub fn stop_all(&mut self, cx: &mut Context<Self>) {
        let working = self.sessions.iter().filter(|s| s.is_working());
        let ids: Vec<String> = working.map(|s| s.meta.id.clone()).collect();
        for id in &ids {
            self.with(id, cx, |s, store| s.stop_all(store));
        }
        let text = match ids.len() {
            0 => "No agent is working.".into(),
            1 => "One agent was stopped.".into(),
            n => format!("{n} agents were stopped."),
        };
        self.message(Level::Info, text, cx);
    }

    /// Saves everything and ends all agents. Blocks for a few seconds at most.
    pub fn shutdown(&mut self) {
        for session in &mut self.sessions {
            if session.is_live() {
                session.flush(&self.store);
            }
        }
        self.tests.kill_all();
        self.runtime.shutdown();
    }
}

/// A folder for one job, gone with it.
struct Folder(Option<PathBuf>);

impl Drop for Folder {
    fn drop(&mut self) {
        if let Some(folder) = &self.0 {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

pub fn uuid() -> String {
    // The store already uses the same ids for sessions.
    SessionMeta::default().id
}

/// Whether a message may name something that is looked up for it.
fn refers(text: &str) -> bool {
    text.contains(['@', '/']) || wants_long_plan(text)
}

/// How a title is written after `@codemap:` and the like.
pub fn slug_of(title: &str) -> String {
    let words = title.split(|c: char| !c.is_alphanumeric());
    let words: Vec<String> = words
        .filter(|w| !w.is_empty())
        .take(8)
        .map(str::to_lowercase)
        .collect();
    words.join("-")
}

/// The gist of a conversation for another agent: requests and the last answer.
fn summary(session: &Session) -> String {
    let mut text = format!("“{}”", session.title());
    for item in &session.items {
        if let Body::User(prompt) = &item.body {
            text.push_str(&format!("\nUser: {}", first_line(&prompt.text, 300)));
        }
    }
    let last = session.items.iter().rev().find_map(|i| match &i.body {
        Body::Assistant { text } if i.parent.is_none() && !text.trim().is_empty() => Some(text),
        _ => None,
    });
    if let Some(last) = last {
        let last: String = last.chars().take(4000).collect();
        text.push_str(&format!("\nLast answer: {last}"));
    }
    text
}

/// "now", "5m ago", "3d ago".
/// The default agent, or one that is installed if that one is not.
fn first_agent(settings: &Settings) -> String {
    let agents = || settings.agents.iter().filter(|a| a.enabled);
    let chosen = agents().find(|a| a.id == settings.default_agent);
    if chosen.is_none_or(|a| a.installed() == Some(false))
        && let Some(other) = agents().find(|a| a.installed() == Some(true))
    {
        return other.id.clone();
    }
    settings.default_agent.clone()
}

pub fn ago(time: u64) -> String {
    let seconds = now().saturating_sub(time);
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86400 => format!("{}h ago", seconds / 3600),
        86400..2592000 => format!("{}d ago", seconds / 86400),
        _ => format!("{}mo ago", seconds / 2592000),
    }
}

/// What a remembered "always allow" would cover, in words.
pub fn rule_text(request: &event::Request) -> &'static str {
    match request.kind {
        RequestKind::Command { .. } => "this exact command",
        RequestKind::Outside { .. } => "this exact command outside the sandbox",
        RequestKind::Edit { .. } => "edits to these files",
        RequestKind::Read { .. } => "reading this file",
        _ => match Subject::of(request) {
            Some(Subject::Fetch(_)) => "reading pages of this site",
            Some(Subject::Tool(name)) if name.starts_with("BrowserTab ") => {
                "the browser on this site"
            }
            Some(Subject::Tool(name)) if name.starts_with("TerminalApp ") => "typing into this app",
            Some(Subject::Tool(name)) if name.starts_with("TerminalScreen ") => {
                "looking at this app"
            }
            _ => "this tool",
        },
    }
}

/// The conversation as Markdown, for the clipboard.
pub fn transcript(session: &Session) -> String {
    let mut text = format!("# {}\n", session.title());
    for item in session.items.iter().filter(|i| i.parent.is_none()) {
        match &item.body {
            Body::User(prompt) => text.push_str(&format!("\n**You:** {}\n", prompt.text)),
            Body::Assistant { text: said } if !said.trim().is_empty() => {
                text.push_str(&format!("\n{said}\n"))
            }
            Body::Tool(tool) => text.push_str(&format!("\n- {}: `{}`\n", tool.name, tool.title)),
            _ => {}
        }
    }
    text
}

/// What went wrong, as a person reads it: an error from below starts small, and the path of
/// the person's own folder says nothing.
pub fn sentence(text: &str) -> String {
    let home = debil_core::config::home().display().to_string();
    let text = match home.len() > 1 {
        true => text.replace(&format!("{home}/"), "~/"),
        false => text.to_owned(),
    };
    let word = text.split(' ').next().unwrap_or_default();
    let plain = word != text && word.chars().all(|c| c.is_ascii_lowercase());
    let mut letters = text.chars();
    match letters.next().filter(|_| plain) {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::sentence;

    #[::core::prelude::v1::test]
    fn messages_read_as_sentences() {
        let home = debil_core::config::home();
        let file = home.join("Downloads/a.pdf");
        let text = format!("saved to {}", file.display());
        assert_eq!(sentence(&text), "Saved to ~/Downloads/a.pdf");
        // Names stay as they are.
        assert_eq!(sentence("cargo.toml is broken"), "cargo.toml is broken");
        assert_eq!(sentence("git: nothing to do"), "git: nothing to do");
        assert_eq!(sentence("a.b"), "a.b");
        assert_eq!(sentence(""), "");
    }
}
