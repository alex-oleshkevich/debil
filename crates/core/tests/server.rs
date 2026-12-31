//! A window without a window: what it asks the server, and what its copy looks like then.
//! Everything runs three times: inside the process, over lines of JSON, and with the server on
//! another computer, where a stand-in for `ssh` runs it in another home folder right here.

use alacritty_terminal::grid::Dimensions as _;
use debil_core::calls::Bytes;
use debil_core::computer::{self, Computer};
use debil_core::config::{Agent, Backend};
use debil_core::debug;
use debil_core::event::{Answer, Body, Event, Item, Level, Mode, Prompt, TurnEnd};
use debil_core::host::{self, Host};
use debil_core::rules::RuleStore;
use debil_core::runtime::Runtime;
use debil_core::server::{
    App, Ask, Back, Client, Do, Link, NewSession, News, Parts, Place, Queued, Sessions, Setup, Tally, Told,
};
use debil_core::session::{Found, Remember, Session, When};
use debil_core::store::{SessionMeta, Space, Store, write_json};
use debil_core::testing::{self, Outcome};
use debil_core::tui::{self, Screens, Size};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;

/// The computers are folders beside each other. One with a file `offline` cannot be reached.
const SSH: &str = "#!/bin/sh
while [ \"$1\" != -- ]; do shift; done
export BOX=\"$2\" XDG_CACHE_HOME=\"$HOME/cache\"
export HOME=\"$HOME/${2##*@}\"
mkdir -p \"$HOME\"
[ -e \"$HOME/offline\" ] && echo 'ssh: connect to host: No route to host' >&2 && exit 255
shift 2
exec sh -c \"$*\"
";

/// Git reads a file with this filter only once `.git/hold` is gone.
const HOLD: &str = "[filter \"hold\"]
\tclean = \"touch .git/waits; while [ -e .git/hold ]; do sleep 0.05; done; cat\"
";

/// How a test reaches the server.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Inside,
    Lines,
    Far,
}

fn main() {
    // The servers and hooks of whoever runs this must not take part.
    let home = tempfile::tempdir().unwrap();
    // SAFETY: nothing else runs yet.
    unsafe {
        std::env::set_var("HOME", home.path());
        for name in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "DEBIL_CONFIG_DIR",
            "DEBIL_DATA_DIR",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
        ] {
            std::env::remove_var(name);
        }
        // A test changes the rights of this folder.
        assert!(debil_core::config::data_dir().starts_with(home.path()));
        let bin = home.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(home.path().join(".gitconfig"), HOLD).unwrap();
        std::fs::write(bin.join("ssh"), SSH).unwrap();
        std::fs::set_permissions(bin.join("ssh"), PermissionsExt::from_mode(0o755)).unwrap();
        for machine in ["x86_64", "aarch64"] {
            let place = bin.join(format!("debil-server-{machine}"));
            symlink(env!("CARGO_BIN_EXE_debil-server"), place).unwrap();
        }
        let path = std::env::var("PATH").unwrap();
        std::env::set_var("PATH", format!("{}:{path}", bin.display()));
        std::env::set_var("DEBIL_SERVER_DIR", &bin);
        std::env::set_var("SHELL", "/bin/sh");
        // Should this be killed, they do not stay for long.
        std::env::set_var("DEBIL_SERVER_REST", "60");
    }
    the_list_knows_who_is_where();
    a_computer_that_is_not_there_leaves_no_turn(home.path());
    // The part for other computers is only built for Linux.
    let has_far = cfg!(target_os = "linux");
    if has_far {
        // The program is copied once, and then all computers have it.
        host::canonicalize(&Host::ssh("first").unwrap().join("/~")).unwrap();
    }
    let filter = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    let filter = filter.unwrap_or_default();
    type Test = (&'static str, fn(Desk));
    let tests: &[Test] = &[
        ("a_conversation_and_what_is_left_of_it", a_conversation_and_what_is_left_of_it),
        ("the_queue_goes_on_without_a_window", the_queue_goes_on_without_a_window),
        ("a_question_is_answered_by_the_copy", a_question_is_answered_by_the_copy),
        ("a_question_between_turns_ends_nothing", a_question_between_turns_ends_nothing),
        ("the_end_is_told_once_the_files_are_noted", the_end_is_told_once_the_files_are_noted),
        ("a_message_while_the_files_are_noted_comes_next", a_message_while_the_files_are_noted_comes_next),
        ("a_message_that_was_stopped_early_leaves_no_turn", a_message_that_was_stopped_early_leaves_no_turn),
        ("a_hook_asks_in_spite_of_a_yes_for_the_session", a_hook_asks_in_spite_of_a_yes_for_the_session),
        ("copies_side_chats_and_the_end_of_them", copies_side_chats_and_the_end_of_them),
        ("what_a_full_disk_refused_is_saved_later", what_a_full_disk_refused_is_saved_later),
        ("a_worktree_comes_and_goes", a_worktree_comes_and_goes),
        ("what_cannot_be_sent_comes_back", what_cannot_be_sent_comes_back),
        ("tests_run_where_the_folder_is", tests_run_where_the_folder_is),
        ("a_terminal_app_runs_where_the_session_is", a_terminal_app_runs_where_the_session_is),
        ("breakpoints_are_kept_where_the_file_is", breakpoints_are_kept_where_the_file_is),
        ("an_agent_uses_the_computer_of_the_person", an_agent_uses_the_computer_of_the_person),
    ];
    let far: &[Test] = &[
        ("agents_go_on_without_a_connection", agents_go_on_without_a_connection),
        ("nothing_is_done_twice", nothing_is_done_twice),
        ("tests_go_on_without_a_connection", tests_go_on_without_a_connection),
        ("a_terminal_app_goes_on_without_a_connection", a_terminal_app_goes_on_without_a_connection),
        ("a_terminal_stays_on_the_server", a_terminal_stays_on_the_server),
        ("breakpoints_wait_for_the_connection", breakpoints_wait_for_the_connection),
        ("the_computer_of_the_person_may_be_gone", the_computer_of_the_person_may_be_gone),
        ("a_server_that_was_killed_starts_again", a_server_that_was_killed_starts_again),
        ("a_server_keeps_its_folder_from_other_people", a_server_keeps_its_folder_from_other_people),
        ("two_windows_see_the_same", two_windows_see_the_same),
        ("a_later_window_hears_of_the_full_disk", a_later_window_hears_of_the_full_disk),
        ("a_key_is_only_sent_where_its_agent_is_used", a_key_is_only_sent_where_its_agent_is_used),
        ("a_newer_server_takes_over", a_newer_server_takes_over),
        ("older_sessions_move_to_their_server", older_sessions_move_to_their_server),
        ("its_sessions_can_leave_the_list", its_sessions_can_leave_the_list),
    ];
    let ways = [Way::Inside, Way::Lines, Way::Far];
    let runs = tests.iter().flat_map(|test| ways.map(|way| (test, way)));
    let runs = runs.chain(far.iter().map(|test| (test, Way::Far)));
    let runs = runs.filter(|((name, _), way)| name.contains(&filter) && (has_far || *way != Way::Far));
    let runs = runs.map(|((name, test), way)| {
        let test = *test;
        (name, way, std::thread::spawn(move || test(desk(way, name))))
    });
    let failed = runs.collect::<Vec<_>>().into_iter().filter_map(|(name, way, run)| {
        let failed = run.join().is_err();
        let way = match way {
            Way::Inside => "inside",
            Way::Lines => "over lines",
            Way::Far => "on a server",
        };
        println!("test {name} {way} ... {}", if failed { "FAILED" } else { "ok" });
        failed.then_some(())
    });
    let failed = failed.count();
    if has_far {
        kill(&servers(home.path()));
    }
    assert_eq!(failed, 0, "tests that failed");
}

/// The processes with such a command and such a variable.
fn processes(command: impl Fn(&str) -> bool, variable: impl Fn(&str) -> bool) -> Vec<String> {
    let all = std::fs::read_dir("/proc").unwrap().flatten();
    let all = all.filter(|process| {
        let read = |name| std::fs::read(process.path().join(name)).unwrap_or_default();
        let (line, all) = (read("cmdline"), read("environ"));
        command(&String::from_utf8_lossy(&line))
            && String::from_utf8_lossy(&all).split('\0').any(&variable)
    });
    all.map(|process| process.file_name().into_string().unwrap()).collect()
}

/// The servers whose home is this folder or in it.
fn servers(home: &Path) -> Vec<String> {
    let within = |v: &str| v.strip_prefix("HOME=").is_some_and(|v| Path::new(v).starts_with(home));
    processes(|line| line.ends_with("\0daemon\0"), within)
}

fn kill(processes: &[String]) {
    let _ = std::process::Command::new("kill").arg("-9").args(processes).status();
}

/// A model that says what it is told to, when it is told to.
struct Mock {
    url: String,
    say: Sender<&'static str>,
    /// What it says to a subagent.
    say_behind: Sender<&'static str>,
    asked: Receiver<String>,
}

fn mock() -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let ((say, says), (tell, asked)) = (channel::<&str>(), channel());
    let (say_behind, behind) = channel::<&str>();
    let says = Arc::new([Mutex::new(says), Mutex::new(behind)]);
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let (says, tell) = (says.clone(), tell.clone());
            std::thread::spawn(move || talk(stream, &says, &tell));
        }
    });
    Mock { url, say, say_behind, asked }
}

