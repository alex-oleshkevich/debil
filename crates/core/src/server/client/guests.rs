//! Agents on other computers that use the browser, the emulators or the screen of this one. They
//! get what an agent here gets, with the same questions, which are only asked in this app.

use super::there::To;
use super::*;
use crate::bridge::Bridge;
use crate::browser;
use crate::computer::Computer;
use crate::config::{Agent, Backend};
use crate::event::{Event, Request};
use crate::lend::{Gave, Want};
use crate::provider::SessionSpec;
use crate::rules::{Effect, Rule};
use crate::session::allowed;
use crate::android;
use std::collections::VecDeque;
use std::pin::Pin;
use std::task::Poll;
use tokio::sync::watch;

/// What of this computer an agent may be given.
#[derive(Clone)]
pub(super) struct Hands {
    browser: Option<Arc<browser::Hub>>,
    android: Option<Arc<android::Hub>>,
    computer: Option<Arc<Computer>>,
}

impl Hands {
    pub fn of(runtime: &Runtime) -> Self {
        Self {
            browser: runtime.browser.clone(),
            android: runtime.android.clone(),
            computer: runtime.computer.clone(),
        }
    }

    /// The names of the tools that work now.
    pub fn tools(&self) -> Vec<String> {
        let all = [
            (browser::NAME, self.browser.as_ref().is_some_and(|hub| hub.available())),
            (android::NAME, self.android.as_ref().is_some_and(|hub| hub.available())),
            (crate::computer::NAME, self.computer.as_ref().is_some_and(|c| c.is_on())),
        ];
        all.into_iter().filter(|(_, works)| *works).map(|(name, _)| name.into()).collect()
    }
}

enum Said {
    /// Its number, and who gets the answer.
    Want(u64, Box<Want>, mpsc::Sender<To>),
    Unwant(u64),
    Answer(String, Answer, Remember),
    /// Nobody over there waits any more.
    Lost,
}

pub(super) struct Guests {
    hands: Hands,
    rules: Arc<RuleStore>,
    /// Whoever has the client ends the runtime.
    runtime: std::sync::Weak<Runtime>,
    say: UnboundedSender<Told>,
    known: RefCell<HashMap<String, Guest>>,
}

/// One session of another computer.
struct Guest {
    host: Host,
    /// What the names of its questions begin with. No server gets to know it.
    mark: String,
    to: UnboundedSender<Said>,
}

impl Guests {
    pub fn new(hands: Hands, rules: Arc<RuleStore>, runtime: &Arc<Runtime>, say: UnboundedSender<Told>) -> Self {
        Self {
            hands,
            rules,
            runtime: Arc::downgrade(runtime),
            say,
            known: RefCell::default(),
        }
    }

    pub fn want(&self, host: &Host, number: u64, want: Box<Want>, back: mpsc::Sender<To>) {
        let mut known = self.known.borrow_mut();
        if !known.contains_key(&want.session) {
            let Some(runtime) = self.runtime.upgrade() else { return };
            let (to, said) = unbounded_channel();
            let mark = format!("here-{}-", uuid::Uuid::new_v4().simple());
            let host = host.clone();
            known.insert(want.session.clone(), Guest { host, mark: mark.clone(), to });
            let work = Work {
                hands: self.hands.clone(),
                rules: self.rules.clone(),
                say: self.say.clone(),
                session: want.session.clone(),
                mark,
                allowed: vec![],
                requests: vec![],
                waiting: vec![],
                queue: VecDeque::new(),
            };
            runtime.keep(move |stopped| work.run(said, stopped));
        }
        if let Some(guest) = known.get(&want.session).filter(|guest| guest.host == *host) {
            let _ = guest.to.send(Said::Want(number, want, back));
        }
    }

    fn tell(&self, host: &Host, said: impl Fn() -> Said) {
        for guest in self.known.borrow().values().filter(|guest| guest.host == *host) {
            let _ = guest.to.send(said());
        }
    }

    pub fn unwant(&self, host: &Host, number: u64) {
        self.tell(host, || Said::Unwant(number));
    }

    pub fn lost(&self, host: &Host) {
        self.tell(host, || Said::Lost);
    }

    /// True if the question was asked here, so that no server is waiting for the answer.
    pub fn answer(&self, session: &str, request: &str, answer: &Answer, remember: Remember) -> bool {
        let known = self.known.borrow();
        let Some(guest) = known.get(session).filter(|guest| request.starts_with(&guest.mark)) else {
            return false;
        };
        let _ = guest.to.send(Said::Answer(request.into(), answer.clone(), remember));
        true
    }

    /// The person talks to this agent, for which they use the mouse too.
    pub fn spoke(&self, session: &str, new_turn: bool) {
        if let Some(computer) = &self.hands.computer {
            computer.resume(session);
        }
        if let Some(hub) = self.hands.browser.as_ref().filter(|_| new_turn) {
            hub.new_turn(session);
        }
    }

    /// The session is done or gone, and with it its pages.
    pub fn leave(&self, session: &str) {
        self.known.borrow_mut().remove(session);
        if let Some(hub) = &self.hands.android {
            hub.leave(session);
        }
        if let (Some(hub), Some(runtime)) = (self.hands.browser.clone(), self.runtime.upgrade()) {
            let session = session.to_owned();
            drop(runtime.run(move || async move { hub.close_session(&session).await }));
        }
    }
}

struct Waiting {
    number: u64,
    answer: oneshot::Receiver<Gave>,
    back: mpsc::Sender<To>,
}

