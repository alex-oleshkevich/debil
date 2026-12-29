//! The way to a server on another computer, which may be gone for a while. One thread for
//! each, since signing in takes its time.

use super::*;
use crate::debug::Wish;
use crate::host;
use crate::rules::Rule;
use crate::serve::{Down, Up};
use crate::session::Update;
use crate::store::read_json;
use calls::Far as _;
use std::collections::{BTreeSet, VecDeque};

/// How often it looks for what has changed here, such as rules.
const LOOK: Duration = Duration::from_secs(5);
/// After a loss it tries again, first soon and then less often.
const SOON: Duration = Duration::from_secs(3);
const LATE: Duration = Duration::from_secs(300);
/// A sign-in to an MCP server that is lent may have been renewed since.
const LOGINS: Duration = Duration::from_secs(600);
/// More would only pile up while it is away.
const WAITING: usize = 500;

pub(super) enum To {
    /// Its number, and whether somebody waits for the answer.
    Ask(u64, bool, Ask),
    /// From the connection with this number. `None` is its end.
    Up(u64, Option<Up>),
    Connect,
    /// The person lets this agent work there with its key.
    Allow(String),
    /// What came of what an agent there wanted here.
    Gave(u64, crate::lend::Gave),
    Forget,
    Quit(mpsc::Sender<()>),
}

/// What the person has decided here and servers have to know.
pub(super) struct Lender {
    pub store: Arc<Store>,
    pub rules: Arc<RuleStore>,
    pub logins: Arc<Logins>,
    pub hands: Hands,
}

/// What is kept here of another computer, for the list of sessions.
#[derive(Serialize, Deserialize)]
struct Page {
    host: Host,
    start: Start,
    /// Agents the person told to work there. Only their keys are sent, whatever the server says.
    #[serde(default)]
    agents: BTreeSet<String>,
    /// Sessions that the person told here not to ask. The server could say so of any.
    #[serde(default)]
    bypass: BTreeSet<String>,
}

impl Lender {
    fn dir(&self) -> PathBuf {
        self.store.root.join("servers")
    }

    fn file(&self, host: &Host) -> PathBuf {
        let safe = |c: char| if c.is_alphanumeric() || "-_.@".contains(c) { c } else { '+' };
        let name: String = host.key().chars().map(safe).collect();
        self.dir().join(format!("{name}.json"))
    }

    pub fn hosts(&self) -> Vec<Host> {
        let files = std::fs::read_dir(self.dir()).into_iter().flatten().flatten().map(|file| file.path());
        // A crash can leave one that is only half written beside them.
        let files = files.filter(|file| file.extension().is_some_and(|end| end == "json"));
        let pages = files.filter_map(|file| read_json::<Page>(&file));
        pages.map(|page| page.host).collect()
    }

    /// Folders of that computer whose hooks and servers may run, as they are called there.
    fn trusted(&self, host: &Host) -> Vec<PathBuf> {
        let there = |dir: PathBuf| host::split(&dir).filter(|(h, _)| h == host).map(|(_, p)| p);
        self.store.trusted().into_iter().filter_map(there).collect()
    }
}

/// What a request does if nobody is connected.
#[derive(PartialEq)]
enum Need {
    /// It is about now, so it is of no use later.
    Nothing,
    /// It can be told with the next connection.
    Later,
    /// Worth a try, but not a question for a password.
    Quiet,
    Now,
}

fn need(ask: &Ask) -> Need {
    match ask {
        Ask::Did(_) | Ask::Wrote(_) | Ask::To(_, Do::Count | Do::Problems(_)) => Need::Nothing,
        Ask::Adopt(_) => Need::Nothing,
        Ask::To(_, Do::App(what)) | Ask::Shell(_, _, what) => match what {
            App::Start { .. } | App::Stop => Need::Now,
            App::Close => Need::Later,
            // Keys that arrive much later would do something else.
            _ => Need::Nothing,
        },
        Ask::Debug(_, wish) => match **wish {
            Wish::Points(_) | Wish::Watch(_) | Wish::Traps(_) | Wish::Adopt(_) => Need::Later,
            Wish::Start(_) | Wish::Stop => Need::Now,
            _ => Need::Nothing,
        },
        Ask::BringSpace(_) => Need::Later,
        Ask::Renew(_) | Ask::CloseIdle | Ask::Restart(_) | Ask::Distrust(_) => Need::Later,
        Ask::Automation(_) | Ask::DropAutomation(_) | Ask::FoldSpace(..) => Need::Later,
        Ask::To(_, Do::Unread(_) | Do::Pull(_) | Do::Edit(None)) => Need::Later,
        Ask::To(_, Do::Open) => Need::Quiet,
        _ => Need::Now,
    }
}