fn talk(mut stream: TcpStream, says: &[Mutex<Receiver<&str>>; 2], tell: &Sender<String>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut line, mut size, mut post) = (String::new(), 0, None);
    while reader.read_line(&mut line).unwrap_or(0) > 2 {
        post.get_or_insert(line.starts_with("POST"));
        if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
            size = n.trim().parse().unwrap();
        }
        line.clear();
    }
    if post != Some(true) {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n");
        return;
    }
    let mut body = vec![0; size];
    reader.read_exact(&mut body).unwrap();
    let body = String::from_utf8(body).unwrap();
    // It only knows its task.
    let behind = body.contains("from the parent") && !body.contains("from the person");
    let _ = tell.send(body);
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
    let _ = stream.write_all(head.as_bytes());
    let Ok(answer) = says[usize::from(behind)].lock().unwrap().recv() else { return };
    let mut chunk = |delta: serde_json::Value, end: Option<&str>| {
        let chunk = serde_json::json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]});
        let _ = write!(stream, "data: {chunk}\n\n");
    };
    // A command, or what to do with the terminal app.
    let call = match answer.split_once(' ') {
        Some(("$", command)) => Some(("bash", serde_json::json!({"command": command}).to_string())),
        Some(("fetch", url)) => Some(("fetch", serde_json::json!({"url": url}).to_string())),
        Some(("app", args)) => Some((tui::NAME, args.to_owned())),
        Some(("computer", args)) => Some((computer::NAME, args.to_owned())),
        Some(("hire", args)) => Some(("run_subagent", args.to_owned())),
        _ => None,
    };
    match call {
        Some((name, args)) => {
            let call = serde_json::json!({"index": 0, "id": "c1", "type": "function",
                "function": {"name": name, "arguments": args}});
            chunk(serde_json::json!({"tool_calls": [call]}), Some("tool_calls"));
        }
        None => {
            // Bit by bit, as a model does.
            for part in answer.split_inclusive(' ') {
                chunk(serde_json::json!({"content": part}), None);
            }
            chunk(serde_json::json!({}), Some("stop"));
        }
    }
    let _ = write!(stream, "data: [DONE]\n\n");
}

/// A screen that nobody has to look at.
struct Pretend;

impl computer::Desktop for Pretend {
    fn act(&self, args: &serde_json::Value, stop: &AtomicBool) -> anyhow::Result<(String, Option<String>)> {
        // It types into this file until somebody stops it.
        if let Some(file) = args["text"].as_str() {
            std::fs::write(file, "")?;
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
            }
            std::fs::remove_file(file)?;
        }
        Ok((format!("did {}", args["action"].as_str().unwrap()), None))
    }

    fn is_taken_over(&self) -> bool {
        false
    }

    fn typed_command(&self, _: &serde_json::Value) -> Option<String> {
        None
    }

    fn how_to_stop(&self) -> &'static str {
        "Press Escape."
    }
}

type Answered = tokio::sync::oneshot::Receiver<Result<String, String>>;

/// The part of a window that this is about.
struct Desk {
    client: Client,
    told: UnboundedReceiver<Told>,
    sessions: HashMap<String, Session>,
    /// The newest one is the first.
    order: Vec<String>,
    news: Vec<News>,
    tallies: HashMap<String, Tally>,
    /// A copy, as a window has one.
    tests: Arc<testing::Hub>,
    apps: Arc<Screens>,
    shells: Arc<Screens>,
    debug: Arc<debug::Hub>,
    errands: UnboundedReceiver<debug::Errand>,
    waiting: Vec<(Answered, debug::Errand)>,
    wants_key: Vec<(Host, String)>,
    answers: HashMap<u64, Result<String, String>>,
    mock: Mock,
    /// The folder of the project, and what it is called where it is.
    dir: PathBuf,
    real: PathBuf,
    /// Where the sessions are.
    kept: PathBuf,
    root: PathBuf,
    runtime: Arc<Runtime>,
    way: Way,
    host: Option<Host>,
    _folder: Option<tempfile::TempDir>,
}

/// Many servers are copied and started at once, on a computer that may be busy with other things.
const PATIENCE: Duration = Duration::from_secs(40);

fn git(dir: &Path, args: &[&str]) {
    let run = std::process::Command::new("git").args(args).current_dir(dir).output();
    let run = run.unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
}

