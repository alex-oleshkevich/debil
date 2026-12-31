//! A terminal program that the person and the agent of a session try out together.

use crate::model::{Model, ModelEvent};
use crate::shell::confirm;
use crate::terminal::{Terminal, ToChat};
use crate::theme::{HEADER, STATUS_BAR, palette};
use crate::ui::*;
use debil_core::host;
use debil_core::server::{self, Ask, Do};
use debil_core::tui::{Look, Screens, Size as Cells};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

const SIZES: [(usize, usize); 6] = [(40, 24), (60, 20), (80, 24), (100, 30), (120, 40), (132, 43)];
const FRAME: Duration = Duration::from_millis(16);

pub struct TuiView {
    session: String,
    model: Entity<Model>,
    to_chat: ToChat,
    command: Entity<InputState>,
    /// What agents have started here and the person has not agreed to run, whatever is in the field.
    agents: HashSet<String>,
    look: Option<Look>,
    terminal: Option<Entity<Terminal>>,
    /// For the next start.
    size: Cells,
    light: bool,
    /// What the remembered screen was, while two are compared.
    kept: Option<String>,
    /// Text on the screen is selected.
    chosen: bool,
    needs_shift: bool,
    /// There is more room beside a screen than below it.
    wide: bool,
    failed: Option<String>,
    _screen: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// Tells the windows when an app starts, ends or is handed over.
pub fn watch(hub: &Arc<Screens>, cx: &mut Context<Model>) {
    let mut changes = hub.watch();
    cx.spawn(async move |this, cx| {
        while changes.changed().await.is_ok() {
            if this.update(cx, |_, cx| cx.emit(ModelEvent::TerminalApp)).is_err() {
                return;
            }
            cx.background_executor().timer(FRAME).await;
        }
    })
    .detach();
}

impl TuiView {
    pub fn new(
        session: String,
        model: Entity<Model>,
        to_chat: ToChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let command = cx.new(|cx| InputState::new(window, cx).placeholder("Command, such as ./todo"));
        let subscriptions = vec![
            cx.subscribe_in(&command, window, |this, _, event, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => this.start(window, cx),
                    InputEvent::Change => {
                        this.failed = None;
                        cx.notify();
                    }
                    _ => {}
                }
            }),
            cx.subscribe_in(&model, window, |this, _, event, window, cx| {
                if matches!(event, ModelEvent::TerminalApp) {
                    this.sync(window, cx);
                }
            }),
        ];
        let mut drawn = model.read(cx).tui.watch_screens();
        let screen = cx.spawn(async move |this: WeakEntity<Self>, cx| {
            while drawn.changed().await.is_ok() {
                let shown = this.update(cx, |this, cx| {
                    if let Some(terminal) = &this.terminal {
                        terminal.update(cx, |_, cx| cx.notify());
                    }
                    if this.kept.is_some() {
                        cx.notify();
                    }
                });
                if shown.is_err() {
                    return;
                }
                cx.background_executor().timer(FRAME).await;
            }
        });
        let mut this = Self {
            session,
            model,
            to_chat,
            command,
            agents: HashSet::new(),
            look: None,
            terminal: None,
            size: Cells::default(),
            light: !cx.theme().is_dark(),
            kept: None,
            chosen: false,
            needs_shift: false,
            wide: false,
            failed: None,
            _screen: screen,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    fn tell(&self, what: server::App, cx: &App) {
        self.model.read(cx).to(&self.session, Do::App(what));
    }

    /// The agent works on something and has the program for it, or may not type there.
    fn with_agent(&self, cx: &App) -> Option<bool> {
        let look = self.look.as_ref().filter(|look| look.used && look.end.is_none())?;
        let works = || self.model.read(cx).session(&self.session).is_some_and(|s| s.is_working());
        (look.taken || works()).then_some(look.taken)
    }

    fn runs(&self) -> bool {
        self.look.as_ref().is_some_and(|look| look.end.is_none())
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        match &self.terminal {
            Some(terminal) => terminal.update(cx, |terminal, cx| terminal.focus(window, cx)),
            None => self.command.focus_handle(cx).focus(window, cx),
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.model.read(cx).tui.clone();
        let look = hub.look(&self.session);
        if look == self.look {
            return;
        }
        let new = look.as_ref().map(|look| look.number) != self.look.as_ref().map(|look| look.number);
        self.look = look.clone();
        let Some((look, screen)) = look.zip(hub.screen(&self.session)) else {
            (self.terminal, self.kept) = (None, None);
            return cx.notify();
        };
        self.light = look.light;
        // After the end the size is one for the next start.
        if new || look.end.is_none() {
            self.size = look.size;
        }
        if new {
            self.failed = None;
            match look.agent {
                true => self.agents.insert(look.command.clone()),
                false => self.agents.remove(&look.command),
            };
            // Not under the hands of somebody who writes the next one.
            let empty = self.command.read(cx).value().trim().is_empty();
            if empty || !self.command.focus_handle(cx).is_focused(window) {
                let command = look.command.clone();
                self.command.update(cx, |input, cx| input.set_value(command, window, cx));
                if look.agent {
                    // The field may show it a little differently.
                    let shown = self.typed(cx);
                    self.agents.insert(shown);
                }
            }
        }
        match &self.terminal {
            Some(terminal) => terminal.update(cx, |terminal, cx| match new {
                true => terminal.go_on(look, screen, cx),
                false => terminal.set_look(look, cx),
            }),
            None => {
                let (session, model, to_chat) = (self.session.clone(), self.model.clone(), self.to_chat.clone());
                let folder = self.folder(cx).unwrap_or_default();
                let new = |cx: &mut Context<Terminal>| {
                    Terminal::app(session, look, screen, folder, model, to_chat, cx)
                };
                let terminal = cx.new(new);
                cx.observe(&terminal, |this, terminal, cx| {
                    let terminal = terminal.read(cx);
                    let now = (terminal.has_selection(), terminal.needs_shift());
                    if (this.chosen, this.needs_shift) != now {
                        (this.chosen, this.needs_shift) = now;
                        cx.notify();
                    }
                })
                .detach();
                self.terminal = Some(terminal);
            }
        }
        cx.notify();
    }

    fn folder(&self, cx: &App) -> Option<std::path::PathBuf> {
        Some(self.model.read(cx).session(&self.session)?.meta.cwd.clone())
    }

    fn typed(&self, cx: &App) -> String {
        self.command.read(cx).value().trim().to_owned()
    }

    /// The sandbox of an agent does not hold what a person starts, so its command needs a yes.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = self.typed(cx);
        if command.is_empty() {
            return self.command.focus_handle(cx).focus(window, cx);
        }
        if !self.agents.contains(&command) {
            return self.run(command, window, cx);
        }
        let text = format!(
            "The agent started this program. If you run it, it is not in the sandbox and can do all that you can:\n\n{}",
            visible(&command)
        );
        let view = cx.weak_entity();
        confirm("Run the command of the agent?", text, "Run it", window, cx, move |window, cx| {
            let _ = view.update(cx, |this, cx| {
                this.agents.remove(&command);
                this.run(command.clone(), window, cx);
            });
        });
    }

    fn run(&mut self, command: String, window: &mut Window, cx: &mut Context<Self>) {
        let what = server::App::Start { command, size: self.size, light: self.light };
        let ask = Ask::To(self.session.clone(), Do::App(what));
        let (model, session) = (self.model.clone(), self.session.clone());
        let started = model.read(cx).ask(ask, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = started.await;
            let shown = this.update_in(cx, |this, window, cx| {
                this.failed = result.err();
                this.sync(window, cx);
                this.focus(window, cx);
                cx.notify();
            });
            // The tab was closed in the meantime, which ends its program.
            if shown.is_err() {
                let _ = cx.update(|_, cx| model.read(cx).to(&session, Do::App(server::App::Close)));
            }
        })
        .detach();
    }

