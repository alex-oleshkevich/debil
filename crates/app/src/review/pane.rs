//! The diff on screen: a cursor that walks over lines and changes, comments that stand below
//! their lines, and files that fold once they are looked at.

use super::cards::{ComposerButtons, ThreadComposer, ThreadLook, composer_block, draft_block, lost_line, thread_block};
use super::drafts::{
    HUNK_CONTEXT, Place, PlacedDraft, PlacedThread, can_comment, edited_note, in_thread, location,
    pick, pick_new, place_drafts, place_threads, suggestion,
};
use super::kit::{Palette, code_size, hint, key_text, menu_row};
use super::nav::{NavLine, is_stop, nav_lines};
use super::{Can, DraftInput, FileDiff, Review};
use crate::changes::without_lines;
use crate::ui::{counts, quiet, visible};
use debil_core::diff::Part;
use debil_core::review::{Anchor, Draft, DraftId};
use gpui_kit::assets::IconName;
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffChangeIndicator, DiffDecoration, DiffEvent, DiffFile, DiffFileStatus,
    DiffGutterMarker, DiffHunkSeparator, DiffInlineUnit, DiffLinePosition, DiffLineRange, DiffMode,
    DiffSide, DiffState,
};
use gpui_kit::component::input::{Copy, InputEvent, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{InputEvent as _, *};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

const SPLIT_MIN_WIDTH: f32 = 760.;
// gpui's own limit for a press that became a drag
const DRAG_THRESHOLD: f64 = 2.;
const SCROLLBAR_WIDTH: f32 = 16.;
const OUTSIDE_WINDOW: f32 = -1.;
const CURSOR_BAR_WIDTH: f32 = 2.;
const HEADER_BAR_GAP: f32 = 3.;
// the kit lands a revealed line 1 px under the pinned header's lower border
const EDGE_SLACK: f32 = 1.5;
const HEADER_ROWS: usize = 2;
const MARGIN_ROWS: usize = 2;
const COMMENT_LINE_LIMIT: f32 = 2. / 3.;
// the kit's row height, which it keeps private
const ROW_HEIGHT_RATIO: f32 = 1.6;
const COMPOSER_MIN_ROWS: usize = 3;
const COMPOSER_MAX_ROWS: usize = 12;
const FIELD_MIN_ROWS: usize = 1;

const NOT_NEW: &str = "Suggestions go on new or unchanged lines";
const KEPT: &str = "The comment is kept as pending";

actions!(
    review,
    [
        NextLine,
        PreviousLine,
        NextChange,
        PreviousChange,
        NextFile,
        PreviousFile,
        OpenInEditor,
        Comment,
        SuggestChange,
        AddComment,
        CancelComment,
        CommentNow,
        NextThread,
        PreviousThread,
        StagePart,
        StagePartAndPrevious,
        StageFile,
        ViewedAndNext,
        ToggleDiffMode,
        ToggleWhitespace
    ]
);

/// Single letters work only outside of text fields.
pub fn bindings() -> Vec<KeyBinding> {
    const DIFF: Option<&str> = Some("Diff && !Input");
    const WRITING: Option<&str> = Some("Composer");
    vec![
        KeyBinding::new("j", NextLine, DIFF),
        KeyBinding::new("k", PreviousLine, DIFF),
        KeyBinding::new("n", NextChange, DIFF),
        KeyBinding::new("p", PreviousChange, DIFF),
        KeyBinding::new("]", NextFile, DIFF),
        KeyBinding::new("[", PreviousFile, DIFF),
        KeyBinding::new("v", ViewedAndNext, DIFF),
        KeyBinding::new("u", ToggleDiffMode, DIFF),
        KeyBinding::new("c", Comment, DIFF),
        KeyBinding::new("s", SuggestChange, DIFF),
        KeyBinding::new("shift-n", NextThread, DIFF),
        KeyBinding::new("shift-p", PreviousThread, DIFF),
        KeyBinding::new("alt-y", StagePart, DIFF),
        KeyBinding::new("alt-shift-y", StagePartAndPrevious, DIFF),
        KeyBinding::new("shift-a", StageFile, DIFF),
        KeyBinding::new(crate::cmd!("o"), OpenInEditor, DIFF),
        KeyBinding::new(crate::cmd!("enter"), AddComment, WRITING),
        KeyBinding::new(crate::cmd!("shift-enter"), CommentNow, WRITING),
        KeyBinding::new("escape", CancelComment, Some("Composer || Reply")),
    ]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cursor {
    Line(DiffLinePosition),
    File(SharedString),
}

impl Cursor {
    fn path(&self) -> &SharedString {
        match self {
            Self::Line(position) => position.path(),
            Self::File(path) => path,
        }
    }
}

pub struct ReviewPane {
    diff: Entity<DiffState>,
    review: Review,
    files: Arc<[Arc<FileDiff>]>,
    paths: HashMap<SharedString, usize>,
    viewed: Arc<BTreeSet<Arc<str>>>,
    asked: DiffMode,
    wrap: bool,
    width: Rc<Cell<Pixels>>,
    hovered: Option<DiffLinePosition>,
    // the line the pointer last entered; the kit keeps the lines of a text selection to itself,
    // so a press and its release take them from here
    pointed: Option<DiffLinePosition>,
    pressing: Option<Press>,
    marked: Option<(DiffLinePosition, DiffLinePosition)>,
    ready: bool,
    active: Option<SharedString>,
    top: Option<Top>,
    drawn: Rc<Drawn>,
    check: Option<Check>,
    // set by every move made here, and held until the user scrolls, clicks or types: a list
    // that clamps after a move draws one more header a frame later
    jumped: bool,
    pending: Option<Pending>,
    cursor: Option<Cursor>,
    nav: HashMap<SharedString, Arc<[NavLine]>>,
    hunks: HashMap<SharedString, Arc<[NavLine]>>,
    visible_rows: Rc<Cell<usize>>,
    drafts: Arc<[PlacedDraft]>,
    threads: Arc<[PlacedThread]>,
    // resolved threads the user opened
    opened: HashSet<Arc<str>>,
    composer: Option<Composer>,
    writing: bool,
    away: FocusHandle,
    can_comment: bool,
    _diff_subscriptions: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
}

enum Pending {
    File(SharedString),
    // `ix` counts the file's changes: line numbers move when a part is staged
    Change {
        after: u64,
        path: SharedString,
        ix: usize,
        earlier: Vec<SharedString>,
    },
}

struct Press {
    at: Point<Pixels>,
    from: DiffLinePosition,
    to: DiffLinePosition,
}

struct Composer {
    draft_id: Option<DraftId>,
    // a new reply, decided when it opens: `draft_id` can go away later
    field: bool,
    anchor: Anchor,
    quote: Arc<str>,
    place: Place,
    before: SharedString,
    text: Entity<TextareaState>,
    scroll_in: Rc<Cell<bool>>,
    _subscriptions: Vec<Subscription>,
}

impl Composer {
    fn lost_its_line(&self) -> bool {
        matches!(self.anchor, Anchor::Line { .. }) && !matches!(self.place, Place::Line(_))
    }
}

struct Editing {
    anchor: Anchor,
    quote: Arc<str>,
    nowhere: bool,
    draft_id: Option<DraftId>,
    field: bool,
    text: Entity<TextareaState>,
    scroll_in: Rc<Cell<bool>>,
}

// what the blocks of threads, drafts and the composer are built from, for visible rows only
struct Blocks {
    pull: bool,
    busy: bool,
    sending: HashSet<DraftId>,
    opened: HashSet<Arc<str>>,
    drafts: Arc<[PlacedDraft]>,
    editing: Option<Editing>,
}

impl Blocks {
    fn buttons(&self) -> ComposerButtons {
        let Some(editing) = &self.editing else {
            return ComposerButtons::Local;
        };
        if editing.field {
            return ComposerButtons::Field;
        }
        if matches!(editing.anchor, Anchor::Edit { .. }) {
            return ComposerButtons::Edit;
        }
        if !self.pull {
            return ComposerButtons::Local;
        }
        let blocked = editing.nowhere.then_some("This line is not in the pull request any more");
        ComposerButtons::Pull { blocked }
    }

    fn look(&self, item: &PlacedThread) -> ThreadLook {
        let drafts = self
            .drafts
            .iter()
            .filter(|placed| in_thread(&item.thread, &placed.draft.anchor))
            .map(|placed| (placed.clone(), self.sending.contains(&placed.draft.draft_id)))
            .collect();
        let composer = self
            .editing
            .as_ref()
            .filter(|editing| in_thread(&item.thread, &editing.anchor))
            .map(|editing| ThreadComposer {
                note_id: edited_note(&editing.anchor).cloned(),
                quote: editing.quote.clone(),
                draft_id: editing.draft_id,
                text: editing.text.clone(),
                scroll_in: editing.scroll_in.clone(),
                buttons: self.buttons(),
            });
        let location = item.thread.anchor.as_ref();
        ThreadLook {
            open: self.opened.contains(&item.thread.thread_id),
            location: location.and_then(|anchor| lost_line(anchor, &item.place)),
            drafts,
            composer,
            busy: self.busy,
        }
    }
}

#[derive(Clone, PartialEq)]
struct Top {
    path: SharedString,
    pinned: bool,
}

#[derive(Default)]
struct Drawn {
    top: Cell<Option<Top>>,
    header_bottom: Cell<Pixels>,
    // `header_bottom` as the last frame left it, for a press to read
    top_header_bottom: Cell<Pixels>,
    right: Cell<Pixels>,
    bar: Cell<Option<Bounds<Pixels>>>,
    bar_in_view: Cell<bool>,
    diff: Cell<Option<EntityId>>,
}

// a scroll is an estimate, so the next frame checks that the cursor is in view
#[derive(Clone, Copy, PartialEq)]
enum Check {
    Estimate,
    Centered,
    // a comment stands below its line, so the line has to leave room for it
    Comment,
}

/// What a person does with a part or a file.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Stage(Part, bool),
    Reject(Part),
    Seen(Part),
    StageFile(SharedString, bool),
    RejectFile(SharedString),
    SeenFile(SharedString),
    /// Shows them where they can be staged.
    ShowParts,
}

pub enum PaneEvent {
    Active,
    Say(&'static str),
    Discarded(&'static str, DraftInput),
    Save(DraftInput),
    Delete(DraftId),
    /// Send it now.
    Post(DraftInput),
    /// Let the agent see to it.
    Ask(DraftId),
    AskThread(Arc<str>),
    Resolve(Arc<str>, bool),
    DeleteNote(Arc<str>, Arc<str>),
    Viewed(Arc<str>, bool),
    Open(Arc<str>, Option<u32>),
    Act(Act),
    Mode,
    Whitespace,
}

impl EventEmitter<PaneEvent> for ReviewPane {}

pub fn shown_mode(asked: DiffMode, width: Pixels) -> DiffMode {
    if asked == DiffMode::Split && width < px(SPLIT_MIN_WIDTH) {
        DiffMode::Unified
    } else {
        asked
    }
}

impl ReviewPane {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let diff = cx.new(|cx| DiffState::new([], cx));
        // before dispatch: the key's own action may set `jumped` again
        let keys = cx.weak_entity();
        let subscriptions = vec![
            cx.intercept_keystrokes(move |_, _, cx| {
                keys.update(cx, |pane, _| pane.jumped = false).ok();
            }),
            // the comment that is being written was scrolled out of the list, which then no
            // longer draws it
            cx.on_focus_lost(window, |pane, window, cx| {
                if pane.focus_away(window, cx) {
                    // gpui doesn't redraw after a focus change made here
                    window.defer(cx, |window, _| window.refresh());
                }
            }),
        ];
        let mut pane = Self {
            diff,
            review: Review::default(),
            files: Arc::from([]),
            paths: HashMap::new(),
            viewed: Arc::default(),
            asked: DiffMode::Unified,
            wrap: true,
            width: Rc::new(Cell::new(px(0.))),
            hovered: None,
            pointed: None,
            pressing: None,
            marked: None,
            ready: false,
            active: None,
            top: None,
            drawn: Rc::default(),
            check: None,
            jumped: false,
            pending: None,
            cursor: None,
            nav: HashMap::new(),
            hunks: HashMap::new(),
            visible_rows: Rc::default(),
            drafts: Arc::from([]),
            threads: Arc::from([]),
            opened: HashSet::new(),
            composer: None,
            writing: false,
            away: cx.focus_handle(),
            can_comment: false,
            _diff_subscriptions: Vec::new(),
            _subscriptions: subscriptions,
        };
        pane.watch_diff(window, cx);
        pane
    }

    pub fn show(&mut self, review: Review, window: &mut Window, cx: &mut Context<Self>) {
        let new_about = !self.ready || self.review.about != review.about;
        let new_files = new_about || !Arc::ptr_eq(&self.files, &review.files);
        // its place belongs to what is going away
        if new_about && let Some(input) = self.take_comment(cx) {
            cx.emit(PaneEvent::Save(input));
        }
        let new_drafts = new_files || self.review.drafts != review.drafts;
        let new_threads = new_files || self.review.threads != review.threads;
        let old_viewed = std::mem::replace(&mut self.viewed, review.viewed.clone());
        self.review = review;

        if new_files {
            let fresh = new_about || self.files.is_empty();
            self.files = self.review.files.clone();
            let paths = self.files.iter().enumerate();
            self.paths = paths.map(|(ix, file)| (SharedString::from(&file.path), ix)).collect();
            self.nav.clear();
            self.hunks.clear();
            if new_about {
                self.cursor = None;
                self.pending = None;
            } else {
                self.keep_composer(cx);
            }
            if fresh {
                self.install(window, cx);
            } else {
                self.replace(window, cx);
            }
            self.ready = true;
            self.refresh_can_comment(cx);
        }
        if (!new_files || !new_about) && old_viewed != self.viewed {
            self.collapse_viewed(&old_viewed, cx);
        }
        if new_drafts {
            let drafts = place_drafts(&self.files, &self.review.drafts);
            self.close_settled(&drafts, cx);
            self.drafts = drafts;
        }
        if new_threads {
            self.show_threads(cx);
        }
        self.settle(cx);
        cx.notify();
    }

    pub fn stage_part(&mut self, back: bool, cx: &mut Context<Self>) {
        let Some(on) = self.review.can.stage else {
            let text = "Parts are staged from “Not staged” and taken back from “Staged”";
            return cx.emit(PaneEvent::Say(text));
        };
        let line = self.cursor_line(cx);
        let part = line.and_then(|line| self.part_of(&line, cx));
        match part {
            Some((_, part)) if on && part.take.is_none() => {
                cx.emit(PaneEvent::Say("A renamed file can only be staged as a whole"))
            }
            Some((at, part)) => self.stage(&at, part, on, back, cx),
            None => cx.emit(PaneEvent::Say("No change on this line")),
        }
    }

    fn stage(&mut self, at: &DiffLinePosition, part: Part, on: bool, back: bool, cx: &mut Context<Self>) {
        self.pending = self.change_of(at, back, cx);
        cx.emit(PaneEvent::Act(Act::Stage(part, on)));
    }

    /// Stages the file under the cursor, or takes it out again.
    pub fn stage_file(&mut self, cx: &mut Context<Self>) {
        let path = self.cursor.as_ref().map(Cursor::path).or(self.active.as_ref());
        let Some(path) = path.filter(|_| self.review.can.stage_files).cloned() else {
            return;
        };
        let on = !self.is_staged(&path);
        cx.emit(PaneEvent::Act(Act::StageFile(path, on)));
    }

    fn is_staged(&self, path: &str) -> bool {
        self.review.can.all_staged || self.review.staged.get(path) == Some(&true)
    }

    // the run of changed lines that holds `position`, with its first line
    fn part_of(&mut self, position: &DiffLinePosition, cx: &App) -> Option<(DiffLinePosition, Part)> {
        let lines = self.lines(position.path(), cx);
        let at = line_of(&lines, position).filter(|&at| lines[at].changed)?;
        let first = (0..=at).rev().find(|&ix| is_stop(&lines, ix))?;
        let first = &lines[first].position;
        let found = self.review.parts.values().find(|(at, _)| at == first);
        found.cloned()
    }

    fn change_of(&mut self, at: &DiffLinePosition, back: bool, cx: &App) -> Option<Pending> {
        let path = at.path().clone();
        let lines = self.lines(&path, cx);
        let start = line_of(&lines, at)?;
        let mut ix = changes(&lines).take_while(|&ix| ix < start).count();
        let mut earlier = Vec::new();
        // listed before the write: the part's file can leave the view, and its order with it
        if back && ix > 0 {
            ix -= 1;
        } else if back {
            earlier = self.change_files(cx);
            earlier.retain(|file| self.order(file) < self.order(&path));
        }
        Some(Pending::Change {
            after: self.review.load,
            path,
            ix,
            earlier,
        })
    }

    /// Nothing was staged, so there is nowhere to go on to.
    pub fn stage_failed(&mut self) {
        self.pending.take_if(|pending| matches!(pending, Pending::Change { .. }));
    }

    // the staged hunk has left the view, so its number now names the next one
    fn go_to_change(
        &mut self,
        path: &SharedString,
        ix: usize,
        mut earlier: Vec<SharedString>,
        cx: &mut Context<Self>,
    ) {
        earlier.retain(|file| self.paths.contains_key(file));
        if let Some(position) = self.find(&earlier, None, false, is_stop, cx) {
            self.move_to(position, true, cx);
            return;
        }
        let Some(&file_ix) = self.paths.get(path) else {
            return;
        };
        let lines = self.lines(path, cx);
        let target = changes(&lines)
            .nth(ix)
            .map(|at| lines[at].position.clone())
            .or_else(|| {
                let mut later = self.change_files(cx);
                later.retain(|path| self.order(path) > file_ix);
                self.find(&later, None, true, is_stop, cx)
            })
            .or_else(|| {
                changes(&lines)
                    .next_back()
                    .map(|at| lines[at].position.clone())
            });
        if let Some(position) = target {
            self.move_to(position, true, cx);
        }
    }

    fn cursor_line(&self, cx: &App) -> Option<DiffLinePosition> {
        match &self.cursor {
            Some(Cursor::Line(position))
                if !self.diff.read(cx).is_file_collapsed(position.path()) =>
            {
                Some(position.clone())
            }
            _ => None,
        }
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        let load = self.review.load;
        let due = self.pending.take_if(|pending| match pending {
            Pending::File(_) => true,
            Pending::Change { after, .. } => *after != load,
        });
        match due {
            Some(Pending::File(path)) => self.jump(&path, cx),
            Some(Pending::Change {
                path, ix, earlier, ..
            }) => self.go_to_change(&path, ix, earlier, cx),
            None => {}
        }
    }

    pub fn ask_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        self.asked = mode;
        self.apply_mode(cx);
    }

    pub fn asked_mode(&self) -> DiffMode {
        self.asked
    }

    pub fn set_wrap(&mut self, wrap: bool, cx: &mut Context<Self>) {
        self.wrap = wrap;
        cx.notify();
    }

    pub fn mode(&self) -> DiffMode {
        shown_mode(self.asked, self.width())
    }

    pub fn width(&self) -> Pixels {
        self.width.get()
    }

    pub fn diff(&self) -> &Entity<DiffState> {
        &self.diff
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub fn active_file(&self) -> Option<&SharedString> {
        self.active.as_ref()
    }

    pub fn jump(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.ready {
            self.pending = Some(Pending::File(SharedString::from(path.to_string())));
            return;
        }
        self.pending = None;
        if !self.paths.contains_key(path) {
            cx.emit(PaneEvent::Say("This file has no changes here"));
            return;
        }

        self.clear_selection(cx);
        if self.diff.read(cx).is_file_collapsed(path) {
            self.diff
                .update(cx, |diff, cx| diff.set_file_collapsed(path, false, cx));
        }
        self.diff
            .update(cx, |diff, cx| diff.scroll_to_file(path, cx));
        self.check = None;

        let path = SharedString::from(path.to_string());
        // a collapse before the next frame must not scroll back to the old top
        self.top = Some(Top {
            path: path.clone(),
            pinned: false,
        });
        self.active = Some(path.clone());
        self.jumped = true;
        self.cursor = Some(self.file_cursor(&path, cx));
        cx.emit(PaneEvent::Active);
        cx.notify();
    }

    // the cursor's file is the active one until a scroll brings another header to the top
    fn set_cursor(&mut self, position: DiffLinePosition, cx: &mut Context<Self>) {
        self.pending = None;
        let path = position.path().clone();
        self.cursor = Some(Cursor::Line(position));
        self.activate(path, cx);
        cx.notify();
    }

    fn activate(&mut self, path: SharedString, cx: &mut Context<Self>) {
        // keeps the header the next frame records from undoing this
        self.jumped = true;
        if self.active.as_ref() != Some(&path) {
            self.active = Some(path);
            cx.emit(PaneEvent::Active);
        }
    }

    pub fn mark_viewed_and_next(&mut self, cx: &mut Context<Self>) {
        let first = self.files.first().map(|file| SharedString::from(&file.path));
        let Some(target) = self.active.clone().or(first) else {
            return;
        };
        let Some(&at) = self.paths.get(&target) else {
            return;
        };
        cx.emit(PaneEvent::Viewed(self.files[at].path.clone(), true));
        self.set_collapsed(vec![target], true, cx);
        let len = self.files.len();
        let next = (1..len)
            .map(|step| &self.files[(at + step) % len].path)
            .find(|path| !self.viewed.contains(*path))
            .cloned();
        if let Some(next) = next {
            self.jump(&next, cx);
        }
    }

    pub fn move_line(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(cursor) = self.cursor.clone() else {
            self.move_change(true, cx);
            return;
        };

        let files = self.walkable(cx);
        let from = self.place(&cursor, cx);
        let shown = |lines: &[NavLine], ix: usize| lines[ix].shown;
        if let Some(position) = self.find(&files, Some(from), forward, shown, cx) {
            self.move_to(position, false, cx);
        }
    }

    pub fn move_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        let files = self.change_files(cx);
        let from = self.cursor.clone().map(|cursor| self.place(&cursor, cx));
        let target = self
            .find(&files, from, forward, is_stop, cx)
            .or_else(|| self.find(&files, None, forward, is_stop, cx));
        if let Some(position) = target {
            self.move_to(position, true, cx);
        }
    }

    pub fn move_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        let from = self.cursor.as_ref().map(Cursor::path);
        let from = from.or(self.active.as_ref()).cloned();
        let from = from.as_ref();
        let mut files = self
            .diff
            .read(cx)
            .files()
            .iter()
            .map(|file| file.path().clone())
            .collect::<Vec<_>>();
        files.dedup();
        if files.is_empty() {
            return;
        }
        let at = from
            .and_then(|from| files.iter().position(|path| path == from))
            .unwrap_or_default();
        let len = files.len();
        let target = files[(at + if forward { 1 } else { len - 1 }) % len].clone();

        self.jump(&target, cx);
        if let Some(Cursor::Line(position)) = self.cursor.clone()
            && let Some(target) = self.locate(&position, cx)
        {
            self.reveal(target, false, cx);
            self.check = Some(Check::Estimate);
        }
    }

    pub fn open_in_editor(&mut self, cx: &mut Context<Self>) {
        match self.cursor.clone() {
            Some(Cursor::Line(position))
                if !self.diff.read(cx).is_file_collapsed(position.path()) =>
            {
                let selected = self.selected_range(cx);
                let first = selected.and_then(|range| self.selection_start(&range, &position, cx));
                self.open_line(&first.unwrap_or(position), cx)
            }
            Some(cursor) => self.open_at(cursor.path(), None, cx),
            None => {
                if let Some(position) = self.diff.read(cx).top_visible_line(DiffSide::Modified) {
                    self.open_line(&position, cx);
                }
            }
        }
    }

    fn open_line(&mut self, position: &DiffLinePosition, cx: &mut Context<Self>) {
        let line = match self.locate(position, cx) {
            Some((_, line)) => self.lines(position.path(), cx)[line].new_line,
            None => position.line() as u32,
        };
        self.open_at(position.path(), Some(line), cx);
    }

    fn open_at(&self, path: &str, line: Option<u32>, cx: &mut Context<Self>) {
        if let Some(&ix) = self.paths.get(path) {
            cx.emit(PaneEvent::Open(self.files[ix].path.clone(), line));
        }
    }

    // the draft of a comment that was sent goes away
    fn close_settled(&mut self, drafts: &[PlacedDraft], cx: &App) {
        let Some(composer) = &self.composer else {
            return;
        };
        let Some(draft_id) = composer.draft_id else {
            return;
        };
        let kept = drafts.iter().any(|placed| {
            placed.draft.draft_id == draft_id
                || (placed.draft.anchor == composer.anchor
                    && *placed.draft.body == *composer.before)
        });
        if self.placed(draft_id).is_none() || kept {
            return;
        }

        // text typed since then is a comment of its own, and stays
        if composer.text.read(cx).value().trim() == &*composer.before {
            self.composer = None;
        } else if let Some(composer) = &mut self.composer {
            composer.draft_id = None;
        }
    }

    fn show_threads(&mut self, cx: &mut Context<Self>) {
        let threads = place_threads(&self.files, &self.review.threads);
        let has = |threads: &[PlacedThread], anchor: &Anchor| {
            threads.iter().any(|item| in_diff(&item.place) && in_thread(&item.thread, anchor))
        };
        let dropped = self.composer.as_ref().is_some_and(|composer| {
            has(&self.threads, &composer.anchor) && !has(&threads, &composer.anchor)
        });
        self.threads = threads;
        if dropped && let Some(input) = self.take_comment(cx) {
            cx.emit(PaneEvent::Save(input));
            cx.emit(PaneEvent::Say(KEPT));
        }
    }

    pub(super) fn toggle_thread(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        if !self.opened.remove(thread_id) {
            self.opened.insert(Arc::from(thread_id));
        }
        cx.notify();
    }

    fn blocks(&self) -> Blocks {
        Blocks {
            pull: self.review.pull,
            busy: self.review.busy_threads,
            sending: self.review.sending.clone(),
            opened: self.opened.clone(),
            drafts: self.drafts.clone(),
            editing: self.composer.as_ref().map(|composer| Editing {
                anchor: composer.anchor.clone(),
                quote: composer.quote.clone(),
                nowhere: composer.lost_its_line(),
                draft_id: composer.draft_id,
                field: composer.field,
                text: composer.text.clone(),
                scroll_in: composer.scroll_in.clone(),
            }),
        }
    }

    fn take_comment(&mut self, cx: &mut Context<Self>) -> Option<DraftInput> {
        let (input, changed) = self.close_composer(cx)?;
        changed.then_some(input)
    }

    fn close_composer(&mut self, cx: &mut Context<Self>) -> Option<(DraftInput, bool)> {
        let composer = self.composer.take()?;
        cx.notify();

        let text = composer.text.read(cx).value();
        let body = text.trim();
        if body.is_empty() {
            return None;
        }
        let changed = body != &*composer.before;
        let input = DraftInput {
            kept: self.review.kept.clone(),
            draft_id: composer.draft_id,
            anchor: composer.anchor,
            quote: composer.quote,
            body: Arc::from(body),
        };
        Some((input, changed))
    }

    pub(super) fn comment_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let ComposerButtons::Pull {
            blocked: Some(reason),
        } = self.blocks().buttons()
        {
            return cx.emit(PaneEvent::Say(reason));
        }
        if let Some((input, changed)) = self.close_composer(cx) {
            let unchanged_edit =
                !changed && input.draft_id.is_none() && edited_note(&input.anchor).is_some();
            if !unchanged_edit {
                cx.emit(PaneEvent::Post(input));
            }
        }
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(super) fn reply(&mut self, thread_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let thread_id: Arc<str> = Arc::from(thread_id);
        let draft = new_draft(Anchor::Reply {
            thread_id: thread_id.clone(),
        });
        self.open(None, draft, Place::Thread(thread_id), window, cx);
    }

    pub(super) fn edit_note(
        &mut self,
        thread_id: &str,
        note_id: Arc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(quote) = self
            .threads
            .iter()
            .find(|item| *item.thread.thread_id == *thread_id)
            .and_then(|item| {
                item.thread
                    .notes
                    .iter()
                    .find(|note| note.note_id == note_id)
            })
            .map(|note| note.body.clone())
        else {
            return;
        };
        let thread_id: Arc<str> = Arc::from(thread_id);
        let draft = Draft {
            body: Arc::from(quote.replace('\r', "").trim()),
            quote,
            ..new_draft(Anchor::Edit {
                thread_id: thread_id.clone(),
                note_id,
            })
        };
        self.open(None, draft, Place::Thread(thread_id), window, cx);
    }

    pub(super) fn delete_note(
        &mut self,
        thread_id: &str,
        note_id: Arc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(PaneEvent::DeleteNote(Arc::from(thread_id), note_id));
        // its button goes away, and the focus with it
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(super) fn resolve(&mut self, thread_id: &str, on: bool, cx: &mut Context<Self>) {
        // a thread that gets resolved is one row again
        if on {
            self.opened.remove(thread_id);
        }
        cx.emit(PaneEvent::Resolve(Arc::from(thread_id), on));
        cx.notify();
    }

    pub(super) fn ask_thread(&mut self, thread_id: &Arc<str>, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::AskThread(thread_id.clone()));
    }

    pub(super) fn ask(&mut self, draft_id: DraftId, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Ask(draft_id));
    }

    pub fn comment(&mut self, suggest: bool, window: &mut Window, cx: &mut Context<Self>) {
        let range = match (self.selected_range(cx), self.cursor.clone()) {
            (Some(range), _) => range,
            (None, Some(Cursor::Line(position)))
                if !self.diff.read(cx).is_file_collapsed(position.path()) =>
            {
                line_range(&position)
            }
            (None, Some(cursor)) => {
                if suggest {
                    cx.emit(PaneEvent::Say(NOT_NEW));
                } else {
                    let path = cursor.path().clone();
                    self.diff
                        .update(cx, |diff, cx| diff.scroll_to_file(&path, cx));
                    self.comment_file(&path, window, cx);
                }
                return;
            }
            (None, None) => {
                cx.emit(PaneEvent::Say("No line to comment on"));
                return;
            }
        };

        let end = DiffLinePosition::new(range.path().clone(), range.end_side(), range.end());
        if let Some(target) = self.locate(&end, cx) {
            self.reveal(target, false, cx);
        }
        self.comment_on(&range, suggest, window, cx);
    }

    fn focus_away(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let away = self.writing
            && self
                .composer
                .as_ref()
                .is_some_and(|composer| composer.text.read(cx).focus_handle(cx).is_focused(window));
        if away {
            self.away.focus(window, cx);
        }
        away
    }

    pub fn move_thread(&mut self, forward: bool, cx: &mut Context<Self>) {
        let from = self.cursor.clone().map(|cursor| self.place(&cursor, cx));
        let mut drawn = self
            .drafts
            .iter()
            .map(|draft| (draft.order, &draft.place))
            .chain(
                self.threads
                    .iter()
                    .filter(|item| {
                        item.thread.is_open()
                            || self
                                .drafts
                                .iter()
                                .any(|draft| in_thread(&item.thread, &draft.draft.anchor))
                    })
                    .map(|item| (item.order, &item.place)),
            )
            // a reply goes with its thread
            .filter(|(_, place)| matches!(place, Place::Line(_) | Place::File(_)))
            .collect::<Vec<_>>();
        drawn.sort_by_key(|&(order, _)| order);
        let target = if forward {
            drawn
                .iter()
                .find(|&&(order, _)| from.is_none_or(|from| order > from))
                .or_else(|| drawn.first())
        } else {
            drawn
                .iter()
                .rfind(|&&(order, _)| from.is_none_or(|from| order < from))
                .or_else(|| drawn.last())
        };

        match target.map(|&(_, place)| place.clone()) {
            Some(place) => self.scroll_to(&place, cx),
            None => cx.emit(PaneEvent::Say("There are no comments here")),
        }
    }

    pub(super) fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // an edit has no review to wait in
        if matches!(self.blocks().buttons(), ComposerButtons::Edit) {
            return self.comment_now(window, cx);
        }
        // Closed, the next letters would be commands.
        let text = self.composer.as_ref().map(|composer| composer.text.read(cx).value());
        if text.is_some_and(|text| text.trim().is_empty()) {
            return;
        }
        if let Some(input) = self.take_comment(cx) {
            cx.emit(PaneEvent::Save(input));
        }
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(super) fn cancel_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.take_comment(cx) {
            cx.emit(PaneEvent::Discarded("The comment was thrown away", input));
        }
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(super) fn edit_draft(
        &mut self,
        draft_id: DraftId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(placed) = self.placed(draft_id).cloned() {
            self.open(Some(draft_id), placed.draft, placed.place, window, cx);
        }
    }

    pub(super) fn delete_draft(
        &mut self,
        draft_id: DraftId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(placed) = self.placed(draft_id) else {
            return;
        };
        let undo = DraftInput {
            kept: self.review.kept.clone(),
            draft_id: None,
            anchor: placed.draft.anchor.clone(),
            quote: placed.draft.quote.clone(),
            body: placed.draft.body.clone(),
        };
        cx.emit(PaneEvent::Delete(draft_id));
        cx.emit(PaneEvent::Discarded("The comment was deleted", undo));
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn placed(&self, draft_id: DraftId) -> Option<&PlacedDraft> {
        self.drafts
            .iter()
            .find(|placed| placed.draft.draft_id == draft_id)
    }

    fn comment_on(
        &mut self,
        range: &DiffLineRange,
        suggest: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(&ix) = self.paths.get(range.path()) else {
            return;
        };
        let lines = self.hunk_lines(range.path());
        let patch = &self.files[ix].patch;
        let picked = if suggest {
            pick_new(&lines, patch, range)
        } else {
            pick(&lines, patch, range)
        };
        let Some(picked) = picked else {
            cx.emit(PaneEvent::Say(
                if suggest && pick(&lines, patch, range).is_some() {
                    NOT_NEW
                } else {
                    "Comments go on changed lines and the 3 lines around them"
                },
            ));
            return;
        };

        let block = suggest.then(|| suggestion(&picked.quote));
        let draft = Draft {
            quote: picked.quote.into(),
            ..new_draft(picked.anchor)
        };
        self.open(None, draft, Place::Line(picked.end), window, cx);

        if let (Some(block), Some(composer)) = (block, &self.composer) {
            composer.text.update(cx, |text, cx| {
                let end = text.value().len();
                text.set_selected_range(end..end, cx);
                let gap = if end == 0 { "" } else { "\n\n" };
                text.insert(format!("{gap}{block}"), window, cx);
            });
        }
    }

    fn comment_file(&mut self, path: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&ix) = self.paths.get(path) else {
            return;
        };
        let draft = new_draft(Anchor::File {
            path: self.files[ix].path.clone(),
        });
        self.open(None, draft, Place::File(path.clone()), window, cx);
    }

    // `draft.body` is the text the composer starts with
    fn open(
        &mut self,
        draft_id: Option<DraftId>,
        draft: Draft,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(composer) = &self.composer
            && composer.anchor == draft.anchor
            && composer.quote == draft.quote
            // a field opens a new comment, not the draft being edited
            && (composer.draft_id == draft_id || (draft_id.is_none() && !is_field(&draft.anchor)))
        {
            composer.scroll_in.set(true);
            composer.text.read(cx).focus_handle(cx).focus(window, cx);
            self.writing = true;
            cx.notify();
            return;
        }
        if let Some(input) = self.take_comment(cx) {
            cx.emit(PaneEvent::Save(input));
        }

        self.put(draft_id, draft, place, window, cx);
        if let Some(composer) = &self.composer {
            composer.text.read(cx).focus_handle(cx).focus(window, cx);
        }
        // `on_focus` alone misses this: its subscription starts after this update
        self.writing = true;
    }

    fn put(
        &mut self,
        draft_id: Option<DraftId>,
        draft: Draft,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = SharedString::from(&draft.body);
        let field = draft_id.is_none() && is_field(&draft.anchor);
        let placeholder = match self.review.pull {
            true => "Everybody who can see the pull request will read this",
            false => "What should the agent do here?",
        };
        let text = cx.new(|cx| {
            let text = TextareaState::new(window, cx);
            let text = if field {
                text.auto_grow(FIELD_MIN_ROWS, COMPOSER_MAX_ROWS)
                    .submit_on_enter(true)
                    .placeholder("Answer")
            } else {
                text.auto_grow(COMPOSER_MIN_ROWS, COMPOSER_MAX_ROWS)
                    .placeholder(placeholder)
            };
            text.default_value(before.clone())
        });
        text.update(cx, |text, cx| {
            let end = text.value().len();
            text.set_selected_range(end..end, cx);
        });
        let scroll_in = Rc::new(Cell::new(true));
        let changed = scroll_in.clone();
        let handle = text.read(cx).focus_handle(cx);
        let subscriptions = vec![
            // the pane is cached, so typing is drawn only if the pane is told
            cx.observe(&text, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &text,
                window,
                move |pane, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => changed.set(true),
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    } if field => pane.comment_now(window, cx),
                    _ => {}
                },
            ),
            cx.on_focus(&handle, window, |pane, _, _| pane.writing = true),
        ];
        self.composer = Some(Composer {
            draft_id,
            field,
            anchor: draft.anchor,
            quote: draft.quote,
            place,
            before,
            text,
            scroll_in,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    // the lines may have moved or gone
    fn keep_composer(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = &self.composer else {
            return;
        };
        let draft = Draft {
            quote: composer.quote.clone(),
            ..new_draft(composer.anchor.clone())
        };
        let place = place_drafts(&self.files, &[draft])[0].place.clone();
        if place == composer.place {
            return;
        }
        if let Some(input) = self.take_comment(cx) {
            cx.emit(PaneEvent::Save(input));
            cx.emit(PaneEvent::Say(KEPT));
        }
    }

    fn scroll_to(&mut self, place: &Place, cx: &mut Context<Self>) {
        let path = match place {
            Place::Line(position) => position.path(),
            Place::File(path) => path,
            Place::Thread(thread_id) => {
                let item = self.threads.iter().find(|item| item.thread.thread_id == *thread_id);
                let place = item.map(|item| item.place.clone());
                if let Some(place) = place.filter(in_diff) {
                    self.scroll_to(&place, cx);
                }
                return;
            }
            Place::Gone => return,
        };
        self.jump(path, cx);
        match place {
            Place::Line(position) => {
                self.move_to(position.clone(), true, cx);
                self.check = self.check.map(|_| Check::Comment);
            }
            _ => self.cursor = Some(Cursor::File(path.clone())),
        }
    }

    // `away` has the keys while the composer is scrolled out of the frame
    fn away_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(composer) = &self.composer else {
            return;
        };
        let text = composer.text.clone();
        let scroll_in = composer.scroll_in.clone();
        let place = composer.place.clone();

        let modifiers = event.keystroke.modifiers;
        if let Some(typed) = event.keystroke.key_char.clone()
            && !modifiers.control
            && !modifiers.platform
            && !typed.chars().any(char::is_control)
        {
            text.update(cx, |text, cx| text.insert(typed, window, cx));
        }
        self.scroll_to(&place, cx);
        scroll_in.set(true);
        text.read(cx).focus_handle(cx).focus(window, cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn hunk_lines(&mut self, path: &SharedString) -> Arc<[NavLine]> {
        if let Some(lines) = self.hunks.get(path) {
            return lines.clone();
        }
        let lines: Arc<[NavLine]> = self
            .paths
            .get(path)
            .map(|&ix| nav_lines(path, &self.files[ix].patch, Some(HUNK_CONTEXT), 0))
            .unwrap_or_default()
            .into();
        self.hunks.insert(path.clone(), lines.clone());
        lines
    }

    fn hover(&mut self, position: Option<DiffLinePosition>, cx: &mut Context<Self>) {
        self.hovered = position;
        self.refresh_can_comment(cx);
    }

    // the kit offers "+" on every line, so its handler is set only while this is true
    fn refresh_can_comment(&mut self, cx: &mut Context<Self>) {
        let can = self
            .hovered
            .clone()
            .is_some_and(|at| can_comment(&self.hunk_lines(at.path()), &at));
        if can != self.can_comment {
            self.can_comment = can;
            cx.notify();
        }
    }

    fn pickable(&mut self, range: &DiffLineRange) -> (bool, bool) {
        let Some(&ix) = self.paths.get(range.path()) else {
            return (false, false);
        };
        let lines = self.hunk_lines(range.path());
        let patch = &self.files[ix].patch;
        (
            pick(&lines, patch, range).is_some(),
            pick_new(&lines, patch, range).is_some(),
        )
    }

    // the kit's line selection, else the lines of its text selection
    fn selected_range(&self, cx: &App) -> Option<DiffLineRange> {
        let diff = self.diff.read(cx);
        if let Some(range) = diff.selected_lines() {
            return Some(range);
        }
        let (from, to) = self.marked.as_ref()?;
        if diff.selected_text(cx).is_empty() {
            return None;
        }

        let from = if from.path() == to.path() { from } else { to };
        let range = DiffLineRange::new(to.path().clone(), from.side(), from.line(), to.line());
        Some(range.with_end_side(to.side()))
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.marked = None;
        self.diff
            .update(cx, |diff, cx| diff.set_selected_lines(None, cx));
    }

    fn press(&mut self, at: Point<Pixels>) {
        // the pinned header and the scrollbar leave the line under them hovered
        let on_header = at.y < self.drawn.top_header_bottom.get();
        let on_scrollbar = at.x >= self.drawn.right.get() - px(SCROLLBAR_WIDTH);
        let line = self.pointed.clone().filter(|_| !on_header && !on_scrollbar);
        self.pressing = line.map(|line| Press {
            at,
            from: line.clone(),
            to: line,
        });
    }

    fn release(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(press) = self.pressing.take() else {
            return;
        };
        // a press on a header or a button leaves the text selection be
        let selects = self.hovered.is_some()
            || event.click_count > 1
            || (event.position - press.at).magnitude() > DRAG_THRESHOLD;
        if !selects {
            return;
        }

        let anchor = self.marked.take().filter(|_| event.modifiers.shift);
        let from = anchor.map_or(press.from, |(from, _)| from);
        self.marked = Some((from, press.to.clone()));

        let diff = self.diff.read(cx);
        // a double click or a drag outside the lines leaves `pointed` stale
        if diff.selected_lines().is_none()
            && (self.hovered.is_some() || !diff.selected_text(cx).is_empty())
        {
            self.set_cursor(press.to, cx);
        }
    }

    fn lines(&mut self, path: &SharedString, cx: &App) -> Arc<[NavLine]> {
        if let Some(lines) = self.nav.get(path) {
            return lines.clone();
        }
        let context = self.diff.read(cx).context_lines();
        let min_collapsed = self.diff.read(cx).min_collapsed_lines();
        let lines: Arc<[NavLine]> = self
            .paths
            .get(path)
            .map(|&ix| nav_lines(path, &self.files[ix].patch, context, min_collapsed))
            .unwrap_or_default()
            .into();
        self.nav.insert(path.clone(), lines.clone());
        lines
    }

    // the selection's first line, when the selection holds `position`
    fn selection_start(
        &mut self,
        range: &DiffLineRange,
        position: &DiffLinePosition,
        cx: &App,
    ) -> Option<DiffLinePosition> {
        let one_side = range.side() == range.end_side();
        if position.path() != range.path() || (one_side && position.side() != range.side()) {
            return None;
        }
        let lines = self.lines(range.path(), cx);
        let index = |side, line| {
            line_of(
                &lines,
                &DiffLinePosition::new(range.path().clone(), side, line),
            )
        };
        let start = index(range.side(), range.start())?;
        let end = index(range.end_side(), range.end())?;
        let at = line_of(&lines, position)?;
        let first = start.min(end);
        (first..=start.max(end))
            .contains(&at)
            .then(|| lines[first].position.clone())
    }

    fn walkable(&self, cx: &App) -> Vec<SharedString> {
        let diff = self.diff.read(cx);
        let mut files = diff
            .files()
            .iter()
            .map(|file| file.path())
            .filter(|path| !diff.is_file_collapsed(path))
            .cloned()
            .collect::<Vec<_>>();
        files.dedup();
        files
    }

    fn change_files(&self, cx: &App) -> Vec<SharedString> {
        let mut files = self.walkable(cx);
        files.retain(|path| {
            self.paths
                .get(path)
                .is_none_or(|&ix| !self.files[ix].generated)
        });
        files
    }

    fn locate(&mut self, position: &DiffLinePosition, cx: &App) -> Option<(usize, usize)> {
        let file = self
            .walkable(cx)
            .iter()
            .position(|path| path == position.path())?;
        let line = line_of(&self.lines(position.path(), cx), position)?;
        Some((file, line))
    }

    fn place(&mut self, cursor: &Cursor, cx: &App) -> (usize, Option<usize>) {
        let line = match cursor {
            Cursor::Line(position) => self.locate(position, cx).map(|(_, line)| line),
            Cursor::File(_) => None,
        };
        (self.order(cursor.path()), line)
    }

    fn order(&self, path: &SharedString) -> usize {
        self.paths.get(path).copied().unwrap_or_default()
    }

    fn find(
        &mut self,
        files: &[SharedString],
        from: Option<(usize, Option<usize>)>,
        forward: bool,
        wanted: fn(&[NavLine], usize) -> bool,
        cx: &App,
    ) -> Option<DiffLinePosition> {
        let search = |path: &SharedString| {
            let order = self.order(path);
            if from.is_some_and(|(from, _)| if forward { order < from } else { order > from }) {
                return None;
            }
            let lines = self.lines(path, cx);
            let mut range = 0..lines.len();
            if let Some((_, line)) = from.filter(|&(from, _)| from == order) {
                if forward {
                    range.start = line.map_or(0, |line| line + 1);
                } else {
                    range.end = line.unwrap_or_default();
                }
            }
            let found = if forward {
                range.find(|&ix| wanted(&lines, ix))
            } else {
                range.rev().find(|&ix| wanted(&lines, ix))
            };
            found.map(|ix| lines[ix].position.clone())
        };

        if forward {
            files.iter().find_map(search)
        } else {
            files.iter().rev().find_map(search)
        }
    }

    fn file_cursor(&mut self, path: &SharedString, cx: &App) -> Cursor {
        let lines = self.lines(path, cx);
        (0..lines.len())
            .find(|&ix| is_stop(&lines, ix))
            .or_else(|| lines.iter().position(|line| line.shown))
            .map_or_else(
                || Cursor::File(path.clone()),
                |ix| Cursor::Line(lines[ix].position.clone()),
            )
    }

    fn first_stop(&mut self, cx: &App) -> Option<Cursor> {
        let files = self.change_files(cx);
        self.find(&files, None, true, is_stop, cx).map(Cursor::Line)
    }

    fn keep_cursor(&mut self, cx: &App) {
        let diff = self.diff.read(cx);
        let kept = match &self.cursor {
            Some(Cursor::Line(position)) => diff.has_line(position),
            Some(Cursor::File(path)) => diff.files().iter().any(|file| file.path() == path),
            None => false,
        };
        if kept {
            return;
        }

        let path = self.cursor.as_ref().map(Cursor::path);
        let path = path.filter(|&path| self.paths.contains_key(path)).cloned();
        self.cursor = match path {
            Some(path) => Some(self.file_cursor(&path, cx)),
            None => self.first_stop(cx),
        };
    }

    fn move_to(&mut self, position: DiffLinePosition, center: bool, cx: &mut Context<Self>) {
        self.set_cursor(position.clone(), cx);
        self.clear_selection(cx);
        if let Some(target) = self.locate(&position, cx) {
            self.reveal(target, center, cx);
            self.check = Some(Check::Estimate);
        }
    }

    fn checked(&mut self, step: Check, in_view: bool, cx: &mut Context<Self>) {
        if self.check != Some(step) {
            return;
        }
        self.check = None;
        if in_view {
            return;
        }
        let Some(Cursor::Line(position)) = self.cursor.clone() else {
            return;
        };
        // `scroll_to_line` would reopen a collapsed file, which `locate` leaves out
        let Some(target) = self.locate(&position, cx) else {
            return;
        };

        self.jumped = true;
        match step {
            Check::Estimate => {
                self.reveal(target, true, cx);
                self.check = Some(Check::Centered);
            }
            Check::Centered | Check::Comment => self
                .diff
                .update(cx, |diff, cx| diff.scroll_to_line(position, cx)),
        }
    }

    // an estimate: folds the user opened are the kit's own
    fn reveal(&mut self, target: (usize, usize), center: bool, cx: &mut Context<Self>) {
        let files = self.walkable(cx);
        let target = self.row_of(&files, target, cx);
        let visible_rows = self.visible_rows.get();
        let usable = visible_rows
            .saturating_sub(HEADER_ROWS + MARGIN_ROWS)
            .max(1);
        let mut top = None;
        let mut above = if center { usable / 2 } else { usable - 1 };
        if visible_rows == 0 {
            above = 0;
        } else if !center {
            let position = self.top_line(None, cx);
            top = position
                .and_then(|position| self.locate(&position, cx))
                .map(|top| self.row_of(&files, top, cx));
            if top.is_some_and(|top| top > target) {
                above = 0;
            }
        }

        let pinned = self.top.as_ref().is_some_and(|top| top.pinned);
        let (mut file, mut line) = target;
        let mut lines = self.row_lines(&files[file], cx);
        let target_position = lines[line].position.clone();
        // the top line is under a pinned header, so the walk to it is that much longer
        let slack = if pinned { HEADER_ROWS } else { 0 };
        let mut landing = None;
        let mut rows = 0;
        let position = loop {
            // the top line may be in an opened fold, which the walk steps over
            if top.is_some_and(|top| top <= target && (file, line) <= top) {
                // a pinned header lies over the first rows
                if pinned && rows < HEADER_ROWS {
                    break target_position;
                }
                return;
            }
            let previous = lines[..line]
                .iter()
                .rposition(|line| line.shown)
                .map(|previous| (file, lines.clone(), previous))
                .or_else(|| {
                    (0..file).rev().find_map(|previous_file| {
                        let lines = self.row_lines(&files[previous_file], cx);
                        let previous = lines.iter().rposition(|line| line.shown)?;
                        Some((previous_file, lines, previous))
                    })
                });
            let Some((previous_file, previous_lines, previous)) = previous else {
                break landing.unwrap_or_else(|| lines[line].position.clone());
            };
            // the kit draws a collapsed file in between as a header of its own
            let headers = self
                .order(&files[file])
                .saturating_sub(self.order(&files[previous_file]));
            rows += 1 + usize::from(lines[line].gap_before) + HEADER_ROWS * headers;
            if rows > above {
                let landing = landing.get_or_insert_with(|| lines[line].position.clone());
                if rows > above + slack {
                    break landing.clone();
                }
            }
            (file, lines, line) = (previous_file, previous_lines, previous);
        };

        // a file's first line brings its header and hunk heading along
        let first = self
            .lines(position.path(), cx)
            .iter()
            .find(|line| line.shown)
            .is_some_and(|line| line.position == position);
        self.diff.update(cx, |diff, cx| {
            if first {
                diff.scroll_to_file(position.path(), cx);
            } else {
                diff.scroll_to_line(position, cx);
            }
        });
    }

    // the line that stands for the row `at` is drawn on
    fn row_of(&mut self, files: &[SharedString], at: (usize, usize), cx: &App) -> (usize, usize) {
        if self.mode() != DiffMode::Split {
            return at;
        }
        let (file, line) = at;
        (file, row_heads(&self.lines(&files[file], cx))[line])
    }

    // `lines` with one shown line for each row of the view
    fn row_lines(&mut self, path: &SharedString, cx: &App) -> Arc<[NavLine]> {
        let lines = self.lines(path, cx);
        if self.mode() != DiffMode::Split {
            return lines;
        }
        let heads = row_heads(&lines);
        lines
            .iter()
            .enumerate()
            .map(|(ix, line)| NavLine {
                shown: line.shown && heads[ix] == ix,
                ..line.clone()
            })
            .collect()
    }

    // `top_visible_line` answers for one side, and inside a changed run one side's answer is far off
    fn top_line(&mut self, path: Option<&SharedString>, cx: &App) -> Option<DiffLinePosition> {
        let diff = self.diff.read(cx);
        let [modified, original] = [DiffSide::Modified, DiffSide::Original].map(|side| {
            diff.top_visible_line(side)
                .filter(|line| path.is_none_or(|path| line.path() == path))
        });

        match (modified, original) {
            (Some(modified), Some(original)) => {
                // a file's place in the review, then the line in it
                let mut place = |position: &DiffLinePosition| {
                    let order = self.paths.get(position.path()).copied()?;
                    let line = line_of(&self.lines(position.path(), cx), position)?;
                    Some((order, line))
                };
                let (Some(modified_at), Some(original_at)) = (place(&modified), place(&original))
                else {
                    return Some(modified);
                };
                let ((_, first_line), first, later) = if modified_at <= original_at {
                    (modified_at, modified, original)
                } else {
                    (original_at, original, modified)
                };
                let run_goes_on = self
                    .lines(first.path(), cx)
                    .get(first_line + 1)
                    .is_some_and(|line| line.changed && line.position.side() == first.side());
                Some(if run_goes_on { first } else { later })
            }
            (modified, original) => modified.or(original),
        }
    }

    fn set_viewed(&mut self, path: &str, on: bool, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Viewed(Arc::from(path), on));
        if on {
            self.set_collapsed(vec![SharedString::from(path.to_owned())], true, cx);
        }
    }

    fn toggle_file(&mut self, path: &SharedString, cx: &mut Context<Self>) {
        let collapsed = self.diff.read(cx).is_file_collapsed(path);
        self.set_collapsed(vec![path.clone()], !collapsed, cx);
    }

    pub fn toggle_all(&mut self, cx: &mut Context<Self>) {
        self.diff.update(cx, |diff, cx| {
            let files = diff.files().iter();
            let open = files.map(|f| f.path()).any(|path| !diff.is_file_collapsed(path));
            diff.set_all_files_collapsed(open, cx);
        });
    }

    fn set_collapsed(
        &mut self,
        mut paths: Vec<SharedString>,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) {
        let top = self.top.clone();
        self.diff.update(cx, |diff, cx| {
            paths.retain(|path| diff.is_file_collapsed(path) != collapsed);
            if paths.is_empty() {
                return;
            }
            diff.set_files_collapsed(paths, collapsed, cx);
            self.jumped |= collapsed;
            keep_header(diff, top, cx);
        });
    }

    fn collapse_viewed(&mut self, old: &BTreeSet<Arc<str>>, cx: &mut Context<Self>) {
        let mut collapse = Vec::new();
        let mut expand = Vec::new();
        for file in self.files.iter() {
            let (now, was) = (self.viewed.contains(&file.path), old.contains(&file.path));
            let path = SharedString::from(&file.path);
            if now && !was {
                collapse.push(path);
            } else if was && !now && !file.starts_folded() {
                expand.push(path);
            }
        }
        if !collapse.is_empty() {
            self.set_collapsed(collapse, true, cx);
        }
        if !expand.is_empty() {
            self.set_collapsed(expand, false, cx);
        }
    }

    fn read_top(&mut self, top: Top, cx: &mut Context<Self>) {
        let moved = self.top.as_ref().is_none_or(|old| old.path != top.path);
        let path = top.path.clone();
        self.top = Some(top);
        if self.jumped || !moved {
            return;
        }
        self.active = Some(path);
        cx.emit(PaneEvent::Active);
        cx.notify();
    }

    fn apply_mode(&mut self, cx: &mut Context<Self>) {
        let mode = self.mode();
        if self.diff.read(cx).mode() != mode {
            let top = self.top.clone();
            self.diff.update(cx, |diff, cx| {
                diff.set_mode(mode, cx);
                keep_header(diff, top, cx);
            });
            if self.drawn.bar_in_view.get() {
                self.check = Some(Check::Estimate);
            }
        }
        // the kit's notify after a resize is lost: gpui drops a notify made while drawing
        cx.notify();
    }

    fn watch_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._diff_subscriptions = vec![
            cx.subscribe_in(
                &self.diff,
                window,
                |pane, _, event: &DiffEvent, _, cx| match event {
                    // the kit re-anchors a collapse on a line, which puts a header at the top out of view
                    DiffEvent::FileCollapsed(_) => {
                        if let Some(top) = pane.top.as_ref().filter(|top| !top.pinned) {
                            pane.diff
                                .update(cx, |diff, cx| diff.scroll_to_file(&top.path, cx));
                        }
                    }
                    DiffEvent::Scrolled => {
                        pane.check = None;
                        pane.jumped = false;
                    }
                    DiffEvent::SelectionEnded(range) => {
                        let position = DiffLinePosition::new(
                            range.path().clone(),
                            range.end_side(),
                            range.end(),
                        );
                        pane.set_cursor(position, cx);
                    }
                    _ => {}
                },
            ),
            cx.observe(&self.diff, |_, _, cx| cx.notify()),
            cx.on_focus(
                &self.diff.read(cx).focus_handle(cx),
                window,
                |pane, _, _| pane.writing = false,
            ),
        ];
    }

    fn folded(&self, file: &FileDiff) -> bool {
        file.starts_folded() || self.viewed.contains(&file.path)
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.top = None;
        self.active = None;
        self.jumped = false;

        let files = self.files.iter().filter(|file| self.folded(file));
        let collapsed = files.map(|file| SharedString::from(&file.path)).collect();
        self.new_diff(collapsed, window, cx);
        self.keep_cursor(cx);
        if let Some(path) = self.cursor.as_ref().map(Cursor::path).cloned() {
            self.activate(path, cx);
        }
    }

    fn replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let top = self.top.clone();
        let anchor = top
            .as_ref()
            .filter(|top| top.pinned)
            .and_then(|top| self.top_line(Some(&top.path), cx));
        let old = self.diff.read(cx);
        let mut order = old
            .files()
            .iter()
            .map(|file| file.path().clone())
            .collect::<Vec<_>>();
        order.dedup();
        let before = order.iter().collect::<BTreeSet<_>>();
        let collapsed = self
            .files
            .iter()
            .map(|file| (SharedString::from(&file.path), file))
            .filter(|(path, file)| match before.contains(path) {
                true => old.is_file_collapsed(path),
                false => self.folded(file),
            })
            .map(|(path, _)| path)
            .collect();
        // gpui drops the old diff only after this update, so both would be in memory
        self.diff.update(cx, |diff, cx| diff.set_files([], cx));
        self.new_diff(collapsed, window, cx);
        let gone = self.cursor.as_ref().map(Cursor::path);
        if let Some(gone) = gone.filter(|&path| !self.paths.contains_key(path)).cloned()
            && let Some(next) = self.successor(&order, &gone)
        {
            self.cursor = Some(self.file_cursor(&next, cx));
        }
        self.keep_cursor(cx);
        if let Some(active) = self.active.clone()
            && !self.paths.contains_key(&active)
            && let Some(next) = self.successor(&order, &active)
        {
            self.activate(next, cx);
        }

        let Some(path) = top.and_then(|top| self.successor(&order, &top.path)) else {
            return;
        };
        self.jumped = true;
        self.diff.update(cx, |diff, cx| {
            match anchor.filter(|anchor| diff.has_line(anchor)) {
                Some(anchor) => diff.scroll_to_line(anchor, cx),
                None => diff.scroll_to_file(&path, cx),
            }
        });
    }

    fn successor(&self, order: &[SharedString], path: &SharedString) -> Option<SharedString> {
        if self.paths.contains_key(path) {
            return Some(path.clone());
        }
        let at = order.iter().position(|old| old == path)?;
        order[at + 1..]
            .iter()
            .chain(order[..at].iter().rev())
            .find(|&old| self.paths.contains_key(old))
            .cloned()
    }

    // a reload needs a new state too: once painted, `scroll_to_line` lands a pinned header lower
    fn new_diff(&mut self, collapsed: Vec<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        self.check = None;
        let focused = self.diff.read(cx).focus_handle(cx).is_focused(window);
        let mode = self.mode();
        self.diff = cx.new(|cx| {
            DiffState::new([], cx)
                .with_mode(mode)
                .with_inline_unit(Some(DiffInlineUnit::Word))
        });
        self.watch_diff(window, cx);

        let first = self.files.first();
        let parsed: Vec<DiffFile> = self.files.iter().flat_map(|file| file.parsed.clone()).collect();
        self.diff.update(cx, |diff, cx| {
            diff.set_files(parsed, cx);
            diff.set_files_collapsed(collapsed, true, cx);
            // the collapse re-anchors on a line, which can leave the first header above the view
            if let Some(file) = first {
                diff.scroll_to_file(&file.path, cx);
            }
        });

        if focused {
            self.diff.read(cx).focus_handle(cx).focus(window, cx);
        }
    }
}

