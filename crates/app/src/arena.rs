//! Several agents work on one task side by side until a person keeps one of them.

use crate::model::{Draft, Model, Place};
use crate::ui::model_label;
use debil_core::config::Backend;
use debil_core::event::{Level, Prompt};
use debil_core::git;
use debil_core::session::When;
use debil_core::store::{Arena, SessionMeta, read_json, write_json};
use gpui_kit::*;
use std::collections::BTreeMap;

/// More would not fit next to each other, and each one costs as much as a whole session.
pub const MAX_RIVALS: usize = 3;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rival {
    pub agent: String,
    pub model: Option<String>,
}

/// How often a model was kept, and out of how many times.
pub type Votes = BTreeMap<String, (u32, u32)>;

impl Model {
    fn votes_file(&self) -> std::path::PathBuf {
        self.store.root.join("arena.json")
    }

    /// Models by how often they were kept.
    pub fn votes(&self) -> Vec<(String, (u32, u32))> {
        let votes: Votes = read_json(&self.votes_file()).unwrap_or_default();
        let mut votes: Vec<_> = votes.into_iter().collect();
        votes.sort_by_key(|(_, (kept, all))| std::cmp::Reverse((kept * 1000 / all.max(&1), *all)));
        votes
    }

    /// "Claude · Haiku 5.5".
    pub fn rival_name(&self, agent: &str, model: Option<&str>) -> String {
        let known = self.models_of(agent, self.draft.dir.as_deref());
        let usual = self.agent(agent).and_then(|a| a.model.as_deref());
        match model.or(usual) {
            Some(model) => format!(
                "{} · {}",
                self.agent_name(agent),
                model_label(&known, Some(model))
            ),
            None => self.agent_name(agent),
        }
    }

    /// Who works in a session, unless that is still a secret.
    pub fn worker(&self, meta: &SessionMeta) -> String {
        match &meta.arena {
            Some(arena) if arena.blind => arena.seat_name(),
            Some(_) => self.rival_name(&meta.agent, meta.model.as_deref()),
            None => self.agent_name(&meta.agent),
        }
    }

    /// The kind of agent for its icon, unless that is still a secret.
    pub fn shown_backend(&self, meta: &SessionMeta) -> Option<Backend> {
        if meta.arena.as_ref().is_some_and(|a| a.blind) {
            return None;
        }
        self.agent(&meta.agent).map(|a| a.backend)
    }

    /// The other sessions that work on the same task.
    pub fn rivals(&self, id: &str) -> Vec<String> {
        let arena = |meta: &SessionMeta| meta.arena.as_ref().map(|a| a.id.clone());
        let Some(own) = self.session(id).and_then(|s| arena(&s.meta)) else {
            return vec![];
        };
        self.sessions
            .iter()
            .filter(|s| s.meta.id != id && arena(&s.meta).as_ref() == Some(&own))
            .map(|s| s.meta.id.clone())
            .collect()
    }