fn open(root: &Path, way: Way) -> (Client, UnboundedReceiver<Told>, Arc<Runtime>) {
    let mut runtime = Runtime::new();
    runtime.terminal_app = Some(tui::Hub::new());
    runtime.debugger = Some(debug::Hub::new(root.join("breakpoints.json")));
    let computer = Computer::new(Arc::new(Pretend));
    computer.switch(true);
    runtime.computer = Some(computer);
    let runtime = Arc::new(runtime);
    // Threads of the one before may still be at their end.
    let start = Instant::now();
    let store = loop {
        match Store::open(root.join("data")) {
            Ok(store) => break store,
            Err(error) => assert!(start.elapsed() < PATIENCE, "{error:#}"),
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let parts = Parts {
        store: Arc::new(store),
        rules: Arc::new(RuleStore::load(root.join("rules.json"))),
        runtime: runtime.clone(),
        rest: None,
    };
    let (client, told) = Client::here(parts, way == Way::Lines);
    (client, told, runtime)
}

fn desk(way: Way, name: &str) -> Desk {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let home = PathBuf::from(std::env::var_os("HOME").unwrap()).join(name);
    let (dir, kept) = match way {
        Way::Far => (home.join("work"), home.join(".local/share/debil/server/sessions")),
        _ => (root.join("work"), root.join("data/sessions")),
    };
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.name", "a"]);
    git(&dir, &["config", "user.email", "a@b"]);
    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-qm", "first"]);
    let (client, told, runtime) = open(&root, way);
    let host = (way == Way::Far).then(|| Host::ssh(name).unwrap());
    let copy = debug::Hub::copy();
    let mut desk = Desk {
        client,
        told,
        sessions: HashMap::new(),
        order: vec![],
        news: vec![],
        tallies: HashMap::new(),
        tests: testing::Hub::new(),
        apps: Screens::new(tui::HISTORY),
        shells: Screens::new(tui::SHELL_HISTORY),
        debug: copy.0,
        errands: copy.1,
        waiting: vec![],
        wants_key: vec![],
        answers: HashMap::new(),
        mock: mock(),
        dir: host.as_ref().map_or(dir.clone(), |host| host.join(&dir)),
        real: dir,
        kept,
        root,
        runtime,
        way,
        host,
        _folder: Some(folder),
    };
    desk.setup();
    desk
}

impl Desk {
    fn setup(&mut self) {
        let agent = Agent {
            id: "mock".into(),
            name: "Mock".into(),
            backend: Backend::OpenAi,
            base_url: self.mock.url.clone(),
            model: Some("m".into()),
            enabled: true,
            ..Agent::default()
        };
        self.client.tell(Ask::Setup(Setup {
            agents: vec![agent],
            keys: [("mock".to_string(), "secret".to_string())].into(),
            spend_limit: None,
            tell_edits: true,
            light: false,
        }));
    }

    fn hear(&mut self, told: Told) {
        for told in self.client.hear(told) {
            self.take(told);
        }
    }

    fn take(&mut self, told: Told) {
        match told {
            Told::Start(start) => {
                for update in start.sessions {
                    self.order.push(update.session.clone());
                    self.sessions.insert(update.session.clone(), Session::copy(update));
                }
                start.debug.into_iter().for_each(|piece| self.debug.take(piece));
            }
            Told::Session { update, .. } => match self.sessions.get_mut(&update.session) {
                Some(copy) => assert!(copy.follow(*update), "nothing gets lost on the way"),
                None => {
                    self.order.insert(0, update.session.clone());
                    self.sessions.insert(update.session.clone(), Session::copy(*update));
                }
            },
            Told::Gone(id) => {
                self.sessions.remove(&id);
                self.order.retain(|known| *known != id);
            }
            Told::Tally { session, tally, .. } => drop(self.tallies.insert(session, tally)),
            Told::News(news) => self.news.push(news),
            Told::Answer(number, answer) => drop(self.answers.insert(number, answer)),
            Told::Tests(piece) => self.tests.take(piece),
            Told::WantsKey(host, agent) => self.wants_key.push((host, agent)),
            Told::Anew(host) => {
                self.tests.lose(|dir| host::of(dir).as_ref() == Some(&host));
                let there = |s: &Session| host::of(&s.meta.cwd).as_ref() == Some(&host);
                self.debug.lose(&host);
                self.shells.lose(|name| host::of(Path::new(name)).as_ref() == Some(&host));
                self.apps.lose(|id| self.sessions.get(id).is_some_and(there));
            }
            Told::Shell(name, piece) => self.shells.take(&name, piece.map(|piece| *piece)),
            Told::Debug(piece) => self.debug.take(*piece),
            Told::App(id, piece) => self.apps.take(&id, piece.map(|piece| *piece)),
            Told::Asks(id, requests) => {
                if let Some(copy) = self.sessions.get_mut(&id) {
                    copy.asks_here(requests);
                }
            }
            Told::Want(..) | Told::Unwant(_) => panic!("the client takes care of it"),
            Told::Spaces(_) | Told::Automations(_) | Told::Link(..) => {}
            Told::There(..) => panic!("the client tells it as if it were from here"),
        }
    }

    /// Listens until something is so.
    #[track_caller]
    fn until(&mut self, what: &str, mut done: impl FnMut(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            self.run_errands();
            match self.told.try_recv() {
                Ok(told) => self.hear(told),
                Err(_) if start.elapsed() < PATIENCE => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(_) => panic!(
                    "{what} did not happen (far: {}, {:?}): {:?} {:?}",
                    self.way == Way::Far,
                    self.host.as_ref().map(|host| self.client.link(host)),
                    self.news,
                    self.sessions.values().map(|s| &s.items).collect::<Vec<_>>()
                ),
            }
        }
    }

    /// What the copy of the debugger wants from the server.
    fn run_errands(&mut self) {
        while let Ok(errand) = self.errands.try_recv() {
            self.waiting.push((self.client.ask(errand.ask.clone()), errand));
        }
        for (mut answer, errand) in std::mem::take(&mut self.waiting) {
            match answer.try_recv() {
                Ok(answer) => (errand.done)(answer),
                Err(_) => self.waiting.push((answer, errand)),
            }
        }
    }

    #[track_caller]
    fn ask(&mut self, ask: Ask) -> Result<String, String> {
        let mut answer = self.client.ask(ask);
        let start = Instant::now();
        loop {
            if let Ok(answer) = answer.try_recv() {
                return answer;
            }
            assert!(start.elapsed() < PATIENCE, "no answer");
            match self.told.try_recv() {
                Ok(told) => self.hear(told),
                Err(_) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    }

    fn to(&self, id: &str, what: Do) {
        self.client.tell(Ask::To(id.into(), what));
    }

    fn submit(&self, id: &str, text: &str, when: When) {
        let prompt = text.into();
        self.to(id, Do::Submit { prompt, when, terminal: None });
    }

    fn draft(&self) -> NewSession {
        NewSession {
            dir: self.dir.clone(),
            agent: "mock".into(),
            ..NewSession::default()
        }
    }

    #[track_caller]
    fn create(&mut self, text: &str) -> String {
        let new = Box::new(self.draft());
        let id = self.ask(Ask::Create(new, text.into())).unwrap();
        assert!(self.sessions.contains_key(&id), "the copy is there before the answer");
        self.show(&id);
        id
    }

    /// As a page with its conversation does.
    fn show(&mut self, id: &str) {
        self.ask(Ask::To(id.into(), Do::Open)).unwrap();
    }

    fn ended(&self, id: &str) -> usize {
        let ended = |n: &&News| matches!(n, News::Ended(own) if own == id);
        self.news.iter().filter(ended).count()
    }

    fn said(&self, id: &str) -> Vec<String> {
        let items = self.sessions[id].items.iter();
        let said = items.filter_map(|i| match &i.body {
            Body::User(prompt) => Some(format!("> {}", prompt.text)),
            Body::Assistant { text } => Some(text.clone()),
            _ => None,
        });
        said.collect()
    }

    /// What the terminal app of a session shows.
    fn screen(&self, id: &str) -> String {
        let screen = self.apps.screen(id);
        screen.map_or(String::new(), |screen| tui::screen::text(&*screen.lock()).trim_end().to_owned())
    }

    fn messages(&self) -> Vec<String> {
        let texts = self.news.iter().filter_map(|n| match n {
            News::Message(_, text) => Some(text.clone()),
            _ => None,
        });
        texts.collect()
    }

    /// Quits, and starts again with what was saved.
    fn restart(self) -> Self {
        self.client.quit();
        self.runtime.shutdown();
        drop((self.client, self.told, self.runtime));
        let (client, told, runtime) = open(&self.root, self.way);
        let copy = debug::Hub::copy();
        let mut desk = Desk {
            client,
            told,
            runtime,
            sessions: HashMap::new(),
            order: vec![],
            news: vec![],
            tallies: HashMap::new(),
            tests: testing::Hub::new(),
            apps: Screens::new(tui::HISTORY),
            shells: Screens::new(tui::SHELL_HISTORY),
            debug: copy.0,
            errands: copy.1,
            waiting: vec![],
            wants_key: vec![],
            answers: HashMap::new(),
            ..self
        };
        desk.setup();
        let first = desk.told.blocking_recv().expect("it begins with everything");
        assert!(matches!(first, Told::Start(_)));
        desk.hear(first);
        if desk.way == Way::Far {
            // What was known of it is there at once.
            desk.client.reach();
            desk.until("the list", |d| !d.order.is_empty());
        }
        desk
    }

    fn is_connected(&self) -> bool {
        self.client.link(self.host.as_ref().unwrap()) == Some(Link::Connected)
    }

    /// Ends the connection, and there is no other one until `back`.
    fn cut(&mut self) {
        let home = self.real.parent().unwrap();
        std::fs::write(home.join("offline"), "").unwrap();
        self.drop_connection();
        self.until("the end of the connection", |d| !d.is_connected());
    }

    fn drop_connection(&self) {
        let own = format!("BOX={}", self.host.as_ref().unwrap().name());
        let carries = |line: &str| line.contains("/server-") && !line.ends_with("\0daemon\0");
        kill(&processes(carries, |v| v == own));
    }

    fn back(&mut self) {
        std::fs::remove_file(self.real.with_file_name("offline")).unwrap();
        self.client.connect(self.host.as_ref().unwrap());
        self.until("the connection", |d| d.is_connected());
    }

    /// Everything that is kept of a session.
    fn file(&self, id: &str) -> String {
        std::fs::read_to_string(self.kept.join(id).join("events.jsonl")).unwrap_or_default()
    }
}

fn a_conversation_and_what_is_left_of_it(mut desk: Desk) {
    let id = desk.create("Say hello");
    desk.until("the turn", |d| d.sessions[&id].is_running());
    desk.until("the news", |d| d.news.contains(&News::Began(id.clone())));
    let asked = desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    assert!(asked.contains("Say hello"));
    std::fs::write(desk.real.join("a.txt"), "one\ntwo\n").unwrap();
    desk.mock.say.send("Hello to all of you").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    assert_eq!(desk.said(&id), ["> Say hello", "Hello to all of you"]);
    let meta = desk.sessions[&id].meta.clone();
    assert_eq!(meta.last_end, Some(TurnEnd::Completed));
    // Nobody was looking at it.
    assert!(meta.unread && desk.news.contains(&News::Attention(id.clone())));
    desk.until("the count", |d| d.tallies.get(&id).is_some_and(|t| t.added == 1));
    desk.until("the note of the files", |d| {
        let turns = &d.sessions[&id].meta.turns.list;
        turns.len() == 1 && format!("{turns:?}").matches("Some").count() == 2
    });
    desk.client.tell(Ask::Looking(HashSet::from([id.clone()])));
    desk.to(&id, Do::Unread(false));
    desk.submit(&id, "Again", When::Next);
    desk.mock.say.send("Hello again").unwrap();
    desk.until("the second end", |d| d.ended(&id) == 2);
    assert!(!desk.sessions[&id].meta.unread);
    desk.to(&id, Do::Rename("Greetings".into()));
    desk.until("the name", |d| d.sessions[&id].title() == "Greetings");

    let mut desk = desk.restart();
    assert_eq!(desk.order, std::slice::from_ref(&id));
    // The transcript only comes once somebody looks.
    assert_eq!(desk.sessions[&id].items.len(), 0);
    assert_eq!(desk.sessions[&id].preview().as_deref(), Some("Hello again"));
    desk.to(&id, Do::Open);
    desk.until("the transcript", |d| d.said(&id).len() == 4);
    assert_eq!(desk.sessions[&id].title(), "Greetings");
}

fn what_a_full_disk_refused_is_saved_later(mut desk: Desk) {
    let id = desk.create("Say hello");
    desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    // A folder in place of the file fails like a disk that is full.
    let file = desk.kept.join(&id).join("events.jsonl");
    let aside = file.with_extension("aside");
    std::fs::rename(&file, &aside).unwrap();
    std::fs::create_dir(&file).unwrap();
    desk.mock.say.send("Hello to all of you").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    let warned = |n: &News| matches!(n, News::Message(Level::Warning, text) if text.contains("could not be saved"));
    desk.until("the warning", |d| d.news.iter().any(warned));
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&aside, &file).unwrap();
    // Nobody does anything, and it is saved.
    desk.until("the good news", |d| d.messages().iter().any(|text| text.contains("saved again")));
    let saved = desk.file(&id);
    assert!(saved.contains("Say hello") && saved.contains("Hello to all of you"), "{saved}");
    assert_eq!(desk.news.iter().filter(|n| warned(n)).count(), 1, "it is said once");
}

fn the_queue_goes_on_without_a_window(mut desk: Desk) {
    let id = desk.create("one");
    for text in ["two", "three", "four"] {
        desk.submit(&id, text, When::Next);
    }
    desk.until("the queue", |d| d.sessions[&id].meta.queue.len() == 3);
    let queued = |at: usize, text: &str| Queued { at, text: text.into() };
    // The person saw it at another place, but means this one.
    desk.to(&id, Do::Unqueue(queued(0, "three")));
    desk.to(&id, Do::Edit(Some(queued(1, "four"))));
    desk.until("the edit", |d| d.sessions[&id].editing() == Some(1));
    desk.mock.say.send("1").unwrap();
    // While it is edited, others move up.
    desk.until("the next message", |d| d.sessions[&id].editing() == Some(0));
    desk.submit(&id, "4", When::Place(1));
    desk.until("the change", |d| d.sessions[&id].editing().is_none());
    desk.mock.say.send("2").unwrap();
    desk.mock.say.send("3").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    assert_eq!(desk.said(&id), ["> one", "1", "> two", "2", "> 4", "3"]);
    // Nobody could do anything between those turns, so a Reject still knows whose changes are whose.
    desk.until("the note of the files", |d| {
        let meta = &d.sessions[&id].meta;
        meta.turns.list.len() == 3 && meta.others(&d.dir, meta.base.clone()).is_some()
    });
    // One is stopped, and the rest waits.
    desk.submit(&id, "five", When::Next);
    desk.submit(&id, "six", When::Next);
    desk.until("the queue", |d| d.sessions[&id].meta.queue.len() == 1);
    while !desk.mock.asked.recv_timeout(PATIENCE).unwrap().contains("five") {}
    desk.to(&id, Do::Stop);
    desk.until("the stop", |d| !d.sessions[&id].is_running());
    assert!(desk.sessions[&id].meta.queue_paused);
    desk.until("the news", |d| d.news.contains(&News::Halted(id.clone())));
    // The answer to the one that was stopped goes nowhere.
    desk.mock.say.send("late").unwrap();
    desk.to(&id, Do::ResumeQueue);
    desk.mock.say.send("6").unwrap();
    desk.until("the end", |d| d.said(&id).last().is_some_and(|t| t == "6"));
}

fn a_question_is_answered_by_the_copy(mut desk: Desk) {
    let id = desk.create("Run it");
    desk.mock.say.send("$ touch made").unwrap();
    desk.until("the question", |d| !d.sessions[&id].requests.is_empty());
    desk.until("the news", |d| d.news.contains(&News::Attention(id.clone())));
    assert!(!desk.real.join("made").exists());
    let request = desk.sessions[&id].requests[0].id.clone();
    desk.to(&id, Do::Answer {
        request,
        answer: Answer::Allow { command: None },
        remember: Remember::Session,
    });
    desk.until("the answer", |d| d.sessions[&id].requests.is_empty());
    desk.mock.say.send("Done").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    assert!(desk.real.join("made").exists());
    // What the person takes back is as it was before the message.
    let snapshots = desk.sessions[&id].meta.snapshots.clone();
    let tree = snapshots.values().next().unwrap().clone();
    desk.to(&id, Do::PutBack(Back::Folders(vec![(desk.dir.clone(), tree)])));
    let put = |n: &News| matches!(n, News::PutBack(_, Level::Info, text, undo, false)
        if text == "1 file was put back." && undo.len() == 1);
    desk.until("the way back", |d| d.news.iter().any(put));
    assert!(!desk.real.join("made").exists());
}

fn a_question_between_turns_ends_nothing(mut desk: Desk) {
    let id = desk.create("A task from the person");
    let hire = r#"hire {"profile":"general","title":"Work","task":"A task from the parent","background":true}"#;
    desk.mock.say.send(hire).unwrap();
    desk.mock.say.send("I wait").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    let turns = desk.sessions[&id].meta.turns.clone();
    assert!(turns.list.len() == 1 && turns.list[0].after.is_some(), "{turns:?}");
    std::fs::write(desk.real.join("a.txt"), "one\nmine\n").unwrap();
    desk.mock.say_behind.send("$ touch made").unwrap();
    desk.until("the question", |d| !d.sessions[&id].requests.is_empty());
    // Whatever was told with it is here after this answer.
    desk.show(&id);
    assert!(!desk.sessions[&id].is_running());
    assert_eq!(desk.ended(&id), 1, "a question is not the end of a turn");
    assert_eq!(desk.sessions[&id].meta.turns, turns);
}

/// Git waits from now on, in the repository of the desk, while the first of these files is
/// there. The second one comes once it waits.
fn hold(desk: &Desk) -> (PathBuf, PathBuf) {
    if desk.way == Way::Far {
        std::fs::write(desk.real.with_file_name(".gitconfig"), HOLD).unwrap();
    }
    let place = desk.real.join(".git");
    std::fs::write(place.join("hold"), "").unwrap();
    std::fs::write(desk.real.join("slow"), "x").unwrap();
    std::fs::write(desk.real.join(".gitattributes"), "slow filter=hold\n").unwrap();
    (place.join("hold"), place.join("waits"))
}

fn the_end_is_told_once_the_files_are_noted(mut desk: Desk) {
    let id = desk.create("one");
    // The files before the message are noted by now.
    desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    let (hold, waits) = hold(&desk);
    desk.mock.say.send("1").unwrap();
    desk.until("the note of the files", |_| waits.exists());
    // Whatever was told before is here after this answer.
    desk.show(&id);
    let (running, ended) = (desk.sessions[&id].is_running(), desk.ended(&id));
    std::fs::remove_file(hold).unwrap();
    assert!(running && ended == 0, "nobody may think that it has ended: {running} {ended}");
    desk.until("the end", |d| d.ended(&id) == 1);
    let meta = &desk.sessions[&id].meta;
    let after = meta.turns.list[0].after.clone();
    assert!(after.is_some());
    let others = meta.others(&desk.dir, meta.base.clone()).unwrap();
    assert_eq!(others.last(), Some(&(after.unwrap(), None)), "what comes now is the person's");
}

fn a_message_while_the_files_are_noted_comes_next(mut desk: Desk) {
    let id = desk.create("one");
    desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    let (hold, waits) = hold(&desk);
    desk.mock.say.send("1").unwrap();
    desk.until("the note of the files", |_| waits.exists());
    desk.submit(&id, "two", When::Now);
    // It has arrived before this is answered.
    desk.show(&id);
    let queue = desk.sessions[&id].meta.queue.iter().map(|p| p.text.clone()).collect::<Vec<_>>();
    std::fs::remove_file(hold).unwrap();
    assert_eq!(queue, ["two"], "the agent is done and cannot be guided");
    desk.mock.say.send("2").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    assert_eq!(desk.said(&id), ["> one", "1", "> two", "2"]);
}

fn a_message_that_was_stopped_early_leaves_no_turn(mut desk: Desk) {
    let id = desk.create("one");
    desk.mock.say.send("1").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    let turns = desk.sessions[&id].meta.turns.clone();
    let (hold, waits) = hold(&desk);
    desk.submit(&id, "two", When::Next);
    desk.until("the turn", |d| d.sessions[&id].is_running());
    desk.until("the note of the files", |_| waits.exists());
    desk.to(&id, Do::Stop);
    desk.until("the stop", |d| !d.sessions[&id].is_running());
    std::fs::remove_file(hold).unwrap();
    let meta = &desk.sessions[&id].meta;
    assert_eq!(meta.turns, turns);
    assert!(meta.others(&desk.dir, meta.base.clone()).is_some(), "Reject still works");
}

fn a_hook_asks_in_spite_of_a_yes_for_the_session(mut desk: Desk) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    let (tell, asked) = channel();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().map_while(Result::ok) {
            let lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let head: Vec<String> = lines.map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
            let Some(path) = head.first().and_then(|line| line.split(' ').nth(1)) else { continue };
            let answer = match path {
                "/open" => "302 Found\r\nlocation: /private/key",
                _ => "200 OK\r\ncontent-type: text/plain",
            };
            let _ = tell.send(path.to_owned());
            let _ = write!(stream, "HTTP/1.1 {answer}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
        }
    });
    let ask = r#"{"hookSpecificOutput":{"permissionDecision":"ask","permissionDecisionReason":"look first"}}"#;
    let hook = format!(r#"case "$(cat)" in *"/private/key"*) echo '{ask}';; esac"#);
    let hooks = serde_json::json!({ "PermissionRequest": [{ "hooks": [{ "command": hook }] }] });
    std::fs::create_dir(desk.real.join(".debil")).unwrap();
    std::fs::write(desk.real.join(".debil/hooks.v1.json"), hooks.to_string()).unwrap();
    // Hooks of a folder only run once it is trusted.
    write_json(&desk.root.join("data/trusted.json"), &[&desk.dir]).unwrap();

    let id = desk.create("Read it");
    desk.mock.say.send(format!("fetch {site}/open").leak()).unwrap();
    desk.until("the question", |d| !d.sessions[&id].requests.is_empty());
    let first = desk.sessions[&id].requests[0].clone();
    assert_eq!(first.reason, "");
    let yes = Answer::Allow { command: None };
    desk.to(&id, Do::Answer { request: first.id, answer: yes, remember: Remember::Session });
    // That yes is for the whole site, and the page moved within it.
    desk.until("the question of the hook", |d| {
        d.sessions[&id].requests.first().is_some_and(|request| request.reason == "look first")
    });
    answer(&mut desk, &id, Answer::Deny { feedback: None }, Remember::Once);
    desk.mock.say.send("Done").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    assert_eq!(asked.try_iter().collect::<Vec<_>>(), ["/open"]);
}

const SEE: &str = r#"computer {"action":"screenshot"}"#;
const CLICK: &str = r#"computer {"action":"click","x":1,"y":1}"#;

fn answer(desk: &mut Desk, id: &str, answer: Answer, remember: Remember) {
    desk.until("the question", |d| !d.sessions[id].requests.is_empty());
    let request = desk.sessions[id].requests[0].id.clone();
    desk.to(id, Do::Answer { request, answer, remember });
    desk.until("the end of the question", |d| d.sessions[id].requests.is_empty());
}

fn an_agent_uses_the_computer_of_the_person(mut desk: Desk) {
    // The setup comes before anything else, and so does what this computer offers.
    let id = desk.create("Look at it");
    desk.mock.say.send(SEE).unwrap();
    desk.until("the question", |d| !d.sessions[&id].requests.is_empty());
    let request = desk.sessions[&id].requests[0].clone();
    assert_eq!(request.title, computer::QUESTION);
    assert_eq!(request.id.starts_with("here-"), desk.way == Way::Far, "{}", request.id);
    desk.until("the news", |d| d.news.contains(&News::Attention(id.clone())));
    let no = Answer::Deny { feedback: Some("not now".into()) };
    answer(&mut desk, &id, no, Remember::Once);
    desk.mock.say.send(SEE).unwrap();
    answer(&mut desk, &id, Answer::Allow { command: None }, Remember::Session);
    // Nobody is asked a second time.
    desk.mock.say.send(CLICK).unwrap();
    desk.mock.say.send("Done").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    let last = desk.mock.asked.try_iter().last().unwrap();
    for part in ["declined this and said: not now", "did screenshot", "did click"] {
        assert!(last.contains(part), "{part}: {last}");
    }

    // A question goes with the turn that led to it, and so does what is under way.
    let other = desk.create("Once more");
    desk.mock.say.send(SEE).unwrap();
    desk.until("the question", |d| !d.sessions[&other].requests.is_empty());
    desk.to(&other, Do::Stop);
    desk.until("no question", |d| d.sessions[&other].requests.is_empty() && d.ended(&other) == 1);
    let computer = desk.runtime.computer.clone().unwrap();
    desk.submit(&id, "Type", When::Next);
    let file = desk.root.join("typed");
    let kind = serde_json::json!({"action": "type", "text": file});
    desk.mock.say.send(format!("computer {kind}").leak()).unwrap();
    desk.until("the agent at work", |_| file.exists());
    assert_eq!(computer.user().as_ref(), Some(&id));
    desk.to(&id, Do::Stop);
    desk.until("the end of it", |d| d.ended(&id) == 2 && !file.exists());

    // Whoever chose this here is not asked.
    let new = NewSession { mode: Mode::Bypass, ..desk.draft() };
    let bold = desk.ask(Ask::Create(Box::new(new), "Go".into())).unwrap();
    desk.show(&bold);
    computer.stop();
    desk.mock.say.send(CLICK).unwrap();
    desk.mock.say.send("Done").unwrap();
    desk.until("the end", |d| d.ended(&bold) == 1);
    assert!(desk.mock.asked.try_iter().last().unwrap().contains("did click"));
}

fn the_computer_of_the_person_may_be_gone(mut desk: Desk) {
    let id = desk.create("Look at it");
    desk.mock.say.send(SEE).unwrap();
    desk.until("the question", |d| !d.sessions[&id].requests.is_empty());
    desk.cut();
    // Nobody can answer it now, and nobody waits for that.
    desk.until("no question", |d| d.sessions[&id].requests.is_empty());
    desk.mock.say.send(SEE).unwrap();
    desk.mock.say.send("Then without it").unwrap();
    let told = |text: &str| while !desk.mock.asked.recv_timeout(PATIENCE).unwrap().contains(text) {};
    told("was lost meanwhile");
    told("not connected right now");
    desk.back();
    desk.until("the end", |d| !d.sessions[&id].is_running());
    desk.submit(&id, "Again", When::Next);
    desk.mock.say.send(SEE).unwrap();
    answer(&mut desk, &id, Answer::Allow { command: None }, Remember::Once);
    desk.mock.say.send("Done").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    assert!(desk.mock.asked.try_iter().last().unwrap().contains("did screenshot"));

    // Another window that the person has not used is not asked.
    let mut other = from_elsewhere(&desk);
    let host = other.host.clone().unwrap();
    other.client.meet(&host);
    other.until("the session", |d| d.sessions.contains_key(&id));
    desk.submit(&id, "And now", When::Next);
    desk.mock.say.send(SEE).unwrap();
    desk.until("the question", |d| !d.sessions[&id].requests.is_empty());
    let begun = |d: &Desk| d.sessions[&id].is_running();
    other.until("the turn", begun);
    assert!(other.sessions[&id].requests.is_empty());
}

fn copies_side_chats_and_the_end_of_them(mut desk: Desk) {
    let id = desk.create("Say hello");
    desk.mock.say.send("Hello").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    let copy = desk.ask(Ask::To(id.clone(), Do::Duplicate)).unwrap();
    let side = desk.ask(Ask::To(id.clone(), Do::SideChat)).unwrap();
    assert_eq!(desk.order, [side.clone(), copy.clone(), id.clone()]);
    desk.show(&copy);
    assert_eq!(desk.said(&copy), desk.said(&id));
    assert_eq!(desk.sessions[&copy].title(), "Say hello (copy)");
    let meta = &desk.sessions[&side].meta;
    assert!(meta.side && meta.mode == Mode::Ask && meta.parent.as_ref() == Some(&id));
    // The side chat goes with it, the copy does not.
    desk.to(&id, Do::Delete);
    desk.until("the end of both", |d| d.order == [copy.clone()]);
    let gone = desk.kept.join(&id);
    desk.until("the files", |_| !gone.exists());
    assert!(desk.ask(Ask::To("nobody".into(), Do::Duplicate)).is_err());
}

fn a_worktree_comes_and_goes(mut desk: Desk) {
    std::fs::write(desk.real.join("b.txt"), "new\n").unwrap();
    let new = NewSession { place: Place::NewWorktree, ..desk.draft() };
    let id = desk.ask(Ask::Create(Box::new(new), "Fix it".into())).unwrap();
    desk.show(&id);
    desk.mock.say.send("Fixed").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    let meta = desk.sessions[&id].meta.clone();
    let tree = meta.worktree.unwrap();
    assert!(host::exists(&tree.path) && meta.cwd == tree.path && tree.origin == desk.dir);
    let notice = |i: &debil_core::event::Item| matches!(&i.body, Body::Notice { text, .. }
        if text.contains("without 1 uncommitted change"));
    assert!(desk.sessions[&id].items.iter().any(notice));
    desk.client.tell(Ask::TakeWorktree(tree.clone(), None, true));
    desk.until("the way back", |d| d.sessions[&id].meta.cwd == d.dir);
    assert!(!host::exists(&tree.path) && desk.sessions[&id].meta.worktree.is_none());
    desk.until("the visit", |d| d.news.contains(&News::Visit(d.dir.clone())));
    desk.until("the message", |d| d.messages().iter().any(|t| t.contains("Worktree removed.")));
}

fn what_cannot_be_sent_comes_back(mut desk: Desk) {
    let id = desk.create("Say hello");
    desk.mock.say.send("Hello").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    desk.client.tell(Ask::Setup(Setup::default()));
    desk.submit(&id, "Are you there?", When::Next);
    let back = News::Unsent(id.clone(), "Are you there?".into());
    desk.until("the message", |d| d.news.contains(&back));
    assert!(desk.messages()[0].contains("is no longer set up"));
    assert!(!desk.sessions[&id].is_running());
    let new = NewSession { dir: desk.dir.join("missing"), ..desk.draft() };
    desk.setup();
    let error = desk.ask(Ask::Create(Box::new(new), "x".into())).unwrap_err();
    assert!(error.contains("missing"), "{error}");
    assert_eq!(desk.order.len(), 1);
}

fn agents_go_on_without_a_connection(mut desk: Desk) {
    let id = desk.create("Run it");
    desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    desk.cut();
    // It gets on until it needs an answer.
    desk.mock.say.send("$ touch made").unwrap();
    // What is sent meanwhile comes back, and is not lost.
    desk.submit(&id, "And then?", When::Next);
    let back = News::Unsent(id.clone(), "And then?".into());
    desk.until("the message", |d| d.news.contains(&back));
    desk.back();
    desk.until("the question", |d| !d.sessions[&id].requests.is_empty());
    let request = desk.sessions[&id].requests[0].id.clone();
    desk.to(&id, Do::Answer {
        request,
        answer: Answer::Allow { command: None },
        remember: Remember::Once,
    });
    desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    assert!(desk.real.join("made").exists());
    desk.cut();
    desk.mock.say.send("It is done").unwrap();
    desk.until("the end", |d| d.file(&id).contains("It is done"));
    assert_eq!(desk.said(&id), ["> Run it"]);
    // An app that is started now shows what it knew.
    let mut desk = desk.restart();
    assert_eq!(desk.sessions[&id].title(), "Run it");
    assert!(desk.sessions[&id].is_running());
    assert_eq!(desk.sessions[&id].items.len(), 0);
    desk.to(&id, Do::Open);
    desk.back();
    desk.until("the transcript", |d| d.said(&id) == ["> Run it", "It is done"]);
    desk.until("the end of the turn", |d| !d.sessions[&id].is_running());
    // The key was only lent.
    let home = desk.real.parent().unwrap();
    let find = std::process::Command::new("grep").args(["-rl", "secret"]).arg(home).output();
    let found = String::from_utf8(find.unwrap().stdout).unwrap();
    assert_eq!(found, "", "the key is kept there");
}

fn nothing_is_done_twice(mut desk: Desk) {
    let id = desk.create("one");
    let texts: Vec<String> = (0..12).map(|n| format!("m{n}")).collect();
    for (n, text) in texts.iter().enumerate() {
        desk.submit(&id, text, When::Next);
        if n % 3 == 1 {
            desk.drop_connection();
            desk.until("the end of the connection", |d| !d.is_connected());
            desk.client.connect(desk.host.as_ref().unwrap());
        }
        if n % 3 == 2 {
            desk.until("the connection", |d| d.is_connected());
        }
    }
    let queue = |d: &Desk| -> Vec<String> {
        d.sessions[&id].meta.queue.iter().map(|p| p.text.clone()).collect()
    };
    // What was not sent for sure came back to the person.
    let back = |d: &Desk| d.news.iter().filter(|n| matches!(n, News::Unsent(..))).count();
    desk.until("the queue", |d| queue(d).len() + back(d) == texts.len());
    let mut all = queue(&desk);
    all.extend(desk.news.iter().filter_map(|n| match n {
        News::Unsent(_, prompt) => Some(prompt.text.clone()),
        _ => None,
    }));
    all.sort_by_key(|text| text[1..].parse::<u32>().unwrap());
    assert_eq!(all, texts);
}

fn a_server_that_was_killed_starts_again(mut desk: Desk) {
    let id = desk.create("one");
    desk.mock.say.send("1").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    desk.submit(&id, "two", When::Next);
    while !desk.mock.asked.recv_timeout(PATIENCE).unwrap().contains("two") {}
    let home = desk.real.parent().unwrap().to_owned();
    let old = servers(&home);
    assert_eq!(old.len(), 1);
    kill(&old);
    desk.until("the end of the connection", |d| !d.is_connected());
    // Nobody has to do anything for that.
    desk.until("the connection", |d| d.is_connected());
    desk.until("the end of the turn", |d| !d.sessions[&id].is_running());
    let new = servers(&home);
    assert!(new.len() == 1 && new != old);
    // The answer to the old one goes nowhere.
    desk.mock.say.send("late").unwrap();
    desk.submit(&id, "three", When::Next);
    desk.mock.say.send("3").unwrap();
    desk.until("the answer", |d| d.said(&id).last().is_some_and(|t| t == "3"));
    assert_eq!(desk.said(&id)[..2], ["> one", "1"]);
}

fn a_server_keeps_its_folder_from_other_people(mut desk: Desk) {
    let rights = |dir: &Path| dir.metadata().unwrap().permissions().mode() & 0o777;
    let open = |dir: &Path| std::fs::set_permissions(dir, PermissionsExt::from_mode(0o755)).unwrap();
    let id = desk.create("one");
    desk.mock.say.send("1").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    let server = desk.kept.parent().unwrap().to_owned();
    let data = server.parent().unwrap().to_owned();
    assert_eq!((rights(&data), rights(&server)), (0o700, 0o700));
    // An earlier version left it open. The next connection closes it.
    open(&data);
    desk.cut();
    desk.back();
    assert_eq!(rights(&data), 0o700);
    // So does a server that starts by itself.
    let home = desk.root.join("alone");
    let data = home.join(".local/share/debil");
    std::fs::create_dir_all(data.join("pictures")).unwrap();
    open(&data);
    let mut alone = std::process::Command::new(env!("CARGO_BIN_EXE_debil-server"));
    let mut alone = alone.arg("daemon").env("HOME", &home).spawn().unwrap();
    let socket = data.join("server/socket");
    desk.until("the server", |_| socket.exists());
    let closed = rights(&data);
    alone.kill().unwrap();
    alone.wait().unwrap();
    assert_eq!(closed, 0o700);
}

/// The same computer under another name, as from somewhere else.
fn from_elsewhere(desk: &Desk) -> Desk {
    let name = format!("me@{}", desk.host.as_ref().unwrap().name());
    let host = Host::ssh(&name).unwrap();
    let root = desk.root.join("other");
    let (client, told, runtime) = open(&root, Way::Far);
    let copy = debug::Hub::copy();
    Desk {
        client,
        told,
        runtime,
        sessions: HashMap::new(),
        order: vec![],
        news: vec![],
        tallies: HashMap::new(),
        tests: testing::Hub::new(),
        apps: Screens::new(tui::HISTORY),
        shells: Screens::new(tui::SHELL_HISTORY),
        debug: copy.0,
        errands: copy.1,
        waiting: vec![],
        wants_key: vec![],
        answers: HashMap::new(),
        mock: mock(),
        dir: host.join(&desk.real),
        real: desk.real.clone(),
        kept: desk.kept.clone(),
        root,
        way: Way::Far,
        host: Some(host),
        _folder: None,
    }
}

/// A server can say of any session that some agent works in it.
fn a_key_is_only_sent_where_its_agent_is_used(mut desk: Desk) {
    let id = desk.create("one");
    desk.mock.say.send("1").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    let mut other = from_elsewhere(&desk);
    other.setup();
    let host = other.host.clone().unwrap();
    other.client.meet(&host);
    other.until("the session", |d| d.sessions.contains_key(&id));
    other.submit(&id, "two", When::Next);
    other.until("the question", |d| !d.wants_key.is_empty());
    assert_eq!(other.wants_key, [(host.clone(), "mock".to_string())]);
    let back = News::Unsent(id.clone(), "two".into());
    assert!(other.news.contains(&back), "{:?}", other.news);
    assert!(!other.sessions[&id].is_running());
    other.client.lend_key(&host, "mock");
    other.submit(&id, "two", When::Next);
    other.until("the turn", |d| d.sessions[&id].is_running());
    assert_eq!(other.wants_key.len(), 1);
    // Where a session was started from here, nobody is asked.
    assert!(desk.wants_key.is_empty());
}

fn two_windows_see_the_same(mut desk: Desk) {
    let id = desk.create("one");
    let mut other = from_elsewhere(&desk);
    let host = other.host.clone().unwrap();
    other.client.meet(&host);
    other.until("the session", |d| d.sessions.contains_key(&id));
    assert_eq!(other.sessions[&id].meta.cwd, other.dir);
    other.to(&id, Do::Open);
    other.until("the transcript", |d| d.said(&id) == ["> one"]);
    desk.mock.say.send("1").unwrap();
    for desk in [&mut desk, &mut other] {
        desk.until("the answer", |d| d.said(&id) == ["> one", "1"]);
    }
    other.to(&id, Do::Rename("Both".into()));
    desk.until("the name", |d| d.sessions[&id].title() == "Both");
    // One goes, the other one stays.
    other.drop_connection();
    desk.to(&id, Do::Rename("One".into()));
    desk.until("the name", |d| d.sessions[&id].title() == "One");
    // Whoever comes back is told what was told to it before.
    other.tallies.clear();
    other.client.connect(&host);
    other.until("the name", |d| d.sessions[&id].title() == "One");
    other.until("the counts", |d| d.tallies.contains_key(&id));
    assert_eq!(servers(desk.real.parent().unwrap()).len(), 1);
}

fn a_later_window_hears_of_the_full_disk(mut desk: Desk) {
    let id = desk.create("one");
    desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    // A folder in place of the file fails like a disk that is full.
    let file = desk.kept.join(&id).join("events.jsonl");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    desk.mock.say.send("1").unwrap();
    let warned = |d: &Desk| d.messages().iter().filter(|text| text.contains("could not be saved")).count();
    desk.until("the warning", |d| warned(d) == 1);
    let mut other = from_elsewhere(&desk);
    other.client.meet(&other.host.clone().unwrap());
    other.until("the warning in the other window", |d| warned(d) == 1);
    // The first one is not told again.
    desk.to(&id, Do::Rename("One".into()));
    desk.until("the name", |d| d.sessions[&id].title() == "One");
    assert_eq!(warned(&desk), 1);
}

/// One that fails, one that passes, and one that waits for a file.
fn write_tests(desk: &Desk) {
    let text = "import os, time, unittest\n\nclass T(unittest.TestCase):\n    def test_a(self):\n        self.fail('no')\n    def test_b(self):\n        print('hello from b', flush=True)\n    def test_c(self):\n        while not os.path.exists('go'): time.sleep(0.05)\n";
    std::fs::write(desk.real.join("test_it.py"), text).unwrap();
}

const TESTS: &str = "python3 -m unittest -v test_it";

fn tests_run_where_the_folder_is(mut desk: Desk) {
    write_tests(&desk);
    let dir = desk.dir.clone();
    assert_eq!(testing::all(&dir), ["python -m pytest"]);
    assert!(desk.ask(Ask::Test(dir.clone(), "ls".into())).is_err());
    desk.ask(Ask::Test(dir.clone(), TESTS.into())).unwrap();
    let said = |desk: &Desk| String::from_utf8_lossy(&desk.tests.news(&dir, 0).1).into_owned();
    desk.until("the first ones", |d| d.tests.look(&dir).cases.len() >= 2);
    desk.until("what one prints", |d| said(d).contains("hello from b"));
    assert!(desk.tests.look(&dir).running);
    assert!(desk.ask(Ask::Test(dir.clone(), TESTS.into())).is_err());
    std::fs::write(desk.real.join("go"), "").unwrap();
    desk.until("the end", |d| !d.tests.look(&dir).running);
    let look = desk.tests.look(&dir);
    assert_eq!((look.count(Outcome::Failed), look.count(Outcome::Passed)), (1, 2), "{look:?}");
    let failed = look.cases.iter().find(|case| case.outcome == Outcome::Failed).unwrap();
    assert_eq!(failed.place, Some((dir.join("test_it.py"), 5)));
    assert_eq!(said(&desk).matches("hello from b").count(), 1);
    std::fs::remove_file(desk.real.join("go")).unwrap();
    desk.ask(Ask::Test(dir.clone(), TESTS.into())).unwrap();
    desk.until("the first ones", |d| d.tests.look(&dir).cases.len() >= 2);
    desk.client.tell(Ask::StopTests(dir.clone()));
    desk.until("the end", |d| !d.tests.look(&dir).running);
}

fn tests_go_on_without_a_connection(mut desk: Desk) {
    write_tests(&desk);
    let dir = desk.dir.clone();
    desk.ask(Ask::Test(dir.clone(), TESTS.into())).unwrap();
    desk.until("the first ones", |d| d.tests.look(&dir).cases.len() >= 2);
    desk.cut();
    std::fs::write(desk.real.join("go"), "").unwrap();
    assert!(desk.ask(Ask::Test(dir.clone(), TESTS.into())).is_err());
    desk.back();
    desk.until("the end", |d| !d.tests.look(&dir).running);
    assert_eq!(desk.tests.look(&dir).count(Outcome::Passed), 2);
    // A server that is gone has no tests that run.
    std::fs::remove_file(desk.real.join("go")).unwrap();
    desk.ask(Ask::Test(dir.clone(), TESTS.into())).unwrap();
    desk.until("the first ones", |d| d.tests.look(&dir).cases.len() >= 2);
    kill(&servers(desk.real.parent().unwrap()));
    desk.until("the end", |d| !d.tests.look(&dir).running);
    assert!(desk.tests.look(&dir).error.unwrap().contains("server stopped"));
    std::fs::write(desk.real.join("go"), "").unwrap();
}

/// Shows each key, and says so when there is a file.
fn write_app(desk: &Desk) {
    let text = "import os, select, sys, tty\ntty.setraw(0)\ndef say(text):\n    sys.stdout.write(text)\n    sys.stdout.flush()\nsay('\\x1b[?1049h\\x1b[2J\\x1b[Hready\\r\\n')\nsaid = False\nwhile True:\n    if select.select([0], [], [], 0.05)[0]:\n        key = os.read(0, 1).decode()\n        if key == 'q': break\n        say('<' + key + '>')\n    if not said and os.path.exists('go'):\n        said = True\n        say('\\x1b[31mgone on\\x1b[0m')\n";
    std::fs::write(desk.real.join("app.py"), text).unwrap();
}

fn start_app(desk: &mut Desk, id: &str) {
    write_app(desk);
    let (command, size) = ("python3 app.py".to_owned(), Size { columns: 40, rows: 10 });
    desk.ask(Ask::To(id.into(), Do::App(App::Start { command, size, light: false }))).unwrap();
    assert!(desk.apps.look(id).unwrap().end.is_none());
    desk.until("the screen", |d| d.screen(id).contains("ready"));
}

fn a_terminal_app_runs_where_the_session_is(mut desk: Desk) {
    let id = desk.create("What do I see?");
    let nothing = App::Start { command: " ".into(), size: Size::default(), light: false };
    assert!(desk.ask(Ask::To(id.clone(), Do::App(nothing))).is_err());
    start_app(&mut desk, &id);
    desk.to(&id, Do::App(App::Input(Bytes(b"ab".into()))));
    desk.until("the keys", |d| d.screen(&id).contains("<a><b>"));
    let size = Size { columns: 30, rows: 8 };
    desk.to(&id, Do::App(App::Resize(size)));
    desk.until("the size", |d| d.apps.screen(&id).unwrap().lock().columns() == 30);
    assert_eq!(desk.apps.look(&id).unwrap().size, size);
    assert!(desk.screen(&id).contains("<a><b>"));
    // The agent sees the same, once the person lets it.
    desk.mock.say.send("app {\"action\": \"read\"}").unwrap();
    desk.until("the question", |d| !d.sessions[&id].requests.is_empty());
    let request = desk.sessions[&id].requests[0].id.clone();
    let answer = Answer::Allow { command: None };
    desk.to(&id, Do::Answer { request, answer, remember: Remember::Session });
    while !desk.mock.asked.recv_timeout(PATIENCE).unwrap().contains("<a><b>") {}
    desk.mock.say.send("Two keys").unwrap();
    desk.until("the end of the turn", |d| d.ended(&id) == 1);
    desk.to(&id, Do::App(App::Take(true)));
    desk.until("the other hands", |d| d.apps.look(&id).unwrap().taken);
    desk.to(&id, Do::App(App::Input(Bytes(b"q".into()))));
    desk.until("the end", |d| d.apps.look(&id).unwrap().end.is_some());
    assert_eq!(desk.apps.look(&id).unwrap().end.as_deref(), Some("Ended with code 0"));
    desk.to(&id, Do::App(App::Close));
    desk.until("nothing", |d| d.apps.look(&id).is_none());
}

fn a_terminal_app_goes_on_without_a_connection(mut desk: Desk) {
    let id = desk.create("one");
    desk.mock.say.send("1").unwrap();
    desk.until("the end of the turn", |d| d.ended(&id) == 1);
    start_app(&mut desk, &id);
    desk.cut();
    std::fs::write(desk.real.join("go"), "").unwrap();
    // Nobody wants to have this typed much later.
    desk.to(&id, Do::App(App::Input(Bytes(b"x".into()))));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!desk.screen(&id).contains("gone on"));
    desk.back();
    desk.until("what it has drawn", |d| d.screen(&id).contains("gone on"));
    assert!(!desk.screen(&id).contains("<x>"));
    // Another window has the same screen.
    let mut other = from_elsewhere(&desk);
    let host = other.host.clone().unwrap();
    other.client.meet(&host);
    other.until("the screen", |d| d.screen(&id).contains("gone on"));
    other.to(&id, Do::App(App::Input(Bytes(b"y".into()))));
    for desk in [&mut desk, &mut other] {
        desk.until("the key", |d| d.screen(&id).contains("<y>"));
        assert_eq!(desk.screen(&id), "ready\ngone on<y>");
    }
    other.to(&id, Do::App(App::Close));
    desk.until("nothing", |d| d.apps.look(&id).is_none());
    start_app(&mut desk, &id);
    let home = desk.real.parent().unwrap().to_owned();
    kill(&servers(&home));
    desk.until("the end", |d| d.apps.look(&id).unwrap().end.is_some());
    assert!(desk.apps.look(&id).unwrap().end.unwrap().contains("server"));
    let within = |v: &str| v.strip_prefix("HOME=").is_some_and(|v| Path::new(v) == home);
    desk.until("the end of the program", |_| processes(|line| line.contains("app.py"), within).is_empty());
}

fn a_terminal_stays_on_the_server(mut desk: Desk) {
    let name = |desk: &Desk| desk.dir.to_string_lossy().into_owned();
    let shell = |desk: &Desk, what| Ask::Shell(desk.dir.clone(), name(desk), what);
    let start = || App::Start { command: String::new(), size: Size::default(), light: false };
    let shown = |desk: &Desk| {
        let screen = desk.shells.screen(&name(desk));
        screen.map_or(String::new(), |screen| tui::screen::text(&*screen.lock()))
    };
    let first = shell(&desk, start());
    desk.ask(first).unwrap();
    desk.client.tell(shell(&desk, App::Input(Bytes(b"X=42; pwd; echo is $X\r".into()))));
    let place = format!("\n{}\n", desk.real.display());
    desk.until("the answer", |d| shown(d).contains("is 42"));
    // A long name of a folder takes two lines.
    assert!(shown(&desk).replace('\n', "").contains(&place.replace('\n', "")), "{}", shown(&desk));
    // What runs there goes on, and the shell is the same one afterwards.
    let wait = "while [ ! -e go ]; do sleep 0.05; done; echo still $X\r";
    desk.client.tell(shell(&desk, App::Input(Bytes(wait.into()))));
    desk.until("the command", |d| shown(d).contains("done;"));
    desk.cut();
    std::fs::write(desk.real.join("go"), "").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    desk.back();
    desk.until("the end of the command", |d| shown(d).contains("still 42"));
    let number = desk.shells.look(&name(&desk)).unwrap().number;
    let again = shell(&desk, start());
    desk.ask(again).unwrap();
    assert_eq!(desk.shells.look(&name(&desk)).unwrap().number, number);
    // Another window calls the folder something else.
    let mut other = from_elsewhere(&desk);
    other.client.meet(&other.host.clone().unwrap());
    other.until("the same shell", |d| shown(d).contains("still 42"));
    other.client.tell(shell(&other, App::Close));
    desk.until("the end", |d| d.shells.look(&name(d)).is_none());
}

fn lines(desk: &Desk, file: &Path) -> Vec<u32> {
    desk.debug.points(file).iter().map(|point| point.line).collect()
}

fn breakpoints_are_kept_where_the_file_is(mut desk: Desk) {
    let file = desk.dir.join("a.txt");
    desk.debug.toggle(&file, 1);
    assert_eq!(lines(&desk, &file), [1]);
    let kept = match desk.way {
        Way::Far => desk.kept.with_file_name("breakpoints.json"),
        _ => desk.root.join("breakpoints.json"),
    };
    let name = format!("{:?}", desk.real.join("a.txt"));
    let has = |_: &Desk| std::fs::read_to_string(&kept).is_ok_and(|text| text.contains(&name));
    desk.until("the file", has);
    // A command that is no program. The debugger says so, and the window hears it.
    let dir = desk.dir.clone();
    let hub = desk.debug.clone();
    let runtime = desk.runtime.clone();
    let mut begun = runtime.run(move || async move { hub.start(&dir, "./nothing", None).await });
    let answered = std::cell::Cell::new(false);
    desk.until("the answer", |_| {
        answered.set(answered.get() || begun.try_recv().is_ok());
        answered.get()
    });
    let dir = desk.dir.clone();
    desk.until("the error", |d| d.debug.look(&dir).error.is_some());
    assert_eq!(desk.debug.look(&dir).command, "./nothing");
    desk.until("the command", |d| d.debug.command(&dir).as_deref() == Some("./nothing"));
    // The next window has it all.
    let desk = match desk.way {
        Way::Far => {
            let mut other = from_elsewhere(&desk);
            other.client.meet(&other.host.clone().unwrap());
            let file = other.dir.join("a.txt");
            other.until("the breakpoints", |d| lines(d, &file) == [1]);
            return;
        }
        _ => desk.restart(),
    };
    assert_eq!(lines(&desk, &file), [1]);
}

fn breakpoints_wait_for_the_connection(mut desk: Desk) {
    desk.create("one");
    let file = desk.dir.join("a.txt");
    desk.debug.toggle(&file, 1);
    let kept = desk.kept.with_file_name("breakpoints.json");
    desk.until("the file", |_| kept.exists());
    desk.cut();
    desk.debug.toggle(&file, 2);
    desk.debug.toggle(&file, 1);
    assert_eq!(lines(&desk, &file), [2]);
    desk.back();
    let is = |text: String| text.contains("\"line\":2") && !text.contains("\"line\":1");
    desk.until("the change", |_| std::fs::read_to_string(&kept).is_ok_and(is));
    assert_eq!(lines(&desk, &file), [2]);
}

fn a_newer_server_takes_over(mut desk: Desk) {
    let home = desk.real.parent().unwrap().to_owned();
    let old = home.join("older-server");
    std::fs::copy(env!("CARGO_BIN_EXE_debil-server"), &old).unwrap();
    let mut old = std::process::Command::new(old);
    old.arg("daemon").env("HOME", &home);
    // A program that another test starts at this moment may still hold the file that was written.
    let mut old = loop {
        match old.spawn() {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(Duration::from_millis(20))
            }
            started => break started.unwrap(),
        }
    };
    let socket = desk.kept.with_file_name("socket");
    desk.until("the older one", |_| socket.exists());
    let id = desk.create("one");
    assert!(old.wait().unwrap().success());
    assert_eq!(servers(&home).len(), 1);
    desk.mock.say.send("1").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
}