impl Render for ReviewPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let pane = cx.entity().downgrade();
        let hover_pane = pane.clone();
        let add_pane = self.can_comment.then(|| pane.clone());
        let editing = self
            .composer
            .as_ref()
            .and_then(|composer| composer.draft_id);
        let annotations = self
            .threads
            .iter()
            .filter_map(|item| annotation(item.thread.key(), &item.place))
            .chain(
                self.drafts
                    .iter()
                    .filter(|placed| editing != Some(placed.draft.draft_id))
                    .filter_map(|placed| {
                        annotation(("draft", placed.draft.draft_id.0), &placed.place)
                    }),
            )
            .chain(
                self.composer
                    .as_ref()
                    .and_then(|composer| annotation("composer", &composer.place)),
            )
            .collect::<Vec<_>>();
        let block_pane = pane.clone();
        let threads = self.threads.clone();
        let blocks = self.blocks();
        let away = self.composer.as_ref().map(|composer| {
            div()
                .absolute()
                .size_0()
                // "Input" keeps the bindings for outside inputs away from typed characters
                .key_context(if composer.field {
                    "Reply Input"
                } else {
                    "Composer Input"
                })
                .track_focus(&self.away)
                .on_key_down(cx.listener(Self::away_key))
        });
        let menu_pane = pane.clone();
        let press_pane = pane.clone();
        let release_pane = pane.clone();
        let release_out_pane = pane.clone();
        let click_pane = pane.clone();
        let cursor = match &self.cursor {
            Some(Cursor::Line(position)) => Some(position.clone()),
            _ => None,
        };
        let decoration = cursor.as_ref().map(|position| {
            let line = position.line();
            DiffDecoration::new(DiffLineRange::new(
                position.path().clone(),
                position.side(),
                line,
                line,
            ))
            .with_background(palette.cursor)
        });
        let file_cursor = match &self.cursor {
            Some(Cursor::File(path)) => Some(path.clone()),
            Some(Cursor::Line(position))
                if self.diff.read(cx).is_file_collapsed(position.path()) =>
            {
                Some(position.path().clone())
            }
            _ => None,
        };
        let header_look = HeaderLook {
            viewed: self.viewed.clone(),
            staged: self.review.staged.clone(),
            can: self.review.can,
            cursor: file_cursor,
            pane: pane.clone(),
            drawn: self.drawn.clone(),
        };
        // the marker lane is part of the kit's layout: without a marker every row is laid out again
        let nowhere = || DiffLinePosition::new("", DiffSide::Modified, 1);
        let marker_at = cursor.clone().unwrap_or_else(nowhere);
        let parts = self.review.parts.clone();
        // two markers of one line would lie over each other
        let shared = parts.values().any(|(at, _)| *at == marker_at);
        let markers = parts
            .iter()
            .map(|(id, (at, _))| {
                DiffGutterMarker::new(id.clone(), at.clone()).with_label("This change")
            })
            .chain((!shared).then(|| DiffGutterMarker::new("cursor", marker_at.clone())))
            .collect::<Vec<_>>();
        let part_look = PartLook {
            parts,
            can: self.review.can,
            cursor: marker_at,
            pane: pane.clone(),
            drawn: self.drawn.clone(),
        };
        let diff = Diff::new(&self.diff)
            .bg(palette.editor)
            .border_0()
            .size_full()
            .hunk_separator(DiffHunkSeparator::LineInfo)
            .change_indicator(DiffChangeIndicator::Bars)
            .soft_wrap(self.wrap)
            .sticky_header(true)
            .render_header(move |file, window, cx| header(file, &header_look, window, cx))
            .notice(|file, _, cx| {
                let text = without_lines(file.status(), file.is_binary(), file.extended_headers());
                let line = div().px_3().py_2().text_size(crate::theme::scaled(12.5));
                Some(line.text_color(Palette::of(cx).muted).child(text))
            })
            .on_line_hover(move |position, _, cx| {
                let Some(position) = position.cloned() else {
                    hover_pane.update(cx, |pane, cx| pane.hover(None, cx)).ok();
                    return;
                };
                // at once for the menu of a right click, and again after the old line's `None`,
                // which on a move down comes later
                hover_pane
                    .update(cx, |pane, _| {
                        pane.hovered = Some(position.clone());
                        pane.pointed = Some(position.clone());
                        if let Some(press) = &mut pane.pressing {
                            press.to = position.clone();
                        }
                    })
                    .ok();
                let pane = hover_pane.clone();
                cx.defer(move |cx| {
                    pane.update(cx, |pane, cx| pane.hover(Some(position), cx))
                        .ok();
                });
            })
            .when_some(add_pane, |diff, add_pane| {
                diff.on_add_annotation(move |range, window, cx| {
                    add_pane
                        .update(cx, |pane, cx| pane.comment_on(range, false, window, cx))
                        .ok();
                })
            })
            .annotations(annotations)
            .render_annotation(move |annotation, _, cx| {
                if let Some(editing) = &blocks.editing
                    && *annotation.id() == ElementId::from("composer")
                {
                    let scroll_in = editing.scroll_in.clone();
                    let pane = block_pane.clone();
                    return composer_block(&editing.text, scroll_in, blocks.buttons(), pane, cx);
                }
                if let Some(item) = threads
                    .iter()
                    .find(|item| *annotation.id() == ElementId::from(item.thread.key()))
                {
                    return thread_block(item, &blocks.look(item), block_pane.clone(), cx);
                }
                blocks
                    .drafts
                    .iter()
                    .find(|placed| {
                        *annotation.id() == ElementId::from(("draft", placed.draft.draft_id.0))
                    })
                    .map_or_else(
                        || div().into_any_element(),
                        |placed| {
                            let sending = blocks.sending.contains(&placed.draft.draft_id);
                            draft_block(placed, sending, block_pane.clone(), cx)
                        },
                    )
            })
            .decorations(decoration)
            .gutter_markers(markers)
            .render_gutter_marker(move |marker, _, cx| part_marker(marker, &part_look, palette, cx))
            .on_line_click(move |position, _, _, cx| {
                click_pane
                    .update(cx, |pane, cx| pane.set_cursor(position.clone(), cx))
                    .ok();
            });

        let width = self.width.clone();
        let diff_id = self.diff.entity_id();
        let drawn = self.drawn.clone();
        let recorded = self.top.clone();
        let check = self.check.map(|step| (step, self.cursor.clone()));
        let visible_rows = self.visible_rows.clone();
        let measured = pane.clone();
        let measure = canvas(
            move |bounds, window, cx| {
                let row_height = code_size(window, cx) * ROW_HEIGHT_RATIO;
                visible_rows.set((bounds.size.height / row_height).floor() as usize);
                let resized = width.replace(bounds.size.width) != bounds.size.width;
                // a new diff learns the pane's width while it is painted, so it is laid out twice
                if drawn.diff.replace(Some(diff_id)) != Some(diff_id) || resized {
                    let pane = measured.clone();
                    window.defer(cx, move |_, cx| {
                        pane.update(cx, |pane, cx| pane.apply_mode(cx)).ok();
                    });
                }
                // prepainted after the diff, so `drawn` holds this frame's header and bar
                let header_bottom = drawn.header_bottom.take();
                drawn.top_header_bottom.set(header_bottom);
                drawn.right.set(bounds.right());
                let bar = drawn.bar.take();
                let in_view = bar.is_some_and(|bar| {
                    bar.top() >= header_bottom - px(EDGE_SLACK)
                        && bar.bottom() <= bounds.bottom() + px(EDGE_SLACK)
                });
                drawn.bar_in_view.set(in_view);
                if let Some(top) = drawn.top.take()
                    && recorded.as_ref() != Some(&top)
                {
                    let pane = measured.clone();
                    window.defer(cx, move |_, cx| {
                        pane.update(cx, |pane, cx| pane.read_top(top, cx)).ok();
                    });
                }
                if let Some((step, cursor)) = check {
                    let lowest = bounds.top() + bounds.size.height * COMMENT_LINE_LIMIT;
                    let in_view = in_view
                        && (step != Check::Comment
                            || bar.is_some_and(|bar| bar.bottom() <= lowest));
                    let pane = measured.clone();
                    window.defer(cx, move |_, cx| {
                        pane.update(cx, |pane, cx| {
                            // a key may have moved the cursor since this frame was drawn
                            if pane.cursor == cursor {
                                pane.checked(step, in_view, cx);
                            }
                        })
                        .ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let state = self.diff.clone();
        let body = div()
            .id("review-body")
            .flex_1()
            .min_h_0()
            .relative()
            .child(diff)
            .child(measure)
            .children(away)
            .capture_any_mouse_down(move |event, window, cx| {
                let right = event.button == MouseButton::Right;
                press_pane
                    .update(cx, |pane, _| {
                        pane.check = None;
                        pane.jumped = false;
                        if right {
                            pane.hovered = None;
                        }
                        if event.button == MouseButton::Left {
                            pane.press(event.position);
                        }
                    })
                    .ok();
                if !right {
                    return;
                }
                let (at, modifiers) = (event.position, event.modifiers);
                // after a key gpui reports no hover until the mouse moves, so it leaves and returns
                window.defer(cx, move |window, cx| {
                    let outside = point(px(OUTSIDE_WINDOW), px(OUTSIDE_WINDOW));
                    for position in [outside, at] {
                        let moved = MouseMoveEvent {
                            position,
                            pressed_button: None,
                            modifiers,
                        };
                        window.dispatch_event(moved.to_platform_input(), cx);
                    }
                });
            })
            .capture_any_mouse_up(move |event, _, cx| {
                if event.button == MouseButton::Left {
                    release_pane
                        .update(cx, |pane, cx| pane.release(event, cx))
                        .ok();
                }
            })
            .on_mouse_up_out(MouseButton::Left, move |event, _, cx| {
                release_out_pane
                    .update(cx, |pane, cx| pane.release(event, cx))
                    .ok();
            })
            .test_support()
            .context_menu(move |popup, window, cx| {
                let line = menu_pane
                    .update(cx, |pane, cx| {
                        if !window.last_input_was_keyboard() {
                            return pane.hovered.clone();
                        }
                        pane.cursor_line(cx)
                    })
                    .ok()
                    .flatten();
                let lines = state.read(cx).selected_lines();
                let selected = menu_pane
                    .update(cx, |pane, cx| pane.selected_range(cx))
                    .ok()
                    .flatten();
                let first = line
                    .as_ref()
                    .zip(selected.as_ref())
                    .and_then(|(line, range)| {
                        menu_pane
                            .update(cx, |pane, cx| pane.selection_start(range, line, cx))
                            .ok()
                            .flatten()
                    });
                // read while the menu is built: the click on it clears the selection
                let range = match (&first, &selected) {
                    (Some(_), Some(selected)) => Some(selected.clone()),
                    _ => line.as_ref().map(line_range),
                };
                let (can_pick, can_suggest) = range
                    .as_ref()
                    .and_then(|range| menu_pane.update(cx, |pane, _| pane.pickable(range)).ok())
                    .unwrap_or_default();
                let copied = state.update(cx, |diff, cx| {
                    if let Some(position) = line.as_ref()
                        && first.is_none()
                        && (lines.is_some() || diff.selected_text(cx).is_empty())
                    {
                        diff.set_selected_lines(Some(line_range(position)), cx);
                    }
                    diff.selected_text(cx)
                });
                let line = first.or(line);
                let part = line.as_ref().and_then(|line| {
                    let found = menu_pane.update(cx, |pane, cx| {
                        let part = pane.part_of(line, cx)?;
                        Some((part, pane.review.can))
                    });
                    found.ok().flatten()
                });
                let popup = popup.action_context(state.read(cx).focus_handle(cx));
                let no_line = line.is_none();
                let with = |act: fn(&mut ReviewPane, &DiffLineRange, &mut Window, &mut Context<ReviewPane>)| {
                    let (pane, range) = (menu_pane.clone(), range.clone());
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        if let Some(range) = &range {
                            pane.update(cx, |pane, cx| act(pane, range, window, cx)).ok();
                        }
                    }
                };
                let mut popup = popup
                    .item(item("Comment", Some(&Comment), !can_pick, cx).on_click(with(
                        |pane, range, window, cx| pane.comment_on(range, false, window, cx),
                    )))
                    .item(
                        item("Suggest change", Some(&SuggestChange), !can_suggest, cx).on_click(with(
                            |pane, range, window, cx| pane.comment_on(range, true, window, cx),
                        )),
                    );
                if let Some(((at, part), can)) = part {
                    popup = part_items(popup, &at, &part, can, true, &menu_pane, cx);
                }
                // the click on the menu clears the diff's selection before an action could read it
                let copy = item("Copy", Some(&Copy), copied.is_empty(), cx).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                });
                let open_pane = menu_pane.clone();
                let open = item("Open in the editor", Some(&OpenInEditor), no_line, cx).on_click(
                    move |_, _, cx| {
                        if let Some(position) = &line {
                            open_pane
                                .update(cx, |pane, cx| pane.open_line(position, cx))
                                .ok();
                        }
                    },
                );
                popup.separator().item(copy).item(open)
            });

        // comments that have no line or file to stand at
        let lost = self.drafts.iter().filter(|placed| {
            editing != Some(placed.draft.draft_id)
                && match &placed.place {
                    Place::Gone => true,
                    Place::Thread(id) => !self.threads.iter().any(|item| {
                        in_diff(&item.place) && item.thread.thread_id == *id
                    }),
                    _ => false,
                }
        });
        let lost: Vec<AnyElement> = lost
            .map(|placed| {
                let at = location(&placed.draft.anchor);
                let sending = self.review.sending.contains(&placed.draft.draft_id);
                super::cards::draft_content(placed, sending, Some(visible(&at).into()), pane.clone(), cx)
            })
            .collect();

        v_flex()
            .id("review-pane")
            .size_full()
            .min_w_0()
            .on_action(cx.listener(|pane, _: &AddComment, window, cx| pane.add_comment(window, cx)))
            .on_action(
                cx.listener(|pane, _: &CancelComment, window, cx| pane.cancel_comment(window, cx)),
            )
            .on_action(cx.listener(|pane, _: &CommentNow, window, cx| pane.comment_now(window, cx)))
            .on_action(cx.listener(|pane, _: &NextLine, _, cx| pane.move_line(true, cx)))
            .on_action(cx.listener(|pane, _: &PreviousLine, _, cx| pane.move_line(false, cx)))
            .on_action(cx.listener(|pane, _: &NextChange, _, cx| pane.move_change(true, cx)))
            .on_action(cx.listener(|pane, _: &PreviousChange, _, cx| pane.move_change(false, cx)))
            .on_action(cx.listener(|pane, _: &NextFile, _, cx| pane.move_file(true, cx)))
            .on_action(cx.listener(|pane, _: &PreviousFile, _, cx| pane.move_file(false, cx)))
            .on_action(cx.listener(|pane, _: &NextThread, _, cx| pane.move_thread(true, cx)))
            .on_action(cx.listener(|pane, _: &PreviousThread, _, cx| pane.move_thread(false, cx)))
            .on_action(cx.listener(|pane, _: &ViewedAndNext, _, cx| pane.mark_viewed_and_next(cx)))
            .on_action(cx.listener(|pane, _: &Comment, window, cx| pane.comment(false, window, cx)))
            .on_action(
                cx.listener(|pane, _: &SuggestChange, window, cx| pane.comment(true, window, cx)),
            )
            .on_action(cx.listener(|pane, _: &StagePart, _, cx| pane.stage_part(false, cx)))
            .on_action(cx.listener(|pane, _: &StagePartAndPrevious, _, cx| pane.stage_part(true, cx)))
            .on_action(cx.listener(|pane, _: &StageFile, _, cx| pane.stage_file(cx)))
            .on_action(cx.listener(|pane, _: &OpenInEditor, _, cx| pane.open_in_editor(cx)))
            .on_action(cx.listener(|_, _: &ToggleDiffMode, _, cx| cx.emit(PaneEvent::Mode)))
            .on_action(cx.listener(|_, _: &ToggleWhitespace, _, cx| cx.emit(PaneEvent::Whitespace)))
            .when(!lost.is_empty(), |this| {
                this.child(
                    v_flex()
                        .id("lost-comments")
                        .flex_none()
                        .max_h(relative(0.35))
                        .overflow_y_scroll()
                        .py_1()
                        .border_b_1()
                        .border_color(palette.line)
                        .bg(palette.draft)
                        .text_size(crate::theme::scaled(14.))
                        .children(lost),
                )
            })
            .child(body)
            .test_support()
            .into_any_element()
    }
}

