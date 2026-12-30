//! The files the agent changed, to step through in the editor: a bar below the file, and the
//! changed lines in colour.

use crate::model::{Back, Model, ModelEvent, Taken};
use crate::shell::confirm;
use crate::theme::palette;
use crate::ui::*;
use crate::{NextChange, PreviousChange};
use debil_core::diff::{self, Part, Place};
use debil_core::event::Level;
use debil_core::git;
use debil_core::server::Do;
use gpui_kit::assets::IconName;
use gpui_kit::component::diff::{DiffFile, DiffFileStatus};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_DIFF: usize = 4_000_000;

struct Changed {
    path: PathBuf,
    dir: PathBuf,
    base: Option<String>,
    /// The files as they were when this was read.
    tree: String,
    /// Its name in git, and the one it had before.
    names: Vec<String>,
    new: bool,
    counts: (usize, usize),
    places: Arc<Vec<Place>>,
}

pub struct ReviewBar {
    id: String,
    model: Entity<Model>,
    files: Vec<Changed>,
    _load: Task<()>,
    _changed: Subscription,
}

impl ReviewBar {
    pub fn new(id: String, model: Entity<Model>, cx: &mut Context<Self>) -> Self {
        let changed = cx.subscribe(&model, |this, _, event, cx| {
            if matches!(event, ModelEvent::Files(id) if *id == this.id) {
                this.load(cx);
            }
        });
        let mut this = Self {
            id,
            model,
            files: vec![],
            _load: Task::ready(()),
            _changed: changed,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.model.read(cx).session(&self.id) else {
            return;
        };
        let meta = &session.meta;
        let folders = crate::model::unseen(meta);
        let work = cx.background_spawn(async move {
            let mut all = Vec::new();
            for (base, own, dir) in folders {
                // The Changes tab says what is wrong with a folder.
                let Ok(mut look) = git::look(&dir, base.as_deref(), MAX_DIFF, true) else {
                    continue;
                };
                look.text = git::only_own(&dir, look.text, own.as_deref());
                let files = match look.text.len() > MAX_DIFF {
                    true => vec![],
                    false => DiffFile::parse(&look.text).unwrap_or_default(),
                };
                let texts = diff::split_files(&look.text).into_iter();
                for (file, (_, text)) in files.iter().zip(texts) {
                    // One that is gone cannot be opened.
                    if file.status() == DiffFileStatus::Deleted {
                        continue;
                    }
                    let name = file.path().to_string();
                    let old = file.original_path().map(|p| p.to_string());
                    let old = old.filter(|old| *old != name);
                    all.push(Changed {
                        path: look.root.join(&name),
                        dir: dir.clone(),
                        base: base.clone(),
                        tree: look.tree.clone(),
                        names: std::iter::once(name).chain(old).collect(),
                        new: file.status() == DiffFileStatus::Added,
                        counts: diff::stats(&text),
                        places: diff::places(&text).into(),
                    });
                }
            }
            all
        });
        self._load = cx.spawn(async move |this, cx| {
            let files = work.await;
            let _ = this.update(cx, |this, cx| {
                this.files = files;
                cx.notify();
            });
        });
    }

    /// The places the agent changed in a file.
    pub fn places(&self, path: &Path) -> Arc<Vec<Place>> {
        let file = self.files.iter().find(|f| f.path == path);
        file.map(|f| f.places.clone()).unwrap_or_default()
    }

    /// Whether a part can be decided about now.
    pub fn can_decide(&self, path: &Path, cx: &App) -> bool {
        let file = self.files.iter().find(|f| f.path == path);
        let model = self.model.read(cx);
        file.is_some_and(|file| {
            file.base.is_some() && model.busy(&self.id, std::slice::from_ref(&file.dir)).is_none()
        })
    }

    /// Takes one part of a file, or puts it back.
    pub fn decide(&self, path: &Path, part: Part, keep: bool, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter().find(|f| f.path == path) else {
            return;
        };
        let (id, dir) = (self.id.clone(), file.dir.clone());
        self.model.update(cx, |model, _| match keep {
            true => model.to(&id, Do::AcceptSome(dir, Taken::Part(part))),
            false => model.to(&id, Do::PutBack(Back::Part(dir, part))),
        });
    }

    /// The next or the previous changed file, and the line where its first change is.
    pub fn step(&self, now: Option<&Path>, back: bool) -> Option<(PathBuf, u32)> {
        let count = self.files.len();
        let at = self
            .files
            .iter()
            .position(|f| Some(f.path.as_path()) == now);
        let next = match at {
            Some(at) if back => (at + count - 1) % count,
            Some(at) => (at + 1) % count,
            None if back => count.checked_sub(1)?,
            None => 0,
        };
        let file = self.files.get(next)?;
        let first = file.places.first().map(|place| place.rows.start);
        Some((file.path.clone(), first.map_or(1, |row| row as u32 + 1)))
    }

    fn reject(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.get(at) else {
            return;
        };
        let model = self.model.read(cx);
        let Some(session) = model.session(&self.id) else {
            return;
        };
        let others = session.meta.others(&file.dir, file.base.clone());
        let problem = match file.base {
            None => Some("It is not known how this folder was when the session began. The Changes tab can go back to the last commit.".to_owned()),
            Some(_) => {
                let busy = model.busy(&self.id, std::slice::from_ref(&file.dir));
                busy.or_else(|| others.is_none().then(|| crate::changes::UNKNOWN.to_owned()))
            }
        };
        if let Some(text) = problem {
            let text = format!("Nothing was rejected. {text}");
            return (self.model).update(cx, |model, cx| model.message(Level::Warning, text, cx));
        }
        let others = others.unwrap_or_default();
        let name = &file.names[0];
        let mut text = match others.is_empty() {
            true => format!(
                "Puts {name} back to how it was before the session. Your own edits since then go as well."
            ),
            false => format!(
                "Takes back what the agent changed in {name}. What you or other sessions changed between its turns stays, except in the same lines."
            ),
        };
        if file.new {
            text += " The file is new and is deleted.";
        }
        text += " You can undo this.";
        let (model, id) = (self.model.clone(), self.id.clone());
        let (dir, base, tree) = (file.dir.clone(), file.base.clone(), file.tree.clone());
        let names = file.names.clone();
        confirm(
            "Reject changes?",
            text,
            "Reject",
            window,
            cx,
            move |_, cx| {
                let what = Back::Files {
                    dir: dir.clone(),
                    base: base.clone(),
                    others: others.clone(),
                    shown: tree.clone(),
                    paths: names.clone(),
                };
                model.update(cx, |model, _| model.to(&id, Do::PutBack(what)))
            },
        );
    }

    /// Nothing while there is nothing to look at.
    pub fn bar(
        this: &Entity<Self>,
        open: Option<(&Path, bool)>,
        step: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
        cx: &App,
    ) -> Option<AnyElement> {
        let bar = this.read(cx);
        if bar.files.is_empty() {
            return None;
        }
        let p = palette(cx);
        let at = open.and_then(|(path, _)| bar.files.iter().position(|f| f.path == path));
        let dirty = open.is_some_and(|(_, dirty)| dirty);
        let running = bar
            .model
            .read(cx)
            .session(&bar.id)
            .is_some_and(|s| s.is_running());
        let count = bar.files.len();
        let text = match (at, count) {
            (Some(at), _) => format!("Changed file {} of {count}", at + 1),
            (None, 1) => "1 changed file".into(),
            (None, _) => format!("{count} changed files"),
        };
        let go = |id: &'static str, icon, tip, action: &dyn Action, back| {
            let step = step.clone();
            quiet(id, cx)
                .xsmall()
                .icon(icon)
                .tooltip_with_action(tip, action, None)
                .on_click(move |_, window, cx| step(back, window, cx))
        };
        let row = h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(p.line)
            .text_size(crate::theme::scaled(12.))
            .text_color(p.soft)
            .child(go(
                "previous-change",
                IconName::ChevronLeft,
                "Previous changed file",
                &PreviousChange,
                true,
            ))
            .child(div().truncate().child(text))
            .child(go(
                "next-change",
                IconName::ChevronRight,
                "Next changed file",
                &NextChange,
                false,
            ))
            .when_some(at, |row, at| {
                let file = &bar.files[at];
                let (reject, seen) = (this.clone(), this.clone());
                let off = running || dirty;
                let tip = match (running, dirty) {
                    (true, _) => "The agent is at work",
                    (_, true) => "Save the file first",
                    _ => "Put it back to how it was before the agent changed it",
                };
                row.child(counts(file.counts.0, file.counts.1, cx).flex_none())
                    .child(div().flex_1())
                    .child(
                        quiet("reject-change", cx)
                            .xsmall()
                            .label("Reject")
                            .tooltip(tip)
                            .disabled(off)
                            .on_click(move |_, window, cx| {
                                reject.update(cx, |this, cx| this.reject(at, window, cx))
                            }),
                    )
                    .child(
                        quiet("take-change", cx)
                            .xsmall()
                            .label("Mark as seen")
                            .disabled(off || file.base.is_none())
                            .on_click(move |_, _, cx| {
                                seen.update(cx, |this, cx| {
                                    let Some(file) = this.files.get(at) else {
                                        return;
                                    };
                                    let what = Taken::Files(file.tree.clone(), file.names.clone());
                                    let (id, dir) = (this.id.clone(), file.dir.clone());
                                    this.model.update(cx, |model, _| {
                                        model.to(&id, Do::AcceptSome(dir, what))
                                    });
                                })
                            }),
                    )
            });
        Some(row.into_any_element())
    }
}
