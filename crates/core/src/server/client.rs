//! The side of the window: the ways to the server in this process and to those on other
//! computers. Whoever asks need not know where a session is.

mod guests;
mod there;

use super::*;
use crate::calls;
use crate::host::Host;
use crate::oauth::Logins;
use crate::session::Update;
use serde::de::DeserializeOwned;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::mpsc;
use guests::{Guests, Hands};
use there::{Lender, There, To};
use tokio::sync::mpsc::unbounded_channel;

/// How long the app waits for everything to be saved when it quits.
const SAVE: Duration = Duration::from_secs(3);
/// The only window of the server in this process.
const OWN: u64 = 1;

/// How it stands with another computer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    Connecting,
    Connected,
    /// Agents go on there. Says why, or nothing if nobody has tried yet.
    Away(String),
}

/// What is known of a server on another computer.
struct Known {
    to: mpsc::Sender<To>,
    link: Link,
    sessions: HashSet<String>,
    spaces: Vec<Space>,
    automations: Vec<Automation>,
}

pub struct Client {
    here: UnboundedSender<Heard>,
    lines: bool,
    next: Cell<u64>,
    waiting: RefCell<HashMap<u64, oneshot::Sender<Result<String, String>>>>,
    saved: mpsc::Receiver<()>,
    say: UnboundedSender<Told>,
    lender: Arc<Lender>,
    setup: RefCell<Setup>,
    spaces: RefCell<Vec<Space>>,
    automations: RefCell<Vec<Automation>>,
    far: RefCell<BTreeMap<Host, Known>>,
    guests: Guests,
    /// The sessions of this computer.
    own: RefCell<HashSet<String>>,
    /// Sessions that are kept here though they work on another computer.
    old: RefCell<HashMap<String, Old>>,
    moving: RefCell<HashMap<String, Moving>>,
    /// Those that could not move. The next connection tries again.
    stay: RefCell<HashSet<String>>,
}

struct Old {
    agent: String,
    dir: PathBuf,
    /// A window shows its transcript.
    loaded: bool,
}

/// A session on its way to the server that works on it.
struct Moving {
    host: Host,
    /// The request that has to be answered first.
    step: u64,
    /// What was asked of it meanwhile.
    held: Vec<(u64, bool, Ask)>,
}

/// The computer whose own server has the sessions in this folder. Containers are on this
/// computer and lose what is in them when they are built again, so theirs are kept here.
pub fn server_of(path: &Path) -> Option<Host> {
    host::of(path).filter(|host| !host.is_container())
}

/// Who has to hear of something.
enum Way {
    Here,
    There(Host),
    /// What a person did is also news to old sessions, which are kept here.
    Both(Host),
    All,
}

impl Client {
    /// Starts a server in this process. With `lines` everything is sent as it would be to
    /// another computer, which shows what would not arrive there.
    pub fn here(parts: Parts, lines: bool) -> (Self, UnboundedReceiver<Told>) {
        let (here, heard) = unbounded_channel();
        let (say, told) = unbounded_channel();
        let (done, saved) = mpsc::channel();
        let hands = Hands::of(&parts.runtime);
        let lender = Arc::new(Lender {
            store: parts.store.clone(),
            rules: parts.rules.clone(),
            logins: parts.runtime.logins.clone(),
            hands: hands.clone(),
        });
        let guests = Guests::new(hands, parts.rules.clone(), &parts.runtime, say.clone());
        let (own, asks) = (say.clone(), here.clone());
        start(parts, heard, move || {
            let out = if lines { as_json(own) } else { own };
            let _ = asks.send(Heard::Came(OWN, None, out));
        }, move || {
            let _ = done.send(());
        });
        let client = Self {
            here,
            lines,
            next: Cell::new(1),
            waiting: RefCell::default(),
            saved,
            say,
            lender,
            setup: RefCell::default(),
            spaces: RefCell::default(),
            automations: RefCell::default(),
            far: RefCell::default(),
            guests,
            own: RefCell::default(),
            old: RefCell::default(),
            moving: RefCell::default(),
            stay: RefCell::default(),
        };
        (client, told)
    }

