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

    /// The same for what terminal apps draw.
    pub(super) fn follow_apps(&self) {
        let Some(hub) = &self.runtime.terminal_app else { return };
        let (me, mut changes) = (self.me.clone(), hub.watch_screens());
        spawn_local(async move {
            while changes.changed().await.is_ok() {
                let Some(server) = me.upgrade() else { return };
                let sent = {
                    let mut server = server.borrow_mut();
                    let sent = server.tell_apps();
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
    fn tell_apps(&mut self) -> usize {
        let Some(hub) = self.runtime.terminal_app.clone().filter(|_| !self.windows.is_empty()) else {
            return 0;
        };
        let (all, mut sent) = (hub.sessions(), 0);
        let closed = self.shown.extract_if(|id, _| !all.contains(id));
        let closed = closed.map(|(id, _)| (None, Told::App(id, None)));
        self.news.extend(closed);
        for id in all {
            if let Some((piece, known)) = hub.piece(&id, self.shown.get(&id)) {
                sent += piece.size();
                self.shown.insert(id.clone(), known);
                self.news.push((None, Told::App(id, Some(Box::new(piece)))));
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

    pub(super) fn all_apps(&self) -> Vec<(String, tui::Piece)> {
        let Some(hub) = &self.runtime.terminal_app else { return vec![] };
        let all = hub.sessions().into_iter();
        all.filter_map(|id| Some((id.clone(), hub.piece(&id, None)?.0))).collect()
    }

    pub(super) fn app(&mut self, id: &str, what: App, reply: Reply) {
        let Some(hub) = self.runtime.terminal_app.clone() else {
            return reply.give(self, Err("There are no terminal apps here.".into()));
        };
        let done = match what {
            App::Start { command, size, light } => match self.sessions.find(id) {
                Some(session) => hub.start(id, tui::Start {
                    command: &command,
                    folder: &session.meta.cwd,
                    size,
                    light: Some(light),
                    agent: false,
                    remove_env: &[],
                    sandbox: None,
                }),
                None => Err(anyhow::anyhow!("The session is gone.")),
            },
            App::Input(bytes) => Ok(hub.input(id, bytes.0)),
            App::Resize(size) => Ok(hub.resize(id, size)),
            App::Light(light) => Ok(hub.paint_light(id, light)),
            App::Take(taken) => Ok(hub.take(id, taken)),
            App::Stop => Ok(hub.stop(id)),
            App::Close => Ok(hub.close(id)),
        };
        // Whoever hears that it runs sees it too.
        self.tell_apps();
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