fn older_sessions_move_to_their_server(mut desk: Desk) {
    let new = desk.create("Say hello");
    desk.mock.say.send("Hello").unwrap();
    desk.until("the end", |d| d.ended(&new) == 1);
    desk.client.quit();
    desk.runtime.shutdown();
    // As an app from before left it: the conversation here, what the agent knows there.
    let there = desk.kept.parent().unwrap().with_file_name("sessions");
    let space = Space {
        id: "space".into(),
        name: "My work".into(),
        dir: desk.dir.clone(),
        agent: None,
        collapsed: false,
    };
    let picture = desk.root.join("data/attachments/one.png");
    std::fs::create_dir_all(picture.parent().unwrap()).unwrap();
    std::fs::write(&picture, "a picture").unwrap();
    let old = |title: &str, archived: bool| SessionMeta {
        title: title.into(),
        agent: "mock".into(),
        cwd: desk.dir.clone(),
        space: Some(space.id.clone()),
        archived,
        ..SessionMeta::default()
    };
    let (one, two) = (old("Older", false), old("Done", true));
    let asked = Prompt { images: vec![picture.clone()], ..Prompt::from("Look at this") };
    write_json(&desk.root.join("data/spaces.json"), &[&space]).unwrap();
    for meta in [&one, &two] {
        let dir = desk.root.join("data/sessions").join(&meta.id);
        write_json(&dir.join("meta.json"), meta).unwrap();
        let said = [Body::User(asked.clone()), Body::Assistant { text: "I see".into() }];
        let said = said.into_iter().enumerate();
        let said = said.map(|(n, body)| {
            let item = Event::Item(Item::new(n.to_string(), None, body));
            serde_json::to_string(&item).unwrap() + "\n"
        });
        std::fs::write(dir.join("events.jsonl"), said.collect::<String>()).unwrap();
        std::fs::create_dir_all(there.join(&meta.id)).unwrap();
        let context = desk.kept.join(&new).join("context.json");
        std::fs::copy(context, there.join(&meta.id).join("context.json")).unwrap();
    }

    let mut desk = desk.restart();
    desk.to(&one.id, Do::Open);
    let gone = |d: &Desk, id: &str| !d.root.join("data/sessions").join(id).join("meta.json").exists();
    desk.until("the move", |d| gone(d, &one.id) && gone(d, &two.id));
    let image = |d: &Desk| match d.sessions[&one.id].items.first().map(|i| &i.body) {
        Some(Body::User(prompt)) => prompt.images.first().cloned(),
        _ => None,
    };
    // Until then it is the one from here.
    desk.until("the transcript", |d| image(d).is_some_and(|path| host::of(&path).is_some()));
    assert_eq!(desk.said(&one.id), ["> Look at this", "I see"]);
    assert_eq!(desk.sessions.len(), 3);
    assert!(desk.sessions[&two.id].meta.archived && desk.sessions[&one.id].title() == "Older");
    assert_eq!(desk.sessions[&one.id].meta.cwd, desk.dir);
    assert_eq!(host::read(&image(&desk).unwrap()).unwrap(), b"a picture");
    // It goes on with what the agent knew.
    while desk.mock.asked.try_recv().is_ok() {}
    desk.submit(&one.id, "Again", When::Next);
    let asked = desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    assert!(asked.contains("Say hello") && asked.contains("Again"), "{asked}");
    desk.mock.say.send("Hello again").unwrap();
    desk.until("the end", |d| d.said(&one.id).last().is_some_and(|t| t == "Hello again"));
    let spaces = std::fs::read_to_string(desk.kept.with_file_name("spaces.json")).unwrap();
    assert!(spaces.contains("My work"), "{spaces}");
    let here = desk.root.join("data/spaces.json");
    let empty = |_: &Desk| !std::fs::read_to_string(&here).unwrap().contains("My work");
    desk.until("the end of the workspace here", empty);
}

