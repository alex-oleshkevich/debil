//! What a session changed on disk: diff, comments, accept and reject, and committing.

use crate::FindText;
use crate::find::{FindBar, FindEvent};
use crate::model::{Back, Fetch, Model, ModelEvent, Taken};
use crate::pull_view::address;
use crate::review::{
    Act, Can, DraftInput, FileDiff, PaneEvent, Parts, Review, ReviewPane, Thread, ToggleDiffMode,
    file_list, hint, row_of,
};
use crate::session_view::SessionView;
use crate::shell::{confirm, with_button};
use crate::theme::palette;
use crate::ui::*;
use debil_core::diff::{self, Part};
use debil_core::event::Level;
use debil_core::git;
use debil_core::pull::{self, Pull, Remark, Verdict};
use debil_core::review::{Anchor as At, Draft, DraftId, LineSide, Reviews, Saved};
use debil_core::server::Do;
use debil_core::session::workspace_name;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::diff::{
    DiffFile, DiffFileStatus, DiffLinePosition, DiffLineRange, DiffMode, DiffSide,
};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// The diff view gets slow long before this; the text says what was left out.
const MAX_DIFF: usize = 4_000_000;
/// The list of files stands beside the diff if there is this much room.
const LIST_ROOM: f32 = 860.;
/// Why nothing is rejected if some turns of the agent were not noted.
pub const UNKNOWN: &str = "It was not noted how the files were each time the agent began or ended its work, so your own changes cannot be told from its changes. If it has only just ended, try again in a moment. You can reject single parts, or choose “Uncommitted” in Changes to go back to the last commit.";
const STILL: &str = "The changes are still being read. Try again in a moment.";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Since {
    Start,
    Seen,
    Commit,
    Unstaged,
    Staged,
    /// What the pull request of the branch changes, as the server has it.
    Pull,
}

impl Since {
    const ALL: [Since; 6] = [
        Since::Start,
        Since::Seen,
        Since::Commit,
        Since::Unstaged,
        Since::Staged,
        Since::Pull,
    ];

    fn label(self) -> &'static str {
        match self {
            Since::Start => "All changes",
            Since::Seen => "Since last seen",
            Since::Commit => "Uncommitted",
            Since::Unstaged => "Not staged",
            Since::Staged => "Staged",
            Since::Pull => "Pull request",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Since::Start => "What the agent of this session changed",
            Since::Seen => "What came after you last accepted changes",
            Since::Commit => "What differs from the last commit",
            Since::Unstaged => "What the next commit leaves out, if anything is staged",
            Since::Staged => "What goes into the next commit",
            Since::Pull => "What reviewers see, with their comments",
        }
    }
}