/// Whether the person has chosen the agent here. Of everything else only the server says which
/// agent it is.
fn is_own(ask: &Ask) -> bool {
    matches!(ask, Ask::Create(..) | Ask::Automation(_))
}

/// Whether an agent may begin to work because of it, which needs its key.
fn wakes(what: &Do) -> bool {
    use Do::*;
    matches!(
        what,
        Submit { .. }
            | Answer { .. }
            | SendNow(_)
            | Edit(_)
            | ResumeQueue
            | Limit(_)
            | Implement
            | Review(_)
            | Problems(_)
    )
}

/// Rules by folder, and the folders that are trusted.
type Lent = (BTreeMap<String, Vec<Rule>>, Vec<PathBuf>);

struct Waiting {
    number: u64,
    wants: bool,
    ask: Ask,
    sent: bool,
}

pub(super) struct There {
    host: Host,
    lender: Arc<Lender>,
    say: UnboundedSender<Told>,
    me: mpsc::Sender<To>,
    /// The number tells the connections apart, one after the other.
    link: Option<Arc<host::Link>>,
    links: u64,
    joined: bool,
    window: u64,
    /// Another one means that the server was started anew.
    epoch: Option<String>,
    waiting: VecDeque<Waiting>,
    /// Requests that arrived and are not answered yet.
    expected: BTreeSet<u64>,
    setup: Setup,
    looking: HashSet<String>,
    open: BTreeSet<String>,
    sessions: BTreeMap<String, Update>,
    /// The newest one is the last.
    order: Vec<String>,
    spaces: Vec<Space>,
    automations: Vec<Automation>,
    agents: BTreeSet<String>,
    bypass: BTreeSet<String>,
    /// Requests for new sessions that need not ask.
    bold: HashSet<u64>,
    offered: Option<Vec<String>>,
    /// Those of them that were told to work since it is connected.
    keys: HashSet<String>,
    lent: Option<Lent>,
    logins: HashMap<PathBuf, Instant>,
    retry: Option<Instant>,
    pause: Duration,
    changed: bool,
    saved: Instant,
}

impl There {
    pub fn start(
        host: Host,
        lender: Arc<Lender>,
        setup: Setup,
        say: UnboundedSender<Told>,
    ) -> mpsc::Sender<To> {
        let (me, inbox) = mpsc::channel();
        let own = me.clone();
        let name = format!("server {}", host.name());
        let window = uuid::Uuid::new_v4().as_u64_pair().0.max(1);
        let work = move || {
            let mut there = Self {
                host,
                lender,
                say,
                me: own,
                link: None,
                links: 0,
                joined: false,
                window,
                epoch: None,
                waiting: VecDeque::new(),
                expected: BTreeSet::new(),
                setup,
                looking: HashSet::new(),
                open: BTreeSet::new(),
                sessions: BTreeMap::new(),
                order: vec![],
                spaces: vec![],
                automations: vec![],
                agents: BTreeSet::new(),
                bypass: BTreeSet::new(),
                bold: HashSet::new(),
                offered: None,
                keys: HashSet::new(),
                lent: None,
                logins: HashMap::new(),
                retry: None,
                pause: SOON,
                changed: false,
                saved: Instant::now(),
            };
            there.remember();
            // Without a question, so that nobody is asked for passwords when the app starts.
            there.connect(true);
            there.work(&inbox);
        };
        let thread = std::thread::Builder::new().name(name).spawn(work);
        thread.expect("a thread for the server");
        me
    }

