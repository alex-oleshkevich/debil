//! The editor in a window without a screen. Run with `cargo test -p debil --features driver`.

use crate::editor::EditorView;
use crate::model::Model;
use crate::next_edit::NextEdit;
use crate::shell::{Shell, confirm};
use debil_core::doings::Doing;
use debil_core::store::Store;
use gpui_kit::component::{Root, WindowExt as _};
// Not everything: `test` of the kit would take the place of the usual one.
use gpui_kit::{AppContext as _, Context, Entity, TestAppContext, VisualTestContext, Window};
use std::path::{Path, PathBuf};
use std::time::Duration;

struct Desk<'a> {
    view: Entity<EditorView>,
    cx: &'a mut VisualTestContext,
    dir: PathBuf,
    _folder: tempfile::TempDir,
}

/// An editor for a folder with one file.
fn desk<'a>(name: &str, text: &str, cx: &'a mut TestAppContext) -> Desk<'a> {
    cx.executor().allow_parking();
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().canonicalize().unwrap().join("project");
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join(name), text).unwrap();
    let store = Store::open(folder.path().join("data")).unwrap();
    let config = folder.path().join("config");
    let model = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::keys::bind(&Default::default(), cx);
        cx.new(|cx| Model::new(store, config, cx))
    });
    let mut view = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| EditorView::new(model, None, false, window, cx));
        view = Some(editor.clone());
        Root::new(editor, window, cx)
    });
    let mut desk = Desk {
        view: view.unwrap(),
        cx,
        dir: dir.clone(),
        _folder: folder,
    };
    desk.act(|view, _, cx| view.set_folders(vec![dir], cx));
    desk.open(name);
    desk
}

impl Desk<'_> {
    fn act<R>(
        &mut self,
        f: impl FnOnce(&mut EditorView, &mut Window, &mut Context<EditorView>) -> R,
    ) -> R {
        let done = self.view.update_in(self.cx, f);
        self.settle();
        done
    }

    fn settle(&mut self) {
        self.cx.run_until_parked();
    }

    fn open(&mut self, name: &str) {
        let path = self.dir.join(name);
        self.act(|view, window, cx| view.open_file(path, None, window, cx));
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(&crate::keys::pressed(keys));
        self.settle();
    }

    fn text(&mut self) -> String {
        self.act(|view, _, cx| view.open[view.active].editor.read(cx).value().to_string())
    }

    fn cursor(&mut self) -> usize {
        self.act(|view, _, cx| view.open[view.active].editor.read(cx).cursor())
    }

    fn put_cursor(&mut self, at: usize) {
        self.act(|view, _, cx| {
            let editor = view.open[view.active].editor.clone();
            editor.update(cx, |editor, cx| editor.set_selected_range(at..at, cx));
        });
    }

    fn write(&self, name: &str, text: &str) {
        // The time on disk has to differ.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(self.dir.join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap()
    }

    fn code(&mut self, old: &str, new: &str) {
        let (text, path) = (self.text(), self.dir.join("a.rs"));
        let start = text.find(old).unwrap();
        let place = (text, start..start + old.len());
        self.act(|view, window, cx| {
            view.put_code(Path::new(&path), place, new.into(), None, window, cx)
        });
    }
}

#[gpui_kit::test]
fn a_newer_file_keeps_place_and_undo(cx: &mut TestAppContext) {
    let mut desk = desk("a.rs", "one\r\ntwo\r\nthree\r\n", cx);
    assert_eq!(desk.text(), "one\ntwo\nthree\n");
    desk.put_cursor(5);
    desk.write("a.rs", "one\r\ntwo\r\nthree\r\nfour\r\n");
    desk.act(|view, window, cx| view.reload(window, cx));
    assert_eq!(desk.text(), "one\ntwo\nthree\nfour\n");
    assert_eq!(desk.cursor(), 5);
    assert!(!desk.act(|view, _, _| view.open[0].dirty));
    desk.keys("ctrl-z");
    assert_eq!(desk.text(), "one\ntwo\nthree\n");
    assert!(desk.act(|view, _, _| view.open[0].dirty));
    desk.keys("ctrl-s");
    assert_eq!(desk.read("a.rs"), "one\r\ntwo\r\nthree\r\n");
    std::fs::remove_file(desk.dir.join("a.rs")).unwrap();
    desk.act(|view, window, cx| view.reload(window, cx));
    assert!(desk.act(|view, _, _| view.open[0].gone));
}

#[gpui_kit::test]
fn a_change_on_disk_is_not_overwritten_unasked(cx: &mut TestAppContext) {
    let mut desk = desk("a.rs", "one\n", cx);
    desk.cx.simulate_input("x");
    desk.write("a.rs", "theirs\n");
    desk.act(|view, window, cx| view.reload(window, cx));
    assert_eq!(desk.text(), "xone\n");
    desk.keys("ctrl-s");
    assert_eq!(desk.read("a.rs"), "theirs\n");
}

#[gpui_kit::test]
fn new_code_waits_for_a_decision(cx: &mut TestAppContext) {
    let start = "fn a() {\n    1\n}\n";
    let mut desk = desk("a.rs", start, cx);
    desk.code("    1\n", "    2\n    3\n");
    assert!(desk.act(|view, _, _| view.decides()));
    // It moves along with what is typed above it.
    desk.put_cursor(0);
    desk.cx.simulate_input("//");
    desk.keys("ctrl-shift-backspace");
    assert_eq!(desk.text(), format!("//{start}"));
    assert!(!desk.act(|view, _, _| view.decides()));
    desk.code("    1\n", "    2\n");
    desk.keys("ctrl-enter");
    assert_eq!(desk.text(), "//fn a() {\n    2\n}\n");
    assert!(!desk.act(|view, _, _| view.decides()));
    // Undone by hand there is nothing left to decide.
    desk.code("    2\n", "    4\n");
    desk.keys("ctrl-z");
    assert!(!desk.act(|view, _, _| view.decides()));
}

