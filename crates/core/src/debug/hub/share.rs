//! The hub of a window: a copy of what the servers have, and the way to them for what a person
//! does.

use super::*;
use crate::calls::Far;
use crate::host::Host;
use crate::server::{Ask, server_of};
use std::sync::Weak;

/// What a person does with the debugger of a folder, or with the breakpoints of a file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wish {
    Points(Vec<Point>),
    Watch(Vec<String>),
    Traps(Vec<String>),
    Clear,
    /// Answers once it has begun.
    Start(String),
    Stop,
    Step(Step),
    Thread(u64),
    Frame(u64),
    /// A request of the protocol. Answers with JSON.
    Ask(String, Value),
    /// Something for the console.
    Typed(String),
    /// What was kept elsewhere before. What is here already goes first.
    Adopt(Kept),
    /// It is kept there now.
    Forget(Host),
}

/// What is kept for the next time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    points: Vec<(PathBuf, Vec<Point>)>,
    commands: Vec<(PathBuf, String)>,
    watched: Vec<(PathBuf, Vec<String>)>,
    traps: Vec<(plan::Kind, Vec<String>)>,
}

impl Kept {
    /// Only what is in folders like this.
    fn only(mut self, wanted: impl Fn(&Path) -> bool) -> Self {
        self.points.retain(|(file, _)| wanted(file));
        self.commands.retain(|(folder, _)| wanted(folder));
        self.watched.retain(|(folder, _)| wanted(folder));
        self
    }

    fn is_empty(&self) -> bool {
        self.points.is_empty() && self.commands.is_empty() && self.watched.is_empty()
    }
}

/// Something new, for the copies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Piece {
    /// Everything that this server keeps. A window knows which one it is.
    Kept(Option<Host>, Kept),
    Run {
        folder: PathBuf,
        number: u64,
        /// If it is another one than before.
        look: Option<Box<Look>>,
        /// `said` takes the place of what was there.
        fresh: bool,
        said: Vec<(Voice, String)>,
        /// How much was ever said.
        total: u64,
    },
}

impl Piece {
    /// About how much there is to send.
    pub fn size(&self) -> usize {
        match self {
            Piece::Kept(..) => 1000,
            Piece::Run { said, .. } => said.iter().map(|(_, text)| text.len()).sum::<usize>() + 1000,
        }
    }
}

impl Far for Piece {
    fn at(self, host: &Host) -> Self {
        fn ours<T>(all: Vec<(PathBuf, T)>, host: &Host) -> Vec<(PathBuf, T)> {
            all.into_iter().map(|(path, what)| (path.at(host), what)).collect()
        }
        match self {
            Piece::Kept(_, kept) => Piece::Kept(Some(host.clone()), Kept {
                points: ours(kept.points, host),
                commands: ours(kept.commands, host),
                watched: ours(kept.watched, host),
                traps: kept.traps,
            }),
            Piece::Run { folder, number, mut look, fresh, said, total } => {
                if let Some(look) = &mut look {
                    for frame in &mut look.frames {
                        frame.path = frame.path.take().at(host);
                    }
                    let placed = std::mem::take(&mut look.placed).into_iter();
                    look.placed = placed.map(|(path, placed)| (path.at(host), placed)).collect();
                }
                Piece::Run { folder: folder.at(host), number, look, fresh, said, total }
            }
        }
    }
}

/// What the copies have.
#[derive(Default)]
pub struct Known {
    kept: Option<Kept>,
    runs: HashMap<PathBuf, (Look, (u64, u64))>,
}

type Done = Box<dyn FnOnce(Result<String, String>) + Send>;

/// Something for a server, and what to do with its answer.
pub struct Errand {
    pub ask: Ask,
    pub done: Done,
}

/// How a copy reaches the servers.
pub(super) struct Away {
    errands: UnboundedSender<Errand>,
    me: Weak<Hub>,
}

/// What a copy knows of the servers.
#[derive(Default)]
pub(super) struct Servers {
    kept: HashMap<Option<Host>, Kept>,
    /// So many changes of these breakpoints are on their way. Until they have arrived, what a
    /// server says of them is old.
    changing: HashMap<PathBuf, usize>,
}

impl Away {
    pub fn tell(&self, place: &Path, wish: Wish) {
        self.send(place, wish, Box::new(|_| {}));
    }

