//! What runs on another computer: it does there what a person asks for here, in lines of JSON.
//!
//! The server itself goes on when nobody is connected (see `daemon`). What ssh starts only
//! carries lines between it and the app, so it needs no port and no password (see `front`).

#[cfg(unix)]
mod daemon;
#[cfg(unix)]
mod front;
pub(crate) mod moving;

#[cfg(unix)]
pub use daemon::daemon;
#[cfg(unix)]
pub use front::front;

use crate::config::{Agent, data_dir};
use crate::event::{Command, Event, Level, Mode};
use crate::oauth::Logins;
use crate::provider::SessionSpec;
use crate::rules::{Rule, RuleStore};
use crate::server::{Ask, Told};
use crate::store::{Team, Tuning, project_dir, session_dir};
use crate::{customize, debug, git, host, programs, pull, search};
use anyhow::{Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, from_value, to_value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

/// The first line, after whatever the shell of the person prints.
pub const READY: &str = "debil-ready";

/// What the app says.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Down {
    Call {
        id: u64,
        name: String,
        args: Value,
    },
    Start {
        session: u64,
        start: Box<Start>,
    },
    Command {
        session: u64,
        command: Command,
        /// The pictures of a message, which are files on the computer of the person.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pictures: Vec<Option<String>>,
    },
    Rules {
        session: u64,
        rules: Vec<Rule>,
    },
    /// The program that ssh has started says where the ssh keys are that it was lent.
    From { keys: Option<PathBuf> },
    /// An app of another version wants to start its own server.
    Leave,
    /// A window wants to see the sessions here. It has the same number when it comes back.
    Join {
        window: u64,
        /// The sessions whose transcript it shows.
        open: Vec<String>,
    },
    Ask {
        number: u64,
        wants: bool,
        ask: Box<Ask>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pictures: Vec<Option<String>>,
    },
    /// What the person has decided. It stays the same while nobody is connected.
    Lend {
        rules: Option<BTreeMap<String, Vec<Rule>>>,
        trusted: Option<Vec<PathBuf>>,
        /// Access to MCP servers, by address.
        logins: BTreeMap<String, String>,
    },
}

/// What the other computer says.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Up {
    Answer {
        id: u64,
        answer: Result<Value, String>,
    },
    Event {
        session: u64,
        event: Event,
    },
    /// The first line of the server.
    Hello {
        version: String,
        protocol: u32,
        /// An agent works or somebody else is connected.
        needed: bool,
    },
    Joined {
        /// Another one after the server was started anew.
        epoch: String,
        /// The last request it has from this window.
        got: u64,
    },
    Got {
        number: u64,
    },
    Told {
        told: Box<Told>,
    },
}

/// A session as it is sent. What stays on the computer of the person is left out.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Start {
    agent: Agent,
    /// Not part of the agent when it is saved. The server only has it in memory.
    key: Option<String>,
    cwd: PathBuf,
    extra: Vec<PathBuf>,
    project: PathBuf,
    mode: Mode,
    agent_mode: Option<String>,
    #[serde(default)]
    agent_options: BTreeMap<String, String>,
    model: Option<String>,
    resume: Option<String>,
    fork: bool,
    clean: bool,
    session: String,
    trusted: bool,
    team: Team,
    #[serde(default)]
    tuning: Tuning,
    rules: Vec<Rule>,
    /// Access to MCP servers, by address.
    logins: BTreeMap<String, String>,
    /// A question nobody will come back to.
    short: bool,
}

impl Start {
    pub fn new(spec: &SessionSpec, rules: Vec<Rule>, logins: BTreeMap<String, String>) -> Self {
        let spec = spec.clone();
        Self {
            short: spec.short,
            key: spec.agent.api_key.clone(),
            agent: spec.agent,
            cwd: spec.cwd,
            extra: spec.extra,
            project: spec.project,
            mode: spec.mode,
            agent_mode: spec.agent_mode,
            agent_options: spec.agent_options,
            model: spec.model,
            resume: spec.resume,
            fork: spec.fork,
            clean: spec.clean,
            session: spec.session,
            trusted: spec.trusted,
            team: spec.team,
            tuning: spec.tuning,
            rules,
            logins,
        }
    }

    fn spec(self) -> SessionSpec {
        let logins = Logins::new().0;
        for (server, token) in self.logins {
            logins.set(&server, crate::oauth::lent(token));
        }
        let folder = match self.short {
            true => std::env::temp_dir().join(format!("debil-{}", uuid::Uuid::new_v4())),
            false => session_dir(&data_dir(), &self.session),
        };
        SessionSpec {
            agent: Agent {
                api_key: self.key,
                ..self.agent
            },
            context_file: folder.join("context.json"),
            memory_file: project_dir(&data_dir(), &self.project).join("memory.md"),
            rules: Arc::new(RuleStore::lent(&self.project, self.rules)),
            cwd: self.cwd,
            extra: self.extra,
            project: self.project,
            mode: self.mode,
            original: None,
            agent_mode: self.agent_mode,
            agent_options: self.agent_options,
            model: self.model,
            resume: self.resume,
            fork: self.fork,
            clean: self.clean,
            short: self.short,
            session: self.session,
            trusted: self.trusted,
            team: self.team,
            tuning: self.tuning,
            browser: None,
            debugger: None,
            terminal_app: None,
            android: None,
            computer: None,
            lent: None,
            logins,
            bridge: None,
        }
    }
}

