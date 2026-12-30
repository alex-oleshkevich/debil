//! The server on another computer. There is one for each person. It keeps the sessions and
//! goes on without a connection, until there is nothing left to do.

use super::*;
use crate::runtime::{Handle, Runtime};
use crate::server::{Heard, Parts, start};
use crate::store::Store;
use anyhow::Context as _;
use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::Shutdown;
use std::os::fd::AsRawFd as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::oneshot;

/// Without windows and without anything to do, it ends after this.
const REST: Duration = Duration::from_secs(30 * 60);
/// Whoever does not take what is said for so long is gone.
const DEAF: Duration = Duration::from_secs(60);
/// The name of a socket cannot be longer than about this.
const LONG: usize = 100;

/// Where its sessions are, apart from those of an app that the same person may use there.
pub(super) fn home() -> PathBuf {
    data_dir().join("server")
}

/// The same, made and closed to other people, together with the pictures, sessions and
/// worktrees beside it.
pub(super) fn closed_home() -> Result<PathBuf> {
    open_only_to_us(&data_dir())?;
    let home = home();
    open_only_to_us(&home)?;
    Ok(home)
}

/// What agents read ends up in here.
fn open_only_to_us(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// The app copies every build under a name of its own.
pub(super) fn version() -> String {
    let own = std::env::current_exe().ok();
    let name = own.as_ref().and_then(|own| own.file_name());
    name.unwrap_or_default().to_string_lossy().into_owned()
}

/// The socket, and what has to stay open while its name is used.
fn socket(home: &Path) -> std::io::Result<(PathBuf, Option<std::fs::File>)> {
    let path = home.join("socket");
    if path.as_os_str().len() < LONG {
        return Ok((path, None));
    }
    let dir = std::fs::File::open(home)?;
    let short = format!("/proc/self/fd/{}/socket", dir.as_raw_fd());
    Ok((short.into(), Some(dir)))
}

pub(super) fn connect(home: &Path) -> std::io::Result<UnixStream> {
    let (path, _dir) = socket(home)?;
    UnixStream::connect(path)
}

struct Daemon {
    heard: UnboundedSender<Heard>,
    store: Arc<Store>,
    rules: Arc<RuleStore>,
    runtime: Arc<Runtime>,
    home: PathBuf,
    epoch: String,
    /// The last request of each window, and the connection it has now.
    windows: Mutex<HashMap<u64, (u64, u64)>>,
    connections: AtomicU64,
}

/// Works until nobody needs it any more.
pub fn daemon() -> Result<()> {
    AWAY.store(true, Ordering::Relaxed);
    let home = closed_home()?;
    let lock = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        // The store has a lock of its own.
        .open(home.join("running"))?;
    // SAFETY: the file is open.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        // Another one was faster.
        return Ok(());
    }
    // The keys of whoever is connected, in one place for agents that were started before.
    let keys = home.join("keys");
    // SAFETY: there is no other thread yet.
    unsafe { std::env::set_var("SSH_AUTH_SOCK", &keys) };
    crate::config::load_shell_path();
    let store = Arc::new(Store::open(home.clone())?);
    let mut runtime = Runtime::new();
    runtime.terminal_app = Some(crate::tui::Hub::new());
    runtime.shells = Some(crate::tui::Hub::with(crate::tui::SHELL_HISTORY));
    runtime.debugger = Some(crate::debug::Hub::new(home.join("breakpoints.json")));
    runtime.person = Some(Arc::default());
    let runtime = Arc::new(runtime);
    let rules = Arc::new(RuleStore::load(home.join("rules.json")));
    std::thread::spawn(|| forget_pictures(&data_dir().join("pictures")));
    let (heard, hears) = unbounded_channel();
    let rest = std::env::var("DEBIL_SERVER_REST").ok();
    let rest = rest.and_then(|rest| rest.parse().ok());
    let parts = Parts {
        store: store.clone(),
        rules: rules.clone(),
        runtime: runtime.clone(),
        rest: Some(rest.map_or(REST, Duration::from_secs)),
    };
    let (path, dir) = socket(&home)?;
    let _ = std::fs::remove_file(home.join("socket"));
    let listener = UnixListener::bind(path).context("the socket")?;
    drop(dir);
    let (ending, own, place) = (heard.clone(), runtime.clone(), home.clone());
    let first = move || {
        tokio::task::spawn_local(async move {
            use tokio::signal::unix::{SignalKind, signal};
            if let Ok(mut asked) = signal(SignalKind::terminate()) {
                asked.recv().await;
                let _ = ending.send(Heard::End);
            }
        });
    };
    let last = move || {
        // Nobody finds it any more while the agents end.
        let _ = std::fs::remove_file(place.join("socket"));
        own.shutdown();
        std::process::exit(0);
    };
    start(parts, hears, first, last);
    let daemon = Arc::new(Daemon {
        heard,
        store,
        rules,
        runtime,
        home,
        epoch: uuid::Uuid::new_v4().to_string(),
        windows: Mutex::default(),
        connections: AtomicU64::new(1),
    });
    for stream in listener.incoming() {
        let (daemon, stream) = (daemon.clone(), stream?);
        std::thread::spawn(move || {
            if let Err(error) = daemon.serve(stream) {
                eprintln!("a connection: {error:#}");
            }
        });
    }
    drop(lock);
    Ok(())
}