fn in_diff(place: &Place) -> bool {
    matches!(place, Place::Line(_) | Place::File(_))
}

fn annotation(id: impl Into<ElementId>, place: &Place) -> Option<DiffAnnotation> {
    match place {
        Place::Line(position) => Some(DiffAnnotation::line(id, position.clone())),
        Place::File(path) => Some(DiffAnnotation::file(id, path.clone())),
        // drawn inside their thread, or above the diff
        Place::Gone | Place::Thread(_) => None,
    }
}

fn is_field(anchor: &Anchor) -> bool {
    matches!(anchor, Anchor::Reply { .. })
}

fn new_draft(anchor: Anchor) -> Draft {
    Draft {
        draft_id: DraftId::default(),
        anchor,
        quote: Arc::from(""),
        body: Arc::from(""),
    }
}

fn line_range(position: &DiffLinePosition) -> DiffLineRange {
    DiffLineRange::new(
        position.path().clone(),
        position.side(),
        position.line(),
        position.line(),
    )
}

fn item(
    label: &'static str,
    action: Option<&dyn Action>,
    disabled: bool,
    cx: &App,
) -> PopupMenuItem {
    let keys = action.and_then(|action| key_text(action, cx));
    PopupMenuItem::element(move |_, cx| menu_row(label, keys.clone(), disabled, cx))
        .accessibility_label(label)
        .disabled(disabled)
}

