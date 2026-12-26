//! Choosing a folder on another computer that `ssh` can reach, or in a container.

use crate::model::Fetch;
use crate::theme::palette;
use crate::ui::{Pick, busy, quiet, visible};
use debil_core::askpass::Question;
use debil_core::container::{self, Build, Running};
use debil_core::host::{self, Host};
use debil_core::runtime::Runtime;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};

pub struct Picker {
    /// Names from the ssh settings.
    known: Vec<String>,
    /// `None` to choose a server instead.
    containers: Option<Fetch<Vec<Running>>>,
    server: Entity<InputState>,
    path: Entity<InputState>,
    host: Option<Host>,
    /// The folder that is shown, with the folders in it.
    dir: PathBuf,
    folders: Fetch<Vec<String>>,
    pick: Pick<PathBuf>,
    _load: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// Shows the dialog. `pick` gets a folder that exists.
pub fn choose(pick: Pick<PathBuf>, window: &mut Window, cx: &mut App) {
    let picker = cx.new(|cx| Picker::new(pick, window, cx));
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let server = picker.read(cx).server.clone();
            server.update(cx, |input, cx| input.focus(window, cx));
        }
        dialog
            .title("Folder on a server")
            .w(px(520.))
            // Enter connects or goes to the folder that was typed.
            .on_ok(|_, _, _| false)
            .child(picker.clone())
    });
}

/// The same for a container that runs.
pub fn choose_container(pick: Pick<PathBuf>, window: &mut Window, cx: &mut App) {
    let picker = cx.new(|cx| {
        let mut picker = Picker::new(pick, window, cx);
        picker.list_containers(cx);
        picker
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Folder in a container")
            .w(px(520.))
            .on_ok(|_, _, _| false)
            .child(picker.clone())
    });
}

