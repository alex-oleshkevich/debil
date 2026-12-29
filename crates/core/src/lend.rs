//! The browser, the emulators and the screen of a person, for agents that work on another
//! computer. Their server only passes on what they want. Whether they may is decided where the
//! person is, since a server could claim anything.

use crate::calls::Far;
use crate::event::Mode;
use crate::host::Host;
use crate::provider::SessionSpec;
use crate::rules::{Effect, Rule};
use crate::server::Told;
use crate::{android, browser, computer};
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

const NOBODY: &str = "The user is not connected right now, and this only works on their own computer. \
    Go on without it, and say what you could not do.";
const LOST: &str = "The connection to the user's computer was lost meanwhile, so nobody knows whether this was \
    done. Look before you try it again.";

/// Text and maybe a picture as a data address, or what went wrong.
pub type Gave = Result<(String, Option<String>), String>;

/// What an agent on a server wants to do on the computer of the person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Want {
    pub session: String,
    pub tool: String,
    pub args: Value,
    /// Those of the session, the working one first.
    pub folders: Vec<PathBuf>,
    pub project: PathBuf,
    pub mode: Mode,
    /// What makes it stricter there, such as a file in the project.
    pub rules: Vec<Rule>,
    /// Something there wants the person to be asked in any case.
    pub ask: bool,
}

impl Want {
    pub(crate) fn new(spec: &SessionSpec, mode: Mode, tool: &str, args: &Value, ask: bool) -> Self {
        let mut rules = spec.rules.for_project(&spec.project);
        rules.retain(|rule| rule.effect != Effect::Allow);
        Self {
            session: spec.session.clone(),
            tool: tool.into(),
            args: args.clone(),
            folders: spec.folders(),
            project: spec.project.clone(),
            mode,
            rules,
            ask,
        }
    }
}

impl Far for Want {
    fn at(mut self, host: &Host) -> Self {
        let path = self.args["path"].as_str().filter(|path| path.starts_with('/'));
        if let Some(path) = path.map(|path| host.join(path)) {
            self.args["path"] = json!(path.to_string_lossy());
        }
        Self {
            folders: self.folders.at(host),
            project: self.project.at(host),
            ..self
        }
    }
}

/// How the tools are told to an agent.
pub(crate) fn definition(tool: &str) -> Option<Value> {
    match tool {
        browser::NAME => Some(browser::definition()),
        android::NAME => Some(android::definition()),
        computer::NAME => Some(computer::definition()),
        _ => None,
    }
}

pub(crate) fn only_looks(tool: &str, action: &str) -> bool {
    match tool {
        browser::NAME => browser::only_looks(action),
        android::NAME => android::only_looks(action),
        _ => computer::only_looks(action),
    }
}

/// The windows that are connected to a server, as far as agents may ask them for something.
#[derive(Default)]
pub struct Person(Mutex<Windows>);

#[derive(Default)]
struct Windows {
    here: HashMap<u64, Window>,
    /// Which one sent the last message to a session, and to any.
    spoke: HashMap<String, u64>,
    last: u64,
    number: u64,
    /// By number: the window that was asked, and who waits for it.
    waiting: HashMap<u64, (u64, oneshot::Sender<Gave>)>,
}

struct Window {
    tell: UnboundedSender<Told>,
    tools: Vec<String>,
}

impl Windows {
    /// The window at which the person is, as far as that is known.
    fn of(&self, session: &str) -> Option<(u64, &Window)> {
        let known = [self.spoke.get(session).copied(), Some(self.last)];
        let known = known.into_iter().flatten().find(|id| self.here.contains_key(id));
        let id = known.or_else(|| self.here.keys().next().copied())?;
        Some((id, self.here.get(&id)?))
    }

    /// Whoever waits for this window learns that nothing comes any more.
    fn forsake(&mut self, window: u64) {
        self.waiting.retain(|_, (asked, _)| *asked != window);
    }
}