    /// Shows what was known of other computers, and connects to those that ask for nothing.
    pub fn reach(&self) {
        let old = self.old.borrow().values().filter_map(|old| server_of(&old.dir)).collect();
        for host in [self.lender.hosts(), old].concat() {
            self.meet(&host);
        }
    }

    /// Another computer the person works with.
    pub fn meet(&self, host: &Host) {
        if host.is_container() {
            return;
        }
        let mut far = self.far.borrow_mut();
        far.entry(host.clone()).or_insert_with(|| Known {
            to: There::start(
                host.clone(),
                self.lender.clone(),
                self.setup.borrow().clone(),
                self.say.clone(),
            ),
            link: Link::Away(String::new()),
            sessions: HashSet::new(),
            spaces: vec![],
            automations: vec![],
        });
    }

    /// Connects now. The person may be asked for a password.
    /// This agent may work there with its key from now on.
    pub fn lend_key(&self, host: &Host, agent: &str) {
        if let Some(known) = self.far.borrow().get(host) {
            let _ = known.to.send(To::Allow(agent.into()));
        }
    }

    pub fn connect(&self, host: &Host) {
        self.meet(host);
        if let Some(known) = self.far.borrow().get(host) {
            let _ = known.to.send(To::Connect);
        }
    }

    /// Takes everything of another computer out of the lists. Nothing is lost there.
    pub fn forget(&self, host: &Host) {
        if let Some(known) = self.far.borrow_mut().remove(host) {
            let _ = known.to.send(To::Forget);
            for id in known.sessions {
                self.guests.leave(&id);
                let _ = self.say.send(Told::Gone(id));
            }
        }
        let _ = self.say.send(Told::Spaces(self.spaces.borrow().clone()));
        let _ = (self.say).send(Told::Automations(self.automations.borrow().clone()));
    }

    /// Where a session is, if it is on another computer.
    pub fn host_of(&self, session: &str) -> Option<Host> {
        let far = self.far.borrow();
        let has = |(_, known): &(&Host, &Known)| known.sessions.contains(session);
        far.iter().find(has).map(|(host, _)| host.clone())
    }

    pub fn link(&self, host: &Host) -> Option<Link> {
        Some(self.far.borrow().get(host)?.link.clone())
    }

    /// The computers there are, by name.
    pub fn hosts(&self) -> Vec<Host> {
        self.far.borrow().keys().cloned().collect()
    }

    fn way(&self, ask: &Ask) -> Way {
        let place = |host: Option<Host>| host.map_or(Way::Here, Way::There);
        let far = self.far.borrow();
        let having = |has: &dyn Fn(&Known) -> bool| {
            let found = far.iter().find(|(_, known)| has(known));
            place(found.map(|(host, _)| host.clone()))
        };
        match ask {
            Ask::Setup(_) | Ask::Looking(_) => Way::All,
            Ask::Renew(_) | Ask::CloseIdle | Ask::Restart(_) => Way::All,
            Ask::To(id, _) => having(&|known| known.sessions.contains(id)),
            Ask::Create(new, _) => place(server_of(&new.dir)),
            Ask::Distrust(dir) | Ask::AddSpace(dir) => place(server_of(dir)),
            Ask::Test(dir, _) | Ask::StopTests(dir) => place(server_of(dir)),
            Ask::Debug(dir, _) | Ask::Shell(dir, ..) => place(server_of(dir)),
            Ask::TakeWorktree(tree, ..) => {
                let kept = self.old.borrow().values().any(|old| old.dir.starts_with(&tree.path));
                place(server_of(&tree.origin).filter(|_| !kept))
            }
            Ask::Automation(job) => place(server_of(&job.dir)),
            Ask::DropAutomation(id) | Ask::RunAutomation(id) => {
                having(&|known| known.automations.iter().any(|a| a.id == *id))
            }
            Ask::RenameSpace(id, _) | Ask::FoldSpace(id, _) | Ask::DropSpace(id) => {
                having(&|known| known.spaces.iter().any(|s| s.id == *id))
            }
            Ask::Did(doing) => server_of(doing.place()).map_or(Way::Here, Way::Both),
            // These are only sent to the one they are for.
            Ask::Pack(_) | Ask::Adopt(_) | Ask::Moved(_) => Way::Here,
            Ask::BringSpace(_) | Ask::LeaveSpaces(_) => Way::Here,
            Ask::Offer(_) | Ask::Gave(..) => Way::Here,
            Ask::Wrote(path) => server_of(path).map_or(Way::Here, Way::Both),
        }
    }