    fn resize(&mut self, size: Cells, cx: &mut Context<Self>) {
        self.size = size;
        if self.runs() {
            self.tell(server::App::Resize(size), cx);
        }
        cx.notify();
    }

    fn paint(&mut self, light: bool, cx: &mut Context<Self>) {
        self.light = light;
        self.tell(server::App::Light(light), cx);
        cx.notify();
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        let (Some(look), Some(terminal)) = (&self.look, &self.terminal) else { return };
        self.kept = match self.kept {
            None => Some(format!("Before: {}, {}", look.size, shade(look.light))),
            Some(_) => None,
        };
        let on = self.kept.is_some();
        terminal.update(cx, |terminal, cx| terminal.compare(on, cx));
        cx.notify();
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let runs = self.runs();
        let row = || h_flex().flex_wrap().max_w_full().min_h(HEADER - px(1.));
        let agent = self.with_agent(cx).map(|taken| {
            let (words, action, color) = match taken {
                true => ("The agent only watches", "Hand back", p.soft),
                false => ("Agent is using it", "Take over", p.blue),
            };
            row()
                .gap_2()
                .text_size(crate::theme::scaled(13.))
                .child(
                    h_flex()
                        .flex_none()
                        .whitespace_nowrap()
                        .gap(px(6.))
                        .text_color(color)
                        .child(Icon::new(IconName::Bot).small())
                        .child(words),
                )
                .child(
                    quiet("app-take", cx)
                        .label(action)
                        .border_1()
                        .border_color(p.edge)
                        .text_color(p.text)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.tell(server::App::Take(!taken), cx);
                            this.focus(window, cx);
                        })),
                )
        });
        let again = self.look.is_some();
        let nothing = self.command.read(cx).value().trim().is_empty();
        let tools = row()
            .gap(px(2.))
            .children(runs.then(|| {
                quiet("app-stop", cx)
                    .icon(IconName::Square)
                    .tooltip("Stop the program")
                    .on_click(cx.listener(|this, _, _, cx| this.tell(server::App::Stop, cx)))
            }))
            .child(
                quiet("app-run", cx)
                    .icon(if again { IconName::RotateCw } else { IconName::Play })
                    .disabled(nothing)
                    .tooltip(if again { "Run it again" } else { "Run the command (Enter)" })
                    .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
            )
            .child(self.screen_menu(cx));
        // What has no room goes into the next row, so everything can be reached in a narrow panel.
        h_flex()
            .flex_none()
            .w_full()
            .min_h(HEADER)
            .flex_wrap()
            .px_2()
            .gap_x(px(6.))
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex().flex_1().flex_basis(px(120.)).min_w_0().h(HEADER - px(1.)).child(
                    Input::new(&self.command)
                        .small()
                        .rounded(px(5.))
                        .font_family(cx.theme().mono_font_family.clone())
                        .aria_label("Command"),
                ),
            )
            .child(tools)
            .children(agent)
    }

    /// Size and background of the screen, and keeping it to compare with another one.
    fn screen_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (now, light, view) = (self.size, self.light, cx.weak_entity());
        let compares = self.kept.is_some();
        let terminal = self.terminal.as_ref();
        let some = terminal.is_some();
        // The background is told where it is not the one of the window.
        let label = match light == cx.theme().is_dark() {
            true => format!("{now}, {}", shade(light)),
            false => now.to_string(),
        };
        quiet("app-size", cx)
            .label(label)
            .dropdown_caret(true)
            .tooltip("Size and background of the screen, and comparing")
            .dropdown_menu(move |mut menu, _, cx| {
                let shown = view.upgrade().and_then(|view| view.read(cx).terminal.clone());
                let room = shown.and_then(|terminal| terminal.read(cx).room());
                let item = |label: String, run: fn(&mut Self, Cells, &mut Context<Self>), size: Cells| {
                    let view = view.clone();
                    PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| run(this, size, cx));
                    })
                };
                for (columns, rows) in SIZES {
                    let size = Cells { columns, rows };
                    menu = menu.item(item(size.to_string(), Self::resize, size).checked(size == now));
                }
                if let Some(room) = room {
                    let label = format!("As large as the tab, {room}");
                    menu = menu.item(item(label, Self::resize, room).checked(room == now));
                }
                let compare = if compares { "Stop comparing" } else { "Keep this screen to compare" };
                menu.separator()
                    .item(item("Dark background".into(), |this, _, cx| this.paint(false, cx), now).checked(!light))
                    .item(item("Light background".into(), |this, _, cx| this.paint(true, cx), now).checked(light))
                    .separator()
                    .item(item(compare.into(), |this, _, cx| this.compare(cx), now).disabled(!some))
            })
    }

    fn state(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (p, look) = (palette(cx), self.look.as_ref()?);
        let bad = look.end.as_ref().is_some_and(|end| end != "Ended with code 0" && !end.starts_with("Stopped"));
        let here = self.terminal.as_ref().is_some_and(|terminal| terminal.read(cx).has_focus(window));
        let words = look.end.clone().unwrap_or_else(|| "Running".into());
        let help = match &look.end {
            Some(_) if here => Some("Press Enter to run it again"),
            None if self.needs_shift => Some("Hold Shift to select text"),
            _ => None,
        };
        Some(
            h_flex()
                .flex_none()
                .w_full()
                .h(STATUS_BAR)
                .pl(px(10.))
                .pr(px(4.))
                .gap_2()
                .border_t_1()
                .border_color(p.line)
                .bg(p.bar)
                .text_size(crate::theme::scaled(12.))
                .text_color(p.soft)
                .children(look.end.is_none().then(|| dot(p.green)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(if bad { p.red } else { p.soft })
                        .child(words),
                )
                .children(help.map(|text| {
                    let mut help = div().min_w_0().truncate().text_color(p.text).child(text);
                    // The words before it matter more where there is no room for both.
                    help.style().flex_shrink = Some(100.);
                    help
                }))
                .child(div().flex_1())
                .child(
                    quiet("app-to-chat", cx)
                        .xsmall()
                        .icon(IconName::MessageSquarePlus)
                        .label(if self.chosen { "Add selection to message" } else { "Add to message" })
                        .tooltip("Put this into the message to the agent, with its colours")
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(terminal) = &this.terminal {
                                terminal.update(cx, |terminal, cx| terminal.screen_to_chat(window, cx));
                            }
                        })),
                ),
        )
    }

    fn screens(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let Some(terminal) = &self.terminal else {
            let host = self.folder(cx).and_then(|dir| host::of(&dir));
            let contained = host.is_some_and(|host| host.is_container());
            return match (&self.failed, contained) {
                (Some(error), _) => blank(IconName::TriangleAlert, "The program did not start", error.clone(), cx),
                (None, true) => blank(
                    IconName::AppWindow,
                    "Not in containers",
                    "Terminal apps can be tried in folders on this computer and on servers.",
                    cx,
                ),
                (None, false) => blank(
                    IconName::AppWindow,
                    "Try a terminal program",
                    "Type its command above. The agent sees the same screen, and asks before it types there.",
                    cx,
                ),
            }
            .into_any_element();
        };
        let Some((label, before)) = self.kept.clone().zip(terminal.read(cx).kept(cx)) else {
            return terminal.clone().into_any_element();
        };
        let mut rows: Vec<_> = terminal.read(cx).differences().unwrap_or_default();
        rows.dedup_by_key(|(row, _)| *row);
        let differ = match rows.len() {
            0 => "no difference".to_owned(),
            1 => "1 row differs".into(),
            n => format!("{n} rows differ"),
        };
        let now = self.look.as_ref().map_or(self.size, |look| look.size);
        let title = |text: String| {
            h_flex()
                .flex_none()
                .h(STATUS_BAR)
                .pl(px(10.))
                .pr(px(4.))
                .bg(p.bar)
                .border_b_1()
                .border_color(p.line)
                .text_size(crate::theme::scaled(12.))
                .text_color(p.soft)
                .child(div().flex_1().min_w_0().truncate().child(text))
        };
        let side = || v_flex().flex_1().min_w_0().min_h_0();
        let screen = || div().flex_1().min_h_0().w_full();
        let (view, wide) = (cx.weak_entity(), self.wide);
        // Next to each other or below each other, however they are larger.
        let measure = canvas(
            move |bounds, _, cx| {
                let now = bounds.size.width > bounds.size.height * 1.5;
                if now != wide {
                    let _ = view.update(cx, |this, cx| {
                        this.wide = now;
                        cx.notify();
                    });
                }
            },
            |_, _, _, _| {},
        );
        let stop = quiet("app-compare", cx)
            .xsmall()
            .icon(IconName::X)
            .tooltip("Stop comparing")
            .on_click(cx.listener(|this, _, _, cx| this.compare(cx)));
        div()
            .relative()
            .flex()
            .size_full()
            .when(!wide, |this| this.flex_col())
            .child(measure.absolute().size_full())
            .child(side().child(title(label)).child(screen().child(before)))
            .child(
                side()
                    .border_color(p.line)
                    .map(|this| if wide { this.border_l_1() } else { this.border_t_1() })
                    .child(title(format!("Now: {now}, {}, {differ}", shade(self.light))).child(stop))
                    .child(screen().child(terminal.clone())),
            )
            .into_any_element()
    }
}

