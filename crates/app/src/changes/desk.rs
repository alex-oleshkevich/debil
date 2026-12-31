use super::*;
use core::prelude::v1::test; // the glob above brings the test macro of the kit under the same name
use crate::review::ReviewPane;
use debil_core::store::{SessionMeta, Store};
use gpui_kit::component::Root;
use gpui_kit::{TestAppContext, VisualTestContext};
use std::process::Command;

struct Desk<'a> {
    view: Entity<Changes>,
    cx: &'a mut VisualTestContext,
    dir: PathBuf,
    said: Rc<std::cell::RefCell<Vec<String>>>,
    folder: tempfile::TempDir,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let who = ["-c", "user.name=T", "-c", "user.email=t@example.org"];
    let mut git = Command::new("git");
    let done = git.current_dir(dir).args(who).args(args).output().unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8(done.stdout).unwrap()
}

fn numbered(change: impl Fn(usize) -> Option<String>) -> String {
    let line = |n| change(n).unwrap_or_else(|| format!("line {n}"));
    (1..=40).map(|n| line(n) + "\n").collect()
}

/// A session whose agent changed two places of one file and wrote another.
fn desk(cx: &mut TestAppContext) -> Desk<'_> {
    desk_with(cx, |_| {})
}

fn desk_with(cx: &mut TestAppContext, change: impl FnOnce(&mut SessionMeta)) -> Desk<'_> {
    cx.executor().allow_parking();
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().canonicalize().unwrap().join("project");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), numbered(|_| None)).unwrap();
    git(&dir, &["init", "-q"]);
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-qm", "first"]);
    let base = git(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let changed = |n| matches!(n, 5 | 30).then(|| format!("changed {n}"));
    std::fs::write(dir.join("a.txt"), numbered(changed)).unwrap();
    std::fs::write(dir.join("b.txt"), "new\nfile\n").unwrap();
    let store = Store::open(folder.path().join("data")).unwrap();
    let mut meta = SessionMeta {
        id: "one".into(),
        cwd: dir.clone(),
        base: Some(base),
        ..SessionMeta::default()
    };
    change(&mut meta);
    store.save_meta(&meta).unwrap();
    let config = folder.path().join("config");
    let model = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::keys::bind(&Default::default(), cx);
        cx.new(|cx| Model::new(store, config, cx))
    });
    let said: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
    let heard = said.clone();
    cx.update(|cx| {
        cx.subscribe(&model, move |_, event, _| {
            if let ModelEvent::Message(_, text) = event {
                heard.borrow_mut().push(text.clone());
            }
        })
        .detach()
    });
    let mut view = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let session = WeakEntity::new_invalid();
        let changes = cx.new(|cx| Changes::new("one".into(), model, session, window, cx));
        view = Some(changes.clone());
        Root::new(changes, window, cx)
    });
    let mut desk = Desk {
        view: view.unwrap(),
        cx,
        dir,
        said,
        folder,
    };
    desk.act(|view, _, cx| view.refresh(cx));
    let paths = desk.act(|view, _, _| view.files.iter().map(|f| f.path.to_string()).collect::<Vec<_>>());
    assert_eq!(paths, ["a.txt", "b.txt"]);
    desk.act(|view, window, cx| view.pane.clone().update(cx, |pane, cx| pane.focus(window, cx)));
    desk
}

impl Desk<'_> {
    fn act<R>(
        &mut self,
        f: impl FnOnce(&mut Changes, &mut Window, &mut Context<Changes>) -> R,
    ) -> R {
        let done = self.view.update_in(self.cx, f);
        self.cx.run_until_parked();
        done
    }

    fn pane<R>(&mut self, f: impl FnOnce(&mut ReviewPane, &mut Context<ReviewPane>) -> R) -> R {
        self.act(|view, _, cx| view.pane.update(cx, f))
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(&crate::keys::pressed(keys));
        self.cx.run_until_parked();
    }

    fn write(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.cx.run_until_parked();
    }

    fn drafts(&mut self) -> Vec<(String, String)> {
        let drafts = self.act(|view, _, cx| view.drafts(cx));
        let place = |draft: &Draft| match &draft.anchor {
            At::Line { path, start, end } => format!("{path}:{}-{}", start.line, end.line),
            At::File { path } => path.to_string(),
            other => format!("{other:?}"),
        };
        drafts.iter().map(|d| (place(d), d.body.to_string())).collect()
    }

    fn staged(&self) -> String {
        git(&self.dir, &["diff", "--cached", "-U0"])
    }
}