impl Down {
    /// A command with the content of the pictures it names.
    pub fn command(session: u64, mut command: Command, events: &UnboundedSender<Event>) -> Self {
        let mut pictures = Vec::new();
        if let Command::Prompt(prompt) | Command::Steer(prompt) = &mut command {
            let mut problems = Vec::new();
            (prompt.images, pictures) = packed(&prompt.images, &mut problems);
            for text in problems {
                let _ = events.send(Event::notice(Level::Warning, text));
            }
        }
        Down::Command {
            session,
            command,
            pictures,
        }
    }
}

/// The number of what is said here. A server that is at work and has the same one goes on with
/// a newer app.
const PROTOCOL: u32 = 3;

static AWAY: AtomicBool = AtomicBool::new(false);

/// Whether this program is the part of the app that runs on a server or in a container.
pub fn is_away() -> bool {
    AWAY.load(Ordering::Relaxed)
}

/// Pictures as they are sent, with those left out that cannot be read. One that is on the
/// other computer already has no content.
pub(crate) fn packed(
    images: &[PathBuf],
    problems: &mut Vec<String>,
) -> (Vec<PathBuf>, Vec<Option<String>>) {
    let one = |path: &PathBuf| {
        if host::of(path).is_some() {
            return Some((path.clone(), None));
        }
        match std::fs::read(path) {
            Ok(bytes) => Some((path.clone(), Some(STANDARD.encode(bytes)))),
            Err(error) => {
                problems.push(format!("{} could not be attached: {error}", path.display()));
                None
            }
        }
    };
    images.iter().filter_map(one).unzip()
}

/// Removes pictures that no conversation has needed for a month.
pub(crate) fn forget_pictures(dir: &Path) {
    let month = Duration::from_secs(30 * 24 * 3600);
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let changed = entry.metadata().and_then(|m| m.modified());
        let age = changed.ok().and_then(|when| when.elapsed().ok());
        if age.is_some_and(|age| age > month) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Puts pictures where an agent can read them.
fn keep(dir: &Path, names: &[PathBuf], pictures: &[Option<String>]) -> Vec<PathBuf> {
    let one = |(name, picture): (&PathBuf, &Option<String>)| {
        let Some(picture) = picture else {
            return Some(name.clone());
        };
        let kind = name.extension().and_then(|e| e.to_str()).unwrap_or("png");
        let file = dir.join(format!("{}.{kind}", uuid::Uuid::new_v4()));
        let written = std::fs::create_dir_all(dir)
            .and_then(|()| std::fs::write(&file, STANDARD.decode(picture).unwrap_or_default()));
        written
            .map_err(|e| eprintln!("{}: {e}", file.display()))
            .ok()
            .map(|()| file)
    };
    names.iter().zip(pictures).filter_map(one).collect()
}

/// Runs one of the functions in the tables of [`crate::calls`], or one of those below.
pub(crate) fn answer(name: &str, args: Value) -> Result<Value> {
    let (module, function) = name.rsplit_once('.').unwrap_or_default();
    match module.rsplit("::").next().unwrap_or_default() {
        "customize" => customize::answer(function, args),
        "debug" => debug::answer(function, args),
        "git" => git::answer(function, args),
        "host" => host::answer(function, args),
        "programs" => programs::answer(function, args),
        "pull" => pull::answer(function, args),
        "search" => search::answer(function, args),
        "testing" => crate::testing::answer(function, args),
        _ => only_there(name, args),
    }
}

/// Looks in the sessions that are kept on this computer for the app.
#[cfg(unix)]
fn find(ids: Vec<String>, text: &str) -> Vec<crate::session::Found> {
    let home = daemon::home();
    let file = |id: String| {
        let file = session_dir(&home, &id).join("events.jsonl");
        (id, file)
    };
    crate::session::find(ids.into_iter().map(file), text)
}

#[cfg(not(unix))]
fn find(_: Vec<String>, _: &str) -> Vec<crate::session::Found> {
    vec![]
}

/// What the app only asks of another computer, since it does it in its own way here.
fn only_there(name: &str, args: Value) -> Result<Value> {
    let file = |id: &str| session_dir(&data_dir(), id);
    Ok(match name {
        "listens" => {
            let (port,): (u16,) = from_value(args)?;
            to_value(crate::browser::listens(port))?
        }
        "models" => {
            let (start,): (Start,) = from_value(args)?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            to_value(runtime.block_on(crate::provider::probe_models(&start.spec()))?)?
        }
        "copy session" => {
            let (from, to): (String, String) = from_value(args)?;
            let (from, to) = (file(&from), file(&to));
            let context = from.join("context.json");
            if context.exists() {
                host::write(&to.join("context.json"), std::fs::read(context)?)?;
            }
            to_value(crate::store::copy_agents(&from, &to)?)?
        }
        "find in sessions" => {
            let (ids, text): (Vec<String>, String) = from_value(args)?;
            to_value(find(ids, &text))?
        }
        #[cfg(unix)]
        "keep picture" => {
            let (name, content): (PathBuf, String) = from_value(args)?;
            let place = daemon::home().join("attachments");
            to_value(keep(&place, &[name], &[Some(content)]).pop())?
        }
        #[cfg(unix)]
        "take session" => {
            let (parcel,): (moving::Parcel,) = from_value(args)?;
            to_value(moving::take(&daemon::home(), &data_dir(), parcel)?)?
        }
        "delete session" => {
            let (id,): (String,) = from_value(args)?;
            to_value(crate::store::delete_session(&file(&id))?)?
        }
        _ => bail!("the server does not know {name}"),
    })
}