pub struct Changes {
    id: String,
    model: Entity<Model>,
    session: WeakEntity<SessionView>,
    window: AnyWindowHandle,
    since: Since,
    /// One of the session's folders that was picked.
    picked: Option<PathBuf>,
    /// The folder on screen is the picked one, or the first with changes.
    shown: Shown,
    text: String,
    files: Arc<[Arc<FileDiff>]>,
    parts: Rc<Parts>,
    /// Grows with every look at the files.
    load: u64,
    pane: Entity<ReviewPane>,
    /// What the pane got last.
    review: Review,
    sending: HashSet<DraftId>,
    /// The discussions of the pull request, and what they were made of.
    threads: Arc<[Arc<Thread>]>,
    remarks: Vec<Remark>,
    /// What is said about the pull request as a whole.
    summary: Entity<TextareaState>,
    submitting: bool,
    width: Rc<Cell<Pixels>>,
    list: bool,
    list_scroll: UniformListScrollHandle,
    wrap: bool,
    /// Lines that differ only in white space are changes too.
    spaces: bool,
    loading: bool,
    error: Option<String>,
    /// There are changes, but too many of them to be shown.
    too_large: bool,
    /// Files with something staged, and whether that is all of their changes. If there are any,
    /// only what is staged is committed.
    staged: Rc<HashMap<String, bool>>,
    /// How many changes to what is staged are not done.
    staging: usize,
    staging_one: Arc<Mutex<()>>,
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
    since: Option<Since>,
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

/// One for every file of a diff, with the parts of all of them.
fn files_of(text: &str, generated: &[String]) -> anyhow::Result<(Vec<FileDiff>, Parts)> {
    let parsed = DiffFile::parse(text)?;
    let mut files: Vec<FileDiff> = Vec::with_capacity(parsed.len());
    let mut parts = Parts::new();
    for (file, (_, patch)) in parsed.into_iter().zip(diff::split_files(text)) {
        // The view's own path, as git quotes unusual names in the text.
        let path: Arc<str> = file.path().as_ref().into();
        for part in diff::parts(&patch) {
            let side = if part.removed {
                DiffSide::Original
            } else {
                DiffSide::Modified
            };
            let id = format!("{path}:{}:{}", part.removed, part.line);
            let at = DiffLinePosition::new(path.to_string(), side, part.line);
            parts.insert(id.into(), (at, part));
        }
        let (added, removed) = (file.additions(), file.deletions());
        match files.last_mut().filter(|last| last.path == path) {
            // A file that became a link is there twice: gone, and new.
            Some(last) => {
                last.patch = format!("{}{patch}", last.patch).into();
                last.print = print(&last.patch);
                last.added += added;
                last.removed += removed;
                last.parsed.push(file);
            }
            None => files.push(FileDiff {
                generated: generated.iter().any(|name| **name == *path),
                print: print(&patch),
                patch: patch.into(),
                added,
                removed,
                parsed: vec![file],
                path,
            }),
        }
    }
    Ok((files, parts))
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
        let summary = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .placeholder("What you think of all of it")
        });
        let pane = cx.new(|cx| ReviewPane::new(window, cx));
        let subscriptions = vec![
            cx.observe_in(&model, window, |this, _, window, cx| {
                let now = this.pull(cx).map(|p| p.commit.clone());
                if this.since == Since::Pull && !this.loading && now != this.shown.base {
                    this.refresh(cx);
                }
                this.sync(window, cx);
                cx.notify()
            }),
            cx.subscribe(&model, |this, _, event, cx| {
                // The server knows nothing yet of what happens here.
                let here = this.since != Since::Pull;
                if matches!(event, ModelEvent::Files(id) if *id == this.id && here) {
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
            cx.observe(&summary, |_, _, cx| cx.notify()),
            cx.subscribe_in(&pane, window, Self::pane_event),
        ];
        let model_ = model.read(cx);
        let dir = model_.session(&id).map(|s| s.meta.cwd.clone());
        model.update(cx, |model, _| model.load_review(&id));
        Self {
            id,
            session,
            window: window.window_handle(),
            since: Since::Start,
            picked: None,
            shown: Shown {
                dir: dir.unwrap_or_default(),
                ..Shown::default()
            },
            text: String::new(),
            files: Arc::from([]),
            parts: Rc::default(),
            load: 0,
            pane,
            review: Review::default(),
            sending: HashSet::new(),
            threads: Arc::from([]),
            remarks: Vec::new(),
            summary,
            submitting: false,
            width: Rc::default(),
            list: true,
            list_scroll: UniformListScrollHandle::new(),
            wrap: true,
            spaces: true,
            loading: false,
            error: None,
            too_large: false,
            staged: Rc::default(),
            staging: 0,
            staging_one: Arc::default(),
            finder: None,
            focus: cx.focus_handle(),
            message,
            committing: false,
            writing: false,
            _load: Task::ready(()),
            _subscriptions: subscriptions,
            model,
        }
    }

    fn base(&self, dir: &Path, cx: &App) -> Option<String> {
        let session = self.model.read(cx).session(&self.id)?;
        match self.since {
            Since::Start => session.meta.base_of(dir),
            Since::Seen => session.meta.unseen_base(dir),
            _ => None,
        }
    }

    fn pull<'a>(&self, cx: &'a App) -> Option<&'a Pull> {
        match self.model.read(cx).pulls.get(&self.id)? {
            Fetch::Done(pull) => pull.as_ref(),
            _ => None,
        }
    }

    /// Shows the pull request, or everything if there is none.
    pub fn show_pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pane.read(cx).diff().clone().focus_handle(cx).focus(window, cx);
        self.since = match self.pull(cx) {
            Some(_) => Since::Pull,
            None => Since::Start,
        };
        self.refresh(cx);
    }

    fn folders(&self, cx: &App) -> Vec<PathBuf> {
        let session = self.model.read(cx).session(&self.id);
        session.map_or(vec![], |s| s.meta.folders())
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let mut folders = self.folders(cx);
        // A pull request belongs to the session's own folder, whatever was picked.
        let picked = self.picked.clone().filter(|_| self.since != Since::Pull);
        if let Some(dir) = picked.filter(|dir| folders.contains(dir)) {
            folders = vec![dir];
        }
        let Some(first) = folders.first().cloned() else {
            return;
        };
        let (since, spaces) = (self.since, self.spaces);
        let pull = self.pull(cx).map(|p| (p.number, p.commit.clone()));
        // It belongs to the first folder.
        let folders = match since {
            Since::Pull => vec![first.clone()],
            _ => folders,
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
            let own = (first, bases[0].clone());
            let mut all = folders.into_iter().zip(bases);
            let (dir, base) = match all.len() {
                1 => all.next(),
                _ => all.find(|(dir, (base, own))| {
                    git::changes(dir, base.as_deref())
                        .is_ok_and(|text| !git::only_own(dir, text, own.as_deref()).is_empty())
                }),
            }
            .unwrap_or(own);
            let (base, own) = base;
            let mut shown = Shown {
                since: Some(since),
                dir,
                base,
                ..Shown::default()
            };
            let mut read = || {
                let failed = |e: anyhow::Error| (false, format!("{e:#}"));
                let look = match (since, &pull) {
                    (Since::Pull, None) => {
                        Err(anyhow::anyhow!("There is no pull request for this branch."))
                    }
                    (Since::Pull, Some((number, commit))) => {
                        shown.base = Some(commit.clone());
                        pull::diff(&shown.dir, *number).map(|text| git::Look {
                            root: git::root(&shown.dir).unwrap_or_else(|| shown.dir.clone()),
                            text,
                            ..git::Look::default()
                        })
                    }
                    (Since::Unstaged | Since::Staged, _) => {
                        // What is rejected goes back to this.
                        shown.base = Some(git::index_tree(&shown.dir).map_err(failed)?);
                        git::look_staging(&shown.dir, since == Since::Staged, MAX_DIFF, spaces)
                    }
                    _ => git::look(&shown.dir, shown.base.as_deref(), MAX_DIFF, spaces),
                };
                let git::Look {
                    root,
                    mut text,
                    tree,
                    generated,
                } = look.map_err(failed)?;
                if matches!(since, Since::Start | Since::Seen) {
                    text = git::only_own(&shown.dir, text, own.as_deref());
                }
                (shown.root, shown.tree) = (root, tree);
                if text.len() > MAX_DIFF {
                    let size = text.len() / 1_000_000;
                    return Err((true, format!("The diff is too large to show ({size} MB).")));
                }
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                let (files, mut parts) = files_of(&text, &generated)
                    .map_err(|e| (false, format!("The diff could not be read: {e:#}")))?;
                if since == Since::Pull || !spaces {
                    // The first cannot be changed here, and the others are not whole.
                    parts.clear();
                }
                Ok((text, files, parts))
            };
            let result = read();
            // A folder without git has nothing to stage either.
            let staged = git::staged(&shown.dir).unwrap_or_default();
            (shown, staged, result)
        });
        let window = self.window;
        self._load = cx.spawn(async move |this, cx| {
            let (shown, staged, result) = work.await;
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.loading = false;
                    this.load += 1;
                    this.staged = Rc::new(staged.into_iter().collect());
                    this.shown = shown;
                    // Somebody pushed while it was read.
                    if since == Since::Pull && this.shown.base != this.pull(cx).map(|p| p.commit.clone()) {
                        this.refresh(cx);
                    }
                    match result {
                        Ok((text, files, parts)) => {
                            this.error = None;
                            this.too_large = false;
                            this.take(files);
                            this.parts = Rc::new(parts);
                            this.text = text;
                        }
                        Err((too_large, error)) => {
                            this.too_large = too_large;
                            this.text.clear();
                            this.files = Arc::from([]);
                            this.parts = Rc::default();
                            this.error = Some(error);
                        }
                    }
                    this.sync(window, cx);
                    cx.notify();
                });
            });
        });
        cx.notify();
    }

    /// The view knows by the address of a file that it is still the same.
    fn take(&mut self, files: Vec<FileDiff>) {
        let same = files.len() == self.files.len()
            && files.iter().zip(self.files.iter()).all(|(new, old)| **old == *new);
        if !same {
            self.files = files.into_iter().map(Arc::new).collect();
        }
    }

    /// Whose comments and marks are on screen.
    fn kept(&self, cx: &App) -> Arc<str> {
        match (self.since, self.pull(cx)) {
            (Since::Pull, Some(pull)) => format!("pull {}", pull.number).into(),
            _ => format!("local {}", self.shown.root.display()).into(),
        }
    }

    /// Comments that are not sent, and files marked as viewed.
    fn reviews<'a>(&self, cx: &'a App) -> std::borrow::Cow<'a, Reviews> {
        let all = self.model.read(cx).reviews.get(&self.id);
        all.map_or_else(Default::default, std::borrow::Cow::Borrowed)
    }

    fn drafts(&self, cx: &App) -> Vec<Draft> {
        self.reviews(cx).of(&self.kept(cx)).drafts
    }

    /// Gives the pane what is new.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.load == 0 {
            return;
        }
        let pull = self.pull(cx).filter(|_| self.since == Since::Pull);
        let remarks = pull.map_or(&[][..], |pull| &pull.remarks);
        if self.remarks != remarks {
            self.remarks = remarks.to_vec();
            let threads = self.remarks.iter().filter_map(Thread::new);
            // What is about nothing in particular is beside the description.
            let threads = threads.filter(|thread| thread.anchor.is_some());
            self.threads = threads.map(Arc::new).collect();
        }
        let local = self.since != Since::Pull;
        let kept = self.kept(cx);
        let Saved { viewed, drafts } = self.reviews(cx).of(&kept);
        let is_viewed = |file: &&Arc<FileDiff>| viewed.get(&file.path) == Some(&file.print);
        let review = Review {
            about: match local {
                true => format!("{:?} {}", self.since, self.shown.dir.display()),
                false => kept.to_string(),
            },
            kept,
            load: self.load,
            files: self.files.clone(),
            viewed: Arc::new(
                self.files.iter().filter(is_viewed).map(|file| file.path.clone()).collect(),
            ),
            parts: self.parts.clone(),
            staged: self.staged.clone(),
            can: Can {
                stage_files: local,
                stage: self.can_stage(),
                // The files may have more changes than those that are staged.
                reject: local && self.since != Since::Staged,
                accept: self.can_accept(cx),
                busy: self.busy(cx),
                all_staged: self.since == Since::Staged,
            },
            drafts: drafts.into(),
            sending: self.sending.clone(),
            pull: !local,
            threads: self.threads.clone(),
            busy_threads: self.model.read(cx).pulls_busy.contains_key(&self.id),
        };
        if review.same(&self.review) {
            return;
        }
        self.review = review.clone();
        self.pane.update(cx, |pane, cx| pane.show(review, window, cx));
        cx.notify();
    }

    fn change_kept(
        &mut self,
        kept: &str,
        change: impl FnOnce(&mut Saved),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.model.update(cx, |model, cx| model.change_review(&self.id, kept, change, cx));
        self.sync(window, cx);
    }

    fn say(&self, level: Level, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        self.model
            .update(cx, |model, cx| model.message(level, text, cx));
    }

    fn save_draft(
        &mut self,
        input: DraftInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> DraftId {
        let draft_id = input.draft_id.unwrap_or_else(|| self.reviews(cx).next_id());
        let draft = Draft {
            draft_id,
            anchor: input.anchor,
            quote: input.quote,
            body: input.body,
        };
        let change = |saved: &mut Saved| {
            match saved.drafts.iter_mut().find(|old| old.draft_id == draft_id) {
                Some(old) => *old = draft,
                None => saved.drafts.push(draft),
            }
        };
        self.change_kept(&input.kept, change, window, cx);
        draft_id
    }

    fn drop_drafts(
        &mut self,
        kept: &str,
        ids: &[DraftId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let change = |saved: &mut Saved| {
            saved.drafts.retain(|draft| !ids.contains(&draft.draft_id));
        };
        self.change_kept(kept, change, window, cx);
    }

    fn pane_event(
        &mut self,
        _: &Entity<ReviewPane>,
        event: &PaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PaneEvent::Active => {
                let active = self.pane.read(cx).active_file().cloned();
                if let Some(row) = active.and_then(|path| row_of(&self.review, &path)) {
                    self.list_scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                }
                cx.notify();
            }
            PaneEvent::Say(text) => self.say(Level::Info, *text, cx),
            PaneEvent::Discarded(text, input) => {
                let (view, input) = (cx.weak_entity(), input.clone());
                let note = with_button(Notification::info(*text), text, move |_, _| {
                    let (view, input) = (view.clone(), input.clone());
                    Button::new("undo-comment").small().label("Undo").on_click(
                        move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.save_draft(input.clone(), window, cx);
                            });
                            window.remove_notification::<Discarded>(cx);
                        },
                    )
                });
                window.push_notification(note.id::<Discarded>(), cx);
            }
            PaneEvent::Save(input) => {
                self.save_draft(input.clone(), window, cx);
            }
            PaneEvent::Delete(id) => {
                let kept = self.kept(cx);
                self.drop_drafts(&kept, &[*id], window, cx);
            }
            PaneEvent::Post(input) => self.post(input.clone(), window, cx),
            PaneEvent::Ask(id) => self.give(Some(*id), window, cx),
            PaneEvent::AskThread(id) => {
                let thread = self.threads.iter().find(|thread| thread.thread_id == *id);
                if let Some(remark) = thread.map(|thread| thread.remark.clone()) {
                    address(std::slice::from_ref(&remark), &self.id, &self.model, cx);
                }
            }
            PaneEvent::Resolve(id, on) => {
                let on = *on;
                self.change_thread(id, move |dir, pull, thread| pull::resolve(dir, pull, thread, on), cx)
            }
            PaneEvent::DeleteNote(id, note) => {
                let note = note.clone();
                let work = move |dir: &Path, pull: &Pull, thread: &pull::Thread| {
                    pull::rewrite(dir, pull, thread, &note, None)
                };
                self.change_thread(id, work, cx)
            }
            PaneEvent::Viewed(path, on) => {
                let file = self.files.iter().find(|file| file.path == *path);
                let Some(print) = file.map(|file| file.print) else {
                    return;
                };
                let (kept, path, on) = (self.kept(cx), path.clone(), *on);
                let change = move |saved: &mut Saved| match on {
                    true => drop(saved.viewed.insert(path, print)),
                    false => drop(saved.viewed.remove(&path)),
                };
                self.change_kept(&kept, change, window, cx)
            }
            PaneEvent::Open(path, line) => {
                let (full, line) = (self.shown.root.join(&**path), *line);
                let _ = self.session.update(cx, |session, cx| {
                    session.open_file(&full, line, window, cx)
                });
            }
            PaneEvent::Act(act) => self.act(act.clone(), window, cx),
            PaneEvent::Mode => self.toggle_mode(cx),
            PaneEvent::Whitespace => self.toggle_spaces(cx),
        }
    }

    /// Whether what is on screen is what was asked for last.
    fn is_shown(&self, cx: &App) -> bool {
        let old = self.since == Since::Pull
            && (self.loading || self.shown.base != self.pull(cx).map(|p| p.commit.clone()));
        self.shown.since == Some(self.since) && !old
    }

    fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_shown(cx) {
            return self.say(Level::Info, STILL, cx);
        }
        match act {
            Act::Stage(part, on) => self.stage(move |dir| git::stage_part(dir, &part, on), cx),
            Act::Reject(part) => {
                let (id, dir) = (self.id.clone(), self.shown.dir.clone());
                let what = Back::Part(dir, part);
                self.model
                    .read(cx).to(&id, Do::PutBack(what));
            }
            Act::Seen(part) => self.accept(Taken::Part(part), cx),
            Act::StageFile(path, on) => {
                let paths = self.both(&path);
                self.stage(move |dir| git::stage(dir, &paths, on), cx)
            }
            Act::ShowParts => {
                self.since = Since::Unstaged;
                self.refresh(cx);
            }
            Act::RejectFile(path) => self.reject(Some(&path), window, cx),
            Act::SeenFile(path) => {
                let what = Taken::Files(self.shown.tree.clone(), self.both(&path));
                self.accept(what, cx)
            }
        }
    }

    fn change_thread(
        &mut self,
        id: &str,
        work: impl FnOnce(&Path, &Pull, &pull::Thread) -> anyhow::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let thread = self.threads.iter().find(|thread| *thread.thread_id == *id);
        if let Some(thread) = thread.and_then(|thread| thread.remark.thread.clone()) {
            let id = self.id.clone();
            self.model.update(cx, |model, cx| {
                model.change_pull(&id, move |dir, pull| work(dir, pull, &thread), cx)
            });
        }
    }

    /// Sends a comment right away. It is kept until the server has it.
    fn post(&mut self, input: DraftInput, window: &mut Window, cx: &mut Context<Self>) {
        let kept = input.kept.clone();
        let id = self.save_draft(input, window, cx);
        if self.since != Since::Pull {
            return self.give(Some(id), window, cx);
        }
        let draft = self.drafts(cx).into_iter().find(|draft| draft.draft_id == id);
        if let Some(draft) = draft {
            self.send(kept, vec![draft], None, window, cx);
        }
    }

    /// Sends comments one by one, or with a verdict as one review.
    fn send(
        &mut self,
        kept: Arc<str>,
        drafts: Vec<Draft>,
        verdict: Option<(Verdict, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_shown(cx) {
            return self.say(Level::Info, STILL, cx);
        }
        if let Some(place) = crate::review::lost(&self.files, &self.threads, &drafts) {
            let text = format!("Nothing was sent: what your comment on {place} is about has changed. Write it again or delete it.");
            return self.say(Level::Warning, text, cx);
        }
        let ids: Vec<DraftId> = drafts.iter().map(|draft| draft.draft_id).collect();
        let written = verdict.as_ref().map(|(_, text)| text.clone()).unwrap_or_default();
        let threads = self.threads.iter();
        let threads: HashMap<Arc<str>, pull::Thread> = threads
            .filter_map(|thread| Some((thread.thread_id.clone(), thread.remark.thread.clone()?)))
            .collect();
        let whole = verdict.is_some();
        self.sending.extend(&ids);
        self.submitting |= whole;
        // If one fails, those before it are not sent again.
        let sent: Arc<Mutex<Vec<DraftId>>> = Arc::default();
        let done = sent.clone();
        // Whether the text of the review is out.
        let out = Arc::new(AtomicBool::new(false));
        let told = out.clone();
        let work = move |dir: &Path, pull: &Pull| {
            let find = |id: &Arc<str>| {
                let gone = "The discussion is not there any more.";
                threads.get(id).ok_or_else(|| anyhow::anyhow!(gone))
            };
            let mut comments = Vec::new();
            for draft in drafts {
                match (&draft.anchor, draft.anchor.place()) {
                    (At::Reply { thread_id }, _) => {
                        pull::reply(dir, pull, find(thread_id)?, &draft.body)?
                    }
                    (At::Edit { thread_id, note_id }, _) => {
                        pull::rewrite(dir, pull, find(thread_id)?, note_id, Some(&draft.body))?
                    }
                    // A review on GitHub cannot hold comments on whole files.
                    (_, Some(at)) if whole && (at.line.is_some() || pull.service != pull::Kind::GitHub) => {
                        comments.push((draft.draft_id, (at, draft.body.to_string())));
                        continue;
                    }
                    (_, at) => pull::comment(dir, pull, at.as_ref(), &draft.body)?,
                }
                done.lock().expect("not poisoned").push(draft.draft_id);
            }
            if let Some((verdict, text)) = verdict {
                let (ids, comments): (Vec<_>, Vec<_>) = comments.into_iter().unzip();
                let empty = comments.is_empty() && text.is_empty();
                if !(empty && verdict == Verdict::Comment) {
                    let mut review = pull::Review { verdict, text, comments };
                    // Two steps there, so the first is not done again if the second fails.
                    if pull.service == pull::Kind::GitLab && verdict == Verdict::Approve && !empty {
                        let first = pull::Review { verdict: Verdict::Comment, ..review };
                        pull::submit(dir, pull, &first)?;
                        done.lock().expect("not poisoned").extend(&ids);
                        told.store(true, Ordering::Relaxed);
                        review = pull::Review { verdict, text: String::new(), comments: vec![] };
                    }
                    pull::submit(dir, pull, &review)?;
                    told.store(true, Ordering::Relaxed);
                }
                done.lock().expect("not poisoned").extend(ids);
            }
            Ok(())
        };
        let id = self.id.clone();
        let work = self
            .model
            .update(cx, |model, cx| model.try_pull(&id, work, cx));
        cx.spawn_in(window, async move |this, cx| {
            let fine = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sending.retain(|id| !ids.contains(id));
                if whole {
                    this.submitting = false;
                    // What was written meanwhile stays.
                    let same = this.summary.read(cx).value().trim() == written;
                    if same && (fine || out.load(Ordering::Relaxed)) {
                        this.summary
                            .update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    if fine {
                        this.say(Level::Info, "The review was sent", cx);
                    }
                }
                let sent = std::mem::take(&mut *sent.lock().expect("not poisoned"));
                this.drop_drafts(&kept, &sent, window, cx);
            });
        })
        .detach();
        self.sync(window, cx);
    }

    fn submit(&mut self, verdict: Verdict, window: &mut Window, cx: &mut Context<Self>) {
        let drafts = self.drafts(cx);
        let drafts = drafts.into_iter().filter(|d| !self.sending.contains(&d.draft_id));
        let text = self.summary.read(cx).value().trim().to_owned();
        self.send(self.kept(cx), drafts.collect(), Some((verdict, text)), window, cx);
    }

    /// Puts one comment or all of them into the message to the agent.
    fn give(&mut self, only: Option<DraftId>, window: &mut Window, cx: &mut Context<Self>) {
        let drafts = self.drafts(cx).into_iter();
        let drafts: Vec<Draft> = drafts
            .filter(|draft| only.is_none_or(|id| id == draft.draft_id))
            .filter(|draft| draft.anchor.place().is_some())
            .collect();
        if drafts.is_empty() {
            return;
        }
        let said = drafts.iter().map(|draft| self.said(draft, cx));
        let text = said.collect::<Vec<_>>().join("\n\n");
        let given = self
            .session
            .update(cx, |view, cx| view.insert(text, window, cx));
        // Those for a pull request are still to be sent there.
        if given.is_ok() && self.since != Since::Pull {
            let ids: Vec<_> = drafts.iter().map(|draft| draft.draft_id).collect();
            let kept = self.kept(cx);
            self.drop_drafts(&kept, &ids, window, cx);
        }
    }

    /// A comment for an agent that sees only what the files are now.
    fn said(&self, draft: &Draft, cx: &App) -> String {
        let body = draft.body.trim();
        let place = match &draft.anchor {
            At::Line { path, start, end } => {
                let path = self.agent_path(path, cx);
                // From an old line to a new one: the new one is still there to be found.
                let start = if start.side == end.side { start.line } else { end.line };
                let lines = match start == end.line {
                    true => start.to_string(),
                    false => format!("{start}-{}", end.line),
                };
                match end.side {
                    LineSide::Old => format!("{path}:{lines} before the change"),
                    LineSide::New => format!("{path}:{lines}"),
                }
            }
            At::File { path } => self.agent_path(path, cx),
            At::Reply { .. } | At::Edit { .. } => return body.to_owned(),
        };
        match body.starts_with("```") {
            true => format!("`{place}`:\n{body}"),
            false => format!("`{place}`: {body}"),
        }
    }

    fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        self.pane.update(cx, |pane, cx| {
            let mode = match pane.asked_mode() {
                DiffMode::Split => DiffMode::Unified,
                _ => DiffMode::Split,
            };
            pane.ask_mode(mode, cx)
        });
        cx.notify();
    }

    fn toggle_spaces(&mut self, cx: &mut Context<Self>) {
        if self.since != Since::Pull {
            self.spaces = !self.spaces;
            self.refresh(cx);
        }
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
                            this.pane.read(cx).diff().clone()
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
        let state = self.pane.read(cx).diff().clone();
        // The view's own paths, as git quotes unusual names in the text.
        let files = state.read(cx).files().iter().map(|f| f.path().clone());
        let texts = diff::split_files(&self.text).into_iter();
        let found = files.zip(texts).flat_map(|(path, (_, text))| {
            let lines = diff::lines_with(&text, &what).into_iter();
            lines.map(move |(removed, line)| (path.clone(), removed, line))
        });
        let found: Vec<_> = found.collect();
        bar.update(cx, |bar, cx| bar.found(found.len(), first, cx));
        let here = found.get(bar.read(cx).at()).cloned();
        state.update(cx, |state, cx| {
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
        if message.is_empty() || self.committing || self.staging > 0 || self.busy(cx) {
            return;
        }
        if !self.is_shown(cx) {
            return self.say(Level::Info, STILL, cx);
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
        let shown = HashMap::clone(&self.staged);
        let written = message.clone();
        self.committing = true;
        window.remove_notification::<Uncommitted>(cx);
        let before = self.staging_one.clone();
        let work = cx.background_spawn(async move {
            let _one = before.lock();
            let staged: HashMap<_, _> = git::staged(&dir)?.into_iter().collect();
            anyhow::ensure!(
                staged == shown,
                "Nothing was committed: what is staged has changed. Look at it and commit again."
            );
            match !staged.is_empty() {
                true => git::commit_staged(&dir, &message),
                false => git::commit_all(&dir, &message),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.committing = false;
                let id = this.id.clone();
                this.model.read(cx).to(&id, Do::Count);
                match result {
                    Ok(hash) => {
                        if this.message.read(cx).value().trim() == written {
                            this.message
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        this.say(Level::Info, format!("Committed as {hash}"), cx);
                    }
                    Err(error) => {
                        let note = Notification::error(crate::model::sentence(&format!("{error:#}")));
                        window.push_notification(note.autohide(false).id::<Uncommitted>(), cx);
                    }
                }
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// A renamed file is two: the old one that is gone and the new one.
    fn both(&self, path: &str) -> Vec<String> {
        let file = self.files.iter().find(|file| *file.path == *path);
        let old = file.into_iter().flat_map(|file| &file.parsed);
        let old = old.filter_map(|file| file.original_path().map(|old| old.to_string()));
        let old = old.filter(|old| old != path);
        std::iter::once(path.to_owned()).chain(old).collect()
    }

    /// Changes what is staged, then reads it again.
    fn stage(
        &mut self,
        work: impl FnOnce(&Path) -> anyhow::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.committing || !self.is_shown(cx) {
            self.pane.update(cx, |pane, _| pane.stage_failed());
            let text = match self.committing {
                true => "Wait until the commit is done.",
                false => STILL,
            };
            return self.say(Level::Info, text, cx);
        }
        let (dir, before) = (self.shown.dir.clone(), self.staging_one.clone());
        self.staging += 1;
        let work = cx.background_spawn(async move {
            // Two of them at once would find the index locked.
            let _one = before.lock();
            work(&dir)
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.staging -= 1;
                if let Err(error) = result {
                    let text = format!("{error:#}");
                    this.model
                        .update(cx, |model, cx| model.message(Level::Error, text, cx));
                    this.pane.update(cx, |pane, _| pane.stage_failed());
                }
                let state = this.pane.read(cx).diff().clone();
                state.update(cx, |state, cx| state.set_selected_lines(None, cx));
                this.refresh(cx);
            });
        })
        .detach();
    }

    /// Whether lines and parts on screen can be put into the index, or taken out of it.
    fn can_stage(&self) -> Option<bool> {
        match self.since {
            // What is not shown would be left out of a part.
            Since::Unstaged if self.spaces => Some(true),
            Since::Staged if self.spaces => Some(false),
            _ => None,
        }
    }

    /// The selected lines as a part of their own, and how many of them have changed.
    fn selected(&self, cx: &App) -> Option<(Part, usize)> {
        self.can_stage()?;
        let state = self.pane.read(cx).diff().read(cx);
        let range = state.selected_lines()?;
        let at = state.files().iter().position(|f| f.path() == range.path())?;
        let (_, text) = diff::split_files(&self.text).into_iter().nth(at)?;
        let old = |side| side == DiffSide::Original;
        let from = (old(range.side()), range.start());
        let to = (old(range.end_side()), range.end());
        let alone = state.mode() == DiffMode::Split && from.0 == to.0;
        let mut lines = diff::between(&text, from, to, alone);
        if lines.is_empty() {
            // It was drawn from below.
            lines = diff::between(&text, to, from, alone);
        }
        let count = lines.len();
        let part = diff::pick(&text, |old, line| lines.contains(&(old, line)))?;
        Some((part, count))
    }

    /// Lets a small model name the commit. It is only filled in, never committed.
    fn write_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.writing = true;
        let before = self.message.read(cx).value();
        let dir = self.shown.dir.clone();
        let id = self.id.clone();
        let staged = !self.staged.is_empty();
        let (place, about) = (dir.clone(), dir.clone());
        let diff = cx.background_spawn(async move {
            let diff = match staged {
                // Zero, as only what is around the changes is of use here.
                true => git::look_staging(&dir, true, 0, true).map(|look| look.text),
                false => git::changes(&dir, None),
            };
            let diff = diff.map_err(|e| format!("{e:#}"))?;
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
                    // The person wrote one meanwhile, or looks at something else.
                    Ok(_) if this.message.read(cx).value() != before || this.shown.dir != about => {}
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
            .read(cx).to(&id, Do::AcceptSome(dir, what));
        cx.notify();
    }

    /// While the agent writes, nobody else should.
    fn busy(&self, cx: &App) -> bool {
        let session = self.model.read(cx).session(&self.id);
        session.is_some_and(|s| s.is_running())
    }

    /// Asks before the changes to some of the files on screen, or to all of them, go.
    fn reject(&mut self, only: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_shown(cx) {
            return self.say(Level::Info, STILL, cx);
        }
        let shown = self.shown.clone();
        let (id, dir) = (self.id.clone(), shown.dir.clone());
        let (mut paths, mut count, mut new) = (Vec::new(), 0, 0);
        for file in self.files.iter() {
            if only.is_none_or(|only| *only == *file.path) {
                paths.extend(self.both(&file.path));
                count += 1;
                new += usize::from(file.status() == DiffFileStatus::Added);
            }
        }
        let model = self.model.read(cx);
        let others = match self.since {
            Since::Commit | Since::Unstaged => Some(vec![]),
            _ => (model.session(&id)).map_or(Some(vec![]), |s| s.meta.others(&dir, shown.base.clone())),
        };
        let problem = if shown.base.is_none() && matches!(self.since, Since::Start | Since::Seen) {
            let text = "It is not known how this folder was when the session began, so the agent's changes cannot be told from yours. Choose “Uncommitted” to go back to the last commit.";
            Some(text.to_owned())
        } else {
            let busy = model.busy(&id, std::slice::from_ref(&dir));
            busy.or_else(|| others.is_none().then(|| UNKNOWN.to_owned()))
        };
        if let Some(text) = problem {
            let text = format!("Nothing was rejected. {text}");
            return (self.model).update(cx, |model, cx| model.message(Level::Warning, text, cx));
        }
        let others = others.unwrap_or_default();
        if paths.is_empty() {
            return;
        }
        let what = match only {
            Some(path) => path.to_owned(),
            None if count == 1 => "the file listed here".into(),
            None => format!("the {count} files listed here"),
        };
        let mut text = match (others.is_empty(), self.since) {
            (_, Since::Unstaged) => {
                format!("Puts {what} back to what is staged, whoever made the changes.")
            }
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
                model.read(cx).to(&id, Do::PutBack(what))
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

    /// The button for the lines that are selected.
    fn stage_lines(&self, cx: &mut Context<Self>) -> Option<Button> {
        let on = self.can_stage()?;
        let (part, count) = self.selected(cx)?;
        let what = if on { "Stage" } else { "Unstage" };
        let lines = if count == 1 { "line" } else { "lines" };
        Some(
            Button::new("stage-lines")
                .small()
                .outline()
                .label(format!("{what} {count} {lines}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let part = part.clone();
                    this.stage(move |dir| git::stage_part(dir, &part, on), cx)
                })),
        )
    }

    fn toolbar(&self, count: usize, totals: (usize, usize), cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let (since, view) = (self.since, cx.weak_entity());
        let split = self.pane.read(cx).asked_mode() == DiffMode::Split;
        let files = if count == 1 { "file" } else { "files" };
        let folders = self.folders(cx);
        let has_pull = self.pull(cx).is_some();
        let folder = (folders.len() > 1 && since != Since::Pull).then(|| {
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
            .when(count > 1 && self.roomy(), |this| {
                this.child(
                    quiet("file-list", cx)
                        .icon(IconName::ListTree)
                        .selected(self.list)
                        .tooltip("List of files")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.list = !this.list;
                            cx.notify();
                        })),
                )
            })
            .children(folder)
            .child(
                quiet("since", cx)
                    .label(since.label())
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        for value in Since::ALL {
                            if value == Since::Pull && !has_pull {
                                continue;
                            }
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
                quiet("diff-mode", cx)
                    .icon(if split {
                        IconName::Rows2
                    } else {
                        IconName::Columns2
                    })
                    .tooltip(match split {
                        true => hint("Show in one column", &ToggleDiffMode, cx),
                        false => hint("Show side by side, if there is room", &ToggleDiffMode, cx),
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_mode(cx))),
            )
            .child(self.view_menu(cx))
            .into_any_element()
    }

    /// How the diff is shown.
    fn view_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (view, wrap, spaces) = (cx.weak_entity(), self.wrap, self.spaces);
        let local = self.since != Since::Pull;
        quiet("diff-view", cx)
            .icon(IconName::Ellipsis)
            .tooltip("How it is shown")
            .dropdown_menu(move |menu, _, _| {
                let on = |act: fn(&mut Changes, &mut Context<Changes>)| {
                    let view = view.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, act);
                    }
                };
                menu.item(
                    PopupMenuItem::new("Wrap long lines")
                        .checked(wrap)
                        .on_click(on(|this, cx| {
                            this.wrap = !this.wrap;
                            let wrap = this.wrap;
                            this.pane.update(cx, |pane, cx| pane.set_wrap(wrap, cx));
                            cx.notify();
                        })),
                )
                .when(local, |menu| {
                    menu.item(
                        PopupMenuItem::new("Show changes of white space")
                            .checked(spaces)
                            .on_click(on(Self::toggle_spaces)),
                    )
                })
                .separator()
                .item(
                    PopupMenuItem::new("Fold or unfold all files")
                        .icon(IconName::ListCollapse)
                        .on_click(on(|this, cx| {
                            this.pane.update(cx, |pane, cx| pane.toggle_all(cx))
                        })),
                )
                .item(
                    PopupMenuItem::new("Read the changes again")
                        .icon(IconName::RefreshCw)
                        .on_click(on(Self::refresh)),
                )
            })
    }

    fn roomy(&self) -> bool {
        self.width.get() >= px(LIST_ROOM)
    }

    /// The comments that wait, and where they go.
    fn pending(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let pull = self.since == Since::Pull;
        let count = self.review.drafts.len();
        let places = self.review.drafts.iter().filter_map(|draft| draft.anchor.place());
        let for_agent = places.count();
        if count == 0 && !pull {
            return None;
        }
        let words = |n: usize| match n {
            1 => "1 comment".to_owned(),
            n => format!("{n} comments"),
        };
        let find = (count > 0).then(|| {
            link("pending", format!("{} not sent", words(count)), cx)
                .tooltip("Go to the next one")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pane.update(cx, |pane, cx| pane.move_thread(true, cx))
                }))
        });
        let give = (for_agent > 0).then(|| {
            let label = format!("Give {} to the agent", words(for_agent));
            let button = match pull {
                true => Button::new("give-all").small().outline(),
                false => solid("give-all", cx),
            };
            button
                .label(label)
                .tooltip("Puts them into the message to the agent")
                .on_click(cx.listener(|this, _, window, cx| this.give(None, window, cx)))
        });
        let row = h_flex().flex_wrap().gap_2().children(find).child(div().flex_1()).children(give);
        if !pull {
            return Some(bar(p.line).child(row).into_any_element());
        }
        if !self.pull(cx).is_some_and(Pull::open) {
            return (count > 0).then(|| bar(p.line).child(row).into_any_element());
        }
        let empty = count == 0 && self.summary.read(cx).value().trim().is_empty();
        let view = cx.weak_entity();
        let submit = solid("submit-review", cx)
            .label("Send review")
            .loading(self.submitting)
            .disabled(self.submitting)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                let all = [
                    ("Only comment", IconName::MessageSquare, Verdict::Comment),
                    ("Approve", IconName::Check, Verdict::Approve),
                    ("Request changes", IconName::CircleX, Verdict::RequestChanges),
                ];
                for (label, icon, verdict) in all {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .icon(icon)
                            .disabled(empty && verdict == Verdict::Comment)
                            .on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| this.submit(verdict, window, cx));
                            }),
                    );
                }
                menu
            });
        let bar = bar(p.line)
            .child(Textarea::new(&self.summary).aria_label("Comment on the whole pull request"))
            .child(row.child(submit));
        Some(bar.into_any_element())
    }
}