    /// Starts one session for every rival, one after the other because git locks.
    pub fn compete(
        &mut self,
        draft: Draft,
        prompt: Prompt,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<String>, String>> {
        if !draft.extra.is_empty() {
            let text = "Several agents would write into the other folders at once. Leave those out, or start one agent.";
            return Task::ready(Err(text.into()));
        }
        let mut starts: Vec<Draft> = vec![Draft {
            rivals: vec![],
            ..draft.clone()
        }];
        starts.extend(draft.rivals.iter().map(|rival| Draft {
            agent: rival.agent.clone(),
            model: rival.model.clone(),
            team: Default::default(),
            rivals: vec![],
            ..draft.clone()
        }));
        let arena = Arena {
            id: SessionMeta::default().id,
            blind: draft.blind,
            together: true,
            seat: 0,
        };
        if draft.blind {
            // The order would tell who is who.
            starts.sort_by_key(|_| SessionMeta::default().id);
        }
        cx.spawn(async move |this, cx| {
            let mut ids: Vec<String> = Vec::new();
            for (seat, start) in starts.into_iter().enumerate() {
                let start = Draft {
                    place: Place::NewWorktree,
                    parent: ids.first().cloned().or(start.parent.clone()),
                    arena: Some(Arena {
                        seat: seat as u8,
                        ..arena.clone()
                    }),
                    ..start
                };
                let name = this
                    .read_with(cx, |this, _| {
                        this.rival_name(&start.agent, start.model.as_deref())
                    })
                    .map_err(|e| e.to_string())?;
                let created = this
                    .update(cx, |this, cx| this.create_from(start, prompt.clone(), cx))
                    .map_err(|e| e.to_string())?
                    .await;
                match created {
                    Ok(id) => ids.push(id),
                    // Nobody works yet, so the message can stay in its box.
                    Err(error) if ids.is_empty() => return Err(error),
                    Err(error) => {
                        let text = format!("{name} does not take part: {error}");
                        let _ = this.update(cx, |this, cx| this.message(Level::Error, text, cx));
                    }
                }
            }
            if let [only] = ids.as_slice() {
                let _ = this.update(cx, |this, cx| {
                    this.with(only, cx, |s, store| {
                        s.meta.arena = None;
                        s.save_meta(store);
                    })
                });
            }
            Ok(ids)
        })
    }

    /// Sends a message to a session, and to those it competes with if they go together.
    pub fn submit_together(
        &mut self,
        id: &str,
        prompt: Prompt,
        when: When,
        cx: &mut Context<Self>,
    ) -> bool {
        let together = self
            .session(id)
            .and_then(|s| s.meta.arena.as_ref())
            .is_some_and(|a| a.together);
        if together {
            // Their queues are their own, so a place in this one means nothing there.
            let when = match when {
                When::Place(_) => When::Next,
                when => when,
            };
            for rival in self.rivals(id) {
                if self.session(&rival).is_some_and(|s| !s.meta.archived) {
                    self.submit(&rival, prompt.clone(), when, cx);
                }
            }
        }
        self.submit(id, prompt, when, cx)
    }

    pub fn set_together(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        let mut all = self.rivals(id);
        all.push(id.into());
        for id in all {
            self.with(&id, cx, |s, store| {
                if let Some(arena) = &mut s.meta.arena {
                    arena.together = on;
                }
                s.save_meta(store);
            });
        }
    }

    /// Everybody goes on as an ordinary session.
    pub fn end_arena(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut all = self.rivals(id);
        all.push(id.into());
        for id in all {
            self.with(&id, cx, |s, store| {
                s.meta.arena = None;
                s.save_meta(store);
            });
        }
    }

    /// Goes on with one session. The others are archived and their work stays on their branches.
    pub fn keep(&mut self, id: &str, cx: &mut Context<Self>) {
        let rivals = self.rivals(id);
        let name = |this: &Self, id: &str| {
            this.session(id)
                .map(|s| this.rival_name(&s.meta.agent, s.meta.model.as_deref()))
        };
        let Some(winner) = name(self, id) else { return };
        let losers: Vec<String> = rivals.iter().filter_map(|id| name(self, id)).collect();
        let mut votes: Votes = read_json(&self.votes_file()).unwrap_or_default();
        votes.entry(winner.clone()).or_default().0 += 1;
        for name in losers.iter().chain([&winner]) {
            votes.entry(name.clone()).or_default().1 += 1;
        }
        if let Err(error) = write_json(&self.votes_file(), &votes) {
            self.message(
                Level::Warning,
                format!("The choice was not saved: {error:#}"),
                cx,
            );
        }
        let parent = self.session(id).and_then(|s| s.meta.parent.clone());
        // The first one started the group. Whatever it belonged to is where the kept one goes.
        let above = parent
            .as_ref()
            .filter(|p| rivals.contains(p))
            .map(|first| self.session(first).and_then(|s| s.meta.parent.clone()));
        self.with(id, cx, |s, store| {
            s.meta.arena = None;
            if let Some(above) = above {
                s.meta.parent = above;
            }
            s.save_meta(store);
        });
        let mut trees = Vec::new();
        for rival in &rivals {
            let tree = self.with(rival, cx, |s, store| {
                s.stop(store);
                s.close();
                s.meta.arena = None;
                s.meta.archived = true;
                s.meta.unread = false;
                s.meta.queue.clear();
                s.save_meta(store);
                s.meta.worktree.clone()
            });
            trees.extend(tree.flatten());
        }
        let text = format!("You kept {winner}. {} went to Done.", losers.join(", "));
        self.message(Level::Info, text, cx);
        cx.spawn(async move |this, cx| {
            // Their processes may still be writing the last file.
            for _ in 0..200 {
                let busy = this.read_with(cx, |this, _| {
                    let running = |id: &String| this.session(id).is_some_and(|s| s.is_running());
                    rivals.iter().any(running)
                });
                if !busy.unwrap_or(false) {
                    break;
                }
                let moment = std::time::Duration::from_millis(100);
                cx.background_executor().timer(moment).await;
            }
            let _ = this.update(cx, |this, cx| {
                for tree in trees {
                    // A copy or a child of a rival may go on there.
                    let (users, _) = this.users_of(&tree);
                    let mut users = users.iter().filter_map(|id| this.session(id));
                    if let Some(user) = users.find(|s| !s.meta.archived) {
                        let place = debil_core::host::shown(&tree.path);
                        let text = format!(
                            "The worktree {place} was kept, since “{}” works in it.",
                            user.title()
                        );
                        this.message(Level::Info, text, cx);
                        continue;
                    }
                    this.take_worktree(tree, Some("Not kept in the arena"), false, cx);
                }
            });
        })
        .detach();
    }

    /// Makes the changes of a worktree in the folder it was made from.
    pub fn bring(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(meta) = self.session(id).map(|s| s.meta.clone()) else {
            return;
        };
        let (Some(tree), Some(base)) = (meta.worktree, meta.base) else {
            return;
        };
        let place = debil_core::session::workspace_name(&tree.origin);
        let work = cx.background_spawn(async move { git::bring(&tree.path, &base, &tree.origin) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(count) => {
                    let files = if count == 1 { "file" } else { "files" };
                    let text = format!(
                        "{count} changed {files} brought into {place}. Nothing is committed there."
                    );
                    this.message(Level::Info, text, cx)
                }
                Err(error) => this.message(
                    Level::Error,
                    format!("{place} was left as it is. {error:#}"),
                    cx,
                ),
            });
        })
        .detach();
    }
}