    fn send(&self, wanted: Option<oneshot::Sender<Result<String, String>>>, ask: Ask) {
        let number = self.number();
        let wants = wanted.is_some();
        if let Some(wanted) = wanted {
            self.waiting.borrow_mut().insert(number, wanted);
        }
        if let Ask::Setup(setup) = &ask {
            *self.setup.borrow_mut() = setup.clone();
        }
        if let Ask::Automation(job) = &ask {
            self.move_automation(job);
        }
        self.pass(number, wants, ask);
    }

    fn number(&self) -> u64 {
        self.next.replace(self.next.get() + 1)
    }

    fn pass(&self, number: u64, wants: bool, ask: Ask) {
        if let Ask::To(id, _) = &ask
            && let Some(moving) = self.moving.borrow_mut().get_mut(id)
        {
            return moving.held.push((number, wants, ask));
        }
        let way = self.way(&ask);
        if let (Way::There(_), Ask::To(id, what)) = (&way, &ask)
            && self.is_for_guests(id, what)
        {
            if wants {
                let _ = self.say.send(Told::Answer(number, Ok(String::new())));
            }
            return;
        }
        if let Way::There(host) | Way::Both(host) = &way {
            self.meet(host);
        }
        let far = self.far.borrow();
        for (host, known) in &*far {
            let ask = match &way {
                Way::There(to) | Way::Both(to) if to == host => ask.clone(),
                Way::All => match &ask {
                    Ask::Looking(ids) => {
                        let own = ids.intersection(&known.sessions);
                        Ask::Looking(own.cloned().collect())
                    }
                    ask => ask.clone(),
                },
                _ => continue,
            };
            let _ = known.to.send(To::Ask(number, wants, ask));
        }
        if !matches!(way, Way::There(_)) {
            let ask = if self.lines { turned(ask) } else { Some(ask) };
            if let Some(ask) = ask {
                let number = if wants { number } else { 0 };
                let _ = self.here.send(Heard::Ask(OWN, number, ask));
            }
        }
    }

    /// What the person does with a session of another computer may be about what its agent does
    /// here. True if it is about nothing else.
    fn is_for_guests(&self, id: &str, what: &Do) -> bool {
        match what {
            Do::Answer { request, answer, remember } => {
                self.guests.spoke(id, false);
                return self.guests.answer(id, request, answer, *remember);
            }
            Do::Submit { .. } => self.guests.spoke(id, true),
            Do::Done(true) | Do::Delete => self.guests.leave(id),
            _ => {}
        }
        false
    }

    /// An automation runs where its folder is, which may be another one than before.
    fn move_automation(&self, job: &Automation) {
        let there = server_of(&job.dir);
        let (id, mut old) = (&job.id, Vec::new());
        if there.is_some() && self.automations.borrow().iter().any(|a| a.id == *id) {
            old.push(None);
        }
        for (host, known) in &*self.far.borrow() {
            if there.as_ref() != Some(host) && known.automations.iter().any(|a| a.id == *id) {
                old.push(Some(known.to.clone()));
            }
        }
        for place in old {
            let drop = Ask::DropAutomation(id.clone());
            let number = self.number();
            let _ = match place {
                Some(to) => to.send(To::Ask(number, false, drop)).is_ok(),
                None => self.here.send(Heard::Ask(OWN, 0, drop)).is_ok(),
            };
        }
    }

    pub fn tell(&self, ask: Ask) {
        self.send(None, ask);
    }

    /// The answer comes after everything that led to it.
    pub fn ask(&self, ask: Ask) -> oneshot::Receiver<Result<String, String>> {
        let (tx, rx) = oneshot::channel();
        self.send(Some(tx), ask);
        rx
    }