/// What can be done with one part. `keys` if the part under the cursor is meant.
fn part_items(
    mut popup: PopupMenu,
    at: &DiffLinePosition,
    part: &Part,
    can: Can,
    keys: bool,
    pane: &WeakEntity<ReviewPane>,
    cx: &App,
) -> PopupMenu {
    let send = |act: Act| {
        let pane = pane.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let act = act.clone();
            pane.update(cx, |_, cx| cx.emit(PaneEvent::Act(act))).ok();
        }
    };
    if let Some(on) = can.stage {
        let label = if on { "Stage this part" } else { "Unstage this part" };
        let whole = on && part.take.is_none();
        let (pane, at, part) = (pane.clone(), at.clone(), part.clone());
        let action: Option<&dyn Action> = if keys { Some(&StagePart) } else { None };
        popup = popup.item(item(label, action, whole, cx).on_click(move |_, _, cx| {
            let part = part.clone();
            pane.update(cx, |pane, cx| pane.stage(&at, part, on, false, cx)).ok();
        }));
    } else if can.stage_files {
        let show = item("Stage or unstage parts…", None, false, cx);
        popup = popup.item(show.on_click(send(Act::ShowParts)));
    }
    if can.accept && part.take.is_some() {
        let seen = item("Mark this part as seen", None, false, cx);
        popup = popup.item(seen.on_click(send(Act::Seen(part.clone()))));
    }
    if can.reject {
        let reject = item("Reject this part", None, can.busy, cx);
        popup = popup.item(reject.on_click(send(Act::Reject(part.clone()))));
    }
    popup
}

