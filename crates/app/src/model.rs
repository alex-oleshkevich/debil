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
use debil_core::doings::Doing;
use debil_core::event::{Answer, Body, Level, Mode, ModelInfo, Prompt, RequestKind};
use debil_core::host::{self, Host};
use debil_core::oauth::{self, Login};
use debil_core::provider;
use debil_core::pull::{self, Pull};
use debil_core::review::{Reviews, Saved};
use debil_core::rules::{RuleStore, Subject};
use debil_core::runtime::Runtime;
pub use debil_core::server::Link;
use debil_core::server::{
    self, Ask, Client, Do, News, NewSession, Parts, Queued, Setup, Start, Told,
};
pub use debil_core::server::{Back, Place, Sessions, Taken, Tally, slug_of, unseen, wants_long_plan};
pub use debil_core::session::Found as Hit;
use debil_core::session::{Remember, Session, When, find};
use debil_core::speech::{self, SpeechModel};
use debil_core::store::{
    Arena, SessionMeta, Space, Store, Team, Tuning, broken, now, read_json, write_json,
};
use debil_core::undo::Undo;
use debil_core::{event, git};
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc::UnboundedReceiver, oneshot};

/// What is new in the browser is shown at most this often.
const COALESCE: Duration = Duration::from_millis(33);

/// A search does not wait longer for other computers.
const SEARCH: Duration = Duration::from_secs(5);

