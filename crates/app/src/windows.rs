//! The windows of the app, and what goes on while none is open.

use crate::model::{Model, ModelEvent};
use crate::shell::{Shell, Start};
use crate::tray::{News, Tray, Wish};
use crate::ui::visible;
use crate::*;
use debil_core::event::Answer;
use debil_core::session::Remember;
use std::collections::HashSet;

struct Opened {
    window: AnyWindowHandle,
    shell: WeakEntity<Shell>,
}

pub struct Windows {
    model: Entity<Model>,
    open: Vec<Opened>,
    tray: Tray,
    news: News,
    /// Where the first window was last, for the next start.
    place: window_place::Last,
    _changes: [Subscription; 2],
}

impl Global for Windows {}

const NOTE: &str = "debil-session-";

pub fn set_up(
    model: Entity<Model>,
    root: PathBuf,
    start: Option<Start>,
    place: window_place::Last,
    cx: &mut App,
) {
    let (wishes, mut wished) = tokio::sync::mpsc::unbounded_channel();
    let changes = [
        cx.observe(&model, tell_tray),
        cx.subscribe(&model, |model, event, cx| {
            if let ModelEvent::Attention(id) = event {
                notify(&model, id, cx);
            }
        }),
    ];
    cx.set_global(Windows {
        model: model.clone(),
        open: vec![],
        tray: Tray::new(wishes),
        news: News::default(),
        place,
        _changes: changes,
    });
    cx.set_quit_mode(QuitMode::Explicit);
    cx.on_window_closed(|cx, id| {
        let model = cx.global::<Windows>().model.clone();
        model.update(cx, |model, _| model.visible.remove(&id));
        cx.global_mut::<Windows>()
            .open
            .retain(|o| o.window.window_id() != id);
        // `may_close` let the last one go although agents work, so the tray is there.
        let windows = cx.global::<Windows>();
        let stays = windows.tray.is_there() && windows.model.read(cx).running() > 0;
        if windows.open.is_empty() && !stays {
            cx.quit();
        }
    })
    .detach();
    cx.on_action(|_: &NewWindow, cx| {
        let model = cx.global::<Windows>().model.clone();
        // The window is busy with the key that led here.
        cx.defer(move |cx| open(model, None, cx));
    });
    cx.on_action(|_: &Quit, cx| cx.defer(quit));
    cx.on_system_notification_response(answer);
    crate::stop_window::watch(model.clone(), cx);
    if let Some(mut looking) = model.update(cx, |model, _| model.looking.take()) {
        cx.spawn(async move |cx| {
            while let Some(question) = looking.recv().await {
                let ours = cx.update(|cx| {
                    let mut ours = desktop::Ours::default();
                    for window in cx.windows() {
                        let _ = window.update(cx, |_, window, _| {
                            ours.hovered |= window.is_window_hovered();
                            ours.active |= window.is_window_active();
                        });
                    }
                    ours
                });
                let _ = question.send(ours);
            }
        })
        .detach();
    }
    let (sender, mut questions) = tokio::sync::mpsc::unbounded_channel();
    let asking = std::env::current_exe().map_err(anyhow::Error::from);
    let asking = asking.and_then(|program| {
        debil_core::askpass::listen(program, move |question| {
            let _ = sender.send(question);
        })
    });
    if let Err(error) = asking {
        log::warn!("ssh cannot ask for a password: {error:#}");
    }
    cx.spawn(async move |cx| {
        while let Some(question) = questions.recv().await {
            // Without a window the question is dropped, which is "no answer".
            cx.update(|cx| {
                if let Some((window, _)) = front(cx) {
                    let _ = window.update(cx, |_, window, cx| remote::ask(question, window, cx));
                }
            });
        }
    })
    .detach();
    let (sender, mut later) = tokio::sync::mpsc::unbounded_channel();
    let listening = single::listen(&root, move |argument| {
        let _ = sender.send(argument);
    });
    if let Err(error) = listening {
        log::warn!("a second start will not find this window: {error:#}");
    }
    cx.spawn(async move |cx| {
        while let Some(argument) = later.recv().await {
            let start = match argument.strip_prefix(ui::SESSION_LINK) {
                Some(id) => Some(Start::Session(id.to_owned())),
                None if argument.is_empty() => None,
                None => Some(Start::at(PathBuf::from(argument))),
            };
            cx.update(|cx| bring(start, cx));
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Some(wish) = wished.recv().await {
            cx.update(|cx| match wish {
                Wish::Show => bring(None, cx),
                Wish::New => bring(Some(Start::New), cx),
                Wish::Session(id) => bring(Some(Start::Session(id)), cx),
                Wish::Quit => quit(cx),
            });
        }
    })
    .detach();
    open(model, start, cx);
    cx.activate(true);
}

pub fn open(model: Entity<Model>, start: Option<Start>, cx: &mut App) {
    let place = none_open(cx).then(|| cx.global::<Windows>().place.clone());
    let bounds = match &place {
        Some(last) => last
            .get()
            .unwrap_or_else(|| window_place::load(&model.read(cx).store.root, cx)),
        None => WindowBounds::Windowed(Bounds::centered(None, size(px(1320.), px(860.)), cx)),
    };
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(760.), px(480.))),
        app_id: Some("debil".into()),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("debil");
        window.on_window_should_close(cx, may_close);
        let shell = cx.new(|cx| Shell::new(model, start, window, cx));
        if let Some(place) = place {
            shell.update(cx, |_, cx| {
                let note = move |_: &mut Shell, window: &mut Window, _: &mut Context<Shell>| {
                    place.set(Some(window.window_bounds()))
                };
                cx.observe_window_bounds(window, note).detach();
            });
        }
        cx.global_mut::<Windows>().open.push(Opened {
            window: window.window_handle(),
            shell: shell.downgrade(),
        });
        shell
    })
    .detach_and_log_err(cx);
}

