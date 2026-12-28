//! How the debugger sits in the editor.

use super::{DebugPanel, Dots, Wish, edit_point, gutter_menu};
use crate::editor::{Around, EditorView, SAVING};
use crate::pane::Kind;
use crate::terminal::ToChat;
use debil_core::event::Level;
use debil_core::debug::{Point as Breakpoint, State, Step};
use gpui_kit::component::input::{EditorState, GutterColumn, InputHitArea, Position};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// The line, from 0, whose place for breakpoints is under the pointer.
fn gutter_row(editor: &EditorState, position: Point<Pixels>) -> Option<usize> {
    let hit = editor.hit_test(position)?;
    match hit.area {
        // This one folds the code.
        InputHitArea::Gutter {
            column: Some(GutterColumn::FoldIcons),
            ..
        } => None,
        InputHitArea::Gutter { .. } => hit.row.filter(|_| !hit.spacer),
        _ => None,
    }
}

impl EditorView {
    pub(crate) fn debug_panel(
        model: &Entity<crate::model::Model>,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<DebugPanel>, Subscription) {
        let view = cx.weak_entity();
        // Later, since the panel may be busy telling this.
        let ask = move |wish: Wish, window: &mut Window, cx: &mut App| {
            let view = view.clone();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |this, cx| this.debug_wish(wish, window, cx));
            });
        };
        let view = cx.weak_entity();
        let to_chat: ToChat = Rc::new(move |text, window, cx| {
            let _ = view.update(cx, |this, cx| this.send_to_chat(text, window, cx));
        });
        let model = model.clone();
        let panel = cx.new(|cx| DebugPanel::new(model, compact, ask, to_chat, window, cx));
        let changed = cx.observe(&panel, |this, _, cx| this.show_points(cx));
        (panel, changed)
    }

    fn debug_wish(&mut self, wish: Wish, window: &mut Window, cx: &mut Context<Self>) {
        match wish {
            Wish::Start => self.start_debug(window, cx),
            // An agent may use the debugger while the person types in another file.
            Wish::Stand(path, line) if self.debug_open && !self.is_typing(window, cx) => {
                let at = window.focused(cx);
                let mut files = (self.open.iter())
                    .flat_map(|file| [file.editor.focus_handle(cx), file.focus.clone()]);
                self.quiet = at.is_some_and(|at| at != self.focus && !files.any(|file| file == at));
                self.open_file(path, Some(line), window, cx);
                self.quiet = false;
            }
            Wish::Stand(..) => {}
            Wish::Show(path, line) => self.open_file(path, Some(line), window, cx),
            Wish::Look => {
                self.show_debugger(true, cx);
                self.tell(Around::Offer(Kind::Debugger), cx);
            }
            Wish::Close => self.show_debugger(false, cx),
            Wish::Test(command) => self.run_tests(command, false, window, cx),
            Wish::Debug(command) => {
                self.debug.update(cx, |panel, cx| panel.set_command(command, window, cx));
                self.start_debug(window, cx);
            }
        }
    }

    fn is_typing(&self, window: &Window, cx: &App) -> bool {
        let file = self.open.get(self.active).filter(|file| file.dirty);
        file.is_some_and(|file| file.editor.focus_handle(cx).is_focused(window))
    }

    pub fn show_debugger(&mut self, on: bool, cx: &mut Context<Self>) {
        self.debug_open = on;
        if on {
            self.terminal_open = false;
            self.debug.update(cx, |panel, cx| panel.find_targets(cx));
        }
        cx.notify();
    }

    /// Tells the panels beside a session. The IDE view has everything in itself.
    pub(crate) fn tell(&self, what: Around, cx: &mut Context<Self>) {
        if self.compact {
            cx.emit(what);
        }
    }

    pub(crate) fn show_tests(&mut self, on: bool, cx: &mut Context<Self>) {
        if on {
            self.debug.update(cx, |panel, cx| panel.show_tests(true, cx));
            self.tell(Around::Open(Kind::Tests), cx);
        }
        self.show_debugger(on, cx);
    }

    /// Saves the files and runs what the panel names.
    pub(crate) fn start_debug(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_debugger(true, cx);
        self.debug.update(cx, |panel, cx| panel.show_tests(false, cx));
        self.tell(Around::Open(Kind::Debugger), cx);
        self.once_saved(window, cx, |this, window, cx| {
            let near = this.near(cx);
            this.debug.update(cx, |panel, cx| panel.start(near, window, cx))
        });
    }

    pub(crate) fn run_tests(
        &mut self,
        command: String,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_tests(true, cx);
        self.once_saved(window, cx, move |this, window, cx| {
            let tests = this.debug.read(cx).tests().clone();
            tests.update(cx, |tests, cx| {
                if shown {
                    tests.set_command(command.clone(), window, cx);
                }
                tests.run(command, cx)
            })
        });
    }

    fn once_saved(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.save_all(window, cx);
        self._debug = cx.spawn_in(window, async move |this, cx| {
            while this.update(cx, |this, _| this.saving()).unwrap_or(false) {
                cx.background_executor().timer(SAVING).await;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if this.open.iter().any(|file| file.dirty) {
                    let text = "Nothing was started, because not all files are saved.";
                    return this.say(Level::Warning, text, cx);
                }
                let Some(root) = this.root.clone() else {
                    return;
                };
                this.debug.update(cx, |panel, cx| panel.set_folder(root, window, cx));
                then(this, window, cx);
            });
        });
        cx.notify();
    }

    /// The key that starts also goes on.
    pub(crate) fn start_or_go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.debug.read(cx).look().state {
            State::Off => self.start_debug(window, cx),
            State::Paused => self.step_debug(Step::Continue, cx),
            _ => {}
        }
    }

    pub(crate) fn step_debug(&mut self, step: Step, cx: &mut Context<Self>) {
        self.debug.update(cx, |panel, cx| match panel.look().is_on() {
            true => panel.step(step, cx),
            false => cx.propagate(),
        });
    }

    /// The open file and the line of the cursor.
    fn near(&self, cx: &App) -> Option<(PathBuf, u32)> {
        let file = self.open.get(self.active).filter(|f| f.other.is_none())?;
        Some((file.path.clone(), file.editor.read(cx).cursor_position().line + 1))
    }

    /// Tells the panel which folder and file this is about.
    pub(crate) fn sync_debug(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let near = self.near(cx).filter(|_| self.debug_open);
        let panel = self.debug.clone();
        window.defer(cx, move |window, cx| {
            panel.update(cx, |panel, cx| {
                panel.set_folder(root, window, cx);
                if near.is_some() {
                    panel.set_near(near, cx);
                }
            })
        });
    }

    /// Brings the marks beside the lines up to date.
    pub(crate) fn show_points(&self, cx: &mut Context<Self>) {
        let hub = self.model.read(cx).debugger.clone();
        for file in &self.open {
            if file.dots.refresh(&hub, self.root.as_deref()) {
                file.editor.update(cx, |_, cx| cx.notify());
            }
            let values = self.debug.read(cx).beside(&file.path, &file.seen);
            if file.beside.set(values) {
                file.editor.update(cx, |editor, cx| editor.refresh(cx));
            }
        }
        cx.notify();
    }

    pub(crate) fn over_gutter(
        &self,
        path: &Path,
        position: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.open.iter().find(|file| file.path == path) else {
            return;
        };
        let row = position.and_then(|at| gutter_row(file.editor.read(cx), at));
        if file.dots.hover(row) {
            file.editor.update(cx, |_, cx| cx.notify());
        }
    }

    /// Whether a click was for the breakpoints.
    pub(crate) fn press_gutter(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(file) = self.open.get(self.active).filter(|f| f.dots.takes()) else {
            return false;
        };
        let Some(row) = gutter_row(file.editor.read(cx), event.position) else {
            return false;
        };
        match event.button {
            MouseButton::Left => {
                let hub = self.model.read(cx).debugger.clone();
                hub.toggle(&file.path, file.dots.asked(row as u32 + 1));
                true
            }
            MouseButton::Right => {
                // The menu is about the line of the cursor.
                file.editor.update(cx, |editor, cx| {
                    editor.set_cursor_position(Position::new(row as u32, 0), window, cx)
                });
                false
            }
            _ => false,
        }
    }

    fn at_cursor(&self, cx: &App) -> Option<(&Path, u32)> {
        let file = self.open.get(self.active)?;
        let file = file.other.is_none().then_some(file)?;
        let line = file.editor.read(cx).cursor_position().line + 1;
        file.dots.takes().then(|| (&*file.path, file.dots.asked(line)))
    }

    pub(crate) fn toggle_point(&mut self, cx: &mut Context<Self>) {
        if let Some((file, line)) = self.at_cursor(cx) {
            self.model.read(cx).debugger.toggle(file, line);
        }
    }

    pub(crate) fn switch_point(&mut self, cx: &mut Context<Self>) {
        if let Some((file, line)) = self.at_cursor(cx) {
            let hub = &self.model.read(cx).debugger;
            let mut points = hub.points(file);
            for point in points.iter_mut().filter(|p| p.line == line) {
                point.off = !point.off;
            }
            hub.set_points(file, points);
        }
    }

    pub(crate) fn change_point(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((file, line)) = self.at_cursor(cx) {
            let (hub, file) = (self.model.read(cx).debugger.clone(), file.to_owned());
            edit_point(hub, file, line, window, cx);
        }
    }
}

/// The menu of a right click beside the text, if that is where it was.
pub fn menu_beside(
    menu: NativeMenu,
    hub: &Arc<debil_core::debug::Hub>,
    path: &Path,
    dots: &Dots,
    editor: &Entity<EditorState>,
    window: &Window,
    cx: &App,
) -> Result<NativeMenu, NativeMenu> {
    let row = gutter_row(editor.read(cx), window.mouse_position());
    let Some(row) = row.filter(|_| debil_core::debug::takes_points(path)) else {
        return Err(menu);
    };
    let points: Vec<Breakpoint> = hub.points(path);
    let point = points.iter().find(|p| p.line == dots.asked(row as u32 + 1));
    Ok(gutter_menu(menu, point))
}
