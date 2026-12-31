//! Owns the sessions and everything their agents do. A window only asks for things and shows
//! a copy, so it cannot tell whether this runs in the same process or on another computer.
//!
//! What goes to and fro is plain data. It can be sent as lines of JSON.

mod client;
mod far;
mod files;
mod moving;
mod places;
mod sessions;
mod tools;
mod turns;

use tools::all_screens;
pub(crate) use client::start;
pub use client::{Client, Link, server_of};
pub use sessions::{Sessions, slug_of};
pub use turns::{plans, wants_long_plan};

use crate::automation::Automation;
use crate::config::Agent;
use crate::doings::{Doing, Doings};
use crate::event::{Answer, Level, Mode, ModelInfo, Prompt, Request};
use crate::lend::{Gave, Want};
use crate::rules::RuleStore;
use crate::runtime::Runtime;
use crate::session::{Remember, Session, Update, When, workspace_name};
use crate::store::{
    Arena, Checkpoint, SessionMeta, Space, Spans, Store, Team, Tuning, WorktreeInfo, now,
    read_or_keep, write_json,
};
use crate::undo::Undo;
use crate::host::Host;
use crate::calls::Bytes;
use crate::{debug, diff, git, host, pull, testing, tui};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, spawn_blocking, spawn_local};

/// How often it looks for automations that are due and agents that rest.
const TICK: Duration = Duration::from_secs(20);
/// Seconds after which an agent without work is ended.
const IDLE: u64 = 2 * 60 * 60;
/// An open terminal keeps a server that nobody visits.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// What a person has to know is kept until a window comes, but not without end.
const KEPT: usize = 100;

/// What a person has set up that counts for all sessions.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub agents: Vec<Agent>,
    /// By agent. They are never written to a disk.
    pub keys: HashMap<String, String>,
    pub spend_limit: Option<f64>,
    /// Agents hear what the person does in the editor and the terminal.
    pub tell_edits: bool,
    /// The window has a light background, which programs may want to know.
    pub light: bool,
}

/// Where a new session works.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    #[default]
    Local,
    NewWorktree,
    Worktree(git::Worktree),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewSession {
    pub dir: PathBuf,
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
    pub arena: Option<Arena>,
    /// What the terminal shows, if the message is about it.
    pub terminal: Option<String>,
}

/// What a session changed that nobody has looked at yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tally {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
    /// Some could not be read. The Changes tab says why.
    pub failed: bool,
}

/// What to count as looked at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Taken {
    Part(diff::Part),
    /// Some files as they are in a tree.
    Files(String, Vec<String>),
}

/// What goes back to how it was.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

/// A message in the queue. It may have moved since the person saw it, so its text counts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Queued {
    pub at: usize,
    pub text: String,
}

/// File, line and what is wrong there.
pub type Problem = (PathBuf, u32, String);

/// What a person does with the terminal app of a session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum App {
    /// Answers once it runs.
    Start {
        command: String,
        size: tui::Size,
        light: bool,
    },
    Input(Bytes),
    Resize(tui::Size),
    Light(bool),
    /// Keeps the agent from typing, or lets it again.
    Take(bool),
    Stop,
    /// Ends it and forgets its screen.
    Close,
}

