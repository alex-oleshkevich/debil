//! Sessions on servers used to be kept here. Each one moves to the server that works on it.

use super::*;
use crate::event::{Body, Event, Item};
use crate::serve::moving::{Parcel, count};
use crate::store::read_json;
use anyhow::ensure;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use std::collections::BTreeSet;

impl Server {
    /// Sends the files of a session there. It stays here until it is known to have arrived.
    pub(super) fn pack(&mut self, id: String, reply: Reply) {
        let session = self.sessions.find(&id);
        let host = session.and_then(|s| far(&s.meta)).filter(|host| !host.is_container());
        let busy = session.is_some_and(Session::is_needed) || self.copying.contains(&id);
        let Some(host) = host.filter(|_| !busy) else {
            return reply.give(self, Err("It is at work.".into()));
        };
        self.with(&id, |s, _| s.close());
        let (pump, me) = (self.pumps.remove(&id), self.me.clone());
        spawn_local(async move {
            if let Some(pump) = pump {
                // It ends with the agent, which may still write.
                let _ = tokio::time::timeout(Duration::from_secs(10), pump).await;
            }
            let Some(server) = me.upgrade() else { return };
            let mut server = server.borrow_mut();
            let meta = server.with(&id, |s, store| {
                s.flush(store);
                match s.unsaved() {
                    // Only what is on the disk is sent, and the rest would be lost.
                    Some(error) => Err(format!("It could not be saved: {error}")),
                    None => Ok(s.meta.clone()),
                }
            });
            let meta = match meta {
                None => return,
                Some(Ok(meta)) => meta,
                Some(Err(error)) => {
                    reply.give(&mut server, Err(error));
                    return server.tell();
                }
            };
            server.packed.insert(id.clone(), meta.updated);
            let dir = server.store.session_dir(&id);
            server.later(
                move || send(&dir, meta, &host),
                move |this, sent| {
                    let sent = sent.map(|()| id).map_err(|error| format!("{error:#}"));
                    reply.give(this, sent);
                },
            );
            server.tell();
        });
    }

    /// The files of a session are here now.
    pub(super) fn adopt(&mut self, id: String, reply: Reply) {
        let known = self.sessions.iter().position(|s| s.meta.id == id);
        if known.is_some_and(|at| self.sessions.0[at].is_needed()) {
            return reply.give(self, Ok(id));
        }
        let file = self.store.session_dir(&id).join("meta.json");
        let Some(meta) = read_json::<SessionMeta>(&file) else {
            return reply.give(self, Err("It did not arrive.".into()));
        };
        let mut session = Session::restore(meta, &self.store);
        session.meta.space = Some(self.space_for(session.meta.project()));
        session.save_meta(&self.store);
        if let Some(at) = known {
            self.sessions.0.remove(at).close();
        }
        self.mark(&id, true);
        let older = |s: &Session| s.meta.updated <= session.meta.updated;
        let at = self.sessions.iter().position(older).unwrap_or(self.sessions.0.len());
        self.sessions.0.insert(at, session);
        reply.give(self, Ok(id));
    }

    /// It is kept there now. Nobody is told, since the windows have it from there.
    pub(super) fn moved(&mut self, id: String, reply: Reply) {
        let Some(session) = self.sessions.find(&id) else {
            return reply.give(self, Ok(id));
        };
        if session.is_needed() {
            // Somebody has used it here while the connection was gone.
            let me = self.me.clone();
            spawn_local(async move {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let Some(server) = me.upgrade() else { return };
                let mut server = server.borrow_mut();
                server.moved(id, reply);
                server.tell();
            });
            return;
        }
        let updated = session.meta.updated;
        if self.packed.remove(&id).is_some_and(|sent| sent != updated) {
            // Nothing gets lost, and it moves as a session of its own.
            self.duplicate(&id);
        }
        let Some(at) = self.sessions.iter().position(|s| s.meta.id == id) else {
            return;
        };
        let mut session = self.sessions.0.remove(at);
        session.close();
        session.load(&self.store);
        self.drop_pictures(&session);
        self.changed.retain(|(changed, _)| *changed != id);
        let dir = self.store.session_dir(&id);
        spawn_blocking(move || {
            // The window keeps its own notes about a review beside them.
            for name in ["meta.json", "events.jsonl", "context.json", "sidekick.json"] {
                let _ = std::fs::remove_file(dir.join(name));
            }
            let _ = std::fs::remove_dir(dir);
        });
        reply.give(self, Ok(id));
    }

    pub(super) fn bring_space(&mut self, space: Space) {
        match self.spaces.iter_mut().find(|s| s.dir == space.dir) {
            Some(known) => *known = Space { id: known.id.clone(), ..space },
            None => self.spaces.push(space),
        }
        self.save_spaces();
    }

    /// Workspaces of that computer that have no session here any more.
    pub(super) fn leave_spaces(&mut self, host: &host::Host) {
        let used: HashSet<_> = self.sessions.iter().filter_map(|s| s.meta.space.clone()).collect();
        self.spaces.retain(|s| used.contains(&s.id) || host::of(&s.dir).as_ref() != Some(host));
        self.save_spaces();
    }
}

fn send(dir: &Path, mut meta: SessionMeta, host: &host::Host) -> anyhow::Result<()> {
    let events = std::fs::read(dir.join("events.jsonl")).unwrap_or_default();
    let mut events = String::from_utf8_lossy(&events).into_owned();
    let all = count(&events);
    let shown = events.lines().filter_map(|line| match serde_json::from_str(line) {
        Ok(Event::Item(Item { body: Body::User(prompt), .. })) => Some(prompt.images),
        _ => None,
    });
    let mut pictures: BTreeSet<PathBuf> = shown.flatten().collect();
    pictures.extend(meta.queue.iter().flat_map(|prompt| prompt.images.clone()));
    for picture in pictures.into_iter().filter(|p| host::of(p).is_none()) {
        // One that is gone was not shown here either.
        let Ok(content) = std::fs::read(&picture) else {
            continue;
        };
        let content = STANDARD.encode(content);
        let there: Option<PathBuf> = host.call("keep picture", (&picture, content))?;
        let there = there.ok_or_else(|| anyhow::anyhow!("a picture could not be saved there"))?;
        let (old, new) = (serde_json::to_string(&picture)?, serde_json::to_string(&there)?);
        events = events.replace(&old, &new);
        for image in meta.queue.iter_mut().flat_map(|prompt| &mut prompt.images) {
            if *image == picture {
                image.clone_from(&there);
            }
        }
    }
    let plan = meta.plan_file.take_if(|file| host::of(file).is_none());
    let plan = plan.and_then(|file| {
        let name = file.file_name()?.to_string_lossy().into_owned();
        Some((name, std::fs::read_to_string(file).ok()?))
    });
    meta.space = None;
    let arrived: usize = host.call("take session", (Parcel { meta, events, plan },))?;
    ensure!(arrived == all, "only {arrived} of {all} parts of the conversation arrived");
    Ok(())
}