/// Marks the note that offers to bring a comment back.
struct Discarded;

/// Marks the note that a commit failed, which goes with the next try.
struct Uncommitted;

fn bar(line: Hsla) -> Div {
    v_flex().flex_none().p_2().gap_2().border_t_1().border_color(line)
}

impl Render for Changes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.files.len();
        let (added, removed) = self.files.iter().fold((0, 0), |(a, r), f| (a + f.added, r + f.removed));
        let running = self.busy(cx);
        let some = count > 0 || self.too_large;
        let can_commit = some
            && !running
            && !self.committing
            && self.staging == 0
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
        } else if self.text.is_empty() && self.review.drafts.is_empty() {
            let text = match self.since {
                Since::Start => "Files the agent changes are listed here.",
                Since::Seen => "You have seen everything.",
                Since::Commit => "Everything is committed.",
                Since::Unstaged => "Everything that changed is staged.",
                Since::Staged => {
                    "Nothing is staged, so a commit takes all changes. Stage files with + or single lines under “Not staged”."
                }
                Since::Pull => "This pull request changes nothing.",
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
            let list = (self.list && count > 1 && self.roomy()).then(|| {
                let active = self.pane.read(cx).active_file().cloned();
                let pane = self.pane.downgrade();
                let open = move |path: &str, window: &mut Window, cx: &mut App| {
                    let _ = pane.update(cx, |pane, cx| {
                        pane.jump(path, cx);
                        pane.focus(window, cx);
                    });
                };
                file_list(&self.review, active.as_ref(), &self.list_scroll, cx, open)
            });
            h_flex()
                .size_full()
                .items_start()
                .children(list)
                .child(div().flex_1().min_w_0().h_full().child(self.pane.clone()))
                .into_any_element()
        };
        let pending = self.pending(cx).filter(|_| {
            count > 0 || self.error.is_none() && !self.loading && self.since == Since::Pull
                || !self.review.drafts.is_empty()
        });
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
                let (width, view) = (self.width.clone(), cx.weak_entity());
                canvas(
                    move |bounds, window, _| {
                        let was = width.replace(bounds.size.width);
                        let room = |width: Pixels| width >= px(LIST_ROOM);
                        if room(was) != room(bounds.size.width) {
                            window.on_next_frame(move |_, cx| {
                                let _ = view.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full()
            }))
            .children(pending)
            .when(
                (self.too_large || self.error.is_none() && count > 0)
                    && self.since != Since::Pull,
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
                                    .children(self.stage_lines(cx))
                                    .child(
                                        Button::new("reject-all")
                                            .small()
                                            .label("Reject all")
                                            // What is not listed is not rejected.
                                            .disabled(
                                                running
                                                    || self.too_large
                                                    || self.since == Since::Staged,
                                            )
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.reject(None, window, cx)
                                            })),
                                    )
                                    .child(
                                        Button::new("accept-all")
                                            .small()
                                            .label("Mark as seen")
                                            // Uncommitted changes are only a part of what is new.
                                            .disabled(
                                                running
                                                    || !matches!(
                                                        self.since,
                                                        Since::Start | Since::Seen
                                                    ),
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if !this.is_shown(cx) {
                                                    return this.say(Level::Info, STILL, cx);
                                                }
                                                let (id, shown) =
                                                    (this.id.clone(), this.shown.clone());
                                                let what = Do::AcceptShown(shown.dir, shown.tree);
                                                this.model.read(cx).to(&id, what);
                                            })),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        solid("commit", cx)
                                            .label(match self.staged.len() {
                                                0 => "Commit all".into(),
                                                1 => "Commit 1 staged file".into(),
                                                n => SharedString::from(format!(
                                                    "Commit {n} staged files"
                                                )),
                                            })
                                            .tooltip(if running {
                                                "Wait until the agent is done"
                                            } else if self.staged.is_empty() {
                                                "Commits every change in this folder"
                                            } else {
                                                "Commits only what is staged"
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
pub fn without_lines(status: DiffFileStatus, binary: bool, headers: &[SharedString]) -> &'static str {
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

#[cfg(all(test, feature = "driver"))]
mod desk;
