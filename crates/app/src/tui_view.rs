//! A terminal program that the person and the agent of a session try out together.

use crate::model::{Model, ModelEvent};
use crate::terminal::{Terminal, ToChat};
use crate::theme::{HEADER, STATUS_BAR, palette};
use crate::ui::*;
use debil_core::host;
use debil_core::tui::{Hub, Look, Size as Cells, Start};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use std::sync::Arc;
use std::time::Duration;

const SIZES: [(usize, usize); 6] = [(80, 24), (100, 30), (120, 40), (132, 43), (60, 20), (40, 24)];
const FRAME: Duration = Duration::from_millis(16);

pub struct TuiView {
    session: String,
    model: Entity<Model>,
    to_chat: ToChat,
    command: Entity<InputState>,
    look: Option<Look>,
    terminal: Option<Entity<Terminal>>,
    /// For the next start.
    size: Cells,
    light: bool,
    /// What the remembered screen was, while two are compared.
    kept: Option<String>,
    failed: Option<String>,
    _screen: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// Tells the windows when an app starts, ends or is handed over.
pub fn watch(hub: &Arc<Hub>, cx: &mut Context<Model>) {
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
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.start(window, cx);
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
            look: None,
            terminal: None,
            size: Cells::default(),
            light: !cx.theme().is_dark(),
            kept: None,
            failed: None,
            _screen: screen,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    fn hub(&self, cx: &App) -> Arc<Hub> {
        self.model.read(cx).tui.clone()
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
        let hub = self.hub(cx);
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
        (self.size, self.light) = (look.size, look.light);
        if new {
            self.failed = None;
            let command = look.command.clone();
            self.command.update(cx, |input, cx| input.set_value(command, window, cx));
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
                self.terminal = Some(cx.new(new));
            }
        }
        cx.notify();
    }

