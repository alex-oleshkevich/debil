//! What a person and an agent use beside the conversation, where the folder is.

use super::*;

/// So often a window hears of what runs at most.
const PACE: Duration = Duration::from_millis(100);
/// A terminal app is something to look at while it moves.
const FRAME: Duration = Duration::from_millis(16);
/// Somebody who steps through a program should not have to wait.
const STEP: Duration = Duration::from_millis(30);
/// Not more than this in a second goes to a window, which may be far away.
const MOST: usize = 1 << 20;

impl Server {
    /// Tells the windows what is new as long as there is a server.
    pub(super) fn follow_tools(&self) {
        let (me, mut changes) = (self.me.clone(), self.tests.watch());
        spawn_local(async move {
            while changes.changed().await.is_ok() {
                let Some(server) = me.upgrade() else { return };
                {
                    let mut server = server.borrow_mut();
                    server.tell_tests();
                    server.tell();
                }
                drop(server);
                tokio::time::sleep(PACE).await;
            }
        });
    }

    /// The same for what is drawn on the screens of terminal apps or shells.
    pub(super) fn follow_screens(&self, which: fn(&Self) -> &Option<Arc<tui::Hub>>) {
        let Some(hub) = which(self) else { return };
        let (me, mut changes) = (self.me.clone(), hub.watch_screens());
        spawn_local(async move {
            while changes.changed().await.is_ok() {
                let Some(server) = me.upgrade() else { return };
                let sent = {
                    let mut server = server.borrow_mut();
                    let sent = server.tell_screens();
                    server.tell();
                    sent
                };
                drop(server);
                let pause = Duration::from_secs_f64(sent as f64 / MOST as f64);
                tokio::time::sleep(pause.max(FRAME)).await;
            }
        });
    }

    /// Gives back how much there was to tell.
    fn tell_screens(&mut self) -> usize {
        if self.windows.is_empty() {
            return 0;
        }
        let mut sent = 0;
        type Tell = fn(String, Option<Box<tui::Piece>>) -> Told;
        for (hub, known, tell) in [
            (&self.runtime.terminal_app, &mut self.shown, Told::App as Tell),
            (&self.runtime.shells, &mut self.typed, Told::Shell),
        ] {
            let Some(hub) = hub else { continue };
            let all = hub.sessions();
            let closed = known.extract_if(|id, _| !all.contains(id));
            self.news.extend(closed.map(|(id, _)| (None, tell(id, None))));
            for id in all {
                if let Some((piece, now)) = hub.piece(&id, known.get(&id)) {
                    sent += piece.size();
                    known.insert(id.clone(), now);
                    self.news.push((None, tell(id, Some(Box::new(piece)))));
                }
            }
        }
        sent
    }

    pub(super) fn follow_debugger(&self) {
        let Some(hub) = &self.runtime.debugger else { return };
        let (me, mut changes) = (self.me.clone(), hub.watch());
        spawn_local(async move {
            while changes.changed().await.is_ok() {
                let Some(server) = me.upgrade() else { return };
                let sent = {
                    let mut server = server.borrow_mut();
                    let sent = server.tell_debugger();
                    server.tell();
                    sent
                };
                drop(server);
                let pause = Duration::from_secs_f64(sent as f64 / MOST as f64);
                tokio::time::sleep(pause.max(STEP)).await;
            }
        });
    }

    fn tell_debugger(&mut self) -> usize {
        let Some(hub) = self.runtime.debugger.clone().filter(|_| !self.windows.is_empty()) else {
            return 0;
        };
        let pieces = hub.pieces(&mut self.debugged);
        let sent = pieces.iter().map(|piece| piece.size()).sum();
        self.news.extend(pieces.into_iter().map(|piece| (None, Told::Debug(Box::new(piece)))));
        sent
    }

    pub(super) fn all_debug(&self) -> Vec<debug::Piece> {
        let hub = self.runtime.debugger.as_ref();
        hub.map_or(vec![], |hub| hub.pieces(&mut debug::Known::default()))
    }

