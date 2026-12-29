//! What a server on another computer tells, with its paths as we write them.

use super::*;
use crate::calls::{Far, same};
use crate::event::{Request, RequestKind};
use crate::host::Host;
use crate::store::Extra;

same!(Tally);

impl Far for Prompt {
    fn at(self, host: &Host) -> Self {
        let images = self.images.at(host);
        Self { images, ..self }
    }
}

impl Far for Request {
    fn at(mut self, host: &Host) -> Self {
        let ours = |path: &mut String| {
            if path.starts_with('/') {
                *path = host.join(&*path).to_string_lossy().into_owned();
            }
        };
        match &mut self.kind {
            RequestKind::Edit { paths, .. } => paths.iter_mut().for_each(ours),
            RequestKind::Read { path } => ours(path),
            _ => {}
        }
        self
    }
}

impl Far for WorktreeInfo {
    fn at(self, host: &Host) -> Self {
        Self {
            path: self.path.at(host),
            origin: self.origin.at(host),
            ..self
        }
    }
}

impl Far for Extra {
    fn at(self, host: &Host) -> Self {
        let dir = self.dir.at(host);
        Self { dir, ..self }
    }
}

impl Far for Checkpoint {
    fn at(mut self, host: &Host) -> Self {
        for (dir, _) in &mut self.trees {
            *dir = std::mem::take(dir).at(host);
        }
        self
    }
}

impl Far for SessionMeta {
    fn at(self, host: &Host) -> Self {
        Self {
            cwd: self.cwd.at(host),
            extra: self.extra.at(host),
            worktree: self.worktree.at(host),
            checkpoints: self.checkpoints.at(host),
            plan_file: self.plan_file.at(host),
            queue: self.queue.at(host),
            open: self.open.at(host),
            ..self
        }
    }
}

impl Far for Space {
    fn at(self, host: &Host) -> Self {
        let dir = self.dir.at(host);
        Self { dir, ..self }
    }
}

impl Far for Automation {
    fn at(self, host: &Host) -> Self {
        let dir = self.dir.at(host);
        Self { dir, ..self }
    }
}

impl Far for Undo {
    fn at(self, host: &Host) -> Self {
        let place = self.place.at(host);
        Self { place, ..self }
    }
}

impl Far for News {
    fn at(self, host: &Host) -> Self {
        match self {
            News::Refused(id, prompt) => News::Refused(id, prompt.at(host)),
            News::Unsent(id, prompt) => News::Unsent(id, prompt.at(host)),
            News::Visit(dir) => News::Visit(dir.at(host)),
            News::PutBack(id, level, text, undo, undoing) => {
                News::PutBack(id, level, text, undo.at(host), undoing)
            }
            News::Models(agent, dir, models) => News::Models(agent, dir.at(host), models),
            News::Message(level, text) => {
                News::Message(level, format!("{}: {text}", host.name()))
            }
            other => other,
        }
    }
}

/// A terminal may have the name of its folder.
fn named(name: String, host: &Host) -> String {
    match name.starts_with('/') {
        true => host.join(name).to_string_lossy().into_owned(),
        false => name,
    }
}

impl Far for Start {
    fn at(self, host: &Host) -> Self {
        Self {
            sessions: self.sessions.at(host),
            spaces: self.spaces.at(host),
            automations: self.automations.at(host),
            lost: self.lost.at(host),
            tests: self.tests.at(host),
            apps: self.apps,
            shells: self.shells.into_iter().map(|(name, piece)| (named(name, host), piece)).collect(),
            debug: self.debug.at(host),
        }
    }
}

impl Far for Told {
    fn at(self, host: &Host) -> Self {
        match self {
            Told::Start(start) => Told::Start(start.at(host)),
            Told::Session { update, quiet } => Told::Session {
                update: Box::new(update.at(host)),
                quiet,
            },
            Told::Spaces(spaces) => Told::Spaces(spaces.at(host)),
            Told::Automations(jobs) => Told::Automations(jobs.at(host)),
            Told::Tally {
                session,
                tally,
                mut files,
                branch,
            } => {
                for (dir, ..) in &mut files {
                    *dir = std::mem::take(dir).at(host);
                }
                Told::Tally {
                    session,
                    tally,
                    files,
                    branch,
                }
            }
            Told::News(news) => Told::News(news.at(host)),
            Told::Tests(piece) => Told::Tests(piece.at(host)),
            Told::Shell(name, piece) => Told::Shell(named(name, host), piece),
            Told::Debug(piece) => Told::Debug(Box::new(piece.at(host))),
            Told::Want(number, want) => Told::Want(number, Box::new(want.at(host))),
            other => other,
        }
    }
}