struct Work {
    hands: Hands,
    rules: Arc<RuleStore>,
    say: UnboundedSender<Told>,
    session: String,
    mark: String,
    /// Until the app closes.
    allowed: Vec<Rule>,
    requests: Vec<Request>,
    waiting: Vec<Waiting>,
    queue: VecDeque<(Box<Want>, oneshot::Sender<Gave>)>,
}

impl Work {
    async fn run(mut self, mut said: UnboundedReceiver<Said>, mut stopped: watch::Receiver<bool>) {
        let (events, mut happened) = unbounded_channel();
        let (browser, android) = (self.hands.browser.clone(), self.hands.android.clone());
        let computer = self.hands.computer.clone();
        let mut bridge = Bridge::guest(&self.session, &self.mark, browser, android, computer);
        loop {
            tokio::select! {
                next = said.recv() => match next {
                    Some(Said::Want(number, want, back)) => {
                        let (reply, answer) = oneshot::channel();
                        self.waiting.push(Waiting { number, answer, back });
                        self.queue.push_back((want, reply));
                    }
                    Some(Said::Unwant(number)) => {
                        self.waiting.retain(|waiting| waiting.number != number);
                        bridge.drop_forsaken(&events);
                    }
                    Some(Said::Lost) => {
                        self.waiting.clear();
                        bridge.drop_forsaken(&events);
                    }
                    Some(Said::Answer(id, answer, remember)) => {
                        self.remember(&id, &answer, remember);
                        bridge.answer(&id, &answer, &events);
                    }
                    // The session is over.
                    None => {
                        bridge.end_turn(&events);
                        self.requests.clear();
                        return self.tell();
                    }
                },
                () = bridge.idle(), if !self.queue.is_empty() => {
                    if let Some((want, reply)) = self.queue.pop_front() {
                        self.begin(&mut bridge, *want, reply, &events).await;
                    }
                }
                (waited, gave) = first(&mut self.waiting) => {
                    let _ = waited.back.send(To::Gave(waited.number, gave));
                }
                Some(event) = happened.recv() => match event {
                    Event::Request(request) => {
                        self.requests.push(request);
                        self.tell();
                        let news = News::Attention(self.session.clone());
                        let _ = self.say.send(Told::News(news));
                    }
                    Event::RequestClosed { id } => {
                        self.requests.retain(|request| request.id != id);
                        self.tell();
                    }
                    _ => {}
                },
                _ = stopped.changed() => return,
            }
        }
    }

    fn tell(&self) {
        let _ = self.say.send(Told::Asks(self.session.clone(), self.requests.clone()));
    }

    async fn begin(
        &self,
        bridge: &mut Bridge,
        want: Want,
        reply: oneshot::Sender<Gave>,
        events: &UnboundedSender<Event>,
    ) {
        if !self.hands.tools().contains(&want.tool) {
            let text = format!("The user's computer does not offer {} right now.", want.tool);
            let _ = reply.send(Err(text));
            return;
        }
        let Some(cwd) = want.folders.first().cloned() else { return };
        if let Some(hub) = &self.hands.browser {
            // `localhost` is the server for it.
            hub.belongs(&self.session, &cwd);
        }
        // What the person has decided comes from here. What the server says can only add to it.
        let mut rules = self.rules.for_project(&want.project);
        rules.extend(self.allowed.iter().cloned());
        rules.extend(want.rules.into_iter().filter(|rule| rule.effect != Effect::Allow));
        let spec = SessionSpec {
            // One that has our modes.
            agent: Agent { backend: Backend::OpenAi, ..Agent::default() },
            extra: want.folders[1..].to_vec(),
            rules: Arc::new(RuleStore::lent(&want.project, rules)),
            project: want.project,
            original: None,
            mode: want.mode,
            agent_mode: None,
            agent_options: BTreeMap::new(),
            model: None,
            resume: None,
            fork: false,
            clean: false,
            short: false,
            context_file: PathBuf::new(),
            session: self.session.clone(),
            trusted: false,
            team: Team::Single,
            tuning: Tuning::default(),
            memory_file: PathBuf::new(),
            browser: self.hands.browser.clone(),
            android: self.hands.android.clone(),
            computer: self.hands.computer.clone(),
            debugger: None,
            terminal_app: None,
            lent: None,
            logins: Logins::new().0,
            bridge: None,
            cwd,
        };
        bridge.receive(&want.tool, want.args, want.ask, reply, &spec, events).await;
    }

    /// What counts for longer than this session is kept by the window.
    fn remember(&mut self, id: &str, answer: &Answer, remember: Remember) {
        let request = self.requests.iter().find(|request| request.id == id);
        let subject = request.and_then(|request| allowed(request, answer));
        if let Some(subject) = subject.filter(|_| remember != Remember::Once) {
            let rule = |pattern| Rule { effect: Effect::Allow, pattern };
            self.allowed.extend(subject.patterns(Path::new("/")).into_iter().map(rule));
        }
    }
}

/// The first answer that is there.
async fn first(waiting: &mut Vec<Waiting>) -> (Waiting, Gave) {
    std::future::poll_fn(|context| {
        for index in 0..waiting.len() {
            if let Poll::Ready(gave) = Pin::new(&mut waiting[index].answer).poll(context) {
                let gave = gave.unwrap_or_else(|_| Err("It was stopped.".into()));
                return Poll::Ready((waiting.remove(index), gave));
            }
        }
        Poll::Pending
    })
    .await
}