impl Person {
    fn windows(&self) -> MutexGuard<'_, Windows> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn came(&self, window: u64, tell: UnboundedSender<Told>) {
        let mut windows = self.windows();
        // It may be back before anybody has noticed that it was gone.
        windows.forsake(window);
        windows.here.insert(window, Window { tell, tools: vec![] });
    }

    pub(crate) fn left(&self, window: u64) {
        let mut windows = self.windows();
        windows.forsake(window);
        windows.here.remove(&window);
    }

    pub(crate) fn offer(&self, window: u64, tools: Vec<String>) {
        if let Some(window) = self.windows().here.get_mut(&window) {
            window.tools = tools;
        }
    }

    /// The person sent a message or an answer from this window.
    pub(crate) fn spoke(&self, window: u64, session: Option<&str>) {
        let mut windows = self.windows();
        windows.last = window;
        if let Some(session) = session {
            windows.spoke.insert(session.into(), window);
        }
    }

    pub(crate) fn forget(&self, session: &str) {
        self.windows().spoke.remove(session);
    }

    /// What an agent can use now.
    pub fn tools(&self, session: &str) -> Vec<String> {
        let windows = self.windows();
        windows.of(session).map(|(_, window)| window.tools.clone()).unwrap_or_default()
    }

    pub(crate) fn gave(&self, window: u64, number: u64, gave: Gave) {
        let mut windows = self.windows();
        if windows.waiting.get(&number).is_some_and(|(asked, _)| *asked == window)
            && let Some((_, waits)) = windows.waiting.remove(&number)
        {
            let _ = waits.send(gave);
        }
    }

    /// Has it done by the window. To drop this is to take it back.
    async fn act(&self, want: Want) -> Result<(String, Option<String>)> {
        let (number, answer) = {
            let mut windows = self.windows();
            let (id, window) = windows.of(&want.session).context(NOBODY)?;
            if !window.tools.contains(&want.tool) {
                bail!("The user's computer does not offer {} right now. Go on without it.", want.tool);
            }
            let tell = window.tell.clone();
            windows.number += 1;
            let (waits, answer) = oneshot::channel();
            let number = windows.number;
            windows.waiting.insert(number, (id, waits));
            let _ = tell.send(Told::Want(number, Box::new(want)));
            (number, answer)
        };
        let _asked = Asked(self, number);
        match answer.await {
            Ok(gave) => gave.map_err(anyhow::Error::msg),
            Err(_) => bail!(LOST),
        }
    }
}

struct Asked<'a>(&'a Person, u64);

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        let mut windows = self.0.windows();
        if let Some((window, _)) = windows.waiting.remove(&self.1)
            && let Some(window) = windows.here.get(&window)
        {
            let _ = window.tell.send(Told::Unwant(self.1));
        }
    }
}

/// What an agent got of it when it started.
#[derive(Clone)]
pub struct Lent {
    person: Arc<Person>,
    tools: Vec<String>,
}

impl Lent {
    /// Nothing if there is nothing to use.
    pub fn new(person: Arc<Person>, tools: Vec<String>) -> Option<Self> {
        (!tools.is_empty()).then_some(Self { person, tools })
    }

    pub(crate) fn has(&self, tool: &str) -> bool {
        self.tools.iter().any(|own| own == tool)
    }

    pub(crate) fn definitions(&self) -> impl Iterator<Item = Value> {
        self.tools.iter().filter_map(|tool| definition(tool))
    }

    pub(crate) async fn act(&self, want: Want) -> Result<(String, Option<String>)> {
        self.person.act(want).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::mpsc::unbounded_channel;

    fn want(session: &str, tool: &str) -> Want {
        Want {
            session: session.into(),
            tool: tool.into(),
            args: json!({ "action": "list" }),
            folders: vec!["/w".into()],
            project: "/w".into(),
            mode: Mode::Code,
            rules: vec![],
            ask: false,
        }
    }

    #[tokio::test]
    async fn the_window_that_spoke_last_is_asked() {
        let person = Person::default();
        let error = person.act(want("s", "browser")).await.unwrap_err();
        assert_eq!(error.to_string(), NOBODY);

        let (one, mut first) = unbounded_channel();
        let (two, mut second) = unbounded_channel();
        person.came(1, one);
        person.came(2, two);
        person.offer(1, vec!["browser".into()]);
        person.offer(2, vec!["browser".into(), "computer".into()]);
        person.spoke(2, Some("s"));
        person.spoke(1, Some("other"));
        assert_eq!(person.tools("s").len(), 2);
        assert_eq!(person.tools("other"), ["browser"]);
        assert!(person.act(want("other", "computer")).await.is_err());

        let answer = async {
            let Some(Told::Want(number, _)) = second.recv().await else { panic!("no want") };
            // Another window has no say in it.
            person.gave(1, number, Err("no".into()));
            person.gave(2, number, Ok(("done".into(), None)));
        };
        let (done, ()) = tokio::join!(person.act(want("s", "browser")), answer);
        assert_eq!(done.unwrap().0, "done");
        assert!(first.try_recv().is_err() && second.try_recv().is_err());

        // Without that one the person is where they spoke last.
        person.left(2);
        assert_eq!(person.tools("s"), ["browser"]);
    }

    #[tokio::test]
    async fn what_nobody_waits_for_is_taken_back() {
        let person = Person::default();
        let (tell, mut told) = unbounded_channel();
        person.came(1, tell);
        person.offer(1, vec!["browser".into()]);
        let waits = person.act(want("s", "browser"));
        assert!(tokio::time::timeout(Duration::from_millis(20), waits).await.is_err());
        assert!(matches!(told.recv().await, Some(Told::Want(1, _))));
        assert_eq!(told.recv().await, Some(Told::Unwant(1)));

        let leave = async {
            tokio::task::yield_now().await;
            person.left(1);
        };
        let (lost, ()) = tokio::join!(person.act(want("s", "browser")), leave);
        assert_eq!(lost.unwrap_err().to_string(), LOST);
    }
}
