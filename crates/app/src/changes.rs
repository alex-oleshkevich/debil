//! What a session changed on disk: diff, comments, accept and reject, and committing.

use crate::FindText;
use crate::find::{FindBar, FindEvent};
use crate::model::{Back, Model, ModelEvent, Taken};
use crate::question::prompt_text;
use crate::session_view::SessionView;
use crate::shell::confirm;
use crate::theme::palette;
use crate::ui::*;
use debil_core::diff::{self, Part};
use debil_core::event::Level;
use debil_core::git;
use debil_core::session::workspace_name;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::diff::{
    Diff, DiffChangeIndicator, DiffFile, DiffFileStatus, DiffGutterMarker, DiffHunkSeparator,
    DiffLinePosition, DiffLineRange, DiffMode, DiffSide, DiffState,
};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The diff view gets slow long before this; the text says what was left out.
const MAX_DIFF: usize = 4_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Since {
    Start,
    Seen,
    Commit,
}

impl Since {
    const ALL: [Since; 3] = [Since::Start, Since::Seen, Since::Commit];

    fn label(self) -> &'static str {
        match self {
            Since::Start => "All changes",
            Since::Seen => "Since last seen",
            Since::Commit => "Uncommitted",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Since::Start => "What the agent of this session changed",
            Since::Seen => "What came after you last accepted changes",
            Since::Commit => "What differs from the last commit",
        }
    }
}