#[gpui_kit::test]
fn a_comment_is_written_with_the_keyboard_and_kept(cx: &mut TestAppContext) {
    let mut desk = desk(cx);
    // From the old line of the first change to the new one.
    desk.keys("j c");
    desk.write("Why?");
    assert_eq!(desk.drafts(), []);
    desk.keys("ctrl-enter");
    assert_eq!(desk.drafts(), [("a.txt:5-5".into(), "Why?".into())]);

    // Another run of the app finds it.
    let kept = debil_core::store::session_dir(&desk.folder.path().join("data"), "one");
    let read = Reviews::load(&kept);
    let key = format!("local {}", desk.dir.display());
    assert_eq!(read.of(&key).drafts.len(), 1);

    // The line goes on being the same when others come above it, and is lost with its text.
    let text = desk.dir.join("a.txt");
    std::fs::write(&text, numbered(|n| (n == 5).then(|| "other words".into()))).unwrap();
    desk.act(|view, _, cx| view.refresh(cx));
    assert_eq!(desk.drafts().len(), 1, "what a person wrote stays");
}

#[gpui_kit::test]
fn a_comment_that_is_given_up_can_be_brought_back(cx: &mut TestAppContext) {
    let mut desk = desk(cx);
    desk.keys("c");
    desk.keys("ctrl-enter");
    assert_eq!(desk.drafts(), [], "without a word there is no comment");
    desk.write("Half a thou");
    desk.keys("escape");
    assert_eq!(desk.drafts(), []);
    let notes = desk.cx.update(|window, cx| window.notifications(cx).len());
    assert_eq!(notes, 1, "it can be undone");
}

#[gpui_kit::test]
fn parts_are_staged_one_after_the_other(cx: &mut TestAppContext) {
    let mut desk = desk(cx);
    // As a commit has it, whatever the session began with.
    desk.act(|view, _, cx| {
        view.since = Since::Unstaged;
        view.refresh(cx);
    });
    desk.keys("alt-y");
    let staged = desk.staged();
    assert!(staged.contains("+changed 5") && !staged.contains("+changed 30"), "{staged}");
    // The cursor went on, so the same key takes the next one.
    desk.keys("alt-y");
    let staged = desk.staged();
    assert!(staged.contains("+changed 30"), "{staged}");
    // `b.txt` was never added; the key for the file takes all of it.
    desk.keys("] shift-a");
    assert!(desk.staged().contains("+file"), "{}", desk.staged());
    let left = desk.act(|view, _, _| view.files.len());
    assert_eq!((left, desk.said.borrow().len()), (0, 0), "{:?}", desk.said.borrow());
}

#[gpui_kit::test]
fn staging_that_fails_is_said(cx: &mut TestAppContext) {
    let mut desk = desk(cx);
    desk.act(|view, _, cx| {
        view.since = Since::Unstaged;
        view.refresh(cx);
    });
    std::fs::write(desk.dir.join(".git/index.lock"), "").unwrap();
    desk.keys("alt-y");
    assert_eq!(desk.staged(), "");
    assert_eq!(desk.said.borrow().len(), 1, "{:?}", desk.said.borrow());
    std::fs::remove_file(desk.dir.join(".git/index.lock")).unwrap();
    desk.keys("alt-y");
    assert!(desk.staged().contains("+changed 5"), "and it can be tried again");
}

#[gpui_kit::test]
fn a_reject_that_could_take_own_changes_is_refused(cx: &mut TestAppContext) {
    // The end of the first turn was not noted.
    let mut desk = desk_with(cx, |meta| {
        for tree in ["1", "2"] {
            meta.begin_turn(false);
            let dir = meta.cwd.clone();
            meta.note_before(&dir, tree.into());
        }
        let dir = meta.cwd.clone();
        meta.end_turn(&dir, "3".into());
    });
    desk.act(|view, window, cx| view.reject(None, window, cx));
    let said = desk.said.borrow().clone();
    assert!(said.len() == 1 && said[0].contains(UNKNOWN), "{said:?}");
    assert!(std::fs::read_to_string(desk.dir.join("a.txt")).unwrap().contains("changed 5"));
}

#[gpui_kit::test]
fn a_viewed_file_is_folded_until_it_changes(cx: &mut TestAppContext) {
    let mut desk = desk(cx);
    desk.keys("v");
    let viewed = |desk: &mut Desk| desk.act(|view, _, _| view.review.viewed.len());
    assert_eq!(viewed(&mut desk), 1);
    assert_eq!(desk.pane(|pane, _| pane.active_file().cloned()), Some("b.txt".into()));
    std::fs::write(desk.dir.join("a.txt"), numbered(|n| (n == 6).then(|| "x".into()))).unwrap();
    desk.act(|view, _, cx| view.refresh(cx));
    assert_eq!(viewed(&mut desk), 0);
}