    fn send(&self, place: &Path, wish: Wish, done: Done) {
        let ask = Ask::Debug(place.into(), Box::new(wish));
        let _ = self.errands.send(Errand { ask, done });
    }

    pub async fn ask(&self, place: &Path, wish: Wish) -> Result<String> {
        let (reply, answer) = oneshot::channel();
        self.send(place, wish, Box::new(move |answer| drop(reply.send(answer))));
        answer.await.context("the app ends")?.map_err(|why| anyhow!(why))
    }

    pub fn points(&self, file: &Path, points: Vec<Point>) {
        let (me, changed) = (self.me.clone(), file.to_owned());
        self.send(file, Wish::Points(points), Box::new(move |_| {
            if let Some(hub) = me.upgrade() {
                hub.arrived(&changed);
            }
        }));
    }
}

impl Hub {
    /// One for a window. Somebody has to take what it wants to the servers.
    pub fn copy() -> (Arc<Self>, UnboundedReceiver<Errand>) {
        let (errands, wanted) = unbounded_channel();
        let hub = Arc::new_cyclic(|me| Self {
            file: PathBuf::new(),
            state: Mutex::default(),
            changed: watch::channel(0).0,
            away: Some(Away { errands, me: me.clone() }),
        });
        (hub, wanted)
    }

    fn kept(state: &State) -> Kept {
        let mut traps: Vec<_> = state.traps.clone().into_iter().collect();
        traps.sort_by_key(|(kind, _)| format!("{kind:?}"));
        Kept {
            points: state.points.clone().into_iter().collect(),
            commands: state.commands.clone().into_iter().collect(),
            watched: state.watched.clone().into_iter().collect(),
            traps,
        }
    }

    /// What copies that have `known` do not have. They have it then.
    pub fn pieces(&self, known: &mut Known) -> Vec<Piece> {
        let mut found = Vec::new();
        let folders: Vec<PathBuf> = {
            let state = self.state();
            let kept = Self::kept(&state);
            if known.kept.as_ref() != Some(&kept) {
                known.kept = Some(kept.clone());
                found.push(Piece::Kept(None, kept));
            }
            state.runs.keys().cloned().collect()
        };
        for folder in folders {
            let before = known.runs.get(&folder);
            let look = self.look(&folder);
            let ((number, total), fresh, said) = self.news(&folder, before.map_or((0, 0), |(_, seen)| *seen));
            let same = before.is_some_and(|(old, (run, _))| *old == look && *run == number);
            if same && !fresh && said.is_empty() {
                continue;
            }
            known.runs.insert(folder.clone(), (look.clone(), (number, total)));
            let look = (!same).then(|| Box::new(look));
            found.push(Piece::Run { folder, number, look, fresh, said, total });
        }
        found
    }

    pub fn take(&self, piece: Piece) {
        let mut state = self.state();
        match piece {
            Piece::Kept(host, kept) => {
                state.servers.kept.insert(host, kept);
                state.gather();
            }
            Piece::Run { folder, number, look, fresh, said, total } => {
                let new = |by| Run { number, ..Run::new(by) };
                let run = state.runs.entry(folder).or_insert_with(|| new(None));
                if run.number != number {
                    *run = new(None);
                }
                if let Some(look) = look {
                    run.look = *look;
                }
                let size: usize = said.iter().map(|(_, text)| text.len()).sum();
                // Some of it may be here already, from when this window came.
                let mut old = match fresh {
                    true => 0,
                    false => (run.total + size as u64).saturating_sub(total) as usize,
                };
                if fresh {
                    run.said.clear();
                    run.size = 0;
                }
                for (voice, text) in said {
                    let from = old.min(text.len());
                    old -= from;
                    if let Some(text) = text.get(from..).filter(|text| !text.is_empty()) {
                        run.say(voice, text.into());
                    }
                }
                run.total = run.total.max(total);
            }
        }
        drop(state);
        self.change();
    }

    fn arrived(&self, file: &Path) {
        let mut state = self.state();
        if let Some(count) = state.servers.changing.get_mut(file) {
            *count -= 1;
            if *count == 0 {
                state.servers.changing.remove(file);
                state.gather();
            }
        }
        drop(state);
        self.change();
    }