/// Lines of several threads do not mix.
#[derive(Clone)]
struct Out(Arc<Mutex<UnixStream>>);

impl Out {
    fn say(&self, message: &Up) {
        let line = serde_json::to_string(message).expect("messages are plain data");
        let mut out = self.0.lock().expect("not poisoned");
        if writeln!(out, "{line}").is_err() {
            // A part of a line may be out, so nothing can follow it.
            let _ = out.shutdown(Shutdown::Both);
        }
    }
}

struct Running {
    commands: UnboundedSender<Command>,
    rules: Arc<RuleStore>,
    project: PathBuf,
}

impl Daemon {
    fn serve(&self, stream: UnixStream) -> Result<()> {
        stream.set_write_timeout(Some(DEAF))?;
        let out = Out(Arc::new(Mutex::new(stream.try_clone()?)));
        let (tell, needed) = oneshot::channel();
        let _ = self.heard.send(Heard::Needed(tell));
        out.say(&Up::Hello {
            version: version(),
            protocol: PROTOCOL,
            needed: needed.blocking_recv()?,
        });
        let _ = self.heard.send(Heard::Connected(true));
        let connection = self.connections.fetch_add(1, Ordering::Relaxed);
        let mut window = None;
        // Short questions, which end with the connection.
        let mut sessions: HashMap<u64, Running> = HashMap::new();
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            match serde_json::from_str(&line) {
                Ok(message) => self.hear(message, &out, connection, &mut window, &mut sessions),
                Err(error) => eprintln!("unknown message: {error}"),
            }
        }
        for running in sessions.into_values() {
            let _ = running.commands.send(Command::Shutdown);
        }
        if let Some(window) = window
            && self.windows.lock().expect("not poisoned").get(&window).is_some_and(|w| w.1 == connection)
        {
            let _ = self.heard.send(Heard::Left(window));
        }
        let _ = self.heard.send(Heard::Connected(false));
        Ok(())
    }

    fn hear(
        &self,
        message: Down,
        out: &Out,
        connection: u64,
        window: &mut Option<u64>,
        sessions: &mut HashMap<u64, Running>,
    ) {
        match message {
            Down::From { keys } => {
                let place = self.home.join("keys");
                if let Some(keys) = keys.filter(|keys| *keys != place) {
                    let _ = std::fs::remove_file(&place);
                    let _ = std::os::unix::fs::symlink(keys, place);
                }
            }
            Down::Leave => drop(self.heard.send(Heard::End)),
            Down::Join { window: id, open } => {
                if let Some(old) = window.replace(id).filter(|old| *old != id) {
                    let _ = self.heard.send(Heard::Left(old));
                }
                let got = {
                    let mut windows = self.windows.lock().expect("not poisoned");
                    let known = windows.entry(id).or_default();
                    known.1 = connection;
                    known.0
                };
                out.say(&Up::Joined {
                    epoch: self.epoch.clone(),
                    got,
                });
                let (say, mut told) = unbounded_channel();
                let _ = self.heard.send(Heard::Came(id, Some(open), say));
                let out = out.clone();
                std::thread::spawn(move || {
                    while let Some(told) = told.blocking_recv() {
                        let told = Box::new(told);
                        out.say(&Up::Told { told });
                    }
                });
            }
            Down::Ask {
                number,
                wants,
                mut ask,
                pictures,
            } => {
                let Some(id) = *window else { return };
                if number > 0 {
                    let mut windows = self.windows.lock().expect("not poisoned");
                    let known = windows.entry(id).or_default();
                    // It was sent again, since nobody knew whether it had arrived.
                    if number <= known.0 {
                        return out.say(&Up::Got { number });
                    }
                    known.0 = number;
                }
                if let Ask::Create(_, prompt) | Ask::To(_, crate::server::Do::Submit { prompt, .. }) =
                    &mut *ask
                {
                    let place = self.store.root.join("attachments");
                    prompt.images = keep(&place, &prompt.images, &pictures);
                }
                let answer = if wants { number } else { 0 };
                let _ = self.heard.send(Heard::Ask(id, answer, *ask));
                if number > 0 {
                    out.say(&Up::Got { number });
                }
            }
            Down::Lend {
                rules,
                trusted,
                logins,
            } => {
                let kept = rules.map_or(Ok(()), |rules| self.rules.replace(rules));
                let known = trusted.map_or(Ok(()), |all| self.store.trust_only(&all));
                if let Err(error) = kept.and(known) {
                    eprintln!("what was decided could not be kept: {error:#}");
                }
                for (server, token) in logins {
                    self.runtime.logins.set(&server, crate::oauth::lent(token));
                }
            }
            Down::Call { id, name, args } => {
                let out = out.clone();
                std::thread::spawn(move || {
                    let answer = answer(&name, args).map_err(|e| format!("{e:#}"));
                    out.say(&Up::Answer { id, answer });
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
                } = self.runtime.start(spec);
                let out = out.clone();
                std::thread::spawn(move || {
                    while let Some(event) = events.blocking_recv() {
                        out.say(&Up::Event { session, event });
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
                    return;
                };
                if let Command::Prompt(prompt) | Command::Steer(prompt) = &mut command {
                    let place = data_dir().join("pictures");
                    prompt.images = keep(&place, &prompt.images, &pictures);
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
}
