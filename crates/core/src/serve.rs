//! The part that runs on another computer: it does there what a person asks for here.
//! Lines of JSON come in on stdin and go out on stdout, so it needs no port and no password.

use crate::config::{Agent, data_dir};
use crate::event::{Command, Event, Level, Mode};
use crate::oauth::Logins;
use crate::provider::SessionSpec;
use crate::rules::{Rule, RuleStore};
use crate::runtime::{Handle, Runtime};
use crate::store::{Team, Tuning, project_dir, session_dir};
use crate::{customize, debug, git, host, programs, pull, search};
use anyhow::{Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, from_value, to_value};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

/// The first line, after whatever the shell of the person prints.
pub const READY: &str = "debil-ready";

/// What the app says.
#[derive(Debug, Serialize, Deserialize)]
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
        pictures: Vec<String>,
    },
    Rules {
        session: u64,
        rules: Vec<Rule>,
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
            prompt.images.retain(|path| match std::fs::read(path) {
                Ok(bytes) => {
                    pictures.push(STANDARD.encode(bytes));
                    true
                }
                Err(error) => {
                    let text = format!("{} could not be attached: {error}", path.display());
                    let _ = events.send(Event::notice(Level::Warning, text));
                    false
                }
            });
        }
        Down::Command {
            session,
            command,
            pictures,
        }
    }
}

fn say(message: &Up) {
    let line = serde_json::to_string(message).expect("messages are plain data");
    // One lock for all of it, so that lines of several threads do not mix.
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

struct Running {
    commands: UnboundedSender<Command>,
    rules: Arc<RuleStore>,
    project: PathBuf,
}

/// What agents read ends up in here.
fn open_only_to_us(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

static AWAY: AtomicBool = AtomicBool::new(false);

/// Whether this program is the part of the app that runs on a server or in a container.
pub fn is_away() -> bool {
    AWAY.load(Ordering::Relaxed)
}

/// Works until the connection ends, which also ends every agent.
pub fn run() -> Result<()> {
    AWAY.store(true, Ordering::Relaxed);
    crate::config::load_shell_path();
    open_only_to_us(&data_dir())?;
    std::thread::spawn(|| forget_pictures(&data_dir().join("pictures")));
    println!("{READY}");
    let runtime = Runtime::new();
    let mut sessions: HashMap<u64, Running> = HashMap::new();
    for line in std::io::stdin().lock().lines() {
        let message = match serde_json::from_str(&line?) {
            Ok(message) => message,
            Err(error) => {
                eprintln!("unknown message: {error}");
                continue;
            }
        };
        match message {
            Down::Call { id, name, args } => {
                std::thread::spawn(move || {
                    let answer = answer(&name, args).map_err(|e| format!("{e:#}"));
                    say(&Up::Answer { id, answer });
                });
            }
            Down::Start { session, start } => {
                sessions.retain(|_, s| !s.commands.is_closed());
                let short = start.short;
                let spec = start.spec();
                let (rules, project) = (spec.rules.clone(), spec.project.clone());
                let folder = spec.context_file.parent().map(Path::to_owned);
                let Handle {
                    commands,
                    mut events,
                } = runtime.start(spec);
                std::thread::spawn(move || {
                    while let Some(event) = events.blocking_recv() {
                        say(&Up::Event { session, event });
                    }
                    if let Some(folder) = folder.filter(|_| short) {
                        let _ = std::fs::remove_dir_all(folder);
                    }
                });
                sessions.insert(
                    session,
                    Running {
                        commands,
                        rules,
                        project,
                    },
                );
            }
            Down::Command {
                session,
                mut command,
                pictures,
            } => {
                let Some(running) = sessions.get(&session) else {
                    continue;
                };
                if let Command::Prompt(prompt) | Command::Steer(prompt) = &mut command {
                    prompt.images = keep(&prompt.images, &pictures);
                }
                let _ = running.commands.send(command);
            }
            Down::Rules { session, rules } => {
                if let Some(running) = sessions.get(&session) {
                    running.rules.lend(&running.project, rules);
                }
            }
        }
    }
    drop(sessions);
    runtime.shutdown();
    Ok(())
}

/// Removes pictures that no conversation has needed for a month.
fn forget_pictures(dir: &Path) {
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
fn keep(names: &[PathBuf], pictures: &[String]) -> Vec<PathBuf> {
    let dir = data_dir().join("pictures");
    let one = |(name, picture): (&PathBuf, &String)| {
        let kind = name.extension().and_then(|e| e.to_str()).unwrap_or("png");
        let file = dir.join(format!("{}.{kind}", uuid::Uuid::new_v4()));
        let written = std::fs::create_dir_all(&dir)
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
        _ => only_there(name, args),
    }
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
        "delete session" => {
            let (id,): (String,) = from_value(args)?;
            to_value(crate::store::delete_session(&file(&id))?)?
        }
        _ => bail!("the server does not know {name}"),
    })
}