/// What a person wants from one session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Do {
    /// Somebody looks at it, so its transcript is needed. Answers once that is there.
    Open,
    Submit {
        prompt: Prompt,
        when: When,
        /// What the terminal shows, if the message is about it.
        terminal: Option<String>,
    },
    Answer {
        request: String,
        answer: Answer,
        remember: Remember,
    },
    Stop,
    /// Also what goes on beside the turn.
    StopAll,
    StopTask(String),
    MoveTask(String),
    SendNow(Queued),
    /// A message is in the message box, or none any more.
    Edit(Option<Queued>),
    Unqueue(Queued),
    ResumeQueue,
    Limit(Option<f64>),
    Implement,
    DropGoal,
    Mode(Mode),
    AgentMode(String),
    AgentOption(String, String),
    Server(String, bool),
    Models {
        model: Option<String>,
        team: Team,
        tuning: Tuning,
    },
    Tuning(Tuning),
    Rename(String),
    /// Of the list of sessions.
    Folder(Option<String>),
    Unread(bool),
    Done(bool),
    Pull(Option<pull::Badge>),
    /// Messages go to all that compete.
    Together(bool),
    /// It is an ordinary session from now on.
    LeaveArena,
    /// The ones it competes with are done.
    Keep,
    AddFolder(PathBuf),
    DropFolder(PathBuf),
    Count,
    /// Everything as it is now was looked at.
    Accept,
    /// A folder was looked at as it is in this tree.
    AcceptShown(PathBuf, String),
    AcceptSome(PathBuf, Taken),
    Checkpoint(String),
    ForgetCheckpoint(Checkpoint),
    /// Stops the agent, then puts these folders back.
    Revert(Vec<(PathBuf, String)>),
    PutBack(Back),
    /// With another model, if one is given.
    Review(Option<String>),
    /// New errors in its folders. Answers with an empty text if there is nothing to tell.
    Problems(Vec<Problem>),
    App(App),
    /// These answer with the id of the new session.
    Duplicate,
    SideChat,
    Delete,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    Setup(Setup),
    /// The sessions on screen.
    Looking(HashSet<String>),
    To(String, Do),
    /// Answers with the id of the session.
    Create(Box<NewSession>, Prompt),
    /// The settings of an agent have changed.
    Renew(String),
    /// Agents learn their tools when they start, which these do again with the next message.
    CloseIdle,
    /// Sessions with these agents, unless they work right now, start anew with the next message.
    Restart(Vec<String>),
    /// Hooks and servers of the folder stay off from now on.
    Distrust(PathBuf),
    /// Removes a worktree. What is not committed is committed first with this message, if there
    /// is one. The last one says whether the person is in it and wants to go to where it came from.
    TakeWorktree(WorktreeInfo, Option<String>, bool),
    Automation(Automation),
    DropAutomation(String),
    RunAutomation(String),
    AddSpace(PathBuf),
    RenameSpace(String, String),
    FoldSpace(String, bool),
    DropSpace(String),
    /// Sends a session that is kept here to the server that works on it, unless it is at work.
    Pack(String),
    /// The files of this one were sent. It is told as a new one.
    Adopt(String),
    /// It is kept there now, and not here any more.
    Moved(String),
    /// A workspace that was kept elsewhere.
    BringSpace(Space),
    LeaveSpaces(host::Host),
    Did(Doing),
    /// A file was written by the person.
    Wrote(PathBuf),
    /// Runs tests in a folder. Answers once they have begun.
    Test(PathBuf, String),
    StopTests(PathBuf),
    /// The terminal of a person with this name, which belongs to a session or a folder. To start
    /// one that runs already is to look at it.
    Shell(PathBuf, String, App),
    /// The tools for agents that work on the computer of this window now.
    Offer(Vec<String>),
    /// What came of what an agent wanted there.
    Gave(u64, Gave),
    /// Something about the debugger of a folder, or the breakpoints of a file.
    Debug(PathBuf, Box<debug::Wish>),
}

/// Something a person may want to know about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum News {
    Message(Level, String),
    /// A turn begins now.
    Began(String),
    /// A turn is over, and nothing comes after it.
    Ended(String),
    /// A turn ended or a question came up.
    Attention(String),
    /// The person has stopped the agent of this session.
    Halted(String),
    /// The agent did nothing with the first message.
    Refused(String, Prompt),
    /// This could not be sent.
    Unsent(String, Prompt),
    /// It works in other folders now.
    Folders(String),
    /// The person wants to be here now.
    Visit(PathBuf),
    /// What was put back, and how that can be undone. The last one says that this was an undo.
    PutBack(String, Level, String, Vec<(PathBuf, Undo)>, bool),
    /// An agent said what models it has, in this folder.
    Models(String, PathBuf, Vec<ModelInfo>),
}