struct PartLook {
    parts: Rc<super::Parts>,
    can: Can,
    cursor: DiffLinePosition,
    pane: WeakEntity<ReviewPane>,
    drawn: Rc<Drawn>,
}

// the button at the first line of a part, and the bar of the line the cursor is on
fn part_marker(marker: &DiffGutterMarker, look: &PartLook, palette: Palette, cx: &App) -> AnyElement {
    let part = match marker.id() {
        ElementId::Name(name) => look.parts.get(name).cloned(),
        _ => None,
    };
    let here = part.as_ref().is_none_or(|(at, _)| *at == look.cursor);
    let drawn = look.drawn.clone();
    let bar = here.then(|| {
        let record = canvas(
            move |bounds, _, _| drawn.bar.set(Some(bounds)),
            |_, _, _, _| {},
        )
        .size_full();
        cursor_bar(palette)
            .absolute()
            .left_0()
            .top_0()
            .h_full()
            .child(record)
            .id("cursor-bar")
            .test_support()
    });
    let (can, pane) = (look.can, look.pane.clone());
    let button = part.map(|(at, part)| {
        // the menu takes its font from here, and the code around has another
        div()
            .font_family(cx.theme().font_family.clone())
            .text_size(crate::theme::scaled(14.))
            .child(
                quiet(marker.id().clone(), cx)
                    .xsmall()
                    .icon(IconName::EllipsisVertical)
                    .tooltip(marker.label().clone())
                    .dropdown_menu(move |popup, _, cx| {
                        let menu = part_items(popup, &at, &part, can, false, &pane, cx);
                        let (pane, at) = (pane.clone(), at.clone());
                        menu.item(item("Comment", None, false, cx).on_click(move |_, window, cx| {
                            pane.update(cx, |pane, cx| {
                                pane.comment_on(&line_range(&at), false, window, cx)
                            })
                            .ok();
                        }))
                    }),
            )
    });
    h_flex()
        .relative()
        .size_full()
        .children(button)
        .children(bar)
        .into_any_element()
}