    /// Everything that is told goes through here first. It gives back what a window has to
    /// know, as if there were only one server.
    pub fn hear(&self, told: Told) -> Vec<Told> {
        match told {
            Told::Start(start) => {
                *self.spaces.borrow_mut() = start.spaces.clone();
                *self.automations.borrow_mut() = start.automations.clone();
                start.sessions.iter().for_each(|update| self.note(update));
                vec![Told::Start(start)]
            }
            Told::Spaces(spaces) => {
                *self.spaces.borrow_mut() = spaces;
                vec![self.all_spaces()]
            }
            Told::Automations(jobs) => {
                *self.automations.borrow_mut() = jobs;
                vec![self.all_automations()]
            }
            Told::Answer(number, answer) => {
                if self.step(number, &answer) {
                    return vec![];
                }
                self.settle(number, answer.clone());
                vec![Told::Answer(number, answer)]
            }
            Told::Link(host, link) => {
                if let Some(known) = self.far.borrow_mut().get_mut(&host) {
                    known.link = link.clone();
                }
                match link {
                    Link::Connected => {
                        self.bring_automations(&host);
                        self.bring_sessions(&host);
                    }
                    Link::Away(_) => {
                        self.guests.lost(&host);
                        self.give_up(&host);
                    }
                    Link::Connecting => {}
                }
                vec![Told::Link(host, link)]
            }
            Told::There(host, told) => self.hear_from(&host, *told),
            told => {
                match &told {
                    // What is still said about it here is older.
                    Told::Session { update, .. } if self.host_of(&update.session).is_some() => {
                        return vec![];
                    }
                    Told::Session { update, .. } => self.note(update),
                    Told::Gone(id) => {
                        self.own.borrow_mut().remove(id);
                        self.old.borrow_mut().remove(id);
                    }
                    Told::News(News::Ended(id)) => self.move_after(id),
                    _ => {}
                }
                vec![told]
            }
        }
    }

    fn note(&self, update: &Update) {
        let Some((agent, dir)) = update.about() else {
            return;
        };
        let mut old = self.old.borrow_mut();
        match server_of(dir) {
            Some(_) => {
                let (dir, loaded) = (dir.into(), update.is_loaded());
                let agent = agent.into();
                old.insert(update.session.clone(), Old { agent, dir, loaded })
            }
            None => {
                self.own.borrow_mut().insert(update.session.clone());
                old.remove(&update.session)
            }
        };
    }

    // ---- Sessions from before servers kept them ----

    fn bring_sessions(&self, host: &Host) {
        self.stay.borrow_mut().clear();
        let spaces = self.spaces.borrow().clone();
        for space in spaces.into_iter().filter(|s| server_of(&s.dir).as_ref() == Some(host)) {
            self.tell_server(host, Ask::BringSpace(space), false);
        }
        self.move_next(host);
    }

    fn tell_server(&self, host: &Host, ask: Ask, wants: bool) -> u64 {
        let number = self.number();
        if let Some(known) = self.far.borrow().get(host) {
            let _ = known.to.send(To::Ask(number, wants, ask));
        }
        number
    }

    /// One after the other, so that the connection is of use for other things as well.
    fn move_next(&self, host: &Host) {
        if self.moving.borrow().values().any(|moving| moving.host == *host) {
            return;
        }
        let next = {
            let (old, stay) = (self.old.borrow(), self.stay.borrow());
            let mut mine = old.iter().filter(|(_, old)| server_of(&old.dir).as_ref() == Some(host));
            mine.find(|(id, _)| !stay.contains(*id)).map(|(id, _)| id.clone())
        };
        let Some(id) = next else {
            let mut spaces = self.spaces.borrow().clone();
            spaces.retain(|s| server_of(&s.dir).as_ref() == Some(host));
            if !spaces.is_empty() {
                let _ = self.here.send(Heard::Ask(OWN, 0, Ask::LeaveSpaces(host.clone())));
            }
            return;
        };
        let step = self.number();
        let moving = Moving {
            host: host.clone(),
            step,
            held: vec![],
        };
        self.moving.borrow_mut().insert(id.clone(), moving);
        let _ = self.here.send(Heard::Ask(OWN, step, Ask::Pack(id)));
    }

    /// One that was at work can move now.
    fn move_after(&self, id: &str) {
        let host = self.old.borrow().get(id).and_then(|old| server_of(&old.dir));
        if let Some(host) = host
            && self.link(&host) == Some(Link::Connected)
        {
            self.stay.borrow_mut().remove(id);
            self.move_next(&host);
        }
    }