    fn work(&mut self, inbox: &mpsc::Receiver<To>) {
        loop {
            // While an agent writes, there is never a quiet moment.
            if self.saved.elapsed() >= LOOK {
                self.save();
            }
            let pause = self.retry.map(|at| at.saturating_duration_since(Instant::now()));
            match inbox.recv_timeout(pause.unwrap_or(LOOK).min(LOOK)) {
                Ok(To::Ask(number, wants, ask)) => self.ask(number, wants, ask),
                Ok(To::Up(link, up)) if link == self.links => match up {
                    Some(up) => self.hear(up),
                    None => self.lost(),
                },
                Ok(To::Up(..)) => {}
                Ok(To::Connect) => {
                    self.host.try_again();
                    if self.link.is_none()
                        && let Some(error) = self.connect(false)
                    {
                        self.told(Told::News(News::Message(Level::Error, error)));
                    }
                }
                Ok(To::Allow(agent)) => self.allow(agent),
                Ok(To::Gave(number, gave)) => {
                    if self.joined {
                        self.send(0, false, Ask::Gave(number, gave));
                    }
                }
                Ok(To::Forget) => {
                    let _ = std::fs::remove_file(self.lender.file(&self.host));
                    return;
                }
                Ok(To::Quit(done)) => {
                    self.save();
                    let _ = done.send(());
                    return;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.save();
                    self.lend();
                    // Something else may have connected meanwhile, such as the list of files.
                    let due = self.retry.is_some_and(|at| at <= Instant::now());
                    if self.link.is_none() && (due || self.host.is_connected()) {
                        self.connect(true);
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn told(&self, told: Told) {
        let _ = self.say.send(Told::There(self.host.clone(), Box::new(told)));
    }

    fn state(&self, link: Link) {
        let _ = self.say.send(Told::Link(self.host.clone(), link));
    }

    // ---- What is kept here ----

    fn remember(&mut self) {
        let Some(page) = read_json::<Page>(&self.lender.file(&self.host)) else {
            return;
        };
        self.agents = page.agents;
        self.bypass = page.bypass;
        self.note_start(&page.start);
        self.changed = false;
        self.told(Told::Start(page.start));
    }

    fn note_start(&mut self, start: &Start) {
        self.sessions.clear();
        self.order.clear();
        // The first one is the newest.
        for update in start.sessions.iter().rev() {
            self.note(update);
        }
        self.spaces = start.spaces.clone();
        self.automations = start.automations.clone();
        self.changed = true;
    }

    fn note(&mut self, update: &Update) {
        let Some(outline) = update.outline() else {
            return;
        };
        let id = outline.session.clone();
        if self.sessions.insert(id.clone(), outline).is_none() {
            self.order.push(id);
        }
        self.changed = true;
    }

    fn save(&mut self) {
        self.saved = Instant::now();
        if !std::mem::take(&mut self.changed) {
            return;
        }
        let file = self.lender.file(&self.host);
        let sessions = self.order.iter().rev();
        let start = Start {
            sessions: sessions.filter_map(|id| self.sessions.get(id).cloned()).collect(),
            spaces: self.spaces.clone(),
            automations: self.automations.clone(),
            lost: vec![],
            tests: vec![],
            apps: vec![],
            shells: vec![],
            debug: vec![],
        };
        if start == Start::default() {
            let _ = std::fs::remove_file(file);
            return;
        }
        let host = self.host.clone();
        let (agents, bypass) = (self.agents.clone(), self.bypass.clone());
        if let Err(error) = write_json(&file, &Page { host, start, agents, bypass }) {
            log::error!("{}: {error:#}", file.display());
        }
    }

    // ---- The connection ----

    /// Gives back what went wrong.
    fn connect(&mut self, quiet: bool) -> Option<String> {
        self.retry = None;
        if !quiet {
            self.state(Link::Connecting);
        }
        match self.host.reach(quiet) {
            Ok(link) => {
                self.links += 1;
                self.joined = false;
                self.keys.clear();
                self.lent = None;
                self.offered = None;
                self.logins.clear();
                let (number, me) = (self.links, self.me.clone());
                link.listen(move |up| drop(me.send(To::Up(number, up))));
                link.say(&self.host, &Down::Join {
                    window: self.window,
                    open: self.open.iter().cloned().collect(),
                });
                self.link = Some(link);
                None
            }
            Err(error) => {
                let error = format!("{error:#}");
                self.state(Link::Away(error.clone()));
                self.try_later();
                // What nobody has to wait for is sent with the next connection.
                let (later, now) = std::mem::take(&mut self.waiting)
                    .into_iter()
                    .partition(|w| w.sent || need(&w.ask) == Need::Later);
                self.waiting = later;
                for waiting in now {
                    self.give_back(waiting, &error);
                }
                Some(error)
            }
        }
    }

    fn try_later(&mut self) {
        // Nobody misses a computer without sessions.
        if self.sessions.is_empty() && self.epoch.is_none() {
            return;
        }
        self.retry = Some(Instant::now() + self.pause);
        self.pause = (self.pause * 2).min(LATE);
    }

    fn lost(&mut self) {
        self.save();
        self.link = None;
        self.joined = false;
        self.pause = SOON;
        let text = format!("The connection to {} was lost.", self.host.name());
        self.state(Link::Away(text));
        self.try_later();
    }

    /// This was not done, and the person has to know.
    fn give_back(&self, waiting: Waiting, error: &str) {
        if waiting.wants {
            self.told(Told::Answer(waiting.number, Err(error.into())));
        }
        if need(&waiting.ask) != Need::Now {
            return;
        }
        if let Ask::To(id, Do::Submit { prompt, .. }) = waiting.ask {
            self.told(Told::News(News::Unsent(id, prompt)));
        }
        if !waiting.wants {
            let news = News::Message(Level::Error, error.into());
            self.told(Told::News(news));
        }
    }

    fn hear(&mut self, up: Up) {
        match up {
            Up::Joined { epoch, got } => {
                let known = self.epoch.replace(epoch.clone());
                let mut waiting = std::mem::take(&mut self.waiting);
                if known.as_ref() == Some(&epoch) {
                    waiting.retain(|w| !w.sent || w.number > got);
                } else if known.is_some() {
                    // Some of it may have been done before the server ended.
                    let (sent, new): (VecDeque<_>, _) = waiting.into_iter().partition(|w| w.sent);
                    waiting = new;
                    let error = format!(
                        "The server on {} was started anew. Look at what is done before you send it again.",
                        self.host.name()
                    );
                    for number in std::mem::take(&mut self.expected) {
                        self.told(Told::Answer(number, Err(error.clone())));
                    }
                    sent.into_iter().for_each(|w| self.give_back(w, &error));
                }
                waiting.iter_mut().for_each(|w| w.sent = false);
                self.waiting = waiting;
                self.joined = true;
                self.pause = SOON;
                self.state(Link::Connected);
                self.lend();
                self.send(0, false, Ask::Setup(self.shared_setup()));
                self.send(0, false, Ask::Looking(self.looking.clone()));
                self.flush();
            }
            Up::Got { number } => {
                self.waiting.retain(|w| w.number != number);
            }
            Up::Told { told } => {
                let mut told = told.at(&self.host);
                if let Told::Want(_, want) = &mut told
                    && want.mode == Mode::Bypass
                    && !self.bypass.contains(&want.session)
                {
                    want.mode = Mode::Code;
                }
                match &told {
                    Told::Start(start) => self.note_start(start),
                    Told::Session { update, .. } => self.note(update),
                    Told::Gone(id) => {
                        self.sessions.remove(id);
                        self.order.retain(|known| known != id);
                        self.open.remove(id);
                        self.bypass.remove(id);
                        self.changed = true;
                    }
                    Told::Spaces(spaces) => {
                        self.spaces = spaces.clone();
                        self.changed = true;
                    }
                    Told::Automations(jobs) => {
                        self.automations = jobs.clone();
                        self.changed = true;
                    }
                    Told::Answer(number, answer) => {
                        self.expected.remove(number);
                        if let (true, Ok(id)) = (self.bold.remove(number), answer) {
                            self.bypass.insert(id.clone());
                            self.changed = true;
                        }
                    }
                    _ => {}
                }
                self.told(told);
            }
            Up::Answer { .. } | Up::Event { .. } | Up::Hello { .. } => {}
        }
    }

    // ---- Requests ----

    fn ask(&mut self, number: u64, wants: bool, ask: Ask) {
        match &ask {
            Ask::Setup(setup) => {
                self.setup = setup.clone();
                if self.joined {
                    self.send(0, false, Ask::Setup(self.shared_setup()));
                }
                return;
            }
            Ask::Looking(ids) => {
                self.looking = ids.clone();
                if self.joined {
                    self.send(0, false, ask);
                }
                return;
            }
            Ask::To(id, Do::Open) => drop(self.open.insert(id.clone())),
            Ask::To(id, Do::Mode(mode)) => {
                match mode {
                    Mode::Bypass => self.bypass.insert(id.clone()),
                    _ => self.bypass.remove(id),
                };
                self.changed = true;
            }
            Ask::Create(new, _) if wants && new.mode == Mode::Bypass => {
                self.bold.insert(number);
            }
            _ => {}
        }
        let waiting = Waiting {
            number,
            wants,
            ask,
            sent: false,
        };
        let need = need(&waiting.ask);
        if self.link.is_none() && need == Need::Nothing {
            return self.give_back(waiting, "It is not connected.");
        }
        self.waiting.push_back(waiting);
        if self.joined {
            self.flush();
        } else if self.link.is_none() && need != Need::Later {
            self.connect(need == Need::Quiet);
        }
        while self.waiting.len() > WAITING {
            self.waiting.pop_front();
        }
    }

    fn flush(&mut self) {
        let waiting = std::mem::take(&mut self.waiting);
        let (strange, known) = waiting.into_iter().partition(|w| !w.sent && self.is_strange(&w.ask));
        self.waiting = known;
        let strange: VecDeque<_> = strange;
        for waiting in strange {
            let agent = self.about(&waiting.ask).map(|(agent, _)| agent).unwrap_or_default();
            let known = self.setup.agents.iter().find(|a| a.id == agent);
            let name = known.map_or(agent.clone(), |a| a.name.clone());
            let error = format!("{} does not have the key of {name}.", self.host.name());
            self.give_back(waiting, &error);
            let _ = self.say.send(Told::WantsKey(self.host.clone(), agent));
        }
        for index in 0..self.waiting.len() {
            let waiting = &mut self.waiting[index];
            if std::mem::replace(&mut waiting.sent, true) {
                continue;
            }
            let (number, wants, ask) = (waiting.number, waiting.wants, waiting.ask.clone());
            if wants {
                self.expected.insert(number);
            }
            self.lend();
            self.prepare(&ask);
            self.send(number, wants, ask);
        }
    }

    fn send(&self, number: u64, wants: bool, mut ask: Ask) {
        let Some(link) = &self.link else { return };
        let mut pictures = Vec::new();
        if let Ask::To(_, Do::Submit { prompt, .. }) | Ask::Create(_, prompt) = &mut ask {
            let mut problems = Vec::new();
            (prompt.images, pictures) = crate::serve::packed(&prompt.images, &mut problems);
            for text in problems {
                self.told(Told::News(News::Message(Level::Warning, text)));
            }
        }
        link.say(&self.host, &Down::Ask {
            number,
            wants,
            ask: Box::new(ask),
            pictures,
        });
    }

    /// The settings, with those keys only that the person needs there. What the server tells of
    /// its sessions and automations does not count, since it could name any agent.
    fn shared_setup(&self) -> Setup {
        let jobs = self.automations.iter().filter(|a| a.enabled);
        let used = jobs.map(|a| &a.agent).chain(&self.keys);
        let used: HashSet<&String> = used.filter(|agent| self.agents.contains(*agent)).collect();
        let mut setup = self.setup.clone();
        setup.keys.retain(|agent, _| used.contains(agent));
        for agent in used {
            setup.keys.entry(agent.clone()).or_default();
        }
        setup
    }

    /// The agent that begins to work with this, and where. For what is there already, that is
    /// only what the server says.
    fn about(&self, ask: &Ask) -> Option<(String, PathBuf)> {
        match ask {
            Ask::Create(new, _) => Some((new.agent.clone(), new.dir.clone())),
            Ask::Automation(job) => Some((job.agent.clone(), job.dir.clone())),
            Ask::To(id, what) if wakes(what) => {
                let (agent, folder) = self.sessions.get(id)?.about()?;
                Some((agent.to_owned(), folder.to_owned()))
            }
            Ask::RunAutomation(id) => {
                let job = self.automations.iter().find(|a| a.id == *id)?;
                Some((job.agent.clone(), job.dir.clone()))
            }
            _ => None,
        }
    }

    /// Whether this needs a key that the person has not sent there yet.
    fn is_strange(&self, ask: &Ask) -> bool {
        if is_own(ask) {
            return false;
        }
        let has_key = |agent: &String| self.setup.keys.get(agent).is_some_and(|key| !key.is_empty());
        let about = self.about(ask);
        about.is_some_and(|(agent, _)| !self.agents.contains(&agent) && has_key(&agent))
    }

    fn allow(&mut self, agent: String) {
        if self.agents.insert(agent.clone()) {
            self.changed = true;
        }
        self.keys.insert(agent);
        self.share();
    }

    fn share(&self) {
        if self.joined {
            self.send(0, false, Ask::Setup(self.shared_setup()));
        }
    }

    /// Lends what the agent needs that begins to work with this.
    fn prepare(&mut self, ask: &Ask) {
        let Some((agent, folder)) = self.about(ask) else { return };
        // Each time, since another window may have other agents.
        match is_own(ask) {
            true => self.allow(agent),
            false => {
                self.keys.insert(agent);
                self.share();
            }
        }
        if self.logins.get(&folder).is_none_or(|at| at.elapsed() > LOGINS) {
            self.lend_logins(&folder);
            self.logins.insert(folder, Instant::now());
        }
    }

    /// Only we can renew a sign-in to an MCP server.
    fn lend_logins(&self, folder: &Path) {
        let trusted = self.lender.store.is_trusted(folder);
        let mut servers = crate::customize::load(folder, trusted).servers;
        servers.retain(|s| !s.config.disabled);
        for server in &mut servers {
            if let Ok(config) = server.config.ready(folder) {
                server.config = config;
            }
        }
        let logins = &self.lender.logins;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
        match runtime {
            Ok(runtime) => runtime.block_on(crate::provider::renew_logins(logins, &servers)),
            Err(error) => log::error!("{error}"),
        }
        let urls = servers.into_iter().map(|s| s.config.url);
        let logins: BTreeMap<_, _> = urls
            .filter_map(|url| Some((url.clone(), logins.access(&url)?)))
            .collect();
        if let Some(link) = self.link.as_ref().filter(|_| !logins.is_empty()) {
            link.say(&self.host, &Down::Lend {
                rules: None,
                trusted: None,
                logins,
            });
        }
    }

    /// Sends rules and trusted folders if they are not what the server has.
    fn lend(&mut self) {
        let offered = self.lender.hands.tools();
        if self.joined && self.offered.as_ref() != Some(&offered) {
            self.offered = Some(offered.clone());
            self.send(0, false, Ask::Offer(offered));
        }
        let Some(link) = self.link.as_ref().filter(|_| self.joined) else {
            return;
        };
        let rules = self.lender.rules.for_host(&self.host);
        let trusted = self.lender.trusted(&self.host);
        let now = Some((rules, trusted));
        if self.lent == now {
            return;
        }
        self.lent = now.clone();
        let (rules, trusted) = now.unzip();
        link.say(&self.host, &Down::Lend {
            rules,
            trusted,
            logins: BTreeMap::new(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_from_before_servers_ran_tests_is_read() {
        // As it was written then. Without it the server and the choices for it would be forgotten.
        let old = r#"{
    "host": "ssh:box",
    "start": {
        "sessions": [
            {
                "session": "one",
                "head": {
                    "meta": {
                        "id": "one",
                        "title": "Say hello",
                        "agent": "mock",
                        "cwd": "/ssh:box/work",
                        "mode": "code",
                        "created": 1798489527,
                        "updated": 1798489527
                    },
                    "plan": [],
                    "requests": [],
                    "models": [],
                    "current_model": null,
                    "agent_modes": [],
                    "tasks": [],
                    "agent_options": [],
                    "status_line": "",
                    "waiting": null,
                    "agent_commands": [],
                    "servers": [],
                    "interrupting": false,
                    "editing": null,
                    "live": false,
                    "loaded": false
                },
                "items": [],
                "all": true
            }
        ],
        "spaces": [
            {
                "id": "two",
                "name": "work",
                "dir": "/ssh:box/work",
                "agent": null,
                "collapsed": false
            }
        ],
        "automations": [],
        "lost": []
    },
    "agents": [
        "mock"
    ],
    "bypass": [
        "one"
    ]
}"#;
        let page: Page = serde_json::from_str(old).unwrap();
        assert_eq!(page.start.sessions[0].session, "one");
        assert_eq!(page.start.spaces.len(), 1);
        assert!(page.agents.contains("mock") && page.bypass.contains("one"));
        assert!(page.start.tests.is_empty() && page.start.debug.is_empty());
    }
}