pub enum ModelEvent {
    /// The transcript of this session changed.
    Transcript(String),
    /// A turn ended or a question came up.
    Attention(String),
    /// The key of an agent is needed on this computer, and only the person can say yes.
    WantsKey(Host, String),
    /// This computer is there again, and what was said about it before is no longer so.
    Reached(Host, Vec<String>),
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

/// The model that does most of the work, with its agent.
fn tuned(agent: &str, model: Option<&str>, team: &Team) -> String {
    let model = match team {
        Team::Fusion { lead, .. } => Some(lead.as_str()),
        Team::Adaptive => None,
        Team::Single => model,
    };
    format!("{agent}/{}", model.unwrap_or_default())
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
    pub store: Arc<Store>,
    pub rules: Arc<RuleStore>,
    pub settings: Settings,
    pub config_dir: PathBuf,
    /// Copies of what the server has, and the way to change them.
    pub sessions: Sessions,
    client: Client,
    /// Why there was no connection, for each computer without one.
    refused: HashMap<Host, Vec<String>>,
    /// What the server knows of the settings.
    setup: RefCell<Setup>,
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
    pub computer: Arc<Computer>,
    screen: Arc<Screen>,
    /// Programs that tell what is in their windows, for the choice of one.
    pub programs: Vec<String>,
    /// Breakpoints, and the programs that are debugged.
    pub debugger: Arc<debil_core::debug::Hub>,
    pub tests: Arc<debil_core::testing::Hub>,
    /// The screens of terminal apps, which run where the server is.
    pub tui: Arc<debil_core::tui::Screens>,
    /// The screens of terminals on servers, by session or folder.
    pub shells: Arc<debil_core::tui::Screens>,
    /// The background was light when the last message was sent.
    light: Cell<bool>,
    /// What voice input works with, once somebody wanted it.
    pub speech: Option<&'static SpeechModel>,
    speech_load: Option<SpeechLoad>,
    /// Asks whether the window is where the mouse or the keys would go.
    pub looking: Option<UnboundedReceiver<Question>>,
    /// Sessions on screen right now.
    pub visible: HashMap<WindowId, HashSet<String>>,
    /// Files that were opened in an editor, the last one at the end.
    pub recent_files: Vec<PathBuf>,
    /// Files with unsaved changes, by editor.
    pub unsaved: HashMap<EntityId, HashSet<PathBuf>>,
    /// Agents whose key is known, and where it came from.
    pub key_source: BTreeMap<String, &'static str>,
    keys: HashMap<String, String>,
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
    /// What the server was told that the person did.
    #[cfg(all(test, feature = "driver"))]
    pub did: Vec<Doing>,
    /// Errors that were there before a turn, until the agent hears of new ones.
    pub(crate) known_errors: HashMap<String, HashSet<(PathBuf, String)>>,
    pub(crate) checks: HashMap<String, Task<()>>,
    pub(crate) runtime: Arc<Runtime>,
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
        let store = Arc::new(store);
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
        runtime.debugger = Some(debil_core::debug::Hub::new(store.root.join("breakpoints.json")));
        let (debugger, errands) = debil_core::debug::Hub::copy();
        runtime.terminal_app = Some(debil_core::tui::Hub::new());
        let (screen, looking) = Screen::new(store.root.join("remote-control.token"));
        screen.limit(&settings.computer_program);
        let screen = Arc::new(screen);
        let computer = Computer::new(screen.clone());
        computer.switch(settings.computer_use);
        runtime.computer = Some(computer.clone());
        let renewed = runtime.renewed.take();
        let runtime = Arc::new(runtime);
        let parts = Parts {
            store: store.clone(),
            rules: rules.clone(),
            runtime: runtime.clone(),
            rest: None,
        };
        let (client, mut told) = Client::here(parts, debil_core::calls::as_lines());
        let first = told.blocking_recv().map(|told| client.hear(told));
        let start = match first.into_iter().flatten().next() {
            Some(Told::Start(start)) => start,
            _ => Start::default(),
        };
        let mut model = Self {
            store,
            rules,
            settings,
            config_dir,
            sessions: start.sessions.into_iter().collect(),
            client,
            setup: RefCell::default(),
            spaces: start.spaces,
            draft,
            models: HashMap::new(),
            registry: Fetch::Idle,
            tallies: HashMap::new(),
            automations: start.automations,
            codemaps: HashMap::new(),
            wikis: HashMap::new(),
            mapping: HashMap::new(),
            unmapped: HashMap::new(),
            hub,
            undos: HashMap::new(),
            computer,
            android: android.clone(),
            debugger,
            tests: debil_core::testing::Hub::new(),
            tui: debil_core::tui::Screens::new(debil_core::tui::HISTORY),
            shells: debil_core::tui::Screens::new(debil_core::tui::SHELL_HISTORY),
            light: Cell::default(),
            speech: speech::installed(),
            speech_load: None,
            looking: Some(looking),
            screen,
            programs: Vec::new(),
            visible: HashMap::new(),
            unsaved: HashMap::new(),
            touched: HashMap::new(),
            branches: HashMap::new(),
            refused: HashMap::new(),
            recent_files: vec![],
            topics: HashMap::new(),
            writing: HashMap::new(),
            languages: Languages::default(),
            #[cfg(all(test, feature = "driver"))]
            did: vec![],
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
            terminals: HashMap::new(),
            tab_broken: None,
            broken: broken.into_iter().flatten().collect(),
            lost: start.lost,
            tab_until: None,
            tab_wake: Task::ready(()),
            runtime,
        };
        model.listen(told, cx);
        model.tell_setup();
        model.client.reach();
        if let Some(dir) = &model.draft.dir {
            model.meet(dir);
        }
        model.load_keys(cx);
        model.load_logins(renewed, cx);
        model.load_forges(cx);
        model.watch_browser(cx);
        for piece in start.debug {
            model.debugger.take(piece);
        }
        model.run_errands(errands, cx);
        crate::tui_view::watch(&model.tui, cx);
        crate::android_view::watch(android, cx);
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
        self.tell_setup();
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
        self.client.tell(Ask::CloseIdle);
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
            self.client.tell(Ask::Renew(id.clone()));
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
                this.tell_setup();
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

    fn load_logins(
        &mut self,
        renewed: Option<UnboundedReceiver<oauth::Change>>,
        cx: &mut Context<Self>,
    ) {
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
        let Some(mut renewed) = renewed else {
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
            self.tell_setup();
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
        self.tell_setup();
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
            lent: None,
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
        let mine = self.sessions.iter().filter(|s| ids.contains(&s.meta.agent));
        let busy = mine.filter(|s| s.is_running()).count();
        self.client.tell(Ask::Restart(ids.iter().cloned().collect()));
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

    // ---- Sessions ----

    /// Asks the server for something.
    pub fn tell(&self, ask: Ask) {
        self.client.tell(ask);
    }

    /// Asks for something about one session. What comes of it is told later.
    pub fn to(&self, id: &str, what: Do) {
        self.client.tell(Ask::To(id.into(), what));
    }

    /// Asks for a session that is made from this one. It is known here once its id is.
    pub fn new_from(
        &self,
        id: &str,
        what: Do,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, String>> {
        self.ask(Ask::To(id.into(), what), cx)
    }

    pub fn ask(&self, ask: Ask, cx: &App) -> Task<Result<String, String>> {
        let answer = self.client.ask(ask);
        let gone = |_| Err("It was stopped.".to_owned());
        cx.background_spawn(async move { answer.await.unwrap_or_else(gone) })
    }

    /// The server hears of settings that count there.
    fn tell_setup(&self) {
        let setup = Setup {
            agents: self.settings.agents.clone(),
            keys: self.keys.clone(),
            spend_limit: self.settings.spend_limit,
            tell_edits: self.settings.tell_edits,
            light: self.light.get(),
        };
        if *self.setup.borrow() != setup {
            self.client.tell(Ask::Setup(setup.clone()));
            self.setup.replace(setup);
        }
    }

    pub fn did(&mut self, doing: Option<Doing>) {
        #[cfg(all(test, feature = "driver"))]
        self.did.extend(doing.clone());
        if let Some(doing) = doing {
            self.client.tell(Ask::Did(doing));
        }
    }

    /// The sessions that a window shows now, or that it is closed.
    pub fn shows(&mut self, window: WindowId, ids: Option<HashSet<String>>) {
        for id in ids.iter().flatten() {
            self.mark_read(id);
        }
        let old = match ids.clone() {
            Some(ids) => self.visible.insert(window, ids),
            None => self.visible.remove(&window),
        };
        if old != ids {
            let all = self.visible.values().flatten().cloned().collect();
            self.client.tell(Ask::Looking(all));
        }
    }

    fn listen(&self, mut told: UnboundedReceiver<Told>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some(first) = told.recv().await {
                let heard = this.update(cx, |this, cx| {
                    this.hear(first, cx);
                    while let Ok(next) = told.try_recv() {
                        this.hear(next, cx);
                    }
                });
                if heard.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Takes what a person does with the debugger to the server it is for.
    fn run_errands(&self, mut errands: UnboundedReceiver<debil_core::debug::Errand>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some(errand) = errands.recv().await {
                let done = errand.done;
                let Ok(answer) = this.read_with(cx, |this, _| this.client.ask(errand.ask)) else {
                    return;
                };
                cx.background_spawn(async move {
                    done(answer.await.unwrap_or_else(|_| Err("It was stopped.".into())));
                })
                .detach();
            }
        })
        .detach();
    }

    fn hear(&mut self, told: Told, cx: &mut Context<Self>) {
        for told in self.client.hear(told) {
            self.take(told, cx);
        }
    }

    fn take(&mut self, told: Told, cx: &mut Context<Self>) {
        match told {
            // Whoever asked has it already, and the way to a server is known by the client.
            Told::Answer(..) => return,
            Told::Start(_) | Told::There(..) | Told::Want(..) | Told::Unwant(_) => {}
            Told::Asks(id, requests) => {
                if let Some(session) = self.sessions.find_mut(&id) {
                    session.asks_here(requests);
                }
            }
            Told::Link(host, Link::Away(why)) => {
                let refused = self.refused.entry(host).or_default();
                if !refused.contains(&why) {
                    refused.push(why);
                }
            }
            Told::Link(_, Link::Connecting) => {}
            Told::Link(host, Link::Connected) => {
                let said = self.refused.remove(&host).unwrap_or_default();
                cx.emit(ModelEvent::Reached(host, said));
            }
            Told::Session { update, quiet } => {
                let id = update.session.clone();
                self.sessions.follow(*update);
                cx.emit(ModelEvent::Transcript(id));
                if quiet {
                    return;
                }
            }
            Told::Gone(id) => {
                self.sessions.forget(&id);
                self.reviews.remove(&id);
                self.tui.take(&id, None);
            }
            Told::Spaces(spaces) => self.spaces = spaces,
            Told::Automations(automations) => self.automations = automations,
            Told::Tally {
                session,
                tally,
                files,
                branch,
            } => {
                self.tallies.insert(session.clone(), tally);
                self.touched.insert(session.clone(), files);
                match branch {
                    Some(branch) => self.branches.insert(session.clone(), branch),
                    None => self.branches.remove(&session),
                };
                cx.emit(ModelEvent::Files(session));
            }
            Told::Tests(piece) => return self.tests.take(piece),
            Told::Shell(name, piece) => return self.shells.take(&name, piece.map(|piece| *piece)),
            Told::Debug(piece) => return self.debugger.take(*piece),
            Told::App(id, piece) => return self.tui.take(&id, piece.map(|piece| *piece)),
            Told::Anew(host) => {
                self.tests.lose(|dir| host::of(dir).as_ref() == Some(&host));
                self.debugger.lose(&host);
                let there = |s: &Session| host::of(&s.meta.cwd).as_ref() == Some(&host);
                self.tui.lose(|id| self.session(id).is_some_and(there));
                self.shells.lose(|name| match name.starts_with('/') {
                    true => host::of(Path::new(name)).as_ref() == Some(&host),
                    false => self.session(name).is_some_and(there),
                });
                return;
            }
            Told::WantsKey(host, agent) => return cx.emit(ModelEvent::WantsKey(host, agent)),
            Told::News(news) => self.hear_news(news, cx),
        }
        cx.notify();
    }

    fn hear_news(&mut self, news: News, cx: &mut Context<Self>) {
        cx.emit(match news {
            News::Message(level, text) => return self.message(level, text, cx),
            News::Began(id) => return self.note_errors(&id),
            News::Ended(id) => return self.check_later(&id, cx),
            News::Attention(id) => ModelEvent::Attention(id),
            News::Halted(id) => ModelEvent::Halted(id),
            News::Refused(id, prompt) => ModelEvent::Refused(id, prompt),
            News::Unsent(id, prompt) => {
                self.unsent.insert(id, prompt);
                return;
            }
            News::Folders(id) => ModelEvent::Folders(id),
            News::Visit(dir) => ModelEvent::Visit(dir),
            News::PutBack(id, level, text, undo, undoing) => {
                // What was undone needs no second way back, the message has one.
                if undoing && level != Level::Error {
                    self.undos.remove(&id);
                } else if !undoing && !undo.is_empty() {
                    self.undos.insert(id.clone(), undo.clone());
                }
                ModelEvent::PutBack(id, level, text, undo)
            }
            News::Models(agent, dir, models) => {
                let key = (agent, host::of(&dir));
                self.models.insert(key, Fetch::Done(models));
                return;
            }
        });
    }

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.find(id)
    }

    pub fn mark_read(&self, id: &str) {
        if self.session(id).is_some_and(|s| s.meta.unread) {
            self.to(id, Do::Unread(false));
        }
    }

    /// Returns whether there is an agent to send it to. If not, the person was told.
    pub fn submit(&mut self, id: &str, prompt: Prompt, when: When, cx: &mut Context<Self>) -> bool {
        let Some(meta) = self.session(id).map(|s| &s.meta) else {
            return false;
        };
        if self.agent(&meta.agent).is_none() {
            let name = self.agent_name(&meta.agent);
            let text = format!("The agent “{name}” is no longer set up. Add it in Settings.");
            self.message(Level::Error, text, cx);
            return false;
        }
        let terminal = self.terminal_for(id, &meta.cwd, &prompt, cx);
        self.to(
            id,
            Do::Submit {
                prompt,
                when,
                terminal,
            },
        );
        true
    }

    /// What the terminal shows, for a message that is about it.
    fn terminal_for(&self, id: &str, dir: &Path, prompt: &Prompt, cx: &App) -> Option<String> {
        // Programs in the tab for them draw in the colors of the window.
        self.light.set(!gpui_kit::component::ActiveTheme::theme(cx).is_dark());
        self.tell_setup();
        let about = prompt.text.contains("@terminal");
        about.then(|| self.terminal_text(id, dir, cx)).flatten()
    }

    pub fn create_from(
        &mut self,
        draft: Draft,
        prompt: Prompt,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, String>> {
        let Some(dir) = draft.dir else {
            return Task::ready(Err("Choose a folder first.".into()));
        };
        let terminal = self.terminal_for("", &dir, &prompt, cx);
        let new = NewSession {
            dir,
            extra: draft.extra,
            agent: draft.agent,
            mode: draft.mode,
            model: draft.model,
            team: draft.team,
            tuning: draft.tuning,
            place: draft.place,
            parent: draft.parent,
            arena: draft.arena,
            terminal,
        };
        self.ask(Ask::Create(Box::new(new), prompt), cx)
    }

    /// Hands out a queued message for the message box, or ends that without a change.
    pub fn edit_queued(&self, id: &str, index: Option<usize>) -> Option<Prompt> {
        let queued = self.queued(id, index);
        self.to(id, Do::Edit(queued));
        self.session(id)?.meta.queue.get(index?).cloned()
    }

    pub fn queued(&self, id: &str, index: Option<usize>) -> Option<Queued> {
        let at = index?;
        let text = self.session(id)?.meta.queue.get(at)?.text.clone();
        Some(Queued { at, text })
    }

    pub fn send_now(&self, id: &str, index: usize) {
        if let Some(queued) = self.queued(id, Some(index)) {
            self.to(id, Do::SendNow(queued));
        }
    }

    pub fn answer(&self, id: &str, request: &str, answer: Answer, remember: Remember) {
        // What the person allows for longer is kept here, also for sessions on other computers.
        let session = self.session(id).filter(|_| self.client.host_of(id).is_some());
        if let Some((Some(place), rules)) = session.map(|s| s.lasting(request, &answer, remember)) {
            for rule in rules {
                if let Err(error) = self.rules.add(&place, rule) {
                    log::error!("a rule could not be saved: {error:#}");
                }
            }
        }
        let request = request.to_owned();
        self.to(
            id,
            Do::Answer {
                request,
                answer,
                remember,
            },
        );
    }

    /// Why nobody should change files in the folders of a session now.
    pub fn busy(&self, id: &str, folders: &[PathBuf]) -> Option<String> {
        self.sessions.busy(id, folders)
    }

    /// The plans agents wrote, newest first, by the names of their files.
    pub fn plans(&self) -> Vec<(String, PathBuf)> {
        server::plans(&self.store.plans_dir())
    }

    /// Stops what every agent is at. Their sessions can go on later.
    pub fn stop_all(&mut self, cx: &mut Context<Self>) {
        let working = self.sessions.iter().filter(|s| s.is_working());
        let working = working.map(|s| self.to(&s.meta.id, Do::StopAll)).count();
        let text = match working {
            0 => "No agent is working.".into(),
            1 => "One agent was stopped.".into(),
            n => format!("{n} agents were stopped."),
        };
        self.message(Level::Info, text, cx);
    }

    /// Saves everything and ends all agents. Blocks for a few seconds at most.
    pub fn shutdown(&mut self) {
        self.client.quit();
        self.runtime.shutdown();
    }

    pub fn remove_space(&mut self, id: &str, cx: &mut Context<Self>) {
        self.tell(Ask::DropSpace(id.into()));
        if self.settings.sidebar.space.as_deref() == Some(id) {
            self.settings.sidebar.space = None;
            self.save_settings(cx);
        }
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
                    Some(id) => return this.to(&id, Do::AddFolder(dir)),
                    None if this.draft.extra.contains(&dir) => {}
                    None => this.draft.extra.push(dir),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn drop_folder(&mut self, id: Option<&str>, dir: &Path, cx: &mut Context<Self>) {
        match id {
            None => self.draft.extra.retain(|d| d != dir),
            Some(id) => return self.to(id, Do::DropFolder(dir.into())),
        }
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
                        if this.session(&id).is_some_and(|s| s.meta.pull != badge) {
                            this.to(&id, Do::Pull(badge));
                        }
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
            Some(id) => self.to(id, Do::Tuning(tuning)),
            None => self.draft.tuning = tuning,
        }
        cx.notify();
    }

    pub fn set_models(
        &mut self,
        id: &str,
        model: Option<String>,
        team: Team,
    ) {
        let agent = self.session(id).map(|s| s.meta.agent.clone());
        let tuning = self.last_tuning(&agent.unwrap_or_default(), model.as_deref(), &team);
        self.to(id, Do::Models { model, team, tuning });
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

    /// Sessions whose messages contain the text, with the place it was found.
    pub fn search(
        &self,
        text: &str,
        within: impl Fn(&SessionMeta) -> bool,
        cx: &mut Context<Self>,
    ) -> Task<Vec<Hit>> {
        let mut here = Vec::new();
        let mut there: BTreeMap<Host, Vec<String>> = BTreeMap::new();
        for session in self.sessions.iter().filter(|s| within(&s.meta)) {
            let id = session.meta.id.clone();
            match self.client.host_of(&id) {
                Some(host) => there.entry(host).or_default().push(id),
                None => {
                    let file = self.store.session_dir(&id).join("events.jsonl");
                    here.push((id, file));
                }
            }
        }
        // Nobody is asked for a password because of a search.
        there.retain(|host, _| host.is_connected());
        let text = text.to_owned();
        cx.background_spawn(async move {
            let (said, answers) = std::sync::mpsc::channel();
            for (host, ids) in there {
                let (said, text) = (said.clone(), text.clone());
                std::thread::spawn(move || {
                    let found = host.call::<Vec<Hit>>("find in sessions", (ids, text));
                    let found = found.inspect_err(|e| log::warn!("{}: {e:#}", host.name()));
                    let _ = said.send(found.unwrap_or_default());
                });
            }
            drop(said);
            let mut found = find(here, &text);
            let end = Instant::now() + SEARCH;
            while let Ok(more) =
                answers.recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                found.extend(more);
            }
            found
        })
    }

    // ---- Servers on other computers ----

    /// How it stands with the server that has this session. `None` if it is here.
    pub fn link_of(&self, session: &str) -> Option<(Host, Link)> {
        let host = self.client.host_of(session)?;
        let link = self.client.link(&host)?;
        Some((host, link))
    }

    pub fn link(&self, host: &Host) -> Option<Link> {
        self.client.link(host)
    }

    /// The computers with sessions of their own that are known here.
    pub fn servers(&self) -> Vec<Host> {
        self.client.hosts()
    }

    pub fn lend_key(&self, host: &Host, agent: &str) {
        self.client.lend_key(host, agent);
    }

    /// The person may be asked for a password.
    pub fn connect(&self, host: &Host) {
        self.client.connect(host);
    }

    /// Its sessions leave the list. They go on there and come back once it is used again.
    pub fn forget_server(&self, host: &Host) {
        self.client.forget(host);
    }

    /// The next session may be on another computer, which can have sessions already.
    pub fn meet(&self, dir: &Path) {
        if let Some(host) = host::of(dir) {
            self.client.meet(&host);
        }
    }

    pub fn running(&self) -> usize {
        self.sessions.iter().filter(|s| s.is_working()).count()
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
        RequestKind::Read { .. } => "reading this file or folder",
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