    fn folder(&self, cx: &App) -> Option<std::path::PathBuf> {
        Some(self.model.read(cx).session(&self.session)?.meta.cwd.clone())
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = self.command.read(cx).value().trim().to_owned();
        let Some(folder) = self.folder(cx).filter(|_| !command.is_empty()) else {
            return self.command.focus_handle(cx).focus(window, cx);
        };
        let (hub, session, size, light) = (self.hub(cx), self.session.clone(), self.size, self.light);
        let started = self.model.read(cx).runtime.run(move || async move {
            hub.start(
                &session,
                Start {
                    command: &command,
                    folder: &folder,
                    size,
                    light: Some(light),
                    agent: false,
                    remove_env: &[],
                    sandbox: None,
                },
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = started.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.failed = result.err().map(|error| format!("{error:#}"));
                this.sync(window, cx);
                this.focus(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn resize(&mut self, size: Cells, cx: &mut Context<Self>) {
        self.size = size;
        if self.runs() {
            self.hub(cx).resize(&self.session, size);
        }
        cx.notify();
    }

    fn paint(&mut self, light: bool, cx: &mut Context<Self>) {
        self.light = light;
        self.hub(cx).paint_light(&self.session, light);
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
        let used = self.look.as_ref().filter(|look| look.used && look.end.is_none());
        let agent = used.map(|look| look.taken).map(|taken| {
            let (words, action, color) = match taken {
                true => ("The agent only watches", "Hand back", p.soft),
                false => ("Agent is using it", "Take over", p.blue),
            };
            row()
                .gap_2()
                .pr_1()
                .text_size(crate::theme::scaled(13.))
                .child(
                    h_flex()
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
                            this.hub(cx).take(&this.session, !taken);
                            this.focus(window, cx);
                        })),
                )
        });
        let (now, view) = (self.size, cx.weak_entity());
        let room = self.terminal.as_ref().and_then(|terminal| terminal.read(cx).room());
        let sizes = quiet("app-size", cx)
            .label(now.to_string())
            .dropdown_caret(true)
            .tooltip("Size of the screen in cells")
            .dropdown_menu(move |mut menu, _, _| {
                let item = |label: String, size: Cells| {
                    let view = view.clone();
                    PopupMenuItem::new(label).checked(size == now).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.resize(size, cx));
                    })
                };
                for (columns, rows) in SIZES {
                    let size = Cells { columns, rows };
                    menu = menu.item(item(size.to_string(), size));
                }
                match room {
                    Some(room) => menu.separator().item(item(format!("As large as the tab, {room}"), room)),
                    None => menu,
                }
            });
        let light = self.light;
        let tools = row()
            .gap(px(2.))
            .child(match runs {
                true => quiet("app-stop", cx)
                    .icon(IconName::Square)
                    .tooltip("Stop the program")
                    .on_click(cx.listener(|this, _, _, cx| this.hub(cx).stop(&this.session))),
                false => quiet("app-run", cx)
                    .icon(IconName::Play)
                    .tooltip("Run the command (Enter)")
                    .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
            })
            .child(sizes)
            .child(
                quiet("app-ground", cx)
                    .icon(if light { IconName::Sun } else { IconName::Moon })
                    .tooltip(match light {
                        true => "Light background. Click for the dark one",
                        false => "Dark background. Click for the light one",
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.paint(!light, cx))),
            )
            .child(
                quiet("app-compare", cx)
                    .icon(IconName::GitCompare)
                    .selected(self.kept.is_some())
                    .disabled(self.terminal.is_none())
                    .tooltip(match self.kept {
                        Some(_) => "Stop comparing",
                        None => "Keep this screen and mark what changes",
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.compare(cx))),
            );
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
                div().flex_1().flex_basis(px(160.)).min_w_0().child(
                    Input::new(&self.command)
                        .small()
                        .rounded(px(5.))
                        .font_family(cx.theme().mono_font_family.clone())
                        .aria_label("Command"),
                ),
            )
            .children(agent)
            .child(tools)
    }

    fn state(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (p, look) = (palette(cx), self.look.as_ref()?);
        let bad = look.end.as_ref().is_some_and(|end| end != "Ended with code 0" && !end.starts_with("Stopped"));
        let words = look.end.clone().unwrap_or_else(|| "Running".into());
        let differs = self.terminal.as_ref().filter(|_| self.kept.is_some());
        let differs = differs.and_then(|terminal| terminal.read(cx).differences()).map(|all| {
            let mut rows: Vec<usize> = all.into_iter().map(|(row, _)| row).collect();
            rows.dedup();
            match rows.len() {
                0 => "Both screens are the same".to_owned(),
                1 => "1 row differs".into(),
                n => format!("{n} rows differ"),
            }
        });
        let mouse = self.runs() && self.terminal.as_ref().is_some_and(|terminal| terminal.read(cx).takes_mouse());
        Some(
            h_flex()
                .flex_none()
                .w_full()
                .h(STATUS_BAR)
                .px(px(10.))
                .gap_3()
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
                .children(differs.map(|text| div().flex_none().child(text)))
                .children(mouse.then(|| div().min_w_0().truncate().child("Hold Shift to select text"))),
        )
    }

    fn screens(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let Some(terminal) = &self.terminal else {
            let remote = self.folder(cx).is_some_and(|dir| host::of(&dir).is_some());
            return match (&self.failed, remote) {
                (Some(error), _) => blank(IconName::TriangleAlert, "The program did not start", error.clone(), cx),
                (None, true) => blank(
                    IconName::AppWindow,
                    "Not on this computer",
                    "Terminal apps can be tried only in folders on this computer.",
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
        let title = |text: String| {
            h_flex()
                .flex_none()
                .h(STATUS_BAR)
                .px(px(10.))
                .bg(p.bar)
                .border_b_1()
                .border_color(p.line)
                .text_size(crate::theme::scaled(12.))
                .text_color(p.soft)
                .child(text)
        };
        v_flex()
            .size_full()
            .child(title(label))
            .child(div().flex_1().min_h_0().w_full().child(before))
            .child(title(format!("Now: {}, {}", self.size, shade(self.light))).border_t_1())
            .child(div().flex_1().min_h_0().w_full().child(terminal.clone()))
            .into_any_element()
    }
}

fn shade(light: bool) -> &'static str {
    if light { "light" } else { "dark" }
}

impl Render for TuiView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let failed = self.failed.clone().filter(|_| self.terminal.is_some());
        v_flex()
            .size_full()
            .child(self.bar(cx))
            .children(failed.map(|error| div().flex_none().px(px(10.)).py_1().text_color(p.red).child(error)))
            .child(div().flex_1().min_h_0().w_full().child(self.screens(cx)))
            .children(self.state(cx))
    }
}