/// The window somebody looks at, or else the one that was opened first.
fn front(cx: &mut App) -> Option<(AnyWindowHandle, WeakEntity<Shell>)> {
    let active = cx.active_window().map(|w| w.window_id());
    let open = &cx.try_global::<Windows>()?.open;
    let one = open.iter().find(|o| Some(o.window.window_id()) == active);
    let one = one.or(open.first())?;
    Some((one.window, one.shell.clone()))
}

/// Whether the window that is being made is the first one.
pub fn none_open(cx: &App) -> bool {
    let windows = cx.try_global::<Windows>();
    windows.is_none_or(|w| w.open.is_empty())
}

/// Whether this window has to say what is said once.
pub fn speaks(window: &Window, cx: &mut App) -> bool {
    front(cx).is_some_and(|(w, _)| w.window_id() == window.window_handle().window_id())
}

/// Shows a window, a new one if there is none, and goes where `start` says.
pub fn bring(start: Option<Start>, cx: &mut App) {
    let Some((window, shell)) = front(cx) else {
        let model = cx.global::<Windows>().model.clone();
        return open(model, start, cx);
    };
    let _ = window.update(cx, |_, window, cx| {
        window.activate_window();
        if let Some(start) = start {
            let _ = shell.update(cx, |shell, cx| shell.start(start, window, cx));
        }
    });
}

fn tell_tray(model: Entity<Model>, cx: &mut App) {
    let model = model.read(cx);
    let waiting = needs::list(model).into_iter().filter_map(|id| {
        let title = model.session(&id)?.title();
        Some((id, title))
    });
    let news = News {
        waiting: waiting.collect(),
        working: model.running(),
    };
    let windows = cx.global_mut::<Windows>();
    if windows.news != news {
        windows.news = news.clone();
        windows.tray.tell(news);
    }
}

/// A notification of the system, when nobody looks at a window of the app.
fn notify(model: &Entity<Model>, id: &str, cx: &mut App) {
    if cx.active_window().is_some() {
        return;
    }
    let model = model.read(cx);
    let Some(session) = model.session(id).filter(|_| model.settings.notifications) else {
        return;
    };
    let request = session.requests.first();
    let short = request.and_then(|r| needs::short(r, &session.meta.cwd));
    let actions = match (request, &short) {
        (Some(request), Some(_)) => [("allow", "Allow"), ("reject", "Reject")]
            .map(|(name, label)| SystemNotificationAction {
                id: format!("{name}:{}", request.id).into(),
                label: label.into(),
            })
            .into(),
        _ => vec![],
    };
    let body = match short {
        Some(text) => format!("Asks to run or open: {text}"),
        None => session.reason().unwrap_or_else(|| "Finished".into()),
    };
    cx.show_system_notification(SystemNotification {
        tag: format!("{NOTE}{id}").into(),
        title: visible(&session.title()).into(),
        body: visible(&body).into(),
        actions,
    });
}

fn answer(response: SystemNotificationResponse, cx: &mut App) {
    let Some(id) = response.tag.strip_prefix(NOTE).map(str::to_owned) else {
        return;
    };
    cx.dismiss_system_notification(&response.tag).detach();
    let action = response
        .action_id
        .as_deref()
        .and_then(|a| a.split_once(':'));
    let answer = match action {
        Some(("allow", request)) => Some((request, Answer::Allow { command: None })),
        Some(("reject", request)) => Some((request, Answer::Deny { feedback: None })),
        _ => None,
    };
    match answer {
        // An answer to a question that is gone by now changes nothing.
        Some((request, answer)) => {
            let model = cx.global::<Windows>().model.clone();
            model.update(cx, |model, cx| {
                model.answer(&id, request, answer, Remember::Once, cx)
            });
        }
        None => bring(Some(Start::Session(id)), cx),
    }
}

