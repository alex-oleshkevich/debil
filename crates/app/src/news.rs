//! What agents hear without a person writing it: edits, commands, and problems they made.

use crate::model::Model;
use debil_core::event::{Mode, Prompt, TurnEnd};
use debil_core::host;
use debil_core::session::{Session, When};
use gpui_kit::Context;
use lsp_types::DiagnosticSeverity;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

/// When to look for problems after a turn. Some servers need a while to go through a project.
const PAUSES: [Duration; 2] = [Duration::from_secs(6), Duration::from_secs(14)];
/// More would only be the same mistake again.
const MANY: usize = 20;

/// File, line and what is wrong there.
type Problem = (PathBuf, u32, String);

impl Model {
    /// Adds to a message what the person did since the one before.
    pub(crate) fn add_news(&mut self, id: &str, prompt: &mut Prompt) {
        let Some(meta) = self.session(id).map(|s| &s.meta) else {
            return;
        };
        let folders = meta.folders();
        let begun = meta.in_turn || meta.last_end.is_some();
        if !meta.in_turn {
            let now = self.errors(&folders);
            let known = now.into_iter().map(|(path, _, text)| (path, text));
            self.known_errors.insert(id.into(), known.collect());
            self.checks.remove(id);
        }
        // An agent would take this for arguments of its command.
        if prompt.text.starts_with('/') {
            return;
        }
        let news = self.doings.news(id, &folders);
        if begun && self.settings.tell_edits {
            prompt.context.push_str(&news);
        }
    }

    fn errors(&self, folders: &[PathBuf]) -> Vec<Problem> {
        let all = self.languages.all_problems();
        let near = all.filter(|(path, _)| folders.iter().any(|dir| path.starts_with(dir)));
        let errors = near.filter(|(_, d)| d.severity == Some(DiagnosticSeverity::ERROR));
        let mut errors: Vec<Problem> = errors
            .map(|(path, d)| {
                (
                    path.clone(),
                    d.range.start.line + 1,
                    d.message.trim().into(),
                )
            })
            .collect();
        errors.sort();
        errors
    }

    /// After a turn: once the language servers had time, their new errors go to the agent.
    /// That happens at most once for each message of the person.
    pub(crate) fn check_later(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(meta) = self.session(id).map(|s| &s.meta) else {
            return;
        };
        let reads = matches!(meta.mode, Mode::Ask | Mode::Plan);
        if !self.settings.tell_problems
            || reads
            || meta.last_end != Some(TurnEnd::Completed)
            || !self.known_errors.contains_key(id)
        {
            return;
        }
        for dir in meta.folders() {
            self.language_touched(&dir, cx);
        }
        let key = id.to_owned();
        let task = cx.spawn(async move |this, cx| {
            for pause in PAUSES {
                cx.background_executor().timer(pause).await;
                let done = this.update(cx, |this, cx| this.tell_errors(&key, cx));
                if done.unwrap_or(true) {
                    return;
                }
            }
        });
        self.checks.insert(id.into(), task);
    }

    /// Whether there is nothing more to wait for.
    fn tell_errors(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let session = self.session(id).filter(|s| !s.is_running());
        let Some(folders) = session.map(|s: &Session| s.meta.folders()) else {
            return true;
        };
        let none = HashSet::new();
        let known = self.known_errors.get(id).unwrap_or(&none);
        let mut new = self.errors(&folders);
        new.retain(|(path, _, text)| {
            // What the person is working on is not the agent's.
            let own =
                self.doings.touched(id, path) || self.unsaved.values().any(|f| f.contains(path));
            !own && !known.contains(&(path.clone(), text.clone()))
        });
        if new.is_empty() {
            return false;
        }
        let lines = new.iter().take(MANY).map(|(path, line, text)| {
            let name = path.strip_prefix(&folders[0]).unwrap_or(path);
            format!("- `{}:{line}` {text}", host::shown(name))
        });
        let mut lines: Vec<String> = lines.collect();
        if new.len() > MANY {
            lines.push(format!("- and {} more", new.len() - MANY));
        }
        let text = format!(
            "The language server reports new errors after this change:\n{}\nFix those that come from it.",
            lines.join("\n")
        );
        // This task is one of those that a new message ends.
        let checks = self.checks.remove(id);
        self.submit(id, text.into(), When::Next, cx);
        self.known_errors.remove(id);
        if let Some(task) = checks {
            task.detach();
        }
        true
    }
}