    /// The server of this computer started anew, or was reached again. What still runs there is
    /// told next.
    pub fn lose(self: &Arc<Self>, host: &Host) {
        let mut state = self.state();
        for (folder, run) in &mut state.runs {
            if run.look.is_on() && server_of(folder).as_ref() == Some(host) {
                run.look.state = super::super::State::Off;
                run.look.error = Some("The server stopped, and the program with it.".into());
            }
        }
        // Before servers kept running, all breakpoints were kept here.
        let there = |path: &Path| server_of(path).as_ref() == Some(host);
        let old = state.servers.kept.get(&None).cloned().unwrap_or_default().only(there);
        drop(state);
        self.change();
        if let Some(away) = self.away.as_ref().filter(|_| !old.is_empty()) {
            let (me, gone) = (away.me.clone(), host.clone());
            away.send(&host.join("/"), Wish::Adopt(old), Box::new(move |answer| {
                if let (Ok(_), Some(hub)) = (answer, me.upgrade())
                    && let Some(away) = &hub.away
                {
                    away.tell(Path::new("/"), Wish::Forget(gone));
                }
            }));
        }
    }

    /// Does what a window wants. Gives back what it is told then.
    pub async fn fulfil(self: &Arc<Self>, place: &Path, wish: Wish) -> Result<String> {
        match wish {
            Wish::Points(points) => self.set_points(place, points),
            Wish::Watch(expressions) => self.watch_for(place, expressions),
            Wish::Traps(on) => self.set_traps(place, on),
            Wish::Clear => self.clear(place),
            Wish::Start(command) => self.start(place, &command, None).await?,
            Wish::Stop => self.stop(place).await,
            Wish::Step(step) => self.step(place, step)?,
            Wish::Thread(id) => self.thread(place, id)?,
            Wish::Frame(id) => self.frame(place, id)?,
            Wish::Ask(command, arguments) => {
                return Ok(self.ask(place, &command, arguments).await?.to_string());
            }
            Wish::Typed(text) => self.typed(place, &text).await,
            Wish::Adopt(kept) => {
                let mut state = self.state();
                for (file, points) in kept.points {
                    state.points.entry(file).or_insert(points);
                }
                for (folder, command) in kept.commands {
                    state.commands.entry(folder).or_insert(command);
                }
                for (folder, watched) in kept.watched {
                    state.watched.entry(folder).or_insert(watched);
                }
                for (kind, traps) in kept.traps {
                    state.traps.entry(kind).or_insert(traps);
                }
                self.save(&state);
                drop(state);
                self.change();
            }
            Wish::Forget(host) => {
                let mut state = self.state();
                let stays = |path: &Path| server_of(path).as_ref() != Some(&host);
                state.points.retain(|file, _| stays(file));
                state.commands.retain(|folder, _| stays(folder));
                state.watched.retain(|folder, _| stays(folder));
                self.save(&state);
                drop(state);
                self.change();
            }
        }
        Ok(String::new())
    }
}

impl State {
    /// Puts together what the servers keep, each for its own folders.
    fn gather(&mut self) {
        let changing = &self.servers.changing;
        self.points.retain(|file, _| changing.contains_key(file));
        self.commands.clear();
        self.watched.clear();
        for (host, kept) in &self.servers.kept {
            // What was kept here for another computer counts until that one was reached.
            let own = |path: &Path| {
                let server = server_of(path);
                server == *host || host.is_none() && !self.servers.kept.contains_key(&server)
            };
            let kept = kept.clone().only(own);
            let settled = kept.points.into_iter().filter(|(file, _)| !changing.contains_key(file));
            self.points.extend(settled);
            self.commands.extend(kept.commands);
            self.watched.extend(kept.watched);
        }
    }