fn shade(light: bool) -> &'static str {
    if light { "light" } else { "dark" }
}

impl Render for TuiView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let failed = self.failed.clone().filter(|_| self.terminal.is_some());
        v_flex()
            .size_full()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let over = this.look.as_ref().is_some_and(|look| look.end.is_some());
                let here = this.terminal.as_ref().is_some_and(|terminal| terminal.read(cx).has_focus(window));
                let enter = event.keystroke.key == "enter" && !event.keystroke.modifiers.modified();
                if over && here && enter && !event.is_held {
                    this.start(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.bar(cx))
            .children(failed.map(|error| div().flex_none().px(px(10.)).py_1().text_color(p.red).child(error)))
            .child(div().flex_1().min_h_0().w_full().child(self.screens(cx)))
            .children(self.state(window, cx))
    }
}

/// The panel in a window without a screen. Run with `cargo test -p debil --features driver`.
#[cfg(all(test, feature = "driver"))]
mod tests {
    use super::*;
    use debil_core::store::{SessionMeta, Store};
    // Of the kit there is one, too, which would find itself.
    use ::core::prelude::v1::test;
    use gpui_kit::component::{Root, WindowExt as _};
    use std::rc::Rc;
    use std::time::Instant;

    struct Bench<'a> {
        view: Entity<TuiView>,
        cx: &'a mut VisualTestContext,
        folder: tempfile::TempDir,
    }

    fn bench(cx: &mut TestAppContext) -> Bench<'_> {
        cx.executor().allow_parking();
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().canonicalize().unwrap().join("project");
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(folder.path().join("data")).unwrap();
        let meta = SessionMeta { id: "one".into(), cwd: dir, ..Default::default() };
        store.save_meta(&meta).unwrap();
        let config = folder.path().join("config");
        let model = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::keys::bind(&Default::default(), cx);
            cx.new(|cx| Model::new(store, config, cx))
        });
        let mut view = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let to_chat: ToChat = Rc::new(|_: String, _: &mut Window, _: &mut App| {});
            let made = cx.new(|cx| TuiView::new("one".into(), model, to_chat, window, cx));
            view = Some(made.clone());
            Root::new(made, window, cx)
        });
        let mut bench = Bench { view: view.unwrap(), cx, folder };
        bench.settle();
        bench
    }

    impl Bench<'_> {
        fn settle(&mut self) {
            self.cx.run_until_parked();
            self.cx.executor().advance_clock(Duration::from_secs(1));
            self.cx.run_until_parked();
        }

        /// The server tells of a program that has ended, and the keyboard is on its screen.
        fn ended(&mut self, number: u64, command: &str, agent: bool) {
            let (size, place) = (
                serde_json::json!({ "columns": 80, "rows": 24 }),
                serde_json::json!({ "line": 0, "column": 0, "wraps": false }),
            );
            let piece = serde_json::json!({
                "look": { "number": number, "command": command, "size": size, "light": false,
                    "agent": agent, "used": agent, "taken": false, "end": "Ended with code 0" },
                "whole": { "size": size, "cursor": place, "saved": place, "odd": [] },
                "from": 0, "said": "", "typed": 0,
            });
            let piece = serde_json::from_value(piece).unwrap();
            let screens = self.view.read_with(self.cx, |view, cx| view.model.read(cx).tui.clone());
            screens.take("one", Some(piece));
            self.settle();
            self.view.update_in(self.cx, |view, window, cx| view.focus(window, cx));
            self.settle();
        }

        fn press(&mut self, key: &'static str) {
            let keystroke = Keystroke::parse(key).unwrap();
            self.cx.simulate_event(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            self.cx.simulate_event(KeyUpEvent { keystroke });
            self.settle();
        }

        fn asks(&mut self) -> bool {
            self.cx.update(|window, cx| window.has_active_dialog(cx))
        }

        /// Waits until programs have written this, and the last of them is seen to have ended.
        fn until_written(&mut self, text: &str) {
            let (file, start) = (self.folder.path().join("project/ran"), Instant::now());
            loop {
                self.settle();
                let ran = std::fs::read_to_string(&file).unwrap_or_default();
                // The numbers of the server are times, and those of this test are small.
                let over = self.view.read_with(self.cx, |view, _| {
                    view.look.as_ref().is_some_and(|look| look.number > 9 && look.end.is_some())
                });
                if ran == text && over {
                    return;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "{ran:?} instead of {text:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[gpui_kit::test]
    fn a_command_that_the_agent_ran_too_needs_a_question(cx: &mut TestAppContext) {
        let mut bench = bench(cx);
        bench.ended(1, "echo same >>ran", false);
        // The person is in the field, so it is left alone when the agent starts the same.
        bench.view.update_in(bench.cx, |view, window, cx| {
            view.command.focus_handle(cx).focus(window, cx)
        });
        bench.settle();
        bench.ended(2, "echo same >>ran", true);
        bench.press("enter");
        assert!(bench.asks());
    }

    #[gpui_kit::test]
    fn the_program_of_an_agent_runs_again_only_after_a_question(cx: &mut TestAppContext) {
        let mut bench = bench(cx);
        bench.ended(1, "echo agent >>ran", true);
        bench.press("enter");
        assert!(bench.asks());
        // The same key again says no.
        bench.press("enter");
        assert!(!bench.asks());

        bench.ended(2, "echo person >>ran", false);
        bench.press("enter");
        assert!(!bench.asks());
        bench.until_written("person\n");

        bench.ended(3, "echo agent >>ran", true);
        bench.press("enter");
        assert!(bench.asks());
        bench.press("tab");
        bench.press("enter");
        assert!(!bench.asks());
        bench.until_written("person\nagent\n");
    }
}