pub struct Changes {
    id: String,
    model: Entity<Model>,
    session: WeakEntity<SessionView>,
    since: Since,
    /// One of the session's folders that was picked.
    picked: Option<PathBuf>,
    /// The folder on screen is the picked one, or the first with changes.
    shown: Shown,
    text: String,
    state: Entity<DiffState>,
    width: Rc<Cell<Pixels>>,
    /// New files are on their way to the screen.
    fresh: Rc<Cell<bool>>,
    /// Files marked as viewed, with the diff they had then. A new edit clears the mark.
    viewed: HashMap<String, u64>,
    prints: HashMap<String, u64>,
    /// By the id of the marker at their first line.
    parts: Rc<HashMap<SharedString, (DiffLinePosition, Part)>>,
    wrap: bool,
    loading: bool,
    error: Option<String>,
    /// There are changes, but too many of them to be shown.
    too_large: bool,
    /// The only files to commit, unless there are none.
    staged: HashSet<String>,
    message: Entity<TextareaState>,
    finder: Option<(Entity<FindBar>, Subscription)>,
    focus: FocusHandle,
    committing: bool,
    writing: bool,
    _load: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// What the list on screen was read from.
#[derive(Clone, Debug, Default)]
struct Shown {
    dir: PathBuf,
    root: PathBuf,
    /// The tree or commit that the files are compared with.
    base: Option<String>,
    /// All files as they were at that moment.
    tree: String,
}

/// Tells whether a file's diff is still the one that was looked at.
fn print(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// How a comment names lines, for an agent that sees only what the files are now.
fn place(path: &str, side: DiffSide, start: usize, end: usize) -> String {
    let lines = match start == end {
        true => start.to_string(),
        false => format!("{start}-{end}"),
    };
    match side {
        DiffSide::Original => format!("{path}:{lines} before the change"),
        DiffSide::Modified => format!("{path}:{lines}"),
    }
}

impl Changes {
    pub fn new(
        id: String,
        model: Entity<Model>,
        session: WeakEntity<SessionView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .placeholder("Commit message (Ctrl+Enter commits)")
        });
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, ModelEvent::Files(id) if *id == this.id) {
                    this.refresh(cx);
                }
            }),
            cx.subscribe_in(
                &message,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } => this.commit(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
        ];
        let dir = model.read(cx).session(&id).map(|s| s.meta.cwd.clone());
        Self {
            id,
            model,
            session,
            since: Since::Start,
            picked: None,
            shown: Shown {
                dir: dir.unwrap_or_default(),
                ..Shown::default()
            },
            text: String::new(),
            state: cx.new(|cx| DiffState::new([], cx).with_mode(DiffMode::Unified)),
            width: Rc::default(),
            fresh: Rc::default(),
            viewed: HashMap::new(),
            prints: HashMap::new(),
            parts: Rc::default(),
            wrap: true,
            loading: false,
            error: None,
            too_large: false,
            staged: HashSet::new(),
            finder: None,
            focus: cx.focus_handle(),
            message,
            committing: false,
            writing: false,
            _load: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    fn base(&self, dir: &Path, cx: &App) -> Option<String> {
        let session = self.model.read(cx).session(&self.id)?;
        match self.since {
            Since::Start => session.meta.base_of(dir),
            Since::Seen => session.meta.unseen_base(dir),
            Since::Commit => None,
        }
    }

    fn folders(&self, cx: &App) -> Vec<PathBuf> {
        let session = self.model.read(cx).session(&self.id);
        session.map_or(vec![], |s| s.meta.folders())
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let mut folders = self.folders(cx);
        if let Some(dir) = self.picked.clone().filter(|dir| folders.contains(dir)) {
            folders = vec![dir];
        }
        let Some(first) = folders.first().cloned() else {
            return;
        };
        let session = self.model.read(cx).session(&self.id);
        let bases: Vec<_> = (folders.iter())
            .map(|dir| {
                let base = self.base(dir, cx);
                let own = session.and_then(|s| s.meta.own(dir, base.as_ref()));
                (base, own)
            })
            .collect();
        self.loading = true;
        let work = cx.background_spawn(async move {
            let mut all = folders.into_iter().zip(bases);
            let (dir, base) = match all.len() {
                1 => all.next(),
                _ => all.find(|(dir, (base, own))| {
                    git::changes(dir, base.as_deref())
                        .is_ok_and(|text| !git::only_own(dir, text, own.as_deref()).is_empty())
                }),
            }
            .unwrap_or((first, (None, None)));
            let (base, own) = base;
            let mut shown = Shown {
                dir,
                base,
                ..Shown::default()
            };
            let mut read = || {
                let failed = |e: anyhow::Error| (false, format!("{e:#}"));
                let look = git::look(&shown.dir, shown.base.as_deref(), MAX_DIFF);
                let git::Look {
                    root,
                    mut text,
                    tree,
                } = look.map_err(failed)?;
                text = git::only_own(&shown.dir, text, own.as_deref());
                (shown.root, shown.tree) = (root, tree);
                if text.len() > MAX_DIFF {
                    let size = text.len() / 1_000_000;
                    return Err((true, format!("The diff is too large to show ({size} MB).")));
                }
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                let files = DiffFile::parse(&text)
                    .map_err(|e| (false, format!("The diff could not be read: {e}")))?;
                // The view's own paths, as git quotes unusual names in the text.
                let split: Vec<(String, String)> = files
                    .iter()
                    .map(|file| file.path().to_string())
                    .zip(diff::split_files(&text).into_iter().map(|(_, text)| text))
                    .collect();
                let mut parts = HashMap::new();
                for (path, text) in &split {
                    for part in diff::parts(text) {
                        let side = if part.removed {
                            DiffSide::Original
                        } else {
                            DiffSide::Modified
                        };
                        let id = format!("{path}:{}:{}", part.removed, part.line);
                        let at = DiffLinePosition::new(path.clone(), side, part.line);
                        parts.insert(id.into(), (at, part));
                    }
                }
                let prints = split
                    .into_iter()
                    .map(|(path, part)| (path, print(&part)))
                    .collect();
                Ok((text, files, prints, parts))
            };
            let result = read();
            (shown, result)
        });
        self._load = cx.spawn(async move |this, cx| {
            let (shown, result) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                if this.shown.root != shown.root {
                    this.staged.clear();
                }
                this.shown = shown;
                match result {
                    Ok((text, files, prints, parts)) => {
                        this.error = None;
                        this.too_large = false;
                        this.prints = prints;
                        this.staged.retain(|path| this.prints.contains_key(path));
                        this.parts = Rc::new(parts);
                        let prints = &this.prints;
                        let old = this.viewed.clone();
                        this.viewed
                            .retain(|path, mark| prints.get(path) == Some(mark));
                        if text != this.text {
                            this.text = text;
                            this.fresh.set(true);
                            // What changed since it was viewed is there to be read again.
                            let news = old.into_keys().filter(|p| !this.viewed.contains_key(p));
                            this.state.update(cx, |state, cx| {
                                state.set_files(files, cx);
                                for path in news {
                                    state.set_file_collapsed(&path, false, cx);
                                }
                            });
                        }
                    }
                    Err((too_large, error)) => {
                        this.too_large = too_large;
                        this.text.clear();
                        this.state.update(cx, |state, cx| state.set_files([], cx));
                        this.error = Some(error);
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.finder.is_none() {
            let bar = cx.new(|cx| FindBar::new(window, cx));
            let events =
                cx.subscribe_in(
                    &bar,
                    window,
                    |this, _, event: &FindEvent, window, cx| match event {
                        FindEvent::Typed => this.show_found(true, cx),
                        FindEvent::Moved => this.show_found(false, cx),
                        FindEvent::Closed => {
                            this.finder = None;
                            this.state
                                .update(cx, |state, cx| state.set_selected_lines(None, cx));
                            this.focus.focus(window, cx);
                            cx.notify();
                        }
                    },
                );
            self.finder = Some((bar, events));
            cx.notify();
        }
        if let Some((bar, _)) = &self.finder {
            bar.update(cx, |bar, cx| bar.focus(window, cx));
        }
    }

    fn show_found(&self, first: bool, cx: &mut Context<Self>) {
        let Some((bar, _)) = &self.finder else {
            return;
        };
        let what = bar.read(cx).text(cx);
        // The view's own paths, as git quotes unusual names in the text.
        let files = self.state.read(cx).files().iter().map(|f| f.path().clone());
        let texts = diff::split_files(&self.text).into_iter();
        let found = files.zip(texts).flat_map(|(path, (_, text))| {
            let lines = diff::lines_with(&text, &what).into_iter();
            lines.map(move |(removed, line)| (path.clone(), removed, line))
        });
        let found: Vec<_> = found.collect();
        bar.update(cx, |bar, cx| bar.found(found.len(), first, cx));
        let here = found.get(bar.read(cx).at()).cloned();
        self.state.update(cx, |state, cx| {
            let Some((path, removed, line)) = here else {
                return state.set_selected_lines(None, cx);
            };
            let side = if removed {
                DiffSide::Original
            } else {
                DiffSide::Modified
            };
            state.scroll_to_line(DiffLinePosition::new(path.clone(), side, line), cx);
            state.set_selected_lines(Some(DiffLineRange::new(path, side, line, line)), cx);
        });
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.message.read(cx).value().trim().to_owned();
        if message.is_empty() || self.committing || self.busy(cx) {
            return;
        }
        let dir = self.shown.dir.clone();
        if let Some(text) = self
            .model
            .read(cx)
            .busy(&self.id, std::slice::from_ref(&dir))
        {
            let text = format!("Nothing was committed. {text}");
            return (self.model).update(cx, |model, cx| model.message(Level::Warning, text, cx));
        }
        let staged = self.staged_paths(cx);
        self.committing = true;
        let work =
            cx.background_spawn(async move { git::commit(&dir, &message, staged.as_deref()) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.committing = false;
                let id = this.id.clone();
                this.model.update(cx, |model, cx| model.count(&id, cx));
                let (level, text) = match result {
                    Ok(hash) => {
                        this.staged.clear();
                        this.message
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        (Level::Info, format!("Committed as {hash}"))
                    }
                    Err(error) => (Level::Error, format!("{error:#}")),
                };
                this.model
                    .update(cx, |model, cx| model.message(level, text, cx));
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// A renamed file is two: the old one that is gone and the new one.
    fn both(file: &DiffFile) -> Vec<String> {
        let path = file.path().to_string();
        let old = file.original_path().map(|p| p.to_string());
        let old = old.filter(|old| *old != path);
        std::iter::once(path).chain(old).collect()
    }

    /// The files to commit if not all of them are wanted.
    fn staged_paths(&self, cx: &App) -> Option<Vec<String>> {
        if self.staged.is_empty() {
            return None;
        }
        let files = self.state.read(cx).files().iter();
        let files = files.filter(|file| self.staged.contains(&file.path().to_string()));
        Some(files.flat_map(Self::both).collect())
    }

    /// Lets a small model name the commit. It is only filled in, never committed.
    fn write_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.writing = true;
        let dir = self.shown.dir.clone();
        let id = self.id.clone();
        let staged = self.staged_paths(cx);
        let place = dir.clone();
        let diff = cx.background_spawn(async move {
            let diff = git::changes(&dir, None).map_err(|e| format!("{e:#}"))?;
            let wanted = |path: &String| staged.as_ref().is_none_or(|all| all.contains(path));
            let files = diff::split_files(&diff).into_iter();
            let diff: String = files.filter(|(p, _)| wanted(p)).map(|(_, d)| d).collect();
            match diff.trim().is_empty() {
                true => Err("nothing has changed since".to_owned()),
                false => Ok(diff),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let diff = diff.await;
            let answer = this.update(cx, |this, cx| {
                this.model.update(cx, |model, cx| match diff {
                    Ok(diff) => model.commit_message(&id, place, diff, cx),
                    Err(error) => Task::ready(Err(error)),
                })
            });
            let Ok(answer) = answer else { return };
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.writing = false;
                match answer {
                    Ok(text) => (this.message)
                        .update(cx, |input, cx| input.set_value(text.trim(), window, cx)),
                    Err(error) => this.model.update(cx, |model, cx| {
                        let text = format!("No commit message was written: {error}");
                        model.message(Level::Error, text, cx)
                    }),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Whether the diff shown is against what was looked at last, so that a piece of it can
    /// be added to that.
    fn can_accept(&self, cx: &App) -> bool {
        let session = self.model.read(cx).session(&self.id);
        self.since == Since::Seen
            || self.since == Since::Start
                && session.is_some_and(|s| s.meta.seen_of(&self.shown.dir).is_none())
    }

    fn accept(&mut self, what: Taken, cx: &mut Context<Self>) {
        // What was accepted goes away there; the list of all changes would keep it.
        self.since = Since::Seen;
        let (id, dir) = (self.id.clone(), self.shown.dir.clone());
        self.model
            .update(cx, |model, cx| model.accept_some(&id, &dir, what, cx));
        cx.notify();
    }

    fn mark_viewed(&mut self, path: &str, cx: &mut Context<Self>) {
        let on = self.viewed.remove(path).is_none();
        if on {
            let mark = self.prints.get(path).copied().unwrap_or_default();
            self.viewed.insert(path.into(), mark);
        }
        self.state
            .update(cx, |state, cx| state.set_file_collapsed(path, on, cx));
        cx.notify();
    }

    /// While the agent writes, nobody else should.
    fn busy(&self, cx: &App) -> bool {
        let session = self.model.read(cx).session(&self.id);
        session.is_some_and(|s| s.is_running())
    }

    /// Asks before the changes to some of the files on screen, or to all of them, go.
    fn reject(&mut self, only: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown.clone();
        let (id, dir) = (self.id.clone(), shown.dir.clone());
        let (mut paths, mut count, mut new) = (Vec::new(), 0, 0);
        for file in self.state.read(cx).files() {
            if only.is_none_or(|only| *only == *file.path().to_string()) {
                paths.extend(Self::both(file));
                count += 1;
                new += usize::from(file.status() == DiffFileStatus::Added);
            }
        }
        let model = self.model.read(cx);
        let others = match self.since {
            Since::Commit => vec![],
            _ => (model.session(&id)).map_or(vec![], |s| s.meta.others(&dir, shown.base.clone())),
        };
        let problem = if shown.base.is_none() && self.since != Since::Commit {
            let text = "It is not known how this folder was when the session began, so the agent's changes cannot be told from yours. Choose “Uncommitted” to go back to the last commit.";
            Some(text.to_owned())
        } else {
            model.busy(&id, std::slice::from_ref(&dir))
        };
        if let Some(text) = problem {
            let text = format!("Nothing was rejected. {text}");
            return (self.model).update(cx, |model, cx| model.message(Level::Warning, text, cx));
        }
        if paths.is_empty() {
            return;
        }
        let what = match only {
            Some(path) => path.to_owned(),
            None if count == 1 => "the file listed here".into(),
            None => format!("the {count} files listed here"),
        };
        let mut text = match (others.is_empty(), self.since) {
            (_, Since::Commit) => {
                format!("Puts {what} back to the last commit, whoever made the changes.")
            }
            (true, _) => format!(
                "Puts {what} back to how it was before the session. Your own edits since then go as well."
            ),
            (false, _) => format!(
                "Takes back what the agent changed in {what}. What you or other sessions changed between its turns stays, except in the same lines."
            ),
        };
        match (new, only) {
            (0, _) => {}
            (_, Some(_)) => text += " The file is new and is deleted.",
            (1, _) => text += " One new file is deleted, unless git ignored it before.",
            (n, _) => {
                text +=
                    &format!(" {n} new files are deleted, except those that git ignored before.")
            }
        }
        text += " You can undo this.";
        let model = self.model.clone();
        confirm(
            "Reject changes?",
            text,
            "Reject",
            window,
            cx,
            move |_, cx| {
                let what = Back::Files {
                    dir: dir.clone(),
                    base: shown.base.clone(),
                    others: others.clone(),
                    shown: shown.tree.clone(),
                    paths: paths.clone(),
                };
                model.update(cx, |model, cx| model.put_back(&id, what, cx))
            },
        );
    }

    /// A path of the diff as the agent has to write it: relative to its folder if it is in
    /// there.
    fn agent_path(&self, place: &str, cx: &App) -> String {
        let full = self.shown.root.join(place);
        let folders = self.folders(cx);
        let inside = folders.first().and_then(|cwd| full.strip_prefix(cwd).ok());
        match inside {
            Some(inside) => inside.display().to_string(),
            // The agent runs where the folder is and knows no other computers.
            None => match debil_core::host::split(&full) {
                Some((_, path)) => path.display().to_string(),
                None => full.display().to_string(),
            },
        }
    }

    fn comment(&mut self, place: String, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        let place = self.agent_path(&place, cx);
        prompt_text(
            "Comment on this line",
            "What should the agent do here?",
            "Add to message",
            String::new(),
            window,
            cx,
            move |text, window, cx| {
                let _ = session.update(cx, |view, cx| {
                    // The message box is hidden while this panel fills the window.
                    view.pane_full = false;
                    view.insert(format!("`{place}`: {text}"), window, cx)
                });
            },
        );
    }

    /// The button at the first line of every part of a change.
    fn part_menu(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(&DiffGutterMarker, &mut Window, &mut App) -> AnyElement + 'static {
        let (view, parts, can_accept) = (cx.weak_entity(), self.parts.clone(), self.can_accept(cx));
        let busy = self.busy(cx);
        move |marker, _, cx| {
            let ElementId::Name(name) = marker.id() else {
                return Empty.into_any_element();
            };
            let Some((at, part)) = parts.get(name).cloned() else {
                return Empty.into_any_element();
            };
            let view = view.clone();
            // The menu takes its font from here, and the code around has another.
            div()
                .font_family(cx.theme().font_family.clone())
                .text_size(crate::theme::scaled(14.))
                .child(
                    quiet(marker.id().clone(), cx)
                        .xsmall()
                        .icon(IconName::EllipsisVertical)
                        .tooltip(marker.label().clone())
                        .dropdown_menu(move |mut menu, _, _| {
                            let (accept, reject, comment) =
                                (view.clone(), view.clone(), view.clone());
                            if can_accept && part.take.is_some() {
                                let part = part.clone();
                                menu = menu.item(
                                    PopupMenuItem::new("Mark this part as seen")
                                        .icon(IconName::Check)
                                        .on_click(move |_, _, cx| {
                                            let _ = accept.update(cx, |this, cx| {
                                                this.accept(Taken::Part(part.clone()), cx)
                                            });
                                        }),
                                );
                            }
                            let place = place(at.path(), at.side(), at.line(), at.line());
                            let part = part.clone();
                            menu.item(
                                PopupMenuItem::new("Reject this part")
                                    .icon(IconName::Undo2)
                                    .disabled(busy)
                                    .on_click(move |_, _, cx| {
                                        let _ = reject.update(cx, |this, cx| {
                                            let (id, dir) =
                                                (this.id.clone(), this.shown.dir.clone());
                                            let what = Back::Part(dir, part.clone());
                                            this.model.update(cx, |model, cx| {
                                                model.put_back(&id, what, cx)
                                            });
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("Comment")
                                    .icon(IconName::MessageSquare)
                                    .on_click(move |_, window, cx| {
                                        let _ = comment.update(cx, |this, cx| {
                                            this.comment(place.clone(), window, cx)
                                        });
                                    }),
                            )
                        }),
                )
                .into_any_element()
        }
    }

    fn file_header(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(&DiffFile, &mut Window, &mut App) -> AnyElement + 'static {
        let view = cx.weak_entity();
        let viewed: Rc<Vec<String>> = Rc::new(self.viewed.keys().cloned().collect());
        let (staged, root) = (Rc::new(self.staged.clone()), self.shown.root.clone());
        let tree = self.shown.tree.clone();
        let (can_accept, busy) = (self.can_accept(cx), self.busy(cx));
        move |file, _, cx| {
            let p = palette(cx);
            let path = file.path().to_string();
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", &path));
            let seen = viewed.contains(&path);
            let status = match file.status() {
                DiffFileStatus::Added => Some("New"),
                DiffFileStatus::Deleted => Some("Deleted"),
                DiffFileStatus::Renamed => Some("Renamed"),
                _ => None,
            };
            let id = |what: &str| SharedString::from(format!("{what}-{path}"));
            let (open, copy, mark) = (path.clone(), path.clone(), path.clone());
            let (open_view, reject_view, mark_view) = (view.clone(), view.clone(), view.clone());
            let accept_view = view.clone();
            let (accept, reject) = ((tree.clone(), Self::both(file)), path.clone());
            let full = root.join(&open);
            let (stage_view, stage, is_staged) =
                (view.clone(), path.clone(), staged.contains(&path));
            h_flex()
                .w_full()
                .h(px(36.))
                .gap_2()
                .relative()
                .font_family(cx.theme().font_family.clone())
                .text_size(crate::theme::scaled(13.))
                // The kit's row around this one has no colour. Seen through, as it lies over the arrow.
                .child(
                    div()
                        .absolute()
                        .top(px(-4.))
                        .bottom(px(-4.))
                        .left(px(-36.))
                        .right(px(-12.))
                        .bg(p.text.opacity(0.035)),
                )
                .child(
                    div()
                        .id(id("open"))
                        .flex_none()
                        .font_medium()
                        .hover(|style| style.text_color(p.blue))
                        .child(visible(name))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            let _ = open_view.update(cx, |this, cx| {
                                let _ = this.session.update(cx, |session, cx| {
                                    session.open_file(&full, None, window, cx)
                                });
                            });
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(p.faint)
                        .child(visible(dir)),
                )
                .children(status.map(|s| div().flex_none().text_color(p.soft).child(s)))
                .child(
                    quiet(id("copy"), cx)
                        .xsmall()
                        .icon(IconName::Copy)
                        .tooltip("Copy path")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                        }),
                )
                .child(div().flex_1())
                .child(counts(file.additions(), file.deletions(), cx).flex_none())
                .child(
                    quiet(id("stage"), cx)
                        .xsmall()
                        .icon(if is_staged {
                            IconName::Minus
                        } else {
                            IconName::Plus
                        })
                        .selected(is_staged)
                        .tooltip(if is_staged {
                            "Do not commit this file"
                        } else {
                            "Commit only this file and others chosen like this"
                        })
                        .on_click(move |_, _, cx| {
                            let _ = stage_view.update(cx, |this, cx| {
                                if !this.staged.remove(&stage) {
                                    this.staged.insert(stage.clone());
                                }
                                cx.notify();
                            });
                        }),
                )
                .child(
                    quiet(id("reject"), cx)
                        .xsmall()
                        .icon(IconName::Undo2)
                        .disabled(busy)
                        .tooltip("Reject changes to this file")
                        .on_click(move |_, window, cx| {
                            let _ = reject_view
                                .update(cx, |this, cx| this.reject(Some(&reject), window, cx));
                        }),
                )
                .when(can_accept, |this| {
                    this.child(
                        quiet(id("accept"), cx)
                            .xsmall()
                            .icon(IconName::Check)
                            .tooltip("Mark changes to this file as seen")
                            .on_click(move |_, _, cx| {
                                let _ = accept_view.update(cx, |this, cx| {
                                    let (tree, paths) = accept.clone();
                                    this.accept(Taken::Files(tree, paths), cx)
                                });
                            }),
                    )
                })
                .child(
                    quiet(id("viewed"), cx)
                        .xsmall()
                        .icon(if seen {
                            IconName::SquareCheck
                        } else {
                            IconName::Square
                        })
                        .label("Viewed")
                        .selected(seen)
                        .on_click(move |_, _, cx| {
                            let _ = mark_view.update(cx, |this, cx| this.mark_viewed(&mark, cx));
                        }),
                )
                .into_any_element()
        }
    }

    fn toolbar(&self, count: usize, totals: (usize, usize), cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let (since, view) = (self.since, cx.weak_entity());
        let split = self.state.read(cx).mode() == DiffMode::Split;
        let files = if count == 1 { "file" } else { "files" };
        let folders = self.folders(cx);
        let folder = (folders.len() > 1).then(|| {
            let (view, shown) = (view.clone(), self.shown.dir.clone());
            quiet("folder", cx)
                .label(visible(&workspace_name(&shown)))
                .tooltip("Folder")
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for dir in &folders {
                        let (view, dir) = (view.clone(), dir.clone());
                        menu = menu.item(
                            PopupMenuItem::new(visible(&workspace_name(&dir)))
                                .checked(dir == shown)
                                .on_click(move |_, _, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.picked = Some(dir.clone());
                                        this.refresh(cx);
                                    });
                                }),
                        );
                    }
                    menu
                })
        });
        h_flex()
            .flex_none()
            .h(px(36.))
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(p.line)
            .children(folder)
            .child(
                quiet("since", cx)
                    .label(since.label())
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        for value in Since::ALL {
                            let view = view.clone();
                            menu = menu.item(
                                PopupMenuItem::new(format!("{}: {}", value.label(), value.about()))
                                    .checked(value == since)
                                    .on_click(move |_, _, cx| {
                                        let _ = view.update(cx, |this, cx| {
                                            this.since = value;
                                            this.refresh(cx);
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
            )
            .when(count > 0, |this| {
                this.child(
                    div()
                        .flex_none()
                        .text_size(crate::theme::scaled(13.))
                        .text_color(p.soft)
                        .child(format!("{count} {files}")),
                )
                .child(counts(totals.0, totals.1, cx).flex_none())
            })
            .child(div().flex_1())
            .child(
                quiet("find", cx)
                    .icon(IconName::Search)
                    .tooltip_with_action("Find in the changes", &FindText, Some("Changes"))
                    .on_click(cx.listener(|this, _, window, cx| this.find(window, cx))),
            )
            .child(
                quiet("wrap", cx)
                    .icon(IconName::TextWrap)
                    .selected(self.wrap)
                    .tooltip("Wrap long lines")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.wrap = !this.wrap;
                        cx.notify();
                    })),
            )
            .child(
                quiet("fold", cx)
                    .icon(IconName::ListCollapse)
                    .tooltip("Fold or unfold all files")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            let open = state
                                .files()
                                .iter()
                                .any(|f| !state.is_file_collapsed(f.path()));
                            state.set_all_files_collapsed(open, cx);
                        });
                    })),
            )
            .child(
                quiet("diff-mode", cx)
                    .icon(if split {
                        IconName::Rows2
                    } else {
                        IconName::Columns2
                    })
                    .tooltip(if split {
                        "Show in one column"
                    } else {
                        "Show side by side"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mode = if split {
                            DiffMode::Unified
                        } else {
                            DiffMode::Split
                        };
                        this.state.update(cx, |state, cx| state.set_mode(mode, cx));
                        cx.notify();
                    })),
            )
            .child(
                quiet("diff-refresh", cx)
                    .icon(IconName::RefreshCw)
                    .tooltip("Read changes again")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .into_any_element()
    }
}

impl Render for Changes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.state.read(cx).files();
        let (count, added, removed) = files.iter().fold((0, 0, 0), |(n, a, r), f| {
            (n + 1, a + f.additions(), r + f.deletions())
        });
        let running = self.busy(cx);
        let some = count > 0 || self.too_large;
        let can_commit = some
            && !running
            && !self.committing
            && !self.message.read(cx).value().trim().is_empty();
        let p = palette(cx);
        let content = if self.loading && self.text.is_empty() {
            div()
                .p_4()
                .text_color(p.soft)
                .child("Reading changes…")
                .into_any_element()
        } else if let Some(error) = self.error.clone() {
            blank(IconName::CircleX, "Changes cannot be shown", error, cx).into_any_element()
        } else if self.text.is_empty() {
            let text = match self.since {
                Since::Start => "Files the agent changes are listed here.",
                Since::Seen => "You have seen everything.",
                Since::Commit => "Everything is committed.",
            };
            let all = link("all-uncommitted", "Show what is not committed", cx);
            let all = all.on_click(cx.listener(|this, _, _, cx| {
                this.since = Since::Commit;
                this.refresh(cx);
            }));
            blank(IconName::Diff, "No changes", text, cx)
                .when(self.since == Since::Start, |this| this.child(all))
                .into_any_element()
        } else {
            let view = cx.weak_entity();
            Diff::new(&self.state)
                .hunk_separator(DiffHunkSeparator::LineInfo)
                .change_indicator(DiffChangeIndicator::Bars)
                .soft_wrap(self.wrap)
                .sticky_header(true)
                .render_header(self.file_header(cx))
                .gutter_markers(self.parts.iter().map(|(id, (at, _))| {
                    DiffGutterMarker::new(id.clone(), at.clone()).with_label("This change")
                }))
                .render_gutter_marker(self.part_menu(cx))
                .notice(|file, _, cx| {
                    let headers = file.extended_headers();
                    let text = without_lines(file.status(), file.is_binary(), headers);
                    let line = div().px_3().py_2().text_size(crate::theme::scaled(12.5));
                    Some(line.text_color(palette(cx).soft).child(text))
                })
                .on_add_annotation(move |range, window, cx| {
                    // From an old line to a new one: the new one is still there to be found.
                    let start = match range.side() == range.end_side() {
                        true => range.start(),
                        false => range.end(),
                    };
                    let place = place(range.path(), range.end_side(), start, range.end());
                    let _ = view.update(cx, |this, cx| this.comment(place, window, cx));
                })
                .size_full()
                .border_0()
                .into_any_element()
        };
        let toolbar = self.toolbar(count, (added, removed), cx);
        v_flex()
            .size_full()
            .min_w_0()
            .key_context("Changes")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &FindText, window, cx| this.find(window, cx)))
            .child(toolbar)
            .children(self.finder.as_ref().map(|(bar, _)| bar.clone()))
            .child(div().flex_1().min_h_0().relative().child(content).child({
                // The diff learns its width and the height of its rows while it is drawn, so
                // something new needs a second draw.
                let (state, width) = (self.state.clone(), self.width.clone());
                let fresh = self.fresh.clone();
                canvas(
                    move |bounds, window, _| {
                        let wider = width.replace(bounds.size.width) != bounds.size.width;
                        if fresh.take() || wider {
                            window
                                .on_next_frame(move |_, cx| state.update(cx, |_, cx| cx.notify()));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full()
            }))
            .when(
                self.too_large || self.error.is_none() && count > 0,
                |this| {
                    this.child(
                        v_flex()
                            .flex_none()
                            .p_2()
                            .gap_2()
                            .border_t_1()
                            .border_color(p.line)
                            .child(
                                h_flex()
                                    .gap_1()
                                    .child(div().flex_1().min_w_0().child(
                                        Textarea::new(&self.message).aria_label("Commit message"),
                                    ))
                                    .child(
                                        quiet("write-message", cx)
                                            .icon(Icon::new(IconName::Sparkles))
                                            .loading(self.writing)
                                            .tooltip("Write a commit message")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.write_message(window, cx)
                                            })),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("reject-all")
                                            .small()
                                            .label("Reject all")
                                            // What is not listed is not rejected.
                                            .disabled(running || self.too_large)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.reject(None, window, cx)
                                            })),
                                    )
                                    .child(
                                        Button::new("accept-all")
                                            .small()
                                            .label("Mark as seen")
                                            // Uncommitted changes are only a part of what is new.
                                            .disabled(running || self.since == Since::Commit)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let (id, shown) =
                                                    (this.id.clone(), this.shown.clone());
                                                this.model.update(cx, |model, cx| {
                                                    model.accept_shown(
                                                        &id, &shown.dir, shown.tree, cx,
                                                    )
                                                });
                                            })),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        solid("commit", cx)
                                            .label(match self.staged.len() {
                                                0 => "Commit".into(),
                                                1 => "Commit 1 file".into(),
                                                n => {
                                                    SharedString::from(format!("Commit {n} files"))
                                                }
                                            })
                                            .tooltip(if running {
                                                "Wait until the agent is done"
                                            } else if self.staged.is_empty() {
                                                "Commits every change in this folder"
                                            } else {
                                                "Commits only the files chosen with +"
                                            })
                                            .loading(self.committing)
                                            .disabled(!can_commit)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.commit(window, cx)
                                            })),
                                    ),
                            ),
                    )
                },
            )
            .font_family(cx.theme().font_family.clone())
    }
}