#[gpui_kit::test]
fn tab_goes_to_the_edit_first(cx: &mut TestAppContext) {
    let text = "a(1)\nb\nc\na()\n";
    let mut desk = desk("a.rs", text, cx);
    let path = desk.dir.join("a.rs");
    let offer = |desk: &mut Desk| {
        let next = NextEdit::new("a.rs", path.clone(), text.into(), (9..12, "a(2)".into()));
        desk.act(|view, _, cx| view.offer(next, cx));
    };
    offer(&mut desk);
    desk.keys("tab");
    assert_eq!((desk.cursor(), desk.text()), (9, text.into()));
    desk.keys("tab");
    assert_eq!(desk.text(), "a(1)\nb\nc\na(2)\n");
    desk.keys("ctrl-z");
    offer(&mut desk);
    // The offer belongs to the place it was asked at.
    desk.put_cursor(2);
    desk.keys("tab");
    assert_ne!(desk.text(), "a(1)\nb\nc\na(2)\n");
    assert!(desk.act(|view, _, _| view.next.is_none()));
}

#[gpui_kit::test]
fn text_is_found_in_a_page(cx: &mut TestAppContext) {
    let mut desk = desk("a.md", "# Word\n\nOne *word* and\n\n- another WORD\n", cx);
    desk.act(|view, window, cx| {
        view.open[0].preview = true;
        view.focus_file(window, cx);
        cx.notify();
    });
    desk.keys("ctrl-f");
    desk.cx.simulate_input("word");
    desk.settle();
    let bar = desk.act(|view, _, _| view.find_bar(&view.open[0])).unwrap();
    let at = |desk: &mut Desk| desk.cx.read(|cx| (bar.read(cx).count(), bar.read(cx).at()));
    assert_eq!(at(&mut desk), (3, 0));
    desk.keys("enter");
    assert_eq!(at(&mut desk), (3, 1));
    desk.keys("shift-enter shift-enter");
    assert_eq!(at(&mut desk), (3, 2));
    desk.keys("escape");
    assert!(desk.act(|view, _, _| view.find_bar(&view.open[0]).is_none()));
}

#[gpui_kit::test]
fn an_open_file_follows_its_new_name(cx: &mut TestAppContext) {
    let mut desk = desk("a.rs", "one\n", cx);
    let (from, to) = (desk.dir.join("a.rs"), desk.dir.join("new/b.rs"));
    // Edits that are not saved stay where they are.
    desk.cx.simulate_input("x");
    let (old, new) = (from.clone(), to.clone());
    desk.act(|view, window, cx| view.move_file(old, new, window, cx));
    assert!(from.exists());
    desk.keys("ctrl-s");
    let model = desk.act(|view, _, _| view.model.clone());
    let told = model.read_with(desk.cx, |model, _| {
        let edited = |d: &Doing| matches!(d, Doing::Edited(path, _) if *path == from);
        model.did.iter().any(edited)
    });
    assert!(told, "agents hear of what was saved");
    let new = to.clone();
    desk.act(|view, window, cx| view.move_file(from.clone(), new, window, cx));
    assert_eq!(desk.read("new/b.rs"), "xone\n");
    let open = desk.act(|view, _, _| view.open.iter().map(|f| f.path.clone()).collect::<Vec<_>>());
    assert_eq!(open, [to]);
}

/// The keyboard is where it was before a dialog came, not at the window as a whole.
#[gpui_kit::test]
fn a_dialog_gives_the_keyboard_back(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let folder = tempfile::tempdir().unwrap();
    let store = Store::open(folder.path().join("data")).unwrap();
    let config = folder.path().join("config");
    let model = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::keys::bind(&Default::default(), cx);
        cx.new(|cx| Model::new(store, config, cx))
    });
    let mut home = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| Shell::new(model, None, window, cx));
        home = Some(shell.read(cx).home.clone());
        Root::new(shell, window, cx)
    });
    let home = home.unwrap();
    cx.update(|window, cx| {
        let composer = home.read(cx).composer.clone();
        composer.update(cx, |composer, cx| composer.focus(window, cx));
    });
    cx.run_until_parked();
    let before = cx.update(|window, cx| window.focused(cx));
    assert!(before.is_some());
    cx.update(|window, cx| confirm("Delete it?", "", "Delete", window, cx, |_, _| ()));
    cx.run_until_parked();
    assert_ne!(cx.update(|window, cx| window.focused(cx)), before);
    cx.simulate_keystrokes("escape");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(cx.update(|window, cx| window.focused(cx)), before);
    // The same for a picture, twice: the keyboard is in it, so that it can be closed.
    let picture = folder.path().join("a.png");
    image::RgbaImage::from_pixel(30, 20, image::Rgba([255, 0, 0, 255]))
        .save(&picture)
        .unwrap();
    for _ in 0..2 {
        let source = crate::picture::Source::File(picture.clone());
        cx.update(|window, cx| crate::picture::enlarge(source, window, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
        assert_eq!(cx.update(|window, cx| window.focused(cx)), before);
    }
}