impl Picker {
    fn new(pick: Pick<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let server = cx.new(|cx| InputState::new(window, cx).placeholder("me@server"));
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("~/projects/app"));
        let entered = |event: &InputEvent| matches!(event, InputEvent::PressEnter { .. });
        let subscriptions = vec![
            cx.subscribe_in(&server, window, move |this, _, event, window, cx| {
                if entered(event) {
                    this.connect(window, cx);
                }
            }),
            cx.subscribe_in(&path, window, move |this, input, event, window, cx| {
                if entered(event) {
                    let text = input.read(cx).value().trim().to_owned();
                    this.go(typed(&text), window, cx);
                }
            }),
        ];
        Self {
            known: host::known(),
            containers: None,
            server,
            path,
            host: None,
            dir: PathBuf::new(),
            folders: Fetch::Idle,
            pick,
            _load: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    fn list_containers(&mut self, cx: &mut Context<Self>) {
        self.containers = Some(Fetch::Loading);
        let work = cx.background_spawn(async { container::running() });
        self._load = cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.containers = Some(match found {
                    Ok(found) => Fetch::Done(found),
                    Err(error) => Fetch::Failed(format!("{error:#}")),
                });
                cx.notify();
            });
        });
    }

    fn enter(&mut self, running: Running, window: &mut Window, cx: &mut Context<Self>) {
        match running.host() {
            Ok(host) => self.host = Some(host),
            Err(error) => {
                self.folders = Fetch::Failed(error.to_string());
                return cx.notify();
            }
        }
        self.folders = Fetch::Loading;
        cx.notify();
        let work = cx.background_spawn(async move { container::home_of(&running) });
        self._load = cx.spawn_in(window, async move |this, cx| {
            let home = work.await.unwrap_or_else(|| typed("~"));
            let _ = this.update_in(cx, |this, window, cx| this.go(home, window, cx));
        });
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match Host::ssh(&self.server.read(cx).value()) {
            Ok(host) => {
                self.host = Some(host);
                self.go(typed("~"), window, cx);
            }
            Err(error) => {
                self.folders = Fetch::Failed(error.to_string());
                cx.notify();
            }
        }
    }

    /// Shows a folder of the server, connecting to it first if needed.
    fn go(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else {
            return;
        };
        self.folders = Fetch::Loading;
        let work = cx.background_spawn(async move {
            let name = dir.display().to_string().replace("/~", "~");
            let dir = match host::canonicalize(&host.join(dir)) {
                Err(error) if format!("{error:#}").contains("(os error 2)") => {
                    anyhow::bail!("There is no folder {name}.")
                }
                dir => dir?,
            };
            host::folders(&dir).map(|folders| (dir, folders))
        });
        self._load = cx.spawn_in(window, async move |this, cx| {
            let found = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match found {
                    Ok((dir, folders)) => {
                        this.folders = Fetch::Done(folders);
                        let text = host::split(&dir).map_or(dir.clone(), |(_, path)| path);
                        this.dir = dir;
                        this.path.update(cx, |input, cx| {
                            input.set_value(text.display().to_string(), window, cx);
                            input.focus(window, cx);
                        });
                    }
                    Err(error) => {
                        // What was typed may only need a small correction.
                        this.folders = Fetch::Failed(format!("{error:#}"));
                        if this.dir.as_os_str().is_empty() {
                            this.host = None;
                        }
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn servers(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let loading = matches!(self.folders, Fetch::Loading);
        let names = self.known.iter().enumerate().map(|(n, name)| {
            let chosen = name.clone();
            quiet(("known-server", n), cx)
                .icon(IconName::Server)
                .label(visible(name))
                .disabled(loading)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.server.update(cx, |input, cx| {
                        input.set_value(chosen.clone(), window, cx);
                    });
                    this.connect(window, cx);
                }))
        });
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.server).aria_label("Server")),
                    )
                    .child(
                        Button::new("connect")
                            .primary()
                            .label("Connect")
                            .loading(loading)
                            .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
                    ),
            )
            .child(
                div()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(palette(cx).soft)
                    .child("Signs in with your ssh key. A small helper is copied there, and agents run on the server."),
            )
            .child(
                h_flex()
                    .id("known-servers")
                    .flex_wrap()
                    .gap_1()
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .children(names),
            )
    }

    fn running(
        &self,
        found: &Fetch<Vec<Running>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = palette(cx);
        let loading = matches!(self.folders, Fetch::Loading);
        let note = match found {
            Fetch::Done(found) if found.is_empty() => Some("No container is running.".into()),
            Fetch::Failed(error) => Some(visible(error)),
            _ => None,
        };
        let found = match found {
            Fetch::Done(found) => found.clone(),
            _ => vec![],
        };
        let rows = found.into_iter().enumerate().map(|(n, running)| {
            let name = visible(&running.name);
            let about = match &running.folder {
                Some(folder) => format!("dev container of {}", folder.display()),
                None => running.image.clone(),
            };
            h_flex()
                .id(("container", n))
                .role(Role::Button)
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .aria_label(name.clone())
                .flex_none()
                .gap_2()
                .px_2()
                .h(px(30.))
                .rounded(px(6.))
                .text_size(crate::theme::scaled(13.5))
                .cursor_pointer()
                .hover(|this| this.bg(p.fill_hover))
                .child(Icon::new(IconName::Container).small().text_color(p.soft))
                .child(div().flex_none().child(name))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(p.soft)
                        .child(visible(&about)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.enter(running.clone(), window, cx);
                }))
                .test_support()
        });
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(p.soft)
                    .child("A small helper is copied there, and agents run in the container.")
                    .children(loading.then(|| busy(px(14.), p.soft))),
            )
            .children(note.map(|note| div().child(note)))
            .child(
                v_flex()
                    .id("containers")
                    .max_h(px(300.))
                    .overflow_y_scrollbar()
                    .children(rows),
            )
    }

    fn listing(&self, host: &Host, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let names = match &self.folders {
            Fetch::Done(names) => names.clone(),
            _ => vec![],
        };
        let loading = matches!(self.folders, Fetch::Loading);
        let row = |id: SharedString, label: String, icon: IconName, to: PathBuf| {
            h_flex()
                .id(id)
                .role(Role::Button)
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .aria_label(label.clone())
                .flex_none()
                .gap_2()
                .px_2()
                .h(px(28.))
                .rounded(px(6.))
                .text_size(crate::theme::scaled(13.5))
                .cursor_pointer()
                .hover(|this| this.bg(p.fill_hover))
                .child(Icon::new(icon).small().text_color(p.soft))
                .child(visible(&label))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let to = host::split(&to).map_or(to.clone(), |(_, path)| path);
                    this.go(to, window, cx);
                }))
                .test_support()
        };
        let up = self.dir.parent().filter(|d| host::of(d).is_some());
        let up = up.map(|d| row("up".into(), "..".into(), IconName::CornerLeftUp, d.into()));
        let rows = names.iter().map(|name| {
            let id = SharedString::from(format!("folder-{name}"));
            row(id, name.clone(), IconName::Folder, self.dir.join(name))
        });
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        quiet("change-server", cx)
                            .icon(host_icon(host))
                            .label(visible(host.name()))
                            .tooltip(match host.is_container() {
                                true => "Another container",
                                false => "Another server",
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.host = None;
                                this.dir = PathBuf::new();
                                this.folders = Fetch::Idle;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.path).aria_label("Folder")),
                    )
                    .children(loading.then(|| busy(px(14.), p.soft))),
            )
            .child(
                v_flex()
                    .id("server-folders")
                    .h(px(260.))
                    .overflow_y_scrollbar()
                    .children(up)
                    .children(rows),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("open-server-folder")
                        .primary()
                        .label("Open this folder")
                        .disabled(!matches!(self.folders, Fetch::Done(_)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let (pick, dir) = (this.pick.clone(), this.dir.clone());
                            window.close_dialog(cx);
                            window.defer(cx, move |window, cx| pick(dir, window, cx));
                        })),
                ),
            )
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = match &self.folders {
            Fetch::Failed(error) => Some(visible(error)),
            _ => None,
        };
        let shown = self
            .host
            .clone()
            .filter(|_| !self.dir.as_os_str().is_empty());
        v_flex()
            .gap_3()
            .map(|this| match (&shown, &self.containers) {
                (Some(host), _) => this.child(self.listing(host, cx)),
                (None, Some(found)) => this.child(self.running(found, cx)),
                (None, None) => this.child(self.servers(cx)),
            })
            .children(error.map(|e| div().text_color(palette(cx).red).child(e)))
    }
}