    pub(super) fn changing(&mut self, file: &Path) {
        *self.servers.changing.entry(file.into()).or_default() += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(line: u32) -> Point {
        Point { line, ..Point::default() }
    }

    #[tokio::test]
    async fn what_a_person_sets_stays_until_the_server_has_it() {
        let dir = tempfile::tempdir().unwrap();
        let real = Hub::new(dir.path().join("debug.json"));
        let (copy, mut wanted) = Hub::copy();
        let file = Path::new("/work/a.py");
        let mut known = Known::default();
        let mut errand = || {
            let Errand { ask: Ask::Debug(place, wish), done } = wanted.try_recv().unwrap() else {
                panic!("this is about the debugger")
            };
            (place, wish, done)
        };
        copy.toggle(file, 3);
        copy.toggle(file, 5);
        assert_eq!(copy.points(file), [point(3), point(5)]);
        let (place, wish, done) = errand();
        done(real.fulfil(&place, *wish).await.map_err(|e| e.to_string()));
        real.pieces(&mut known).into_iter().for_each(|piece| copy.take(piece));
        // The server knows only the first one yet.
        assert_eq!(copy.points(file), [point(3), point(5)]);
        let (place, wish, done) = errand();
        real.fulfil(&place, *wish).await.unwrap();
        // Another window was there too.
        real.toggle(file, 9);
        real.pieces(&mut known).into_iter().for_each(|piece| copy.take(piece));
        done(Ok(String::new()));
        assert_eq!(copy.points(file), [point(3), point(5), point(9)]);
        assert!(real.pieces(&mut known).is_empty());
    }

    #[tokio::test]
    async fn breakpoints_from_before_move_to_their_server() {
        let (local, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let local = Hub::new(local.path().join("debug.json"));
        let there = Hub::new(there.path().join("debug.json"));
        let host = Host::ssh("box").unwrap();
        let far = host.join("/work/a.py");
        local.set_points(&far, vec![point(3)]);
        local.set_points(Path::new("/b.py"), vec![point(4)]);
        let (copy, mut wanted) = Hub::copy();
        let mut here = Known::default();
        local.pieces(&mut here).into_iter().for_each(|piece| copy.take(piece));
        assert_eq!(copy.points(&far), [point(3)]);
        copy.lose(&host);
        let Errand { ask: Ask::Debug(_, wish), done } = wanted.try_recv().unwrap() else { panic!() };
        let Wish::Adopt(mut kept) = *wish else { panic!("{wish:?}") };
        assert_eq!(kept.points, [(far.clone(), vec![point(3)])]);
        // As it arrives there.
        kept.points[0].0 = "/work/a.py".into();
        there.fulfil(Path::new("/"), Wish::Adopt(kept)).await.unwrap();
        let mut known = Known::default();
        for piece in there.pieces(&mut known) {
            copy.take(piece.at(&host));
        }
        done(Ok(String::new()));
        let Errand { ask: Ask::Debug(place, wish), .. } = wanted.try_recv().unwrap() else { panic!() };
        local.fulfil(&place, *wish).await.unwrap();
        local.pieces(&mut here).into_iter().for_each(|piece| copy.take(piece));
        assert_eq!(copy.points(&far), [point(3)]);
        assert_eq!(copy.points(Path::new("/b.py")), [point(4)]);
        assert!(local.points(&far).is_empty());
        copy.lose(&host);
        assert!(wanted.try_recv().is_err());
    }

    #[test]
    fn a_copy_has_what_was_printed_once() {
        let dir = tempfile::tempdir().unwrap();
        let real = Hub::new(dir.path().join("debug.json"));
        let (copy, _wanted) = Hub::copy();
        let folder = Path::new("/work");
        let mut known = Known::default();
        real.state().runs.insert(folder.into(), Run { number: 7, ..Run::new(None) });
        real.say(folder, Voice::Output, "one\n".into());
        real.pieces(&mut known).into_iter().for_each(|piece| copy.take(piece));
        real.say(folder, Voice::Output, "two\n".into());
        real.say(folder, Voice::Error, "bad\n".into());
        // A window that comes now gets everything, and then what the others get.
        let (late, _wanted) = Hub::copy();
        real.pieces(&mut Known::default()).into_iter().for_each(|piece| late.take(piece));
        for piece in real.pieces(&mut known) {
            copy.take(piece.clone());
            late.take(piece);
        }
        let all = real.said(folder);
        assert_eq!(all.0, 12);
        assert_eq!((copy.said(folder), late.said(folder)), (all.clone(), all));
        real.clear(folder);
        real.say(folder, Voice::Output, "three\n".into());
        real.pieces(&mut known).into_iter().for_each(|piece| copy.take(piece));
        assert_eq!(copy.said(folder).1, [(Voice::Output, "three\n".to_owned())]);
    }
}