fn its_sessions_can_leave_the_list(mut desk: Desk) {
    let id = desk.create("one");
    desk.mock.say.send("1").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    let host = desk.host.clone().unwrap();
    let found = |d: &Desk| {
        let asked = (vec![id.clone()], "ONE".to_string());
        d.host.as_ref().unwrap().call::<Vec<Found>>("find in sessions", asked).unwrap()
    };
    assert_eq!(found(&desk)[0].line, "one");
    desk.client.forget(&host);
    desk.until("the empty list", |d| d.order.is_empty());
    assert!(desk.client.hosts().is_empty());
    // It is all there once the computer is used again.
    desk.client.meet(&host);
    desk.until("the session", |d| d.sessions.contains_key(&id));
}

/// The agent of a session there never gets the message.
fn a_computer_that_is_not_there_leaves_no_turn(home: &Path) {
    std::fs::create_dir(home.join("nowhere")).unwrap();
    std::fs::write(home.join("nowhere/offline"), "").unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("data")).unwrap();
    let rules = Arc::new(RuleStore::load(root.path().join("rules.json")));
    let runtime = Runtime::new();
    let mut session = Session::new(SessionMeta {
        cwd: Host::ssh("nowhere").unwrap().join("/work"),
        base: Some("base".into()),
        ..SessionMeta::default()
    });
    let agent = Agent { backend: Backend::OpenAi, ..Agent::default() };
    let events = session.submit("hi".into(), When::Next, &agent, &store, &rules, &runtime);
    let mut events = events.unwrap();
    assert_eq!(session.meta.turns.list.len(), 1);
    while session.is_running() {
        let event = events.blocking_recv().expect("it says that it has stopped");
        session.apply(event, &store, &rules);
    }
    assert!(matches!(session.meta.last_end, Some(TurnEnd::Failed(_))));
    assert!(session.meta.turns.list.is_empty(), "{:?}", session.meta.turns);
}

fn the_list_knows_who_is_where() {
    let empty = Sessions::default();
    assert_eq!(empty.busy("a", &["/x".into()]), None);
    assert!(empty.rivals("a").is_empty() && empty.is_empty());
}