fn cursor_bar(palette: Palette) -> Div {
    div().w(px(CURSOR_BAR_WIDTH)).bg(palette.accent)
}

// the kit re-anchors on a line, which puts a header at the top out of view
fn keep_header(diff: &mut DiffState, top: Option<Top>, cx: &mut Context<DiffState>) {
    if let Some(top) = top
        && (!top.pinned || diff.is_file_collapsed(&top.path))
    {
        diff.scroll_to_file(&top.path, cx);
    }
}

struct HeaderLook {
    viewed: Arc<BTreeSet<Arc<str>>>,
    staged: Rc<HashMap<String, bool>>,
    can: Can,
    cursor: Option<SharedString>,
    pane: WeakEntity<ReviewPane>,
    drawn: Rc<Drawn>,
}

fn header(file: &DiffFile, look: &HeaderLook, window: &mut Window, cx: &mut App) -> AnyElement {
    let palette = Palette::of(cx);
    let file_path = file.path().clone();
    let path: &str = &file_path;
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let (mut dir, mut tip) = (visible(dir), visible(path));
    if file.status() == DiffFileStatus::Renamed
        && let Some(original) = file.original_path()
    {
        dir = format!("{dir} ← {}", visible(original));
        tip = format!("{tip} ← {}", visible(original));
    }
    let status = match file.status() {
        DiffFileStatus::Added => Some("New"),
        DiffFileStatus::Deleted => Some("Deleted"),
        DiffFileStatus::Renamed => Some("Renamed"),
        _ => None,
    };
    let (can, viewed) = (look.can, look.viewed.contains(path));
    let on_file = look.cursor.as_ref() == Some(&file_path);
    let whole = look.staged.get(path).copied();
    let is_staged = can.all_staged || whole == Some(true);

    let (top_path, drawn) = (file_path.clone(), look.drawn.clone());
    let padding = window.rem_size() / 2.;
    let at_top = canvas(
        move |bounds, window, _| {
            let clip = window.content_mask().bounds;
            // the kit pads its header bar, and clips only the pinned copy to the bar
            if bounds.top() > clip.top() + padding {
                return;
            }
            let pinned_copy = clip.size.height <= bounds.size.height + padding * 2.;
            // the list draws a header row, before the pinned copy, only while part of it shows
            let row_shows = drawn.top.take()
                == Some(Top {
                    path: top_path.clone(),
                    pinned: false,
                });
            drawn.top.set(Some(Top {
                path: top_path,
                pinned: pinned_copy && !row_shows,
            }));
            // the kit's header bar ends half of `padding` below its content
            drawn.header_bottom.set(bounds.bottom() + padding / 2.);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();

    let id = |what: &str| SharedString::from(format!("{what}-{file_path}"));
    let pane = look.pane.clone();
    // a press on a button must not fold the file
    let act = |act: fn(&mut ReviewPane, &SharedString, &mut Window, &mut Context<ReviewPane>)| {
        let (pane, path) = (pane.clone(), file_path.clone());
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            pane.update(cx, |pane, cx| act(pane, &path, window, cx)).ok();
        }
    };
    let comment = quiet(id("comment"), cx)
        .xsmall()
        .icon(IconName::MessageSquarePlus)
        .tooltip("Comment on this file")
        .on_click(act(|pane, path, window, cx| pane.comment_file(path, window, cx)));
    let stage = quiet(id("stage"), cx)
        .xsmall()
        .icon(match (is_staged, whole) {
            (true, _) => IconName::Minus,
            (_, Some(_)) => IconName::CircleDot,
            (_, None) => IconName::Plus,
        })
        .selected(is_staged || whole.is_some())
        .tooltip(match (is_staged, whole) {
            (true, _) => hint("Unstage this file", &StageFile, cx),
            (_, Some(_)) => "A part of it is staged. Stage the rest".into(),
            (_, None) => {
                "Stage this file. Only what is staged goes into the next commit".into()
            }
        })
        .on_click(act(|pane, path, _, cx| {
            let on = !pane.is_staged(path);
            cx.emit(PaneEvent::Act(Act::StageFile(path.clone(), on)));
        }));
    let reject = quiet(id("reject"), cx)
        .xsmall()
        .icon(IconName::Undo2)
        .disabled(can.busy)
        .tooltip("Reject changes to this file")
        .on_click(act(|_, path, _, cx| {
            cx.emit(PaneEvent::Act(Act::RejectFile(path.clone())))
        }));
    let accept = quiet(id("accept"), cx)
        .xsmall()
        .icon(IconName::Check)
        .tooltip("Mark changes to this file as seen")
        .on_click(act(|_, path, _, cx| {
            cx.emit(PaneEvent::Act(Act::SeenFile(path.clone())))
        }));
    let toggle_viewed = |pane: &mut ReviewPane, path: &SharedString, _: &mut Window, cx: &mut Context<ReviewPane>| {
        let on = !pane.viewed.contains(&**path);
        pane.set_viewed(path, on, cx)
    };
    let toggle = quiet(id("viewed"), cx)
        .xsmall()
        .icon(if viewed { IconName::SquareCheck } else { IconName::Square })
        .label("Viewed")
        .selected(viewed)
        .tooltip(hint("Fold it as viewed and go on", &ViewedAndNext, cx))
        .on_click(act(toggle_viewed));

    let click_pane = pane.clone();
    let click_path = file_path.clone();
    h_flex()
        .id(id("header"))
        .w_full()
        .min_w_0()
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
                .bg(palette.text.opacity(0.035)),
        )
        .child(
            div()
                .id(id("open"))
                .relative()
                .flex_none()
                .font_medium()
                .hover(|style| style.text_color(palette.accent))
                .child(visible(name))
                .when(on_file, |this| {
                    this.child(
                        cursor_bar(palette)
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(-(CURSOR_BAR_WIDTH + HEADER_BAR_GAP)))
                            .id("cursor-bar")
                            .test_support(),
                    )
                })
                .on_click(act(|pane, path, _, cx| pane.open_at(path, None, cx))),
        )
        .child(
            div()
                .id(id("dir"))
                .tooltip(crate::ui::tip(tip))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(palette.faint)
                .child(dir),
        )
        .children(status.map(|s| div().flex_none().text_color(palette.muted).child(s)))
        .child(counts(file.additions(), file.deletions(), cx).flex_none())
        .child(comment)
        .when(can.stage_files, |this| this.child(stage))
        .when(can.reject, |this| this.child(reject))
        .when(can.accept, |this| this.child(accept))
        .child(toggle)
        .child(at_top)
        // the kit's pinned header lets a press through to the line numbers under it
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |event, window, cx| {
            // the pinned copy lies over its row, which would toggle the file back
            cx.stop_propagation();
            if let ClickEvent::Mouse(click) = event
                && (click.up.position - click.down.position).magnitude() > DRAG_THRESHOLD
            {
                return;
            }
            click_pane
                .update(cx, |pane, cx| {
                    pane.diff.read(cx).focus_handle(cx).focus(window, cx);
                    pane.toggle_file(&click_path, cx);
                })
                .ok();
        })
        .test_support()
        .context_menu(move |popup, _, cx| {
            let act = |act: fn(&mut ReviewPane, &SharedString, &mut Window, &mut Context<ReviewPane>)| {
                let (pane, path) = (pane.clone(), file_path.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    pane.update(cx, |pane, cx| act(pane, &path, window, cx)).ok();
                }
            };
            let viewed = if viewed { "Mark as not viewed" } else { "Mark as viewed" };
            let stage = if is_staged { "Unstage file" } else { "Stage file" };
            popup
                .item(item("Comment on file", None, false, cx).on_click(act(
                    |pane, path, window, cx| pane.comment_file(path, window, cx),
                )))
                .item(item(viewed, None, false, cx).on_click(act(toggle_viewed)))
                .when(can.stage_files, |popup| {
                    popup.item(item(stage, None, false, cx).on_click(act(|pane, path, _, cx| {
                        let on = !pane.is_staged(path);
                        cx.emit(PaneEvent::Act(Act::StageFile(path.clone(), on)));
                    })))
                })
                .separator()
                .item(
                    item("Open in the editor", None, false, cx)
                        .on_click(act(|pane, path, _, cx| pane.open_at(path, None, cx))),
                )
                .item(item("Copy path", None, false, cx).on_click(act(|_, path, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.to_string()));
                    cx.emit(PaneEvent::Say("The path was copied"));
                })))
        })
        .into_any_element()
}