    pub(super) fn debug(&mut self, place: PathBuf, wish: debug::Wish, reply: Reply) {
        let Some(hub) = self.runtime.debugger.clone() else {
            return reply.give(self, Err("There is no debugger here.".into()));
        };
        let me = self.me.clone();
        // One after the other, as far as they do not have to wait for the program.
        let mut work = Box::pin(async move { hub.fulfil(&place, wish).await });
        let settle = move |server: &mut Self, answer: anyhow::Result<String>| {
            // Whoever gets the answer has seen what came of it.
            server.tell_debugger();
            reply.give(server, answer.map_err(|error| format!("{error:#}")));
        };
        let begun = {
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            work.as_mut().poll(&mut context)
        };
        if let std::task::Poll::Ready(answer) = begun {
            return settle(self, answer);
        }
        spawn_local(async move {
            let answer = work.await;
            if let Some(server) = me.upgrade() {
                let mut server = server.borrow_mut();
                settle(&mut server, answer);
                server.tell();
            }
        });
    }

    pub(super) fn app(&mut self, id: &str, what: App, reply: Reply) {
        let Some(hub) = self.runtime.terminal_app.clone() else {
            return reply.give(self, Err("There are no terminal apps here.".into()));
        };
        let done = match what {
            App::Start { command, size, light } => match self.sessions.find(id) {
                Some(session) => begin(&hub, id, &session.meta.cwd, &command, size, light),
                None => Err(anyhow::anyhow!("The session is gone.")),
            },
            other => {
                change(&hub, id, other);
                Ok(())
            }
        };
        self.shown_to(done, reply);
    }

    pub(super) fn shell(&mut self, folder: &Path, name: &str, what: App, reply: Reply) {
        let Some(hub) = self.runtime.shells.clone() else {
            return reply.give(self, Err("There are no terminals here.".into()));
        };
        let done = match what {
            App::Start { .. } if hub.runs_in(name, folder) => Ok(()),
            App::Start { size, light, .. } => begin(&hub, name, folder, tui::LOGIN, size, light),
            other => {
                change(&hub, name, other);
                Ok(())
            }
        };
        self.shown_to(done, reply);
    }

    fn shown_to(&mut self, done: anyhow::Result<()>, reply: Reply) {
        // Whoever hears that it runs sees it too.
        self.tell_screens();
        reply.give(self, done.map(|()| String::new()).map_err(|error| format!("{error:#}")));
    }

    fn tell_tests(&mut self) {
        // Whoever comes gets everything.
        if self.windows.is_empty() {
            return;
        }
        for folder in self.tests.folders() {
            if let Some((piece, known)) = self.tests.piece(&folder, self.tested.get(&folder)) {
                self.tested.insert(folder, known);
                self.news.push((None, Told::Tests(piece)));
            }
        }
    }

    pub(super) fn all_tests(&self) -> Vec<testing::Piece> {
        let folders = self.tests.folders();
        let pieces = folders.iter().filter_map(|folder| self.tests.piece(folder, None));
        pieces.map(|(piece, _)| piece).collect()
    }

    pub(super) fn test(&mut self, folder: &Path, command: &str, reply: Reply) {
        let begun = self.tests.begin(folder, command).map(|ready| {
            let tests = self.tests.clone();
            // Not one of the threads that the end of the server waits for.
            std::thread::spawn(move || tests.finish(ready));
            String::new()
        });
        // Whoever hears that they run sees it too.
        self.tell_tests();
        reply.give(self, begun.map_err(|error| format!("{error:#}")));
    }
}

fn begin(
    hub: &Arc<tui::Hub>,
    id: &str,
    folder: &Path,
    command: &str,
    size: tui::Size,
    light: bool,
) -> anyhow::Result<()> {
    hub.start(id, tui::Start {
        command,
        folder,
        size,
        light: Some(light),
        agent: false,
        remove_env: &[],
        sandbox: None,
    })
}

fn change(hub: &tui::Hub, id: &str, what: App) {
    match what {
        App::Start { .. } => {}
        App::Input(bytes) => hub.input(id, bytes.0),
        App::Resize(size) => hub.resize(id, size),
        App::Light(light) => hub.paint_light(id, light),
        App::Take(taken) => hub.take(id, taken),
        App::Stop => hub.stop(id),
        App::Close => hub.close(id),
    }
}

/// Everything that a window has to know when it comes.
pub(super) fn all_screens(hub: &Option<Arc<tui::Hub>>) -> Vec<(String, tui::Piece)> {
    let Some(hub) = hub else { return vec![] };
    let all = hub.sessions().into_iter();
    all.filter_map(|id| Some((id.clone(), hub.piece(&id, None)?.0))).collect()
}
