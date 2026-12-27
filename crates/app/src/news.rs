//! What agents hear without a person writing it: edits, commands, and problems they made.

use crate::model::Model;
use debil_core::event::{Mode, TurnEnd};
use debil_core::server::{Do, Problem};
use gpui_kit::{Context, Task};
use lsp_types::DiagnosticSeverity;
use std::path::PathBuf;
use std::time::Duration;

/// When to look for problems after a turn. Some servers need a while to go through a project.
const PAUSES: [Duration; 2] = [Duration::from_secs(6), Duration::from_secs(14)];

impl Model {
    /// Errors that are there when a turn begins are not new after it.
    pub(crate) fn note_errors(&mut self, id: &str) {
        let Some(folders) = self.session(id).map(|s| s.meta.folders()) else {
            return;
        };
        let known = self.errors(&folders).into_iter();
        let known = known.map(|(path, _, text)| (path, text)).collect();
        self.known_errors.insert(id.into(), known);
        self.checks.remove(id);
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
                let told = this.update(cx, |this, cx| this.tell_errors(&key, cx));
                let Ok(Some(told)) = told else { return };
                if told.await.is_ok_and(|told| !told.is_empty()) {
                    return;
                }
            }
        });
        self.checks.insert(id.into(), task);
    }

    /// Tells the agent of errors that are new, which answers with an empty text if there are
    /// none. Nothing if there is nothing to wait for.
    fn tell_errors(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<String, String>>> {
        let session = self.session(id).filter(|s| !s.is_running())?;
        let mut new = self.errors(&session.meta.folders());
        let known = self.known_errors.get(id)?;
        new.retain(|(path, _, text)| {
            // What the person is working on is not the agent's.
            let own = self.unsaved.values().any(|f| f.contains(path));
            !own && !known.contains(&(path.clone(), text.clone()))
        });
        Some(self.new_from(id, Do::Problems(new), cx))
    }
}