fn changes(lines: &[NavLine]) -> impl DoubleEndedIterator<Item = usize> {
    (0..lines.len()).filter(|&ix| is_stop(lines, ix))
}

// split view puts the nth added line of a changed run beside the nth removed one
fn row_heads(lines: &[NavLine]) -> Vec<usize> {
    let mut heads = Vec::with_capacity(lines.len());
    for run in lines.chunk_by(|a, b| {
        a.changed
            && b.changed
            && (a.position.side() == DiffSide::Original || b.position.side() == DiffSide::Modified)
    }) {
        let start = heads.len();
        let removed = run
            .iter()
            .take_while(|line| line.position.side() == DiffSide::Original)
            .count();
        heads.extend((0..run.len()).map(|ix| {
            let beside = (removed..2 * removed).contains(&ix);
            start + if beside { ix - removed } else { ix }
        }));
    }
    heads
}

// split mode puts an unchanged line's old number on its left cell
fn line_of(lines: &[NavLine], position: &DiffLinePosition) -> Option<usize> {
    lines
        .iter()
        .position(|line| line.position == *position)
        .or_else(|| {
            let old_line = (position.side() == DiffSide::Original).then(|| position.line())?;
            lines
                .iter()
                .position(|line| line.old_line == Some(old_line as u32))
        })
}