/// Ends the app, after asking if something would be lost.
fn quit(cx: &mut App) {
    let model = cx.global::<Windows>().model.clone();
    let running = model.read(cx).running();
    let unsaved = model
        .read(cx)
        .unsaved
        .values()
        .map(HashSet::len)
        .sum::<usize>();
    let Some(text) = lost(running, unsaved) else {
        return cx.quit();
    };
    let Some((window, _)) = front(cx) else {
        return cx.quit();
    };
    let _ = window.update(cx, |_, window, cx| {
        window.activate_window();
        if unsaved == 0 {
            return shell::confirm("Quit?", text, "Quit", window, cx, |_, cx| cx.quit());
        }
        let (title, buttons) = (
            "Save before you quit?",
            ("Save and quit", "Quit without saving"),
        );
        let save = |_: &mut Window, cx: &mut App| {
            let open = &cx.global::<Windows>().open;
            let all = open.iter().map(|o| (o.window, o.shell.clone())).collect();
            save(all, cx, |cx| cx.quit());
        };
        shell::save_or_lose((title.into(), text), buttons, window, cx, save, |_, cx| {
            cx.quit()
        });
    });
}

/// Saves all files of these windows, then goes on. If one could not be saved, or a question
/// about it is open, the person sees that and nothing more happens.
fn save(
    windows: Vec<(AnyWindowHandle, WeakEntity<Shell>)>,
    cx: &mut App,
    done: impl FnOnce(&mut App) + 'static,
) {
    cx.spawn(async move |cx| {
        // Not at once: the window with the question is still busy with the click.
        cx.update(|cx| {
            for (window, shell) in &windows {
                let saved = window.update(cx, |_, window, cx| {
                    if let Some(shell) = shell.upgrade() {
                        shell.update(cx, |shell, cx| shell.save_all(window, cx));
                    }
                });
                if let Err(error) = saved {
                    log::warn!("a window was not saved: {error:#}");
                }
            }
        });
        let shells = |cx: &App| -> Vec<_> {
            let shells = windows.iter().filter_map(|(_, shell)| shell.upgrade());
            shells
                .map(|s| (s.read(cx).saving(cx), s.read(cx).unsaved(cx)))
                .collect()
        };
        // Files on another computer take a while.
        while cx.update(|cx| shells(cx).iter().any(|(saving, _)| *saving)) {
            cx.background_executor().timer(crate::editor::SAVING).await;
        }
        cx.update(|cx| {
            if shells(cx).iter().all(|(_, unsaved)| *unsaved == 0) {
                done(cx);
            }
        });
    })
    .detach();
}

/// Whether a window can go without a question.
fn may_close(window: &mut Window, cx: &mut App) -> bool {
    let this = window.window_handle();
    let windows = cx.global::<Windows>();
    let shell = windows.open.iter().find(|o| o.window == this);
    let unsaved = shell
        .and_then(|o| o.shell.upgrade())
        .map_or(0, |shell| shell.read(cx).unsaved(cx));
    let last = windows.open.len() < 2;
    let running = if last && !windows.tray.is_there() {
        windows.model.read(cx).running()
    } else {
        0
    };
    let Some(text) = lost(running, unsaved) else {
        return true;
    };
    let close = |window: &mut Window, _: &mut App| window.remove_window();
    if unsaved == 0 {
        shell::confirm("Close?", text, "Close", window, cx, close);
        return false;
    }
    let (title, buttons) = (
        "Save before you close?",
        ("Save and close", "Close without saving"),
    );
    let shell = shell
        .map(|o| o.shell.clone())
        .unwrap_or_else(WeakEntity::new_invalid);
    let save = move |_: &mut Window, cx: &mut App| {
        save(vec![(this, shell.clone())], cx, move |cx| {
            let _ = this.update(cx, |_, window, _| window.remove_window());
        });
    };
    shell::save_or_lose((title.into(), text), buttons, window, cx, save, close);
    false
}

fn lost(running: usize, unsaved: usize) -> Option<String> {
    let mut text = Vec::new();
    match running {
        0 => {}
        1 => text.push("One agent is still working and will be stopped. You can continue its session later.".to_string()),
        n => text.push(format!("{n} agents are still working and will be stopped. You can continue their sessions later.")),
    }
    match unsaved {
        0 => {}
        1 => text.push("One file in the editor has changes that are not saved.".into()),
        n => text.push(format!(
            "{n} files in the editor have changes that are not saved."
        )),
    }
    (!text.is_empty()).then(|| text.join(" "))
}