    /// Whether this was an answer about a session that moves, and what comes next.
    fn step(&self, number: u64, answer: &Result<String, String>) -> bool {
        let found = {
            let moving = self.moving.borrow();
            let found = moving.iter().find(|(_, moving)| moving.step == number);
            found.map(|(id, moving)| (id.clone(), moving.host.clone()))
        };
        let Some((id, host)) = found else {
            return false;
        };
        match answer {
            Ok(_) => {
                // The person had it work there before.
                if let Some(old) = self.old.borrow().get(&id) {
                    self.lend_key(&host, &old.agent);
                }
                let step = self.tell_server(&host, Ask::Adopt(id.clone()), true);
                if let Some(moving) = self.moving.borrow_mut().get_mut(&id) {
                    moving.step = step;
                }
            }
            Err(error) => {
                log::warn!("{id} stays here for now: {error}");
                self.stay.borrow_mut().insert(id.clone());
                self.release(&id);
                self.move_next(&host);
            }
        }
        true
    }

    /// The same for the answer of the server it moves to. A good one says nothing new, since
    /// the session itself came before it.
    fn arrival(&self, number: u64, answer: &Result<String, String>) -> bool {
        match answer {
            Err(_) => self.step(number, answer),
            Ok(_) => false,
        }
    }

    fn release(&self, id: &str) {
        let moving = self.moving.borrow_mut().remove(id);
        for (number, wants, ask) in moving.into_iter().flat_map(|moving| moving.held) {
            self.pass(number, wants, ask);
        }
    }

    fn give_up(&self, host: &Host) {
        let mut mine: Vec<String> = Vec::new();
        for (id, moving) in &*self.moving.borrow() {
            if moving.host == *host {
                mine.push(id.clone());
            }
        }
        mine.iter().for_each(|id| self.release(id));
    }

    /// The server there has these sessions, so they do not belong here any more.
    fn arrived(&self, host: &Host, ids: &[String]) {
        for id in ids {
            let Some(old) = self.old.borrow_mut().remove(id) else {
                continue;
            };
            let _ = self.here.send(Heard::Ask(OWN, 0, Ask::Moved(id.clone())));
            if old.loaded {
                self.tell_server(host, Ask::To(id.clone(), Do::Open), false);
            }
            self.release(id);
            if self.link(host) == Some(Link::Connected) {
                self.move_next(host);
            }
        }
    }

    fn hear_from(&self, host: &Host, told: Told) -> Vec<Told> {
        let mut far = self.far.borrow_mut();
        // It was forgotten meanwhile.
        let Some(known) = far.get_mut(host) else {
            return vec![];
        };
        match told {
            // These are only said on this computer.
            Told::There(..) | Told::Link(..) | Told::Anew(_) => return vec![],
            Told::WantsKey(..) | Told::Asks(..) => return vec![],
            Told::Want(number, want) => {
                // No server gets what the agent of another session may do.
                let id = &want.session;
                let mine = known.sessions.contains(id) && !self.own.borrow().contains(id);
                let back = known.to.clone();
                let others = far.iter().any(|(other, known)| other != host && known.sessions.contains(id));
                match mine && !others {
                    true => self.guests.want(host, number, want, back),
                    false => drop(back.send(To::Gave(number, Err("There is no such session.".into())))),
                }
                return vec![];
            }
            Told::Unwant(number) => {
                self.guests.unwant(host, number);
                return vec![];
            }
            Told::Start(start) => {
                let now = start.sessions.iter().map(|s| s.session.clone()).collect();
                let old = std::mem::replace(&mut known.sessions, now);
                let gone = old.difference(&known.sessions).cloned().map(Told::Gone);
                let mut all: Vec<_> = gone.collect();
                all.extend(start.sessions.into_iter().rev().map(|update| Told::Session {
                    update: Box::new(update),
                    quiet: false,
                }));
                known.spaces = start.spaces;
                known.automations = start.automations;
                let all_ids: Vec<String> = known.sessions.iter().cloned().collect();
                drop(far);
                self.arrived(host, &all_ids);
                all.extend([self.all_spaces(), self.all_automations()]);
                all.push(Told::Anew(host.clone()));
                all.extend(start.tests.into_iter().map(Told::Tests));
                let shells = start.shells.into_iter();
                all.extend(shells.map(|(name, piece)| Told::Shell(name, Some(Box::new(piece)))));
                all.extend(start.debug.into_iter().map(|piece| Told::Debug(Box::new(piece))));
                let apps = start.apps.into_iter();
                all.extend(apps.map(|(id, piece)| Told::App(id, Some(Box::new(piece)))));
                return all;
            }
            Told::Spaces(spaces) => {
                known.spaces = spaces;
                drop(far);
                return vec![self.all_spaces()];
            }
            Told::Automations(jobs) => {
                known.automations = jobs;
                drop(far);
                return vec![self.all_automations()];
            }
            Told::Answer(number, answer) => {
                drop(far);
                if self.arrival(number, &answer) {
                    return vec![];
                }
                self.settle(number, answer.clone());
                return vec![Told::Answer(number, answer)];
            }
            Told::Session { ref update, .. } => {
                let id = update.session.clone();
                known.sessions.insert(id.clone());
                drop(far);
                self.arrived(host, &[id]);
            }
            Told::Gone(ref id) => {
                known.sessions.remove(id);
                self.guests.leave(id);
            }
            _ => {}
        }
        vec![told]
    }

