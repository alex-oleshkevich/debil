//! The diff with everything that is said about it. The pane, its keys and the way comments
//! keep their lines come from rever, a review tool of the same author.

mod cards;
mod drafts;
mod files;
mod kit;
mod nav;
mod pane;
#[cfg(test)]
mod tests;

pub use drafts::lost;
pub use files::file_list;
pub use files::row_of;
pub use kit::hint;
pub use pane::{Act, PaneEvent, ReviewPane, ToggleDiffMode, bindings};

use debil_core::diff::Part;
use debil_core::pull::Remark;
use debil_core::review::{Anchor, Draft, DraftId, LineRef, LineSide};
use gpui_kit::SharedString;
use gpui_kit::component::diff::{DiffFile, DiffFileStatus, DiffLinePosition};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// Files with more changed lines than this start folded.
const HUGE: usize = 5_000;

#[derive(Clone)]
pub struct FileDiff {
    pub path: Arc<str>,
    pub patch: Arc<str>,
    pub added: usize,
    pub removed: usize,
    /// A program made it.
    pub generated: bool,
    /// Tells whether the diff is still the one that was looked at.
    pub print: u64,
    /// Two if one kind of file took the place of another.
    pub parsed: Vec<DiffFile>,
}

/// `parsed` is made of `patch`, so it says nothing more.
impl PartialEq for FileDiff {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.print == other.print
            && self.generated == other.generated
            && self.patch == other.patch
    }
}

impl std::fmt::Debug for FileDiff {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}\n{}", self.path, self.patch)
    }
}

impl FileDiff {
    pub fn status(&self) -> DiffFileStatus {
        match &*self.parsed {
            [one] => one.status(),
            _ => DiffFileStatus::Modified,
        }
    }

    pub fn starts_folded(&self) -> bool {
        self.generated || is_lockfile(&self.path) || self.added + self.removed > HUGE
    }
}

fn is_lockfile(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(".lock")
        || name.ends_with(".lockfile")
        || name.ends_with(".resolved")
        || matches!(
            name,
            "package-lock.json"
                | "npm-shrinkwrap.json"
                | "pnpm-lock.yaml"
                | "packages.lock.json"
                | "go.sum"
        )
}

/// One comment of a discussion.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub note_id: Arc<str>,
    pub author: SharedString,
    pub own: bool,
    pub body: Arc<str>,
    /// The same text every time, which is then not read again as Markdown.
    pub shown: SharedString,
}

/// A discussion of a pull request.
#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    pub thread_id: Arc<str>,
    /// `None` if it is about nothing in particular.
    pub anchor: Option<Anchor>,
    pub notes: Vec<Note>,
    pub resolved: bool,
    pub resolvable: bool,
    pub remark: Remark,
}

impl Thread {
    /// `None` for what cannot be answered.
    pub fn new(remark: &Remark) -> Option<Self> {
        let thread = remark.thread.as_ref()?;
        let note = |note: &debil_core::pull::Note| Note {
            note_id: note.id.as_str().into(),
            author: crate::ui::visible(&note.author).into(),
            own: note.own,
            body: note.text.as_str().into(),
            shown: crate::ui::visible_lines(&note.text).into(),
        };
        let notes: Vec<Note> = remark.notes.iter().map(note).collect();
        if notes.is_empty() {
            return None;
        }
        let anchor = remark.place.as_ref().map(|(path, line)| {
            let path: Arc<str> = path.as_str().into();
            match line {
                Some(line) => {
                    let at = LineRef {
                        side: if remark.old { LineSide::Old } else { LineSide::New },
                        line: *line as u32,
                    };
                    Anchor::Line { path, start: at, end: at }
                }
                None => Anchor::File { path },
            }
        });
        Some(Self {
            thread_id: thread.id.as_str().into(),
            anchor,
            notes,
            resolved: remark.resolved,
            resolvable: thread.resolvable,
            remark: remark.clone(),
        })
    }

    pub fn is_open(&self) -> bool {
        !self.resolved
    }

    fn key(&self) -> SharedString {
        SharedString::from(format!("thread-{}", self.thread_id))
    }
}

/// What a comment is before it has a number.
#[derive(Clone, Debug, PartialEq)]
pub struct DraftInput {
    /// Whose comments it belongs to, as in [`Review::kept`].
    pub kept: Arc<str>,
    pub draft_id: Option<DraftId>,
    pub anchor: Anchor,
    pub quote: Arc<str>,
    pub body: Arc<str>,
}

pub type Parts = HashMap<SharedString, (DiffLinePosition, Part)>;

/// What can be done with files and parts on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Can {
    /// Files can be put into the index or taken out of it.
    pub stage_files: bool,
    /// The same for parts and lines: `true` puts them in.
    pub stage: Option<bool>,
    pub reject: bool,
    /// Something can be marked as seen.
    pub accept: bool,
    /// The agent is at work.
    pub busy: bool,
    /// Everything on screen is staged.
    pub all_staged: bool,
}

/// All that the pane shows.
#[derive(Clone)]
pub struct Review {
    /// Another one is something else entirely, and begins at the top.
    pub about: String,
    /// Under this name the comments are kept.
    pub kept: Arc<str>,
    /// Grows each time the files were read, also if nothing changed.
    pub load: u64,
    pub files: Arc<[Arc<FileDiff>]>,
    pub viewed: Arc<BTreeSet<Arc<str>>>,
    pub parts: Rc<Parts>,
    /// Files with something staged, and whether that is all.
    pub staged: Rc<HashMap<String, bool>>,
    pub can: Can,
    pub drafts: Arc<[Draft]>,
    /// These are being sent.
    pub sending: HashSet<DraftId>,
    /// Everybody who can see the pull request reads what is said here.
    pub pull: bool,
    pub threads: Arc<[Arc<Thread>]>,
    /// Discussions that are being changed.
    pub busy_threads: bool,
}

impl Review {
    /// Nothing on screen would change.
    pub fn same(&self, other: &Self) -> bool {
        self.about == other.about
            && self.load == other.load
            && Arc::ptr_eq(&self.files, &other.files)
            && self.viewed == other.viewed
            && Rc::ptr_eq(&self.parts, &other.parts)
            && Rc::ptr_eq(&self.staged, &other.staged)
            && self.can == other.can
            && self.drafts == other.drafts
            && self.sending == other.sending
            && Arc::ptr_eq(&self.threads, &other.threads)
            && self.busy_threads == other.busy_threads
    }
}

impl Default for Review {
    fn default() -> Self {
        Self {
            about: String::new(),
            kept: "".into(),
            load: 0,
            files: Arc::from([]),
            viewed: Arc::default(),
            parts: Rc::default(),
            staged: Rc::default(),
            can: Can::default(),
            drafts: Arc::from([]),
            sending: HashSet::new(),
            pull: false,
            threads: Arc::from([]),
            busy_threads: false,
        }
    }
}