/// What is said about a file whose diff has no lines, instead of git's own words.
fn without_lines(status: DiffFileStatus, binary: bool, headers: &[SharedString]) -> &'static str {
    let mode = |start: &str| {
        let line = headers.iter().find_map(|line| line.strip_prefix(start));
        line.map(|mode| mode.trim().ends_with("755"))
    };
    match (binary, status, mode("old mode "), mode("new mode ")) {
        (true, ..) => "Not a text file, so its content is not shown.",
        (_, _, Some(false), Some(true)) => "It can be run as a program now. The text is the same.",
        (_, _, Some(true), Some(false)) => {
            "It can no longer be run as a program. The text is the same."
        }
        (_, DiffFileStatus::Added, ..) => "An empty file.",
        (_, DiffFileStatus::Deleted, ..) => "It was empty.",
        (_, DiffFileStatus::Renamed, ..) => "Only the name has changed.",
        _ => "The text is the same.",
    }
}

#[cfg(test)]
mod tests {
    use super::{DiffFileStatus, SharedString, without_lines as text};

    #[::core::prelude::v1::test]
    fn files_without_lines_are_explained() {
        let mode: [SharedString; 2] = ["old mode 100644".into(), "new mode 100755".into()];
        assert!(text(DiffFileStatus::Modified, false, &mode).contains("run as a program now"));
        assert_eq!(text(DiffFileStatus::Added, false, &[]), "An empty file.");
        assert!(text(DiffFileStatus::Added, true, &[]).starts_with("Not a text file"));
    }
}