/// `~` is the home folder of the server, which only the server knows.
fn typed(text: &str) -> PathBuf {
    match text.strip_prefix('~') {
        Some(rest) => Path::new("/~").join(rest.trim_start_matches('/')),
        None => PathBuf::from(text),
    }
}

pub fn host_icon(host: &Host) -> IconName {
    match host.is_container() {
        true => IconName::Container,
        false => IconName::Server,
    }
}

/// Shows what ssh wants to know. Closing the dialog ends the connection.
pub fn ask(question: Question, window: &mut Window, cx: &mut App) {
    let (server, text) = (visible(&question.server), visible(&question.shown()));
    if question.is_choice() {
        let answer = question.answer;
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let answer = answer.clone();
            dialog
                .title(format!("Is this the right server? {server}"))
                .description(text.clone())
                .ok_text("Connect")
                .show_cancel(true)
                .on_ok(move |_, _, _| {
                    let _ = answer.send("yes".into());
                    true
                })
        });
        return;
    }
    let input = cx.new(|cx| InputState::new(window, cx).masked(true));
    let first = std::cell::Cell::new(true);
    let (answer, again) = (question.answer, question.again);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let (typed, answer) = (input.clone(), answer.clone());
        let send = std::rc::Rc::new(move |cx: &mut App| {
            let _ = answer.send(typed.read(cx).value().to_string());
        });
        let click = send.clone();
        dialog
            .title(format!("Sign in to {server}"))
            .w(px(440.))
            // A click beside it should not end the connection.
            .overlay_closable(false)
            .child(
                v_flex()
                    .gap_2()
                    .child(text.clone())
                    .child(Input::new(&input).aria_label(text.clone()))
                    .when(again, |this| {
                        let text = "That was not accepted. Try again.";
                        this.child(div().text_color(palette(cx).red).child(text))
                    }),
            )
            .on_ok(move |_, _, cx| {
                send(cx);
                true
            })
            .footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("no-answer")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(Button::new("answer").primary().label("Sign in").on_click(
                        move |_, window, cx| {
                            click(cx);
                            window.close_dialog(cx);
                        },
                    )),
            )
    });
}

/// Finds the dev container settings that belong to a folder, which may be in that container
/// already, and opens the dialog for them.
pub fn dev_container(
    dir: Option<PathBuf>,
    how: Build,
    model: Entity<crate::model::Model>,
    pick: Pick<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) {
    let work = cx.background_spawn(async move {
        let dir = dir?;
        match host::of(&dir) {
            Some(host) if host.is_container() => container::origin(&host),
            Some(_) => None,
            None => {
                let file = container::settings(&dir).into_iter().next()?;
                Some((dir, file))
            }
        }
    });
    window
        .spawn(cx, async move |cx| {
            let found = work.await;
            let _ = cx.update(|window, cx| match found {
                Some((project, file)) => build(project, file, how, model, pick, window, cx),
                None => model.update(cx, |model, cx| {
                    let text = "This folder has no devcontainer.json, or its container is gone.";
                    model.message(debil_core::event::Level::Warning, text, cx);
                }),
            });
        })
        .detach();
}

