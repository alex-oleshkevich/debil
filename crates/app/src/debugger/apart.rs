//! The tests as a panel of their own beside a session. The editor of the session runs them.

use super::DebugPanel;
use super::{PauseDebug, RestartDebug, RunTests, StartDebug, StepInto, StepOut, StepOver, StopDebug};
use crate::editor::EditorView;
use debil_core::debug::Step;
use gpui_kit::*;

/// The tests, or the debugger with its console.
pub struct Apart {
    files: Entity<EditorView>,
    debug: Entity<DebugPanel>,
    tests: bool,
    _changed: Subscription,
}

impl Apart {
    pub fn new(files: Entity<EditorView>, tests: bool, cx: &mut Context<Self>) -> Self {
        let debug = files.read(cx).debug.clone();
        let changed = cx.observe(&debug, |_, _, cx| cx.notify());
        Self {
            files,
            debug,
            tests,
            _changed: changed,
        }
    }
}

impl Render for Apart {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The panel of the files does the same, but may not be on screen.
        self.files
            .update(cx, |files, cx| files.sync_debug(window, cx));
        let page = match self.tests {
            true => self.debug.update(cx, |debug, cx| debug.tests_page(cx)),
            false => self.debug.clone().into_any_element(),
        };
        let page = div().size_full().key_context("Files").child(page);
        debug_keys(page, self.files.downgrade())
    }
}

/// The keys of the debugger and the tests, in the editor and in their own panels.
pub fn debug_keys(part: Div, view: WeakEntity<EditorView>) -> Div {
    fn on<A: Action>(
        view: &WeakEntity<EditorView>,
        run: impl Fn(&mut EditorView, &mut Window, &mut Context<EditorView>) + 'static,
    ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        let view = view.clone();
        move |_, window, cx| {
            let _ = view.update(cx, |this, cx| run(this, window, cx));
        }
    }
    let step = |step: Step| {
        move |this: &mut EditorView, _: &mut Window, cx: &mut Context<EditorView>| {
            this.step_debug(step, cx)
        }
    };
    part.on_action(on::<StartDebug>(&view, |this, window, cx| {
        this.start_or_go_on(window, cx)
    }))
    .on_action(on::<RunTests>(&view, |this, window, cx| {
        this.show_tests(true, cx);
        let tests = this.debug.read(cx).tests().clone();
        tests.update(cx, |tests, cx| tests.start(window, cx));
    }))
    .on_action(on::<StopDebug>(&view, |this, _, cx| {
        this.debug.update(cx, |panel, cx| panel.stop(cx))
    }))
    .on_action(on::<RestartDebug>(&view, |this, window, cx| {
        this.debug
            .update(cx, |panel, cx| panel.keep_command(window, cx));
        this.start_debug(window, cx)
    }))
    .on_action(on::<PauseDebug>(&view, step(Step::Pause)))
    .on_action(on::<StepOver>(&view, step(Step::Over)))
    .on_action(on::<StepInto>(&view, step(Step::Into)))
    .on_action(on::<StepOut>(&view, step(Step::Out)))
}
