//! What to run, where the program stands, what its variables hold, and what it prints.

use super::testing::TestPanel;
use super::point::{about, edit_point};
use super::values::{self, Found, Row};
use super::{PauseDebug, RestartDebug, StartDebug, StepInto, StepOut, StepOver, StopDebug};
use crate::model::Model;
use crate::question::prompt_text;
use crate::terminal::{Terminal, ToChat};
use crate::theme::{HEADER, palette, scaled};
use crate::ui::{busy, quiet, tip, visible};
use debil_core::debug::plan::Target;
use debil_core::debug::{
    Frame, Hub, Look, Points, State, Step, Variable, Voice, is_block, targets,
};
use debil_core::event::Level;
use debil_core::host;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    h_flex, v_flex,
};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// A program that prints a lot does not draw the window each time.
const PACE: Duration = Duration::from_millis(40);
/// From one line to the next the old values stay, so that nothing flickers.
const LINGER: Duration = Duration::from_millis(300);

/// What the panel asks of the editor around it.
pub enum Wish {
    /// Files are saved first.
    Start,
    Show(PathBuf, u32),
    /// The program stands there now.
    Stand(PathBuf, u32),
    Look,
    Close,
    /// Runs the tests of this command, once the files are saved.
    Test(String),
    Debug(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Tests,
    Frames,
    Console,
}

type Ask = Rc<dyn Fn(Wish, &mut Window, &mut App)>;

pub struct DebugPanel {
    model: Entity<Model>,
    /// Beside a session the tests have a panel of their own.
    apart: bool,
    hub: Arc<Hub>,
    folder: Option<PathBuf>,
    /// The command of the last time stands there, or stood.
    recalled_command: bool,
    /// What there is to run is being looked for.
    looking: bool,
    ask: Ask,
    command: Entity<InputState>,
    targets: Vec<Target>,
    /// The file and the line that the list of targets is for.
    near: Option<(PathBuf, u32)>,
    look: Look,
    points: Points,
    found: Found,
    /// What a person opened or closed among the variables.
    open: HashMap<String, bool>,
    /// The values of the stop before, to tell what is new.
    before: HashMap<String, String>,
    tab: Tab,
    tests: Entity<TestPanel>,
    points_open: bool,
    /// Worked out once, and gone at the next stop.
    asked: Option<String>,
    watch: Entity<InputState>,
    console: Entity<Terminal>,
    seen: (u64, u64),
    line: Entity<InputState>,
    /// What was typed there, and which of it is shown again.
    typed: Vec<String>,
    recalled: usize,
    _read: Task<()>,
    _targets: Task<()>,
    _watch: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl DebugPanel {
    pub fn new(
        model: Entity<Model>,
        apart: bool,
        ask: impl Fn(Wish, &mut Window, &mut App) + 'static,
        to_chat: ToChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hub = model.read(cx).debugger.clone();
        let ask: Ask = Rc::new(ask);
        let tests = {
            let (model, ask, to_chat) = (model.clone(), ask.clone(), to_chat.clone());
            cx.new(|cx| TestPanel::new(model, ask, to_chat, window, cx))
        };
        let mut line = |hint: &'static str| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let command = line("Such as python app.py, or cargo run");
        let watch = line("Evaluate an expression, or add a watch");
        let typed = line("Work out an expression");
        let subscriptions = vec![
            cx.observe(&tests, |_, _, cx| cx.notify()),
            cx.subscribe_in(&command, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    (this.ask.clone())(Wish::Start, window, cx);
                }
            }),
            cx.subscribe_in(&watch, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let text = input.read(cx).value().trim().to_owned();
                    if this.look.state == State::Paused && !text.is_empty() {
                        this.asked = Some(text);
                        return this.read(cx);
                    }
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                    this.watch_for(text, cx);
                }
            }),
            cx.subscribe_in(&typed, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let text = input.read(cx).value().trim().to_owned();
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                    this.enter(text, cx);
                }
            }),
        ];
        let mut changes = hub.watch();
        let task = cx.spawn_in(window, async move |this, cx| {
            while changes.changed().await.is_ok() {
                let done = this.update_in(cx, |this, window, cx| this.refresh(window, cx));
                if done.is_err() {
                    return;
                }
                cx.background_executor().timer(PACE).await;
            }
        });
        let console = {
            let model = model.clone();
            cx.new(|cx| Terminal::still(PathBuf::new(), model, to_chat, cx))
        };
        Self {
            model,
            apart,
            hub,
            folder: None,
            recalled_command: false,
            looking: false,
            ask,
            command,
            targets: vec![],
            near: None,
            look: Look::default(),
            points: Points::default(),
            found: Found::default(),
            open: HashMap::new(),
            before: HashMap::new(),
            tab: Tab::Frames,
            tests,
            points_open: true,
            asked: None,
            watch,
            console,
            seen: (0, 0),
            line: typed,
            typed: vec![],
            recalled: 0,
            _read: Task::ready(()),
            _targets: Task::ready(()),
            _watch: task,
            _subscriptions: subscriptions,
        }
    }

    pub fn tests(&self) -> &Entity<TestPanel> {
        &self.tests
    }

    pub fn shows_tests(&self) -> bool {
        self.tab == Tab::Tests
    }

    pub fn show_tests(&mut self, on: bool, cx: &mut Context<Self>) {
        self.tab = match on {
            // They are not one of its tabs then.
            true if self.apart => self.tab,
            true => Tab::Tests,
            false => Tab::Frames,
        };
        cx.notify();
    }

    pub fn look(&self) -> &Look {
        &self.look
    }

    pub fn set_folder(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.folder.as_ref() == Some(&folder) {
            return;
        }
        self.recalled_command = false;
        self.command
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.tests.update(cx, |tests, cx| tests.set_folder(folder.clone(), window, cx));
        self.folder = Some(folder);
        (self.targets, self.near) = (vec![], None);
        (self.look, self.found) = (Look::default(), Found::default());
        self._read = Task::ready(());
        self.before.clear();
        self.refresh(window, cx);
        self.find_targets(cx);
    }

    pub fn set_command(&mut self, command: String, window: &mut Window, cx: &mut Context<Self>) {
        self.command
            .update(cx, |input, cx| input.set_value(command, window, cx));
    }

    /// The file that is open, whose tests can be run.
    pub fn set_near(&mut self, near: Option<(PathBuf, u32)>, cx: &mut Context<Self>) {
        if self.near != near {
            self.near = near;
            self.find_targets(cx);
        }
    }

    pub fn find_targets(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let near = self.near.clone();
        self._targets = cx.spawn(async move |this, cx| {
            // The cursor may go on.
            cx.background_executor().timer(LINGER).await;
            let work = cx.background_spawn(async move {
                targets(&folder, near.as_ref())
            });
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.targets = found.unwrap_or_else(|error| {
                    log::warn!("what can be run was not found: {error:#}");
                    vec![]
                });
                this.tests.update(cx, |tests, _| tests.set_targets(&this.targets));
                cx.notify();
            });
        });
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        // A server may say only later what was run there.
        if !self.recalled_command
            && let Some(command) = self.hub.command(&folder)
        {
            self.recalled_command = true;
            if self.command.read(cx).value().is_empty() {
                self.command
                    .update(cx, |input, cx| input.set_value(command, window, cx));
            }
        }
        let look = self.hub.look(&folder);
        self.points = self.hub.points_in(&folder);
        let (seen, fresh, news) = self.hub.news(&folder, self.seen);
        self.seen = seen;
        if fresh || !news.is_empty() {
            self.console.update(cx, |console, cx| {
                if fresh {
                    console.clear();
                }
                for (voice, text) in news {
                    match voice {
                        Voice::Output => console.feed(&text),
                        Voice::Error => console.feed(&format!("\x1b[31m{text}\x1b[39m")),
                        Voice::Debugger => console.feed(&format!("\x1b[90m{text}\x1b[39m")),
                        Voice::Typed => console.feed(&format!("\x1b[34m› {text}\x1b[39m")),
                    }
                }
                cx.notify();
            });
        }
        let at = |look: &Look| (look.state == State::Paused, look.stops, look.frame);
        let (was, is) = (at(&self.look), at(&look));
        let began = look.is_on() && !self.look.is_on();
        let failed = look.error.is_some() && self.look.error != look.error;
        let ended = !look.is_on() && self.look.is_on() && look.error.is_none();
        self.look = look;
        if began || failed {
            self.tab = Tab::Frames;
            (self.ask.clone())(Wish::Look, window, cx);
        } else if ended {
            self.tab = Tab::Console;
        }
        if was != is {
            if is.0 {
                if was.1 != is.1 {
                    let all = self.found.rows.iter().chain(&self.found.watched);
                    let values = all.map(|r| (r.key.clone(), r.variable.value.clone()));
                    self.before = values.collect();
                    self.asked = None;
                }
                self.read(cx);
                if let Some(frame) = self.frame()
                    && let Some(path) = frame.path.clone()
                {
                    let line = frame.line;
                    (self.ask.clone())(Wish::Stand(path, line), window, cx);
                }
            } else {
                self._read = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(LINGER).await;
                    let _ = this.update(cx, |this, cx| {
                        this.found = Found::default();
                        cx.notify();
                    });
                });
            }
        }
        cx.notify();
    }

    fn frame(&self) -> Option<&Frame> {
        let id = self.look.frame?;
        self.look.frames.iter().find(|frame| frame.id == id)
    }

    /// What to show at the ends of the lines of a file.
    pub fn beside(&self, path: &Path, text: &str) -> Vec<(usize, String)> {
        let frame = self.frame().filter(|_| self.look.state == State::Paused);
        let Some(frame) = frame.filter(|frame| frame.path.as_deref() == Some(path)) else {
            return vec![];
        };
        let mut inner = true;
        let local = self.found.rows.iter().take_while(|row| {
            let here = inner;
            inner &= !row.group || is_block(&row.variable.name);
            here || !row.group
        });
        let local = local.filter(|row| row.depth == 1 && !row.group && !row.wrong);
        let local: Vec<_> =
            local.map(|row| (&*row.variable.name, &*row.variable.value)).collect();
        values::beside(text, frame.line as usize, &local)
    }

    /// Reads the variables of the call that is looked at.
    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone().filter(|_| self.look.state == State::Paused) else {
            return;
        };
        let (hub, open) = (self.hub.clone(), self.open.clone());
        let mut watched = hub.watched(&folder);
        if let Some(asked) = &self.asked {
            watched.retain(|text| text != asked);
            watched.insert(0, asked.clone());
        }
        let runtime = &self.model.read(cx).runtime;
        let found = runtime
            .run(move || async move { values::read(hub, &folder, open, watched).await });
        self._read = cx.spawn(async move |this, cx| {
            let Ok(found) = found.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.found = found;
                cx.notify();
            });
        });
    }

    fn watch_for(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone().filter(|_| !text.is_empty()) else {
            return;
        };
        if self.asked.as_ref() == Some(&text) {
            self.asked = None;
        }
        let mut watched = self.hub.watched(&folder);
        if !watched.contains(&text) {
            watched.push(text);
            self.hub.watch_for(&folder, watched);
        }
        self.read(cx);
        cx.notify();
    }

    fn forget(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(folder) = &self.folder else {
            return;
        };
        if self.asked.as_deref() == Some(text) {
            self.asked = None;
            return self.read(cx);
        }
        let mut watched = self.hub.watched(folder);
        watched.retain(|w| w != text);
        self.hub.watch_for(folder, watched);
        self.read(cx);
        cx.notify();
    }

    fn enter(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone().filter(|_| !text.is_empty()) else {
            return;
        };
        self.typed.retain(|before| *before != text);
        self.typed.push(text.clone());
        self.recalled = self.typed.len();
        let hub = self.hub.clone();
        let done = self.model.read(cx).runtime.run(move || async move {
            hub.typed(&folder, &text).await;
        });
        cx.spawn(async move |this, cx| {
            let _ = done.await;
            // It may have changed a variable.
            let _ = this.update(cx, |this, cx| this.read(cx));
        })
        .detach();
    }

    fn recall(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.typed.len();
        self.recalled = match back {
            true => self.recalled.saturating_sub(1),
            false => (self.recalled + 1).min(last),
        };
        let text = self.typed.get(self.recalled).cloned().unwrap_or_default();
        self.line.update(cx, |line, cx| {
            line.set_value(text, window, cx);
            let end = line.value().len();
            line.set_selected_range(end..end, cx);
        });
    }

    fn say(&self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        self.model
            .update(cx, |model, cx| model.message(Level::Warning, text, cx));
    }

    /// To start again is about the program that runs, which an agent may have chosen.
    pub fn keep_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.look.is_on() {
            self.set_command(self.look.command.clone(), window, cx);
        }
    }

    /// Runs what the line says. Files are saved by now.
    pub fn start(
        &mut self,
        near: Option<(PathBuf, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        if self.looking {
            return;
        }
        let command = self.command.read(cx).value().trim().to_owned();
        if !command.is_empty() {
            return self.run(command, cx);
        }
        // The list may be that of another file, or not there yet.
        let found = cx.background_spawn({
            let folder = folder.clone();
            async move {
                targets(&folder, near.as_ref())
            }
        });
        self.looking = true;
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.looking = false;
                // Something may have been typed or started meanwhile.
                let typed = !this.command.read(cx).value().trim().is_empty();
                if this.folder.as_ref() != Some(&folder) || typed || this.look.is_on() {
                    return;
                }
                match found.map(|found| found.into_iter().next()) {
                    Ok(Some(first)) => {
                        this.set_command(first.command.clone(), window, cx);
                        this.run(first.command, cx);
                    }
                    Ok(None) => {
                        this.command.focus_handle(cx).focus(window, cx);
                        this.say("Type what to run, such as python app.py.", cx);
                    }
                    Err(error) => this.say(format!("{error:#}"), cx),
                }
            });
        })
        .detach();
    }

    fn run(&mut self, command: String, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let hub = self.hub.clone();
        let done = self
            .model
            .read(cx)
            .runtime
            .run(move || async move { hub.start(&folder, &command, None).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Err(error)) = done.await {
                let _ = this.update(cx, |this, cx| this.say(format!("{error:#}"), cx));
            }
        })
        .detach();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = self.folder.clone() {
            let hub = self.hub.clone();
            let runtime = &self.model.read(cx).runtime;
            drop(runtime.run(move || async move { hub.stop(&folder).await }));
        }
    }

    pub fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        if let Some(folder) = &self.folder
            && let Err(error) = self.hub.step(folder, step)
        {
            self.say(format!("{error:#}"), cx);
        }
    }

    fn change(&mut self, variable: Variable, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        // Its number means nothing in another folder or after the next step.
        let asked = (self.folder.clone(), self.look.stops, self.look.state);
        prompt_text(
            format!("New value of {}", visible(&variable.name)),
            "An expression in the language of the program",
            "Change",
            variable.value.clone(),
            window,
            cx,
            move |text, _, cx| {
                let variable = variable.clone();
                let _ = view.update(cx, |this, cx| {
                    if (this.folder.clone(), this.look.stops, this.look.state) != asked {
                        return this.say("It was not changed, because the program went on.", cx);
                    }
                    let Some(folder) = this.folder.clone() else {
                        return;
                    };
                    let hub = this.hub.clone();
                    let runtime = &this.model.read(cx).runtime;
                    let done = runtime
                        .run(move || async move { hub.set(&folder, &variable, &text).await });
                    cx.spawn(async move |this, cx| {
                        let done = done.await;
                        let _ = this.update(cx, |this, cx| {
                            if let Ok(Err(error)) = done {
                                this.say(format!("It was not changed: {error:#}"), cx);
                            }
                            this.read(cx);
                        });
                    })
                    .detach();
                });
            },
        );
    }

    fn toggle(&mut self, key: String, open: bool, cx: &mut Context<Self>) {
        self.open.insert(key, open);
        self.read(cx);
    }

    // ---- How it looks ----

    fn heading(&self, name: &'static str, cx: &App) -> Div {
        let p = palette(cx);
        h_flex()
            .flex_none()
            .w_full()
            .h(px(28.))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(p.line)
            .text_size(scaled(12.))
            .font_medium()
            .text_color(p.soft)
            .child(div().flex_1().min_w_0().truncate().child(name))
    }

    fn note(&self, text: impl Into<SharedString>, cx: &App) -> AnyElement {
        div()
            .px_3()
            .py_1()
            .text_size(scaled(12.))
            .text_color(palette(cx).faint)
            .child(text.into())
            .into_any_element()
    }

    fn variable(
        &self,
        index: usize,
        list: &'static str,
        row: &Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let has = row.variable.inside > 0;
        let chevron = match (has, row.open) {
            (false, _) => None,
            (true, true) => Some(IconName::ChevronDown),
            (true, false) => Some(IconName::ChevronRight),
        };
        let one_line = |text: &str| visible(text.lines().next().unwrap_or_default());
        let value = &row.variable.value;
        let old = self.before.get(&row.key);
        let new = old.is_some_and(|old| old != value) && !row.wrong;
        let color = match (row.wrong, new) {
            (true, _) => p.faint,
            (_, true) => p.orange,
            _ => p.text,
        };
        let shown: String = value.chars().take(600).collect();
        let more = if shown.len() < value.len() { "…" } else { "" };
        let title = match row.variable.kind.as_str() {
            "" => format!("{shown}{more}"),
            kind => format!("{kind}\n{shown}{more}"),
        };
        let name = visible(&row.variable.name);
        let label = format!("{name} {}", one_line(value));
        let watched = list == "watched" && row.depth == 0;
        let can_set = self.look.can_set && row.variable.of > 0 && !row.wrong;
        let (key, open) = (row.key.clone(), row.open);
        let line = h_flex()
            .id((list, index))
            .group("variable")
            .flex_none()
            .w_full()
            .h(px(22.))
            .pr_2()
            .pl(px(8.) + px(12.) * row.depth as f32)
            .gap_1()
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(scaled(12.))
            .hover(|style| style.bg(p.fill))
            .role(Role::TreeItem)
            .aria_label(label)
            .child(
                div().flex_none().w(px(12.)).children(
                    chevron.map(|icon| Icon::new(icon).xsmall().text_color(p.faint)),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.5))
                    .truncate()
                    .when(row.group, |this| this.text_color(p.soft))
                    .when(!row.group, |this| this.text_color(p.blue))
                    .child(name),
            )
            .when(!row.group && !value.is_empty() && !row.variable.name.is_empty(), |this| {
                this.child(div().flex_none().text_color(p.faint).child("="))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .child(one_line(value)),
            )
            .when(watched, |this| {
                let text = row.variable.name.clone();
                this.child(
                    div().opacity(0.).group_hover("variable", |s| s.opacity(1.)).child(
                        quiet(("forget", index), cx)
                            .xsmall()
                            .icon(IconName::X)
                            .tooltip("Do not watch it any more")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.forget(&text, cx);
                            })),
                    ),
                )
            })
            .when(!title.is_empty() && !row.group, |this| this.tooltip(tip(title)))
            .on_click({
                let variable = row.variable.clone();
                cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if has {
                        this.toggle(key.clone(), !open, cx);
                    } else if can_set && event.click_count() == 2 {
                        this.change(variable.clone(), window, cx);
                    }
                })
            });
        if row.group || row.variable.name.is_empty() {
            return line.into_any_element();
        }
        let (view, variable) = (cx.weak_entity(), row.variable.clone());
        line.context_menu(move |menu, _, _| {
            let (value, text) = (variable.value.clone(), variable.path.clone());
            let (watching, changing) = (view.clone(), view.clone());
            let own = variable.clone();
            menu.item(PopupMenuItem::new("Copy value").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))
            }))
            .item(
                PopupMenuItem::new("Watch")
                    .disabled(text.is_none() || watched)
                    .on_click(move |_, _, cx| {
                        let text = text.clone().unwrap_or_default();
                        let _ = watching.update(cx, |this, cx| this.watch_for(text, cx));
                    }),
            )
            .item(PopupMenuItem::new("Change value…").disabled(!can_set).on_click(
                move |_, window, cx| {
                    let variable = own.clone();
                    let _ = changing.update(cx, |this, cx| this.change(variable, window, cx));
                },
            ))
        })
        .into_any_element()
    }

    fn variables(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let paused = self.look.state == State::Paused;
        let mut rows = Vec::new();
        if self.found.watched.is_empty() {
            let names = self.folder.as_ref().map(|f| self.hub.watched(f)).unwrap_or_default();
            // Without a value until the program stops.
            for (index, name) in names.into_iter().enumerate() {
                let row = Row {
                    key: format!("= {name}"),
                    depth: 0,
                    group: false,
                    open: false,
                    wrong: true,
                    variable: Variable {
                        name,
                        value: String::new(),
                        kind: String::new(),
                        inside: 0,
                        of: 0,
                        path: None,
                    },
                };
                rows.push(self.variable(index, "watched", &row, cx));
            }
        }
        let watched = self.found.watched.iter().enumerate();
        rows.extend(watched.map(|(index, row)| self.variable(index, "watched", row, cx)));
        if let Some(error) = &self.found.error {
            rows.push(self.note(visible(error), cx));
        }
        let found = self.found.rows.iter().enumerate();
        rows.extend(found.map(|(index, row)| self.variable(index, "variables", row, cx)));
        if rows.is_empty() {
            rows.push(self.note(
                match self.look.is_on() {
                    true => "The variables appear when the program stops at a breakpoint.",
                    false => "Nothing is being debugged.",
                },
                cx,
            ));
        }
        let add = quiet("add-watch", cx)
            .xsmall()
            .icon(IconName::Plus)
            .tooltip("Watch it: work it out at every stop")
            .on_click(cx.listener(|this, _, window, cx| {
                let text = this.watch.read(cx).value().trim().to_owned();
                this.watch.update(cx, |input, cx| input.set_value("", window, cx));
                this.watch_for(text, cx);
            }));
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(28.))
                    .px_1()
                    .border_b_1()
                    .border_color(p.line)
                    .child(
                        Input::new(&self.watch)
                            .xsmall()
                            .appearance(false)
                            .font_family(cx.theme().mono_font_family.clone())
                            .prefix(
                                Icon::new(IconName::Calculator)
                                    .xsmall()
                                    .text_color(if paused { p.soft } else { p.faint }),
                            )
                            .suffix(add)
                            .aria_label("Evaluate an expression, or add a watch"),
                    ),
            )
            .child(
                v_flex()
                    .id("debug-variables")
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    fn call(&self, index: usize, frame: &Frame, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let on = self.look.frame == Some(frame.id);
        let file = frame.path.as_deref().and_then(Path::file_name);
        let place = file.map(|file| format!("{}:{}", file.to_string_lossy(), frame.line));
        let place = visible(&place.unwrap_or_default());
        let (id, path, line) = (frame.id, frame.path.clone(), frame.line);
        let name = visible(&frame.name);
        let (one, frames) = (format!("{name} {place}"), self.look.frames.clone());
        h_flex()
            .id(("call", index))
            .flex_none()
            .w_full()
            .h(px(22.))
            .px_3()
            .gap_2()
            .text_size(scaled(12.))
            .when(on, |this| this.bg(p.chosen))
            .hover(|style| style.bg(p.fill))
            .text_color(if frame.dim { p.faint } else { p.text })
            .role(Role::ListItem)
            .aria_label(format!("{name} {place}"))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(div().flex_none().text_color(p.faint).child(place))
            .on_click(cx.listener(move |this, _, window, cx| {
                let Some(folder) = &this.folder else { return };
                if let Err(error) = this.hub.frame(folder, id) {
                    return this.say(format!("{error:#}"), cx);
                }
                match &path {
                    // Its lines come to the front even if this call was chosen before.
                    Some(path) => {
                        (this.ask.clone())(Wish::Show(path.clone(), line), window, cx)
                    }
                    None => this.say("There is no source for this call.", cx),
                }
            }))
            .context_menu(move |menu, _, _| {
                let (one, frames) = (one.clone(), frames.clone());
                menu.item(PopupMenuItem::new("Copy this frame").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(one.clone()))
                }))
                .item(PopupMenuItem::new("Copy all frames").on_click(move |_, _, cx| {
                    let lines = frames.iter().map(|frame| match &frame.path {
                        Some(path) => format!("{} {}:{}", frame.name, host::shown(path), frame.line),
                        None => frame.name.clone(),
                    });
                    let text = lines.collect::<Vec<_>>().join("\n");
                    cx.write_to_clipboard(ClipboardItem::new_string(text))
                }))
            })
            .into_any_element()
    }

    fn calls(&self, cx: &mut Context<Self>) -> AnyElement {
        let look = &self.look;
        let name = look.threads.iter().find(|(id, _)| Some(*id) == look.thread);
        let name = name.map(|(_, name)| visible(name)).unwrap_or_default();
        let frames = look.frames.iter().enumerate();
        let mut rows: Vec<_> = frames.map(|(index, frame)| self.call(index, frame, cx)).collect();
        if rows.is_empty() {
            rows.push(self.note("Which function called which.", cx));
        }
        let head = match look.threads.len() {
            0 | 1 => self.heading("Frames", cx).into_any_element(),
            _ => {
                let (threads, on, view) = (look.threads.clone(), look.thread, cx.weak_entity());
                let short: String = name.chars().take(28).collect();
                let more = if short.len() < name.len() { "…" } else { "" };
                self.heading("", cx)
                    .overflow_hidden()
                    .child(
                        quiet("debug-thread", cx)
                            .xsmall()
                            .label(format!("{short}{more}"))
                            .dropdown_caret(true)
                            .tooltip("Thread")
                            .dropdown_menu(move |mut menu, _, _| {
                                for (id, name) in &threads {
                                    let (id, view) = (*id, view.clone());
                                    let item = PopupMenuItem::new(visible(name));
                                    menu = menu.item(item.checked(Some(id) == on).on_click(
                                        move |_, _, cx| {
                                            let _ = view.update(cx, |this, cx| {
                                                let Some(folder) = &this.folder else { return };
                                                if let Err(error) = this.hub.thread(folder, id) {
                                                    this.say(format!("{error:#}"), cx);
                                                }
                                            });
                                        },
                                    ));
                                }
                                menu.scrollable(true).max_h(px(420.))
                            }),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .child(head)
            .child(
                v_flex()
                    .id("debug-frames")
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    fn breakpoints(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let mut buttons = Vec::new();
        if !self.points.is_empty() {
            buttons.push(
                quiet("remove-points", cx)
                    .xsmall()
                    .icon(IconName::ListX)
                    .tooltip("Remove all")
                    .on_click(cx.listener(|this, _, _, _| {
                        for file in this.points.keys() {
                            this.hub.set_points(file, vec![]);
                        }
                    }))
                    .into_any_element(),
            );
        }
        let mut all = Vec::new();
        for (index, trap) in self.look.traps.iter().enumerate() {
            let id = trap.id.clone();
            let choice = Checkbox::new(("trap", index))
                .xsmall()
                .label(visible(&trap.name))
                .checked(trap.on)
                .on_change(cx.listener(move |this, on: &bool, _, cx| {
                    let Some(folder) = &this.folder else { return };
                    let all = this.look.traps.iter();
                    let all = all.filter(|t| if t.id == id { *on } else { t.on });
                    let all = all.map(|t| t.id.clone()).collect();
                    this.hub.set_traps(folder, all);
                    cx.notify();
                }));
            all.push(div().px_3().py(px(3.)).child(choice).into_any_element());
        }
        let folder = self.folder.clone().unwrap_or_default();
        let each = self.points.iter().flat_map(|(file, points)| {
            let short = file.strip_prefix(&folder).unwrap_or(file);
            let short = visible(&short.to_string_lossy());
            let placed = self.look.placed.get(file).filter(|p| p.len() == points.len());
            points.iter().enumerate().map(move |(index, point)| {
                let placed = placed.and_then(|p| p.get(index));
                (file, short.clone(), point, placed)
            })
        });
        for (index, (file, short, point, placed)) in each.enumerate() {
            let line = point.line;
            let moved = placed.filter(|_| self.look.is_on()).and_then(|placed| placed.line);
            let place = format!("{short}:{}", moved.unwrap_or(line));
            let fails = placed.filter(|placed| !placed.verified);
            let (shown, edited, removed) = (file.clone(), file.clone(), file.clone());
            let switched = file.clone();
            let more = match fails.map(|placed| placed.why.trim()) {
                Some("") => "There is no code of the program on this line yet.".into(),
                Some(why) => visible(why),
                None => about(point),
            };
            all.push(
                h_flex()
                    .id(("point", index))
                    .group("point")
                    .flex_none()
                    .w_full()
                    .min_h(px(24.))
                    .px_3()
                    .gap_2()
                    .text_size(scaled(12.))
                    .hover(|style| style.bg(p.fill))
                    .child(
                        Checkbox::new(("point-on", index))
                            .xsmall()
                            .checked(!point.off)
                            .accessibility_label(place.clone())
                            .on_change(cx.listener(move |this, on: &bool, _, _| {
                                let mut points = this.hub.points(&switched);
                                for point in points.iter_mut().filter(|p| p.line == line) {
                                    point.off = !on;
                                }
                                this.hub.set_points(&switched, points);
                            })),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(place))
                            .when(!more.is_empty(), |this| {
                                this.child(div().truncate().text_color(p.faint).child(more))
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .opacity(0.)
                            .group_hover("point", |style| style.opacity(1.))
                            .child(
                                quiet(("edit-point", index), cx)
                                    .xsmall()
                                    .icon(IconName::Pencil)
                                    .tooltip("Condition or message…")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        let hub = this.hub.clone();
                                        edit_point(hub, edited.clone(), line, window, cx);
                                    })),
                            )
                            .child(
                                quiet(("remove-point", index), cx)
                                    .xsmall()
                                    .icon(IconName::X)
                                    .tooltip("Remove")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.hub.toggle(&removed, line);
                                    })),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        (this.ask.clone())(Wish::Show(shown.clone(), line), window, cx)
                    }))
                    .into_any_element(),
            );
        }
        if self.points.is_empty() {
            let text = format!(
                "Click beside a line number, or press {} in the line.",
                crate::keys::shown("debil::TogglePoint", cx)
            );
            all.push(self.note(text, cx));
        }
        v_flex()
            .size_full()
            .child(self.heading("Breakpoints", cx).children(buttons))
            .child(
                v_flex()
                    .id("debug-points")
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .overflow_y_scroll()
                    .children(all),
            )
            .into_any_element()
    }

    /// Whether all points are off, and a click turns them on.
    fn muted(&self) -> bool {
        let mut points = self.points.values().flatten().peekable();
        points.peek().is_some() && points.all(|point| point.off)
    }

    fn mute(&mut self) {
        let off = !self.muted();
        for (file, mut points) in self.points.clone() {
            points.iter_mut().for_each(|point| point.off = off);
            self.hub.set_points(&file, points);
        }
    }

    fn controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let (on, paused) = (self.look.is_on(), self.look.state == State::Paused);
        let running = self.look.state == State::Running;
        let small = |id: &'static str, icon: IconName, color: Hsla, cx: &App| {
            quiet(id, cx).small().icon(Icon::new(icon).text_color(color))
        };
        let live = |on: bool, color: Hsla| if on { color } else { p.faint };
        let gap = || div().flex_none().w(px(1.)).h(px(16.)).mx_1().bg(p.line);
        h_flex()
            .flex_none()
            .gap(px(2.))
            .child(
                small("restart", if on { IconName::RotateCw } else { IconName::BugPlay }, p.green, cx)
                    .tooltip_with_action(
                        if on { "Start again" } else { "Start debugging" },
                        &RestartDebug,
                        None,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.keep_command(window, cx);
                        (this.ask.clone())(Wish::Start, window, cx)
                    })),
            )
            .child(
                small("stop", IconName::Square, live(on, p.red), cx)
                    .tooltip_with_action("Stop", &StopDebug, None)
                    .disabled(!on)
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            )
            .child(gap())
            .child(
                small("continue", IconName::StepForward, live(paused, p.green), cx)
                    .tooltip_with_action("Go on", &StartDebug, None)
                    .disabled(!paused)
                    .on_click(cx.listener(|this, _, _, cx| this.step(Step::Continue, cx))),
            )
            .child(
                small("pause", IconName::Pause, live(running, p.soft), cx)
                    .tooltip_with_action("Pause", &PauseDebug, None)
                    .disabled(!running)
                    .on_click(cx.listener(|this, _, _, cx| this.step(Step::Pause, cx))),
            )
            .child(gap())
            .child(
                small("over", IconName::RedoDot, live(paused, p.blue), cx)
                    .tooltip_with_action("Next line", &StepOver, None)
                    .disabled(!paused)
                    .on_click(cx.listener(|this, _, _, cx| this.step(Step::Over, cx))),
            )
            .child(
                small("into", IconName::ArrowDownToDot, live(paused, p.blue), cx)
                    .tooltip_with_action("Into the call", &StepInto, None)
                    .disabled(!paused)
                    .on_click(cx.listener(|this, _, _, cx| this.step(Step::Into, cx))),
            )
            .child(
                small("out", IconName::ArrowUpFromDot, live(paused, p.blue), cx)
                    .tooltip_with_action("Out of the function", &StepOut, None)
                    .disabled(!paused)
                    .on_click(cx.listener(|this, _, _, cx| this.step(Step::Out, cx))),
            )
            .child(gap())
            .child(
                small("mute", IconName::CircleSlash, p.soft, cx)
                    .tooltip("Turn all breakpoints off or on")
                    .selected(self.muted())
                    .disabled(self.points.is_empty())
                    .on_click(cx.listener(|this, _, _, _| this.mute())),
            )
            .child(
                small("points", IconName::ListTree, p.soft, cx)
                    .tooltip("Show or hide the breakpoints")
                    .selected(self.points_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.points_open = !this.points_open;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn state_text(&self) -> Option<String> {
        let look = &self.look;
        Some(match look.state {
            State::Building => "Building…".into(),
            State::Starting => "Starting…".into(),
            State::Running => "Running".into(),
            State::Paused => match look.reason.is_empty() {
                true => "Paused".into(),
                false => format!("Paused: {}", look.reason),
            },
            State::Off if look.command.is_empty() || look.error.is_some() => return None,
            State::Off => match look.code {
                None | Some(0) => "Ended".into(),
                Some(code) => format!("Ended with code {code}"),
            },
        })
    }

    fn status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        if let Some(error) = self.look.error.as_deref().map(crate::model::sentence) {
            let missing = self.look.missing.clone();
            return Some(
                h_flex()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .gap_2()
                    .bg(p.removed)
                    .text_size(scaled(12.))
                    .id("debug-error")
                    .role(Role::Alert)
                    .aria_label(visible(&error))
                    .child(div().flex_1().min_w_0().child(visible(&error)))
                    .children(missing.map(|id| {
                        h_flex().flex_none().child(
                            Button::new("fetch-debugger")
                                .xsmall()
                                .outline()
                                .label("Download…")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let folder = this.folder.clone().unwrap_or_default();
                                    let ask = this.ask.clone();
                                    let (view, place) = (cx.weak_entity(), this.folder.clone());
                                    let command = this.command.read(cx).value();
                                    let again = move |window: &mut Window, cx: &mut App| {
                                        // By now something else may be meant.
                                        let same = view.read_with(cx, |this, cx| {
                                            this.folder == place
                                                && this.command.read(cx).value() == command
                                                && !this.look.is_on()
                                        });
                                        if same.unwrap_or(false) {
                                            ask(Wish::Start, window, cx)
                                        }
                                    };
                                    let model = this.model.clone();
                                    crate::fetching::offer(
                                        id.clone(),
                                        folder,
                                        model,
                                        window,
                                        cx,
                                        again,
                                    );
                                })),
                        )
                    }))
                    .into_any_element(),
            );
        }
        None
    }

    fn state(&self, cx: &App) -> Option<AnyElement> {
        let p = palette(cx);
        let text = self.state_text()?;
        let turning = matches!(self.look.state, State::Building | State::Starting);
        let color = match self.look.state {
            State::Paused => p.orange,
            State::Off if self.look.code.is_some_and(|code| code != 0) => p.red,
            State::Running => p.green,
            _ => p.soft,
        };
        Some(
            h_flex()
                .id("debug-state")
                .min_w_0()
                .gap_2()
                .text_size(scaled(12.))
                .text_color(color)
                .role(Role::Status)
                .aria_label(visible(&text))
                .when(turning, |this| this.child(busy(px(12.), color)))
                .child(div().min_w_0().truncate().child(visible(&text)))
                .into_any_element(),
        )
    }

    fn what(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.look.is_on();
        let (targets, view) = (self.targets.clone(), cx.weak_entity());
        let now = self.command.read(cx).value();
        let picks = quiet("targets", cx)
            .small()
            .icon(IconName::ChevronDown)
            .tooltip("What can be run here")
            .disabled(targets.is_empty())
            .dropdown_menu(move |mut menu, _, _| {
                for target in &targets {
                    let (view, command) = (view.clone(), target.command.clone());
                    let item = PopupMenuItem::new(visible(&target.name));
                    menu = menu.item(item.checked(now == command).on_click(
                        move |_, window, cx| {
                            let command = command.clone();
                            let _ = view.update(cx, |this, cx| {
                                this.command
                                    .update(cx, |input, cx| input.set_value(command, window, cx));
                                cx.notify();
                            });
                        },
                    ));
                }
                menu.scrollable(true).max_h(px(420.))
            });
        if on {
            let command = visible(&self.look.command);
            return div()
                .id("debug-command")
                .min_w(px(60.))
                .max_w(px(280.))
                .truncate()
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(scaled(12.))
                .text_color(palette(cx).soft)
                .tooltip(tip(command.clone()))
                .child(command)
                .into_any_element();
        }
        h_flex()
            .flex_shrink(1.)
            .w(px(280.))
            .min_w(px(90.))
            .gap(px(2.))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.command)
                        .xsmall()
                        .font_family(cx.theme().mono_font_family.clone())
                        .aria_label("What to run"),
                ),
            )
            .child(picks)
            .into_any_element()
    }

    fn printed(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        v_flex()
            .size_full()
            .child(div().flex_1().min_h_0().child(self.console.clone()))
            .child(
                h_flex()
                    .flex_none()
                    .px_2()
                    .pb_1()
                    .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                        cx.stop_propagation();
                        this.recall(true, window, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                        cx.stop_propagation();
                        this.recall(false, window, cx);
                    }))
                    .child(
                        Input::new(&self.line)
                            .small()
                            .disabled(!self.look.is_on())
                            .font_family(cx.theme().mono_font_family.clone())
                            .prefix(Icon::new(IconName::ChevronRight).xsmall().text_color(p.faint))
                            .aria_label("Work out an expression"),
                    ),
            )
            .into_any_element()
    }

    /// What the tests show in a panel of their own.
    pub fn tests_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .bg(palette(cx).page)
            .child(self.bar(true, cx))
            .child(div().flex_1().min_h_0().child(self.tests.clone()))
            .into_any_element()
    }

    fn bar(&self, on_tests: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let place = self.folder.as_deref().and_then(host::of);
        let tab = |id: &'static str, tab: Tab, label: &'static str, cx: &mut Context<Self>| {
            let on = self.tab == tab;
            quiet(id, cx)
                .small()
                .label(label)
                .selected(on)
                .when(on, |this| this.font_medium().text_color(p.text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }))
        };
        h_flex()
            .flex_none()
            .h(HEADER)
            .px_2()
            .gap_2()
            .border_b_1()
            .border_color(p.line)
            .children((!self.apart || !on_tests).then(|| {
                let first = if self.apart { "Variables" } else { "Debugger" };
                h_flex()
                    .flex_none()
                    .gap(px(2.))
                    .child(tab("debug-frames-tab", Tab::Frames, first, cx))
                    .child(tab("debug-console-tab", Tab::Console, "Console", cx))
                    .children((!self.apart).then(|| tab("tests-tab", Tab::Tests, "Tests", cx)))
            }))
            .child(match on_tests {
                true => self.tests.update(cx, |tests, cx| tests.controls(cx)),
                false => self.controls(cx).into_any_element(),
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(80.))
                    .overflow_hidden()
                    .justify_end()
                    .children(match on_tests {
                        true => self.tests.read(cx).state(cx),
                        false => self.state(cx),
                    })
                    .children(place.map(|there| {
                        div().pl_2().text_color(p.faint).child(format!("on {}", there.name()))
                    })),
            )
            .child(match on_tests {
                true => self.tests.update(cx, |tests, cx| tests.what(cx)),
                false => self.what(cx),
            })
            .when(self.tab == Tab::Console && !on_tests, |this| {
                this.child(
                    quiet("clear-console", cx)
                        .small()
                        .icon(IconName::Eraser)
                        .tooltip("Clear")
                        .on_click(cx.listener(|this, _, _, _| {
                            if let Some(folder) = &this.folder {
                                this.hub.clear(folder);
                            }
                        })),
                )
            })
            // A panel of its own has a tab with a cross.
            .children((!self.apart).then(|| {
                quiet("close-debugger", cx)
                    .small()
                    .icon(IconName::X)
                    .tooltip("Hide")
                    .on_click(cx.listener(|this, _, window, cx| {
                        (this.ask.clone())(Wish::Close, window, cx)
                    }))
            }))
            .into_any_element()
    }
}

impl Render for DebugPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let part = |child: AnyElement, line: bool| {
            div()
                .size_full()
                .when(line, |this| this.border_l_1().border_color(p.line))
                .child(child)
        };
        let body = match self.tab {
            Tab::Tests => self.tests.clone().into_any_element(),
            Tab::Console => self.printed(cx),
            Tab::Frames => h_resizable("debug-columns")
                .child(
                    resizable_panel()
                        .size(px(220.))
                        .size_range(px(140.)..px(600.))
                        .child(part(self.calls(cx), false)),
                )
                .child(
                    resizable_panel()
                        .size_range(px(160.)..px(4000.))
                        .child(part(self.variables(cx), true)),
                )
                .when(self.points_open, |this| {
                    this.child(
                        resizable_panel()
                            .size(px(220.))
                            .size_range(px(140.)..px(600.))
                            .child(part(self.breakpoints(cx), true)),
                    )
                })
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .bg(p.page)
            .child(self.bar(self.tab == Tab::Tests, cx))
            .children(self.status(cx).filter(|_| self.tab != Tab::Tests))
            .child(div().flex_1().min_h_0().child(body))
    }
}