/// Builds the dev container of a project and shows what happens meanwhile.
struct Builder {
    project: PathBuf,
    settings: PathBuf,
    how: Build,
    model: Entity<crate::model::Model>,
    pick: Pick<PathBuf>,
    lines: Vec<String>,
    scroll: ScrollHandle,
    /// The work. It ends when this is dropped.
    work: Option<Task<()>>,
    error: Option<String>,
}

const LINES: usize = 500;

pub fn build(
    project: PathBuf,
    settings: PathBuf,
    how: Build,
    model: Entity<crate::model::Model>,
    pick: Pick<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) {
    let builder = cx.new(|_| Builder {
        project,
        settings,
        how,
        model,
        pick,
        lines: vec![],
        scroll: ScrollHandle::new(),
        work: None,
        error: None,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(match how {
                Build::Keep => "Open in its dev container",
                Build::Again => "Rebuild the dev container",
                Build::Clean => "Rebuild the dev container without cache",
            })
            .w(px(640.))
            // A click beside it should not throw away minutes of work.
            .overlay_closable(false)
            .on_ok(|_, _, _| false)
            .child(builder.clone())
    });
}

impl Builder {
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.lines.clear();
        let (say, mut said) = tokio::sync::mpsc::unbounded_channel::<String>();
        let (project, settings, how) = (self.project.clone(), self.settings.clone(), self.how);
        let runtime: &Runtime = &self.model.read(cx).runtime;
        let built = runtime.run(move || async move {
            let out = say.clone();
            let work = container::up(&project, &settings, how, move |line| drop(out.send(line)));
            tokio::select! {
                built = work => Some(built),
                () = say.closed() => None,
            }
        });
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(line) = said.recv().await {
                let heard = this.update(cx, |this, cx| {
                    this.lines.push(line);
                    let extra = this.lines.len().saturating_sub(LINES);
                    this.lines.drain(..extra);
                    this.scroll.scroll_to_bottom();
                    cx.notify();
                });
                if heard.is_err() {
                    return;
                }
            }
            let built = built.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.work = None;
                match built {
                    Ok(Some(Ok(dir))) => {
                        let pick = this.pick.clone();
                        let store = &this.model.read(cx).store;
                        // It is the same project, only in another place.
                        if store.is_trusted(&this.project)
                            && let Err(error) = store.set_trusted(&dir, true)
                        {
                            log::warn!("{error:#}");
                        }
                        window.close_dialog(cx);
                        window.defer(cx, move |window, cx| pick(dir, window, cx));
                    }
                    Ok(Some(Err(error))) => this.error = Some(format!("{error:#}")),
                    _ => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for Builder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let busy = self.work.is_some();
        let near = self.settings.strip_prefix(&self.project);
        let settings = near.unwrap_or(&self.settings).display().to_string();
        let lines = self.lines.iter().map(|line| div().child(visible(line)));
        v_flex()
            .gap_3()
            .child(format!(
                "Starts the container that {} describes, and builds it if needed. \
                 The file can also run commands on this computer, so only go on if you trust the project.",
                visible(&settings)
            ))
            .when(self.how != Build::Keep, |this| {
                this.child(
                    "The container that is there now is removed first. Agents in it stop, and what \
                     was changed in it outside of the project is lost.",
                )
            })
            .when(!self.lines.is_empty(), |this| {
                this.child(
                    v_flex()
                        .id("build-log")
                        .h(px(260.))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .p_2()
                        .rounded(px(6.))
                        .bg(p.fill)
                        .font_family(crate::theme::MONO)
                        .text_size(crate::theme::scaled(12.))
                        .children(lines),
                )
            })
            .children(
                (self.error.as_ref()).map(|e| div().text_color(p.red).child(visible(e))),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("stop-build").ghost().label("Cancel").on_click(
                        cx.listener(|this, _, window, cx| {
                            this.work = None;
                            window.close_dialog(cx);
                        }),
                    ))
                    .child(
                        Button::new("start-build")
                            .primary()
                            .label(if self.error.is_some() { "Try again" } else { "Start" })
                            .loading(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
            )
    }
}