/// What is there when a window comes. It is also kept, so an older one has to be read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Start {
    pub sessions: Vec<Update>,
    pub spaces: Vec<Space>,
    pub automations: Vec<Automation>,
    /// Folders of sessions that could not be read.
    pub lost: Vec<PathBuf>,
    /// The last ones of each folder.
    pub tests: Vec<testing::Piece>,
    /// The terminal apps, by session.
    pub apps: Vec<(String, tui::Piece)>,
    pub shells: Vec<(String, tui::Piece)>,
    pub debug: Vec<debug::Piece>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Told {
    /// The first one.
    Start(Start),
    /// `quiet` if only the conversation goes on. One that is not known yet is new.
    Session {
        update: Box<Update>,
        quiet: bool,
    },
    Gone(String),
    Spaces(Vec<Space>),
    Automations(Vec<Automation>),
    Tally {
        session: String,
        tally: Tally,
        /// Folder, path, lines added and removed.
        files: Vec<(PathBuf, String, usize, usize)>,
        branch: Option<String>,
    },
    News(News),
    /// What is new about the tests of a folder.
    Tests(testing::Piece),
    /// The same about the terminal app of a session. `None` if it was closed.
    App(String, Option<Box<tui::Piece>>),
    Shell(String, Option<Box<tui::Piece>>),
    Debug(Box<debug::Piece>),
    /// An agent wants something done on the computer of the person.
    Want(u64, Box<Want>),
    /// It does not any more.
    Unwant(u64),
    /// What this app asks the person about a session of another computer.
    Asks(String, Vec<Request>),
    /// Whatever ran on this computer before has ended, and what is told next runs there now.
    Anew(Host),
    /// What came of the request with this number.
    Answer(u64, Result<String, String>),
    /// From another computer.
    There(Host, Box<Told>),
    /// How the connection to one is.
    Link(Host, Link),
    /// A session or an automation there needs the key of an agent that was not used there from
    /// here. What the person wanted was not done.
    WantsKey(Host, String),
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

// ---- The server ----

/// What a server works with.
pub struct Parts {
    pub store: Arc<Store>,
    pub rules: Arc<RuleStore>,
    pub runtime: Arc<Runtime>,
    /// Ends after so much time without windows and without anything to do.
    pub rest: Option<Duration>,
}

/// What a server hears. The numbers tell the windows apart.
pub(crate) enum Heard {
    /// With the sessions whose transcript it has open, or none if it wants all of all.
    Came(u64, Option<Vec<String>>, UnboundedSender<Told>),
    /// The connection is lost. The window may come back.
    Left(u64),
    /// The second number is not 0 if somebody waits for the answer.
    Ask(u64, u64, Ask),
    /// Somebody is connected, or is not any more. Not all of them have a window.
    Connected(bool),
    /// Whether something would be lost if it were replaced by a newer one now.
    Needed(oneshot::Sender<bool>),
    End,
}

struct Window {
    out: UnboundedSender<Told>,
    looking: HashSet<String>,
    /// The sessions whose transcript it has. `None` is all.
    open: Option<HashSet<String>>,
}

struct Server {
    me: Weak<RefCell<Server>>,
    store: Arc<Store>,
    rules: Arc<RuleStore>,
    runtime: Arc<Runtime>,
    setup: Setup,
    sessions: Sessions,
    spaces: Vec<Space>,
    automations: Vec<Automation>,
    doings: Doings,
    windows: HashMap<u64, Window>,
    connections: usize,
    /// For windows that are not here now, and those for any with 0.
    kept: Vec<(u64, Told)>,
    /// Windows that want the transcript of a session.
    opening: Vec<(u64, String)>,
    alone: Instant,
    /// Copies of sessions whose agent does not know the conversation yet.
    copying: HashSet<String>,
    /// Sessions that were sent to their server, and when they had changed last.
    packed: HashMap<String, u64>,
    /// Sessions whose changes are being read for a quick review.
    reviewing: HashSet<String>,
    counted: HashSet<String>,
    tests: Arc<testing::Hub>,
    /// What the windows know of them.
    tested: HashMap<PathBuf, testing::Known>,
    /// The same for the terminal apps.
    shown: HashMap<String, tui::Known>,
    typed: HashMap<String, tui::Known>,
    debugged: debug::Known,
    pumps: HashMap<String, JoinHandle<()>>,
    /// Sessions that have changed, and whether that was more than their conversation.
    changed: Vec<(String, bool)>,
    /// Said after those, to all windows or to one.
    news: Vec<(Option<u64>, Told)>,
    /// Answers nobody has given.
    unanswered: Unanswered,
    /// The windows that were there know that something could not be saved.
    warned: bool,
}

type Unanswered = Rc<RefCell<Vec<(u64, u64)>>>;

/// An answer that somebody waits for. It is given in any case.
struct Reply {
    window: u64,
    number: u64,
    unanswered: Unanswered,
}

impl Reply {
    /// The answer goes out after everything that led to it.
    fn give(mut self, server: &mut Server, answer: Result<String, String>) {
        let number = std::mem::take(&mut self.number);
        if number > 0 {
            let answer = Told::Answer(number, answer);
            server.news.push((Some(self.window), answer));
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if self.number > 0 {
            let mut unanswered = self.unanswered.borrow_mut();
            unanswered.push((self.window, self.number));
        }
    }
}

/// Works until somebody ends it, or there is nothing left to do.
pub(crate) async fn run(parts: Parts, mut heard: UnboundedReceiver<Heard>) {
    let rest = parts.rest;
    let server = Server::open(parts);
    let ticking = server.clone();
    spawn_local(async move {
        loop {
            tokio::time::sleep(TICK).await;
            let mut server = ticking.borrow_mut();
            server.run_due();
            server.rest();
            server.save_late();
            server.tell();
        }
    });
    loop {
        let next = tokio::select! {
            next = heard.recv() => next,
            // Looks at this now and then, also if nobody says anything.
            () = tokio::time::sleep(rest.unwrap_or(TICK).min(TICK)), if rest.is_some() => {
                let mut server = server.borrow_mut();
                if server.is_busy() || server.automations.iter().any(|a| a.enabled) {
                    server.alone = Instant::now();
                } else if server.alone.elapsed() >= rest.unwrap_or_default()
                    && (!server.has_shells() || server.alone.elapsed() >= DAY)
                {
                    break;
                }
                continue;
            }
        };
        let mut server = server.borrow_mut();
        server.alone = Instant::now();
        match next {
            None | Some(Heard::End) => break,
            Some(Heard::Came(window, open, out)) => server.welcome(window, open, out),
            Some(Heard::Left(window)) => {
                server.windows.remove(&window);
                if let Some(person) = &server.runtime.person {
                    person.left(window);
                }
            }
            Some(Heard::Connected(true)) => server.connections += 1,
            Some(Heard::Connected(false)) => server.connections -= 1,
            Some(Heard::Needed(answer)) => drop(answer.send(server.is_busy() || server.has_shells())),
            Some(Heard::Ask(window, number, ask)) => {
                let unanswered = server.unanswered.clone();
                let reply = Reply {
                    window,
                    number,
                    unanswered,
                };
                server.hear(window, ask, reply);
            }
        }
        server.tell();
    }
    let mut server = server.borrow_mut();
    server.tests.kill_all();
    server.save();
}

impl Server {
    fn open(parts: Parts) -> Rc<RefCell<Self>> {
        let Parts {
            store,
            rules,
            runtime,
            rest: _,
        } = parts;
        let sessions = store.sessions().into_iter();
        let mut sessions: Vec<_> = sessions.map(|meta| Session::restore(meta, &store)).collect();
        let automations = read_or_keep(&store.root.join("automations.json")).unwrap_or_default();
        let spaces = store.spaces();
        for session in &mut sessions {
            // From now on only what changes is told.
            session.update();
        }
        let server = Rc::new_cyclic(|me| {
            RefCell::new(Self {
                me: me.clone(),
                store,
                rules,
                runtime,
                setup: Setup::default(),
                sessions: Sessions(sessions),
                spaces,
                automations,
                doings: Doings::default(),
                windows: HashMap::new(),
                connections: 0,
                kept: vec![],
                opening: vec![],
                alone: Instant::now(),
                copying: HashSet::new(),
                packed: HashMap::new(),
                reviewing: HashSet::new(),
                counted: HashSet::new(),
                tests: testing::Hub::new(),
                tested: HashMap::new(),
                shown: HashMap::new(),
                typed: HashMap::new(),
                debugged: debug::Known::default(),
                pumps: HashMap::new(),
                changed: vec![],
                news: vec![],
                unanswered: Unanswered::default(),
                warned: false,
            })
        });
        server.borrow().follow_tools();
        server.borrow().follow_screens(|server| &server.runtime.terminal_app);
        server.borrow().follow_screens(|server| &server.runtime.shells);
        server.borrow().follow_debugger();
        server
    }

    /// Runs something slow beside everything else, and then goes on with what came of it.
    fn later<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T) + 'static,
    ) {
        let me = self.me.clone();
        spawn_local(async move {
            let done = match spawn_blocking(work).await {
                Ok(done) => done,
                Err(error) => {
                    log::error!("{error}");
                    // Whoever waits for this learns that nothing comes of it.
                    drop(then);
                    if let Some(server) = me.upgrade() {
                        server.borrow_mut().tell();
                    }
                    return;
                }
            };
            if let Some(server) = me.upgrade() {
                let mut server = server.borrow_mut();
                then(&mut server, done);
                server.tell();
            }
        });
    }

    /// Goes on once none of these sessions runs any more, or after a while.
    fn once_idle(&self, ids: Vec<String>, then: impl FnOnce(&mut Self) + 'static) {
        let me = self.me.clone();
        spawn_local(async move {
            // An agent gets some seconds to stop, and then its files are noted.
            for _ in 0..300 {
                let Some(server) = me.upgrade() else { return };
                let running = |id: &String| {
                    let server = server.borrow();
                    server.sessions.find(id).is_some_and(|s| s.is_running())
                };
                if !ids.iter().any(running) {
                    break;
                }
                drop(server);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            if let Some(server) = me.upgrade() {
                let mut server = server.borrow_mut();
                then(&mut server);
                server.tell();
            }
        });
    }

    fn say(&mut self, news: News) {
        self.news.push((None, Told::News(news)));
    }

    /// A window is there, for the first time or again.
    fn welcome(&mut self, window: u64, open: Option<Vec<String>>, out: UnboundedSender<Told>) {
        // The others get this first, and the new one only what comes after its start.
        self.tell();
        // It knows no counts and no branches yet, also if they were told before.
        self.counted.clear();
        self.count_recent();
        let known: Vec<_> = self.sessions.iter().map(|s| s.meta.clone()).collect();
        let open: Option<HashSet<String>> = open.map(|open| open.into_iter().collect());
        if let Some(open) = &open {
            for session in self.sessions.0.iter_mut().filter(|s| open.contains(&s.meta.id)) {
                session.load(&self.store);
            }
        }
        let whole = |s: &Session| open.as_ref().is_none_or(|open| open.contains(&s.meta.id));
        let start = Start {
            sessions: (self.sessions.iter())
                .map(|session| match whole(session) {
                    true => session.everything(),
                    false => session.outline(),
                })
                .collect(),
            spaces: self.spaces.clone(),
            automations: self.automations.clone(),
            lost: self.store.unreadable(&known),
            tests: self.all_tests(),
            apps: all_screens(&self.runtime.terminal_app),
            shells: all_screens(&self.runtime.shells),
            debug: self.all_debug(),
        };
        let _ = out.send(Told::Start(start));
        // The others were told when it happened. If nobody was, `tell` does it.
        if let Some(text) = self.unsaved().filter(|_| self.warned) {
            let _ = out.send(Told::News(News::Message(Level::Warning, text)));
        }
        let mine = |(to, _): &mut (u64, Told)| *to == 0 || *to == window;
        for (_, told) in self.kept.extract_if(.., mine) {
            let _ = out.send(told);
        }
        if let Some(person) = &self.runtime.person {
            person.came(window, out.clone());
        }
        self.windows.insert(
            window,
            Window {
                out,
                looking: HashSet::new(),
                open,
            },
        );
    }

    /// Whether somebody is connected, or an agent works or is about to.
    fn is_busy(&self) -> bool {
        let waits = |s: &Session| !s.meta.queue.is_empty() && !s.meta.queue_paused;
        !self.windows.is_empty()
            || self.connections > 0
            || !self.copying.is_empty()
            || !self.reviewing.is_empty()
            || self.tests.is_running()
            || self.runtime.terminal_app.as_ref().is_some_and(|hub| hub.is_running())
            || self.runtime.debugger.as_ref().is_some_and(|hub| !hub.running().is_empty())
            || self.sessions.iter().any(|s| {
                s.is_needed() || s.is_live() && waits(s) || s.unsaved().is_some()
            })
    }

    fn has_shells(&self) -> bool {
        self.runtime.shells.as_ref().is_some_and(|hub| hub.is_running())
    }

    fn is_looking(&self, id: &str) -> bool {
        self.windows.values().any(|w| w.looking.contains(id))
    }

    fn message(&mut self, level: Level, text: impl Into<String>) {
        self.say(News::Message(level, text.into()));
    }

    fn mark(&mut self, id: &str, loud: bool) {
        match self.changed.iter_mut().find(|(known, _)| known == id) {
            Some((_, known)) => *known |= loud,
            None => self.changed.push((id.into(), loud)),
        }
    }

    /// Sends everything that is new.
    fn tell(&mut self) {
        self.warn_unsaved();
        for (id, loud) in std::mem::take(&mut self.changed) {
            if let Some(session) = self.sessions.find_mut(&id)
                && let Some(update) = session.update()
            {
                for window in self.windows.values() {
                    let whole = window.open.as_ref().is_none_or(|open| open.contains(&id));
                    let update = match whole {
                        true => Some(update.clone()),
                        false => update.without_items(),
                    };
                    if let Some(update) = update {
                        let _ = window.out.send(Told::Session {
                            update: Box::new(update),
                            quiet: !loud,
                        });
                    }
                }
            }
        }
        for (window, id) in std::mem::take(&mut self.opening) {
            let session = self.sessions.find(&id);
            let window = self.windows.get_mut(&window);
            let open = window.and_then(|w| Some((w.open.as_mut()?, &w.out)));
            if let (Some(session), Some((open, out))) = (session, open)
                && open.insert(id)
            {
                let _ = out.send(Told::Session {
                    update: Box::new(session.everything()),
                    quiet: false,
                });
            }
        }
        for (window, number) in self.unanswered.borrow_mut().drain(..) {
            let answer = Told::Answer(number, Err("It was stopped.".into()));
            self.news.push((Some(window), answer));
        }
        for (window, told) in std::mem::take(&mut self.news) {
            match window {
                Some(id) => match self.windows.get(&id) {
                    Some(window) => drop(window.out.send(told)),
                    None => self.keep_for(id, told),
                },
                None if self.windows.is_empty() => {
                    use News::{Message, Refused, Unsent};
                    if let Told::News(Message(..) | Refused(..) | Unsent(..)) = told {
                        self.keep_for(0, told);
                    }
                }
                None => {
                    for window in self.windows.values() {
                        let _ = window.out.send(told.clone());
                    }
                }
            }
        }
    }

    fn keep_for(&mut self, window: u64, told: Told) {
        self.kept.push((window, told));
        let extra = self.kept.len().saturating_sub(KEPT);
        self.kept.drain(..extra);
    }

    /// Runs `change` on a session together with the store it is saved to.
    fn with<R>(&mut self, id: &str, change: impl FnOnce(&mut Session, &Store) -> R) -> Option<R> {
        let session = self.sessions.find_mut(id)?;
        let result = change(session, &self.store);
        self.mark(id, true);
        Some(result)
    }

    fn insert(&mut self, session: Session) {
        self.mark(&session.meta.id, true);
        self.sessions.0.insert(0, session);
    }

    /// The agent with its key, ready to run.
    fn runnable(&self, id: &str) -> Option<Agent> {
        let mut agent = self.setup.agents.iter().find(|a| a.id == id)?.clone();
        agent.api_key = self.setup.keys.get(id).cloned();
        Some(agent)
    }

    fn hear(&mut self, window: u64, ask: Ask, reply: Reply) {
        if let Some(person) = &self.runtime.person {
            use Do::{Answer, Implement, SendNow, Submit};
            match &ask {
                Ask::To(id, Submit { .. } | SendNow(_) | Answer { .. } | Implement) => {
                    person.spoke(window, Some(id));
                }
                Ask::Create(..) => person.spoke(window, None),
                _ => {}
            }
        }
        match ask {
            Ask::Offer(tools) => {
                if let Some(person) = &self.runtime.person {
                    person.offer(window, tools);
                }
            }
            Ask::Gave(number, gave) => {
                if let Some(person) = &self.runtime.person {
                    person.gave(window, number, gave);
                }
            }
            Ask::Setup(mut setup) => {
                // Another computer only sends the keys that it needs here. An empty one is gone.
                if self.windows.get(&window).is_some_and(|w| w.open.is_some()) {
                    for (agent, key) in std::mem::take(&mut self.setup.keys) {
                        setup.keys.entry(agent).or_insert(key);
                    }
                    setup.keys.retain(|_, key| !key.is_empty());
                }
                if let Some(hub) = &self.runtime.terminal_app {
                    hub.set_light(setup.light);
                }
                self.setup = setup;
            }
            Ask::Looking(ids) => {
                if let Some(window) = self.windows.get_mut(&window) {
                    window.looking = ids;
                }
            }
            Ask::To(id, Do::Open) => {
                self.with(&id, |s, store| s.load(store));
                self.opening.push((window, id.clone()));
                reply.give(self, Ok(id));
            }
            Ask::To(id, what) => self.act(&id, what, reply),
            Ask::Create(new, prompt) => {
                self.create(*new, prompt, move |this, created| {
                    if let (Some(person), Ok(id)) = (&this.runtime.person, &created) {
                        person.spoke(window, Some(id));
                    }
                    reply.give(this, created)
                })
            }
            Ask::Renew(agent) => self.renew(&agent),
            Ask::CloseIdle => {
                let idle = self.sessions.iter().filter(|s| !s.is_needed());
                self.close_all(idle.map(|s| s.meta.id.clone()).collect());
            }
            Ask::Restart(agents) => {
                let mine = |s: &&Session| agents.contains(&s.meta.agent) && !s.is_running();
                let mine = self.sessions.iter().filter(mine).map(|s| s.meta.id.clone());
                self.close_all(mine.collect());
            }
            Ask::Distrust(dir) => self.distrust(&dir),
            Ask::TakeWorktree(tree, shelve, visit) => self.take_worktree(tree, shelve, visit),
            Ask::Automation(mut job) => {
                match self.automations.iter_mut().find(|a| a.id == job.id) {
                    Some(old) => {
                        // It may have run while the form was open.
                        job.last_run = old.last_run;
                        job.last_session = old.last_session.clone();
                        *old = job;
                    }
                    None => self.automations.push(job),
                }
                self.save_automations();
            }
            Ask::DropAutomation(id) => {
                self.automations.retain(|a| a.id != id);
                self.save_automations();
            }
            Ask::RunAutomation(id) => self.run_automation(&id),
            Ask::AddSpace(dir) => drop(self.space_for(&dir)),
            Ask::RenameSpace(id, name) => {
                let space = self.spaces.iter_mut().find(|s| s.id == id);
                if let Some(space) = space.filter(|_| !name.trim().is_empty()) {
                    space.name = name.trim().into();
                }
                self.save_spaces();
            }
            Ask::FoldSpace(id, folded) => {
                if let Some(space) = self.spaces.iter_mut().find(|s| s.id == id) {
                    space.collapsed = folded;
                }
                self.save_spaces();
            }
            Ask::DropSpace(id) => {
                // Only the grouping goes away; sessions and files stay.
                self.spaces.retain(|s| s.id != id);
                self.save_spaces();
                let own = |s: &&Session| s.meta.space.as_ref() == Some(&id);
                let own = self.sessions.iter().filter(own);
                for session in own.map(|s| s.meta.id.clone()).collect::<Vec<_>>() {
                    self.with(&session, |s, store| {
                        s.meta.space = None;
                        s.save_meta(store);
                    });
                }
            }
            Ask::Pack(id) => self.pack(id, reply),
            Ask::Adopt(id) => self.adopt(id, reply),
            Ask::Moved(id) => self.moved(id, reply),
            Ask::BringSpace(space) => self.bring_space(space),
            Ask::LeaveSpaces(host) => self.leave_spaces(&host),
            Ask::Test(folder, command) => self.test(&folder, &command, reply),
            Ask::StopTests(folder) => self.tests.stop(&folder),
            Ask::Shell(folder, name, what) => self.shell(&folder, &name, what, reply),
            Ask::Debug(place, wish) => self.debug(place, *wish, reply),
            Ask::Did(doing) => self.doings.add(doing),
            Ask::Wrote(path) => {
                let near = self.sessions.iter().filter(|s| {
                    let folders = s.meta.folders();
                    let of = folders.iter().any(|dir| path.starts_with(dir));
                    of && !s.is_running() && !s.meta.archived
                });
                // More would only be old conversations in the same folder.
                let near = near.take(4).map(|s| s.meta.id.clone());
                for id in near.collect::<Vec<_>>() {
                    self.count(&id);
                }
            }
        }
    }

    fn act(&mut self, id: &str, what: Do, reply: Reply) {
        match what {
            Do::Open => {}
            Do::Submit {
                prompt,
                when,
                terminal,
            } => self.send(id, prompt, when, terminal),
            Do::Answer {
                request,
                answer,
                remember,
            } => self.answer(id, &request, answer, remember),
            Do::Stop => drop(self.with(id, |s, store| s.stop(store))),
            Do::StopAll => drop(self.with(id, |s, store| s.stop_all(store))),
            Do::StopTask(task) => drop(self.with(id, |s, _| s.stop_task(task))),
            Do::MoveTask(task) => drop(self.with(id, |s, _| s.move_task(task))),
            Do::SendNow(queued) => self.send_now(id, &queued),
            Do::Edit(queued) => self.edit_queued(id, queued.as_ref()),
            Do::Unqueue(queued) => drop(self.with(id, |s, store| {
                if let Some(at) = place(s, &queued) {
                    s.unqueue(at);
                    s.save_meta(store);
                }
            })),
            Do::ResumeQueue => self.resume_queue(id),
            Do::Limit(limit) => self.raise_limit(id, limit),
            Do::Implement => self.implement(id),
            Do::DropGoal => drop(self.with(id, |s, store| s.drop_goal(store))),
            Do::Mode(mode) => drop(self.with(id, |s, store| s.set_mode(mode, store))),
            Do::AgentMode(mode) => drop(self.with(id, |s, store| s.set_agent_mode(mode, store))),
            Do::AgentOption(option, value) => {
                self.with(id, |s, store| s.set_agent_option(option, value, store));
            }
            Do::Server(name, on) => drop(self.with(id, |s, _| s.set_server(&name, on))),
            Do::Models {
                model,
                team,
                tuning,
            } => drop(self.with(id, |s, store| {
                s.set_tuning(tuning, store);
                if model.is_some() || team == Team::Single {
                    s.set_model(model, store);
                }
                if team != Team::Single {
                    s.set_team(team, store);
                }
            })),
            Do::Tuning(tuning) => drop(self.with(id, |s, store| s.set_tuning(tuning, store))),
            Do::Rename(title) => drop(self.with(id, |s, store| s.rename(title, store))),
            Do::Folder(folder) => self.change(id, |meta| meta.folder = folder),
            Do::Unread(unread) => self.change(id, |meta| meta.unread = unread),
            Do::Done(done) => self.set_done(id, done),
            Do::Pull(badge) => self.change(id, |meta| meta.pull = badge),
            Do::Together(on) => {
                for id in self.sessions.rivals(id).iter().chain([&id.to_owned()]) {
                    self.change(id, |meta| {
                        if let Some(arena) = &mut meta.arena {
                            arena.together = on;
                        }
                    });
                }
            }
            Do::LeaveArena => self.change(id, |meta| meta.arena = None),
            Do::Keep => self.keep(id),
            Do::AddFolder(dir) => self.add_folder(id, dir),
            Do::DropFolder(dir) => self.drop_folder(id, &dir),
            Do::Count => self.count(id),
            Do::App(what) => self.app(id, what, reply),
            Do::Accept => self.accept(id),
            Do::AcceptShown(dir, tree) => self.accept_shown(id, dir, tree),
            Do::AcceptSome(dir, what) => self.accept_some(id, dir, what),
            Do::Checkpoint(name) => self.checkpoint(id, name),
            Do::ForgetCheckpoint(gone) => {
                self.change(id, |meta| meta.checkpoints.retain(|c| *c != gone))
            }
            Do::Revert(folders) => {
                self.with(id, |s, store| s.stop(store));
                let own = id.to_owned();
                self.once_idle(vec![id.into()], move |this| {
                    this.put_back(&own, Back::Folders(folders))
                });
            }
            Do::PutBack(what) => self.put_back(id, what),
            Do::Review(model) => self.quick_review(id, model),
            Do::Problems(problems) => {
                let told = self.tell_problems(id, problems);
                let answer = if told { "told" } else { "" };
                reply.give(self, Ok(answer.into()));
            }
            Do::Duplicate => {
                let copy = self.duplicate(id);
                reply.give(self, copy.ok_or_else(String::new));
            }
            Do::SideChat => {
                let side = self.side_chat(id);
                reply.give(self, side.ok_or_else(String::new));
            }
            Do::Delete => self.delete(id),
        }
    }

    /// Changes what is saved about a session.
    fn change(&mut self, id: &str, change: impl FnOnce(&mut SessionMeta)) {
        self.with(id, |s, store| {
            change(&mut s.meta);
            s.save_meta(store);
        });
    }

    fn close_all(&mut self, ids: Vec<String>) {
        for id in ids {
            self.with(&id, |s, _| s.close());
        }
    }

    /// Running agents of this kind start again with their next turn, so that they notice what
    /// has changed.
    fn renew(&mut self, id: &str) {
        let mut busy = false;
        for session in self.sessions.0.iter_mut().filter(|s| s.meta.agent == id) {
            busy |= session.renew();
        }
        if busy {
            let name = self.setup.agents.iter().find(|a| a.id == id);
            let name = name.map_or(id, |a| &a.name);
            let text = format!("{name} is working. What you changed counts from its next turn.");
            self.message(Level::Info, text);
        }
    }

    fn distrust(&mut self, dir: &Path) {
        if let Err(error) = self.store.set_trusted(dir, false) {
            return self.message(Level::Error, format!("{error:#}"));
        }
        let near = self.sessions.iter().filter(|s| s.meta.project() == dir);
        let (busy, idle): (Vec<_>, Vec<_>) = near.partition(|s| s.is_working());
        let busy = !busy.is_empty();
        // Their agents start again with the next message.
        self.close_all(idle.iter().map(|s| s.meta.id.clone()).collect());
        if busy {
            let text =
                "An agent at work there keeps its hooks and servers. Stop it if it should not.";
            self.message(Level::Warning, text);
        }
    }

    // ---- Spaces ----

    /// The space for a folder, created on first use.
    fn space_for(&mut self, dir: &Path) -> String {
        if let Some(space) = self.spaces.iter().find(|s| s.dir == dir) {
            return space.id.clone();
        }
        let id = SessionMeta::default().id;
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

    fn save_spaces(&mut self) {
        if let Err(error) = self.store.save_spaces(&self.spaces) {
            log::error!("spaces: {error:#}");
        }
        self.news.push((None, Told::Spaces(self.spaces.clone())));
    }

    // ---- What happens by itself ----

    fn save_automations(&mut self) {
        let file = self.store.root.join("automations.json");
        if let Err(error) = write_json(&file, &self.automations) {
            self.message(Level::Error, format!("{error:#}"));
        }
        let told = Told::Automations(self.automations.clone());
        self.news.push((None, told));
    }

    /// Ends the processes of agents that have had nothing to do for long. The next message
    /// starts them again.
    fn rest(&mut self) {
        let old = now().saturating_sub(IDLE);
        let idle = self.sessions.iter().filter(|s| {
            let seen = self.is_looking(&s.meta.id);
            s.is_live() && !s.is_needed() && s.meta.updated < old && !seen
        });
        self.close_all(idle.map(|s| s.meta.id.clone()).collect());
    }

    fn run_due(&mut self) {
        let now = now();
        // One at a time: what still works on the last run would only get in its way.
        let busy = |job: &Automation| {
            let last = job.last_session.as_ref();
            let last = last.and_then(|id| self.sessions.find(id));
            last.is_some_and(Session::is_running)
        };
        let due = self.automations.iter();
        let due = due.filter(|a| a.is_due(now) && !busy(a));
        for id in due.map(|a| a.id.clone()).collect::<Vec<_>>() {
            self.run_automation(&id);
        }
    }

    fn run_automation(&mut self, id: &str) {
        let Some(job) = self.automations.iter_mut().find(|a| a.id == id) else {
            return;
        };
        job.last_run = now();
        let job = job.clone();
        self.save_automations();
        let new = NewSession {
            dir: job.dir,
            agent: job.agent,
            mode: job.mode,
            place: match job.worktree {
                true => Place::NewWorktree,
                false => Place::Local,
            },
            ..NewSession::default()
        };
        let (id, name) = (job.id, job.name);
        self.create(new, job.prompt.into(), move |this, created| {
            let error = created.as_ref().err().cloned();
            let job = this.automations.iter_mut().find(|a| a.id == id);
            if let Some(job) = job {
                job.error = error.clone();
                job.last_session = created.as_ref().ok().cloned().or(job.last_session.take());
            }
            this.save_automations();
            if let Ok(session) = created {
                this.with(&session, |s, store| s.rename(name.clone(), store));
            }
            if let Some(error) = error {
                let text = format!("The automation {name} did not start: {error}");
                this.message(Level::Error, text);
            }
        });
    }

    fn save(&mut self) {
        let open = |s: &&mut Session| s.is_live() || s.unsaved().is_some();
        for session in self.sessions.0.iter_mut().filter(open) {
            session.flush(&self.store);
        }
    }

    /// Tries again to write what could not be written.
    fn save_late(&mut self) {
        for session in self.sessions.0.iter_mut().filter(|s| s.unsaved().is_some()) {
            session.flush(&self.store);
        }
        if self.warned && self.sessions.iter().all(|s| s.unsaved().is_none()) {
            self.warned = false;
            self.message(Level::Info, "Everything is saved again.");
        }
    }

    /// What a person has to know while something is not saved.
    fn unsaved(&self) -> Option<String> {
        let error = self.sessions.iter().find_map(Session::unsaved)?;
        Some(format!(
            "A session could not be saved: {error}. What is new in it will be lost if debil ends now. \
             Saving is tried again by itself. If the disk is full, make some room."
        ))
    }

    /// Says once that something could not be saved, until it is. Without a window it waits.
    fn warn_unsaved(&mut self) {
        if self.warned || self.windows.is_empty() {
            return;
        }
        if let Some(text) = self.unsaved() {
            self.warned = true;
            self.message(Level::Warning, text);
        }
    }
}

/// Where a message is in the queue now.
fn place(session: &Session, queued: &Queued) -> Option<usize> {
    let same = |at: usize| (session.meta.queue.get(at)).is_some_and(|p| p.text == queued.text);
    match same(queued.at) {
        true => Some(queued.at),
        false => (0..session.meta.queue.len()).find(|at| same(*at)),
    }
}

/// Another computer, unless it is this one.
fn far(meta: &SessionMeta) -> Option<host::Host> {
    host::of(&meta.cwd)
}