    fn all_spaces(&self) -> Told {
        let mut all = self.spaces.borrow().clone();
        let far = self.far.borrow();
        all.extend(far.values().flat_map(|known| known.spaces.clone()));
        Told::Spaces(all)
    }

    fn all_automations(&self) -> Told {
        let mut all = self.automations.borrow().clone();
        let far = self.far.borrow();
        all.extend(far.values().flat_map(|known| known.automations.clone()));
        Told::Automations(all)
    }

    /// Before servers kept running, all automations were started from here.
    fn bring_automations(&self, host: &Host) {
        let own = self.automations.borrow().clone();
        for job in own.into_iter().filter(|a| server_of(&a.dir).as_ref() == Some(host)) {
            self.tell(Ask::Automation(job));
        }
    }

    fn settle(&self, number: u64, answer: Result<String, String>) {
        if let Some(waiting) = self.waiting.borrow_mut().remove(&number) {
            let _ = waiting.send(answer);
        }
    }

    /// Returns once everything is saved, or after a few seconds.
    pub fn quit(&self) {
        let _ = self.here.send(Heard::End);
        let far = std::mem::take(&mut *self.far.borrow_mut());
        let ended = far.into_values().map(|known| {
            let (done, ended) = mpsc::channel();
            let _ = known.to.send(To::Quit(done));
            ended
        });
        let ended: Vec<_> = ended.collect();
        let end = Instant::now() + SAVE;
        let _ = self.saved.recv_timeout(SAVE);
        for ended in ended {
            let _ = ended.recv_timeout(end.saturating_duration_since(Instant::now()));
        }
    }
}

/// Runs a server in a thread of its own.
pub(crate) fn start(
    parts: Parts,
    heard: UnboundedReceiver<Heard>,
    first: impl FnOnce() + Send + 'static,
    last: impl FnOnce() + Send + 'static,
) {
    std::thread::Builder::new()
        .name("server".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            let local = tokio::task::LocalSet::new();
            local.block_on(&runtime, async move {
                first();
                run(parts, heard).await;
            });
            // Something slow, such as git on a lost disk, does not hold up the end.
            drop(local);
            runtime.shutdown_background();
            last();
        })
        .expect("server thread");
}

fn turned<T: Serialize + DeserializeOwned>(message: T) -> Option<T> {
    let line = serde_json::to_string(&message).and_then(|line| serde_json::from_str(&line));
    line.map_err(|error| log::error!("a message was lost: {error}"))
        .ok()
}

fn as_json(to: UnboundedSender<Told>) -> UnboundedSender<Told> {
    let (tx, mut rx) = unbounded_channel();
    spawn_local(async move {
        while let Some(message) = rx.recv().await {
            if let Some(message) = turned(message) {
                let _ = to.send(message);
            }
        }
    });
    tx
}
