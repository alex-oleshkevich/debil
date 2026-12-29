//! An Android emulator in the panel, used together with the agent.

use crate::browser_view::ToChat;
use crate::model::{Model, ModelEvent};
use crate::theme::{HEADER, palette, scaled};
use crate::ui::*;
use debil_core::android::{
    self, Avd, Crash, Frame, Hub, Input as Touch, Line, Overview, Phase, Screen,
};
use debil_core::event::Level;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const GET_SDK: &str = "https://developer.android.com/studio";
const GET_KVM: &str = "https://developer.android.com/studio/run/emulator-acceleration";
const GET_DEVICE: &str = "https://developer.android.com/studio/run/managing-avds";
/// How long it is shown what the agent pressed.
const MARKED: Duration = Duration::from_millis(2500);
/// The wheel stands still this long before the finger that stands for it goes up.
const WHEEL: Duration = Duration::from_millis(140);
/// The log is beside the screen from this width on, and below it otherwise.
const WIDE: Pixels = px(720.);
/// In a panel that is not even this high it is beside the screen from less width on.
const LOW: Pixels = px(440.);
const WIDE_IF_LOW: Pixels = px(440.);
/// With less width the header has no room for words about the agent.
const NARROW: Pixels = px(520.);
/// The same for the words and the filter above the log.
const NARROW_LOG: Pixels = px(370.);
const LEVELS: [(char, &str); 5] = [
    ('V', "Everything"),
    ('D', "Debug and above"),
    ('I', "Info and above"),
    ('W', "Warnings and errors"),
    ('E', "Errors"),
];

static VIEWERS: AtomicU64 = AtomicU64::new(0);

pub struct AndroidView {
    session: String,
    model: Entity<Model>,
    hub: Arc<Hub>,
    to_chat: ToChat,
    viewer: u64,
    screen: Option<Screen>,
    overview: Option<Overview>,
    image: Option<Arc<RenderImage>>,
    /// The number of the frame in `image`.
    drawn: u64,
    decode: Option<Task<()>>,
    /// Changes since it was last drawn. Many mean that another tab is in front.
    unseen: usize,
    /// Room for the picture, and where it is.
    area: Rc<Cell<Size<Pixels>>>,
    bounds: Bounds<Pixels>,
    /// Of the whole tab.
    room: Rc<Cell<Size<Pixels>>>,
    pressed: bool,
    wheel: Option<(Point<f32>, Task<()>)>,
    unmark: Task<()>,
    log: bool,
    only_crashes: bool,
    all_apps: bool,
    level: char,
    filter: Entity<InputState>,
    paused: bool,
    lines: Vec<Arc<Line>>,
    crashes: Vec<Crash>,
    /// The log that `lines` were made from.
    seen: Option<u64>,
    /// The newest crash that the person has closed the note about.
    dismissed: usize,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// Passes on what the emulators do.
pub fn watch(hub: Arc<Hub>, cx: &mut Context<Model>) {
    let mut changes = hub.watch();
    cx.spawn(async move |this, cx| {
        while changes.changed().await.is_ok() {
            let told = this.update(cx, |this, cx| {
                for text in hub.news() {
                    this.message(Level::Error, text, cx);
                }
                cx.emit(ModelEvent::Android);
            });
            if told.is_err() {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
        }
    })
    .detach();
}

fn picture(frame: &Frame) -> Option<Arc<RenderImage>> {
    // The window wants blue first.
    let pixels = frame
        .data
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|[r, g, b]| [*b, *g, *r, 255]);
    let buffer = image::RgbaImage::from_raw(frame.width, frame.height, pixels.collect())?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

fn title(avd: &Avd) -> String {
    match avd.version.is_empty() {
        true => visible(&avd.name),
        false => format!("{}, {}", visible(&avd.name), avd.version),
    }
}

impl AndroidView {
    pub fn new(
        session: String,
        model: Entity<Model>,
        to_chat: ToChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hub = model.read(cx).android.clone();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter the log"));
        let subscriptions = vec![
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, ModelEvent::Android) {
                    this.sync(cx);
                }
            }),
            cx.observe(&model, |this, _, cx| this.forget_idle(cx)),
            cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refilter(cx);
                }
            }),
        ];
        hub.look();
        let mut this = Self {
            session,
            model,
            to_chat,
            viewer: VIEWERS.fetch_add(1, Ordering::Relaxed),
            screen: None,
            overview: hub.overview(),
            hub,
            image: None,
            drawn: 0,
            decode: None,
            unseen: 0,
            area: Rc::default(),
            bounds: Bounds::default(),
            room: Rc::default(),
            pressed: false,
            wheel: None,
            unmark: Task::ready(()),
            log: true,
            only_crashes: false,
            all_apps: false,
            level: 'V',
            filter,
            paused: false,
            lines: vec![],
            crashes: vec![],
            seen: None,
            dismissed: 0,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    /// The tab was opened again, and something may have been installed since.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
        if self.screen.is_none() {
            self.hub.look();
        }
    }

    fn forget_idle(&self, cx: &App) {
        let model = self.model.read(cx);
        self.hub.forget_idle(&self.session, |who| {
            model
                .session(who)
                .is_some_and(|session| session.is_working())
        });
    }

    /// The part of the width that the log gets beside the screen. `None` if it is below.
    fn beside(&self) -> Option<f32> {
        let room = self.room.get();
        match room.height < LOW {
            true => (room.width > WIDE_IF_LOW).then_some(0.6),
            false => (room.width > WIDE).then_some(0.5),
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        self.forget_idle(cx);
        self.overview = self.hub.overview();
        let new = self.hub.screen(&self.session);
        let device = |screen: &Option<Screen>| screen.as_ref().map(|s| (s.avd.id.clone(), s.since));
        if device(&new) != device(&self.screen) {
            (self.drawn, self.dismissed, self.seen, self.decode) = (0, 0, None, None);
            (self.pressed, self.wheel) = (false, None);
        }
        let lines = |screen: &Option<Screen>| screen.as_ref().map(|screen| screen.lines);
        if device(&new) != device(&self.screen) || lines(&new) != lines(&self.screen) {
            self.crashes = self.hub.crashes(&self.session);
        }
        if new.as_ref().is_none_or(|screen| screen.frame.is_none())
            && let Some(old) = self.image.take()
        {
            cx.drop_image(old, None);
        }
        let mark = |screen: &Option<Screen>| screen.as_ref().and_then(|s| s.mark.clone());
        if mark(&new) != mark(&self.screen) {
            self.unmark = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(MARKED).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            });
        }
        self.screen = new;
        self.unseen += 1;
        if self.unseen == 60 {
            self.hub.view(&self.session, self.viewer, None);
        }
        cx.notify();
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        self.seen = None;
        cx.notify();
    }

    fn read_log(&mut self, cx: &mut Context<Self>) {
        let turn = self.screen.as_ref().map(|screen| screen.lines);
        let hidden = !self.log || self.only_crashes;
        if hidden || self.seen.is_some() && (self.seen == turn || self.paused) {
            return;
        }
        self.seen = turn;
        let wanted = self.filter.read(cx).value().trim().to_lowercase();
        let least = LEVELS
            .iter()
            .position(|(level, _)| *level == self.level)
            .unwrap_or(0);
        let fits = |line: &Arc<Line>| {
            let level = LEVELS
                .iter()
                .position(|(level, _)| *level == line.level)
                .unwrap_or(LEVELS.len());
            level >= least
                && (self.all_apps || line.mine)
                && (wanted.is_empty()
                    || line.text.to_lowercase().contains(&wanted)
                    || line.tag.to_lowercase().contains(&wanted))
        };
        self.lines = self
            .hub
            .log(&self.session)
            .into_iter()
            .filter(fits)
            .collect();
        if !self.lines.is_empty() {
            self.scroll
                .scroll_to_item(self.lines.len() - 1, ScrollStrategy::Bottom);
        }
    }

    /// Only what is drawn is made into a picture, so a tab behind others costs nothing.
    fn draw(&mut self, cx: &mut Context<Self>) {
        let Some(screen) = self.screen.as_ref().filter(|s| s.frames != self.drawn) else {
            return;
        };
        let Some(frame) = screen.frame.clone().filter(|_| self.decode.is_none()) else {
            return;
        };
        let number = screen.frames;
        let work = cx.background_spawn(async move { picture(&frame) });
        self.decode = Some(cx.spawn(async move |this, cx| {
            let image = work.await;
            let _ = this.update(cx, |this, cx| {
                (this.drawn, this.decode) = (number, None);
                if let Some(old) = std::mem::replace(&mut this.image, image) {
                    cx.drop_image(old, None);
                }
                cx.notify();
            });
        }));
    }

    fn open(&mut self, avd: Avd, cx: &mut Context<Self>) {
        self.hub.open(&self.session, avd);
        self.sync(cx);
    }

    /// In parts of the picture.
    fn place(&self, at: Point<Pixels>) -> Point<f32> {
        let at = at - self.bounds.origin;
        let part = |at: Pixels, side: Pixels| (at / side.max(px(1.))).clamp(0., 1.);
        point(
            part(at.x, self.bounds.size.width),
            part(at.y, self.bounds.size.height),
        )
    }

    fn touch(&self, at: Point<f32>, down: bool) {
        self.hub.input(
            &self.session,
            Touch::Touch {
                x: at.x,
                y: at.y,
                down,
            },
        );
    }

    fn released(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.pressed) {
            self.touch(self.place(at), false);
            cx.notify();
        }
    }

    /// Phones have no wheel, so a finger moves instead.
    fn turn_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        if self.pressed {
            return;
        }
        let by = event.delta.pixel_delta(px(40.));
        let inside = |at: &Point<f32>| (0.05..0.95).contains(&at.x) && (0.05..0.95).contains(&at.y);
        let old = self.wheel.take().map(|(at, _)| at);
        let mut at = match old {
            Some(at) if inside(&at) => at,
            old => {
                if let Some(at) = old {
                    self.touch(at, false);
                }
                let at = self.place(event.position);
                self.touch(at, true);
                at
            }
        };
        at.x = (at.x + by.x / self.bounds.size.width.max(px(1.))).clamp(0., 1.);
        at.y = (at.y + by.y / self.bounds.size.height.max(px(1.))).clamp(0., 1.);
        self.touch(at, true);
        let lift = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WHEEL).await;
            let _ = this.update(cx, |this, _| {
                if let Some((at, _)) = this.wheel.take() {
                    this.touch(at, false);
                }
            });
        });
        self.wheel = Some((at, lift));
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        if stroke.key == "v" && stroke.modifiers.secondary(cx) {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                self.hub.input(&self.session, Touch::Text(text));
            }
            return cx.stop_propagation();
        }
        if stroke.modifiers.control || stroke.modifiers.alt || stroke.modifiers.platform {
            return;
        }
        let key = match stroke.key.as_str() {
            "enter" => "enter",
            "tab" => "tab",
            "backspace" => "backspace",
            "delete" => "delete",
            "escape" => "back",
            "left" => "left",
            "right" => "right",
            "up" => "up",
            "down" => "down",
            "home" => "line_start",
            "end" => "line_end",
            "pageup" => "page_up",
            "pagedown" => "page_down",
            _ => return,
        };
        self.hub.input(&self.session, Touch::Key(key));
        cx.stop_propagation();
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let view = cx.weak_entity();
        let narrow = self.room.get().width < NARROW;
        let name = |avd: &Avd| match narrow {
            true => visible(&avd.name),
            false => title(avd),
        };
        let devices = self
            .overview
            .as_ref()
            .map(|o| o.devices.clone())
            .unwrap_or_default();
        let current = self.screen.as_ref().map(|screen| screen.avd.clone());
        let color = match self.screen.as_ref().map(|screen| &screen.phase) {
            Some(Phase::Ready) => p.green,
            Some(Phase::Failed(_)) => p.red,
            Some(_) => p.orange,
            None => p.faint,
        };
        let on = self
            .screen
            .as_ref()
            .is_some_and(|s| matches!(s.phase, Phase::Ready | Phase::Booting));
        let ready = self
            .screen
            .as_ref()
            .is_some_and(|s| s.phase == Phase::Ready);
        let stoppable = on
            || self
                .screen
                .as_ref()
                .is_some_and(|s| s.phase == Phase::Starting);
        let chosen = current.as_ref().map(|avd| avd.id.clone());
        h_flex()
            .flex_none()
            .w_full()
            .h(HEADER)
            .px_2()
            .gap_1()
            .bg(p.bar)
            .border_b_1()
            .border_color(p.line)
            .child(dot(color).ml_1())
            .child(
                // A long name is cut off before a button is.
                div().min_w_0().overflow_hidden().child(
                    quiet("android-device", cx)
                        .label(current.as_ref().map_or("Choose a device".into(), name))
                        .dropdown_caret(true)
                        .disabled(devices.is_empty())
                        .dropdown_menu(move |mut menu, _, _| {
                            for device in &devices {
                                let (view, avd) = (view.clone(), device.avd.clone());
                                let state = if device.on { "" } else { " (off)" };
                                menu = menu.item(
                                    PopupMenuItem::new(format!("{}{state}", title(&avd)))
                                        .checked(chosen.as_ref() == Some(&avd.id))
                                        .on_click(move |_, _, cx| {
                                            let avd = avd.clone();
                                            let _ = view.update(cx, |this, cx| this.open(avd, cx));
                                        }),
                                );
                            }
                            menu
                        }),
                ),
            )
            .child(div().flex_1())
            .children(self.agent(cx))
            .child(
                quiet("android-rotate", cx)
                    .icon(IconName::RotateCwSquare)
                    .tooltip("Turn the device")
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, _, _| this.hub.rotate(&this.session))),
            )
            .child(
                quiet("android-log", cx)
                    .icon(IconName::ScrollText)
                    .tooltip(if self.log {
                        "Hide the log"
                    } else {
                        "Show the log"
                    })
                    .selected(self.log && on)
                    .disabled(!on)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.log = !this.log;
                        cx.notify();
                    })),
            )
            .child(
                quiet("android-stop", cx)
                    .icon(IconName::Power)
                    .tooltip("Stop the emulator")
                    .disabled(!stoppable)
                    .on_click(cx.listener(|this, _, _, _| {
                        if let Some(screen) = &this.screen {
                            this.hub.stop(&screen.avd.id);
                        }
                    })),
            )
            .into_any_element()
    }

    /// Who has the device, while an agent has something to do with it.
    fn agent(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let screen = self.screen.as_ref()?;
        if !matches!(screen.phase, Phase::Ready | Phase::Booting) {
            return None;
        }
        let waits = screen.taken || screen.waiting;
        if !waits && !screen.used {
            return None;
        }
        let (text, color) = match (screen.waiting, screen.taken) {
            (true, _) => ("The agent waits for you", p.orange),
            (_, true) => ("The agent only watches", p.soft),
            _ => ("Agent is using it", p.blue),
        };
        let narrow = self.room.get().width < NARROW;
        let sign = h_flex()
            .id("android-agent")
            .flex_none()
            .gap_1()
            .text_color(color)
            .child(Icon::new(IconName::Bot).small())
            .when(!narrow, |this| this.child(text))
            .when(narrow, |this| this.tooltip(tip(text)));
        let button = match waits {
            true => Button::new("android-back")
                .small()
                .outline()
                .label("Hand back")
                .tooltip("The agent goes on")
                .on_click(cx.listener(|this, _, _, _| this.hub.hand_back(&this.session))),
            false => Button::new("android-take")
                .small()
                .outline()
                .label("Take over")
                .tooltip("The agent waits until you hand it back")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.hub.take_over(&this.session);
                    this.focus.focus(window, cx);
                })),
        };
        let both = h_flex().flex_none().gap_2().pr_1().child(sign);
        Some(both.child(button).into_any_element())
    }

    /// A line below the picture.
    fn note(&self, color: Hsla, text: String, cx: &App) -> Div {
        let p = palette(cx);
        h_flex()
            .flex_none()
            .w_full()
            .min_h(px(32.))
            .px_3()
            .gap_2()
            .border_t_1()
            .border_color(p.line)
            .bg(p.chosen)
            .child(dot(color))
            .child(div().flex_1().min_w_0().truncate().child(text))
    }

    fn dismiss(&mut self) {
        self.dismissed = self.crashes.last().map_or(0, |crash| crash.number);
    }

    fn notes(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        let mut notes = vec![];
        let Some(screen) = &self.screen else {
            return notes;
        };
        if screen.phase == Phase::Booting && self.image.is_some() {
            let text = "Android is starting. The first start can take a few minutes.".to_owned();
            notes.push(self.note(p.orange, text, cx).into_any_element());
        }
        let narrow = self.room.get().width < NARROW;
        let crash = self.crashes.iter().rev().find(|crash| crash.mine);
        if let Some(crash) = crash.filter(|crash| crash.number > self.dismissed) {
            let text = format!(
                "Crash in {}: {}",
                visible(&crash.app),
                visible(&crash.title)
            );
            let sent = crash.clone();
            let note = self
                .note(p.red, text, cx)
                .bg(p.removed)
                .child(
                    quiet("crash-show", cx)
                        .xsmall()
                        .label("Show")
                        .on_click(cx.listener(|this, _, _, cx| {
                            (this.log, this.only_crashes) = (true, true);
                            this.dismiss();
                            cx.notify();
                        })),
                )
                .child(
                    quiet("crash-chat", cx)
                        .xsmall()
                        .map(|this| match narrow {
                            true => this
                                .icon(IconName::MessageSquarePlus)
                                .tooltip("Add to message"),
                            false => this.label("Add to message"),
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dismiss();
                            this.send_crash(&sent, window, cx);
                            cx.notify();
                        })),
                )
                .child(
                    quiet("crash-close", cx)
                        .xsmall()
                        .icon(IconName::X)
                        .tooltip("Close")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dismiss();
                            cx.notify();
                        })),
                );
            notes.push(note.into_any_element());
        }
        notes
    }

    fn send_crash(&self, crash: &Crash, window: &mut Window, cx: &mut App) {
        let note = format!(
            "{} crashed on the emulator:\n```\n{}\n```\n",
            crash.app,
            crash.lines.join("\n")
        );
        (self.to_chat.clone())(note.into(), window, cx);
    }

    /// What the agent pressed a moment ago.
    fn mark(&self, cx: &App) -> Option<AnyElement> {
        let p = palette(cx);
        let screen = self.screen.as_ref()?;
        let mark = screen
            .mark
            .as_ref()
            .filter(|mark| mark.at.elapsed() < MARKED)?;
        let rotation = screen.frame.as_ref()?.rotation;
        let [x, y, width, height] = android::shown(mark.area, rotation);
        // A place without a name is only a point.
        let (x, y, width, height) = match width == 0. {
            true => (x - 0.03, y - 0.015, 0.06, 0.03),
            false => (x, y, width, height),
        };
        let name = div()
            .absolute()
            .left_0()
            .map(|this| {
                if y > 0.1 {
                    this.bottom_full()
                } else {
                    this.top_full()
                }
            })
            .px(px(6.))
            .rounded(px(3.))
            .bg(p.blue)
            .text_color(p.on_blue)
            .text_size(scaled(11.))
            .whitespace_nowrap()
            .child(visible(&mark.name));
        let area = div()
            .absolute()
            .left(relative(x))
            .top(relative(y))
            .w(relative(width))
            .h(relative(height))
            .rounded(px(4.))
            .border_2()
            .border_color(p.blue)
            .child(name);
        Some(area.into_any_element())
    }

    /// Tells the emulator how large the picture is wanted, and remembers where it is.
    fn fit(&mut self, window: &Window) {
        let Some(screen) = &self.screen else { return };
        let most = screen.avd.size.0.max(screen.avd.size.1);
        // In steps, so that dragging the edge does not begin the stream anew for every pixel.
        let side = |side: Pixels| {
            ((f32::from(side) * window.scale_factor()) as u32 / 16 * 16).clamp(160, most)
        };
        let area = self.area.get();
        self.hub.view(
            &self.session,
            self.viewer,
            Some((side(area.width), side(area.height))),
        );
    }

    fn device(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let view = cx.entity();
        let frame = self
            .screen
            .as_ref()
            .and_then(|screen| screen.frame.as_ref());
        let shape = frame.map_or((9., 16.), |frame| (frame.width as f32, frame.height as f32));
        let room = self.area.get();
        let scale = (f32::from(room.width) / shape.0)
            .min(f32::from(room.height) / shape.1)
            .max(0.);
        let area = self.area.clone();
        let picture = div()
            .id("android-screen")
            .role(Role::Image)
            .aria_label("Screen of the emulator")
            .relative()
            .flex_none()
            .w(px((shape.0 * scale).floor()))
            .h(px((shape.1 * scale).floor()))
            .rounded(px(6.))
            .overflow_hidden()
            .border_1()
            .border_color(p.line)
            .track_focus(&self.focus)
            .child(
                canvas(
                    {
                        let view = view.clone();
                        // A note must not move the picture away under a finger.
                        move |bounds, _, cx| {
                            view.update(cx, |this, _| {
                                if !this.pressed {
                                    this.bounds = bounds;
                                }
                            })
                        }
                    },
                    move |bounds, _, window, cx| {
                        let focus = view.read(cx).focus.clone();
                        window.handle_input(&focus, ElementInputHandler::new(bounds, view), cx);
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(
                self.image
                    .clone()
                    .map(|image| img(image).size_full().object_fit(ObjectFit::Fill)),
            )
            .children(self.mark(cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.pressed = true;
                    this.touch(this.place(event.position), true);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, _| {
                if this.pressed {
                    this.touch(this.place(event.position), true);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| this.released(event.position, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| this.released(event.position, cx)),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                this.turn_wheel(event, cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key(event, cx)));
        let button = |id: &'static str, icon, label: &'static str, key: &'static str| {
            quiet(id, cx)
                .icon(icon)
                .tooltip(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.hub.input(&this.session, Touch::Key(key));
                    this.focus.focus(window, cx);
                }))
        };
        let asks = cx.entity();
        let shown = self.image.is_some() && !self.is_stopping();
        v_flex()
            .size_full()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .m_3()
                    .child(
                        canvas(
                            move |bounds, window, cx| {
                                if area.replace(bounds.size) != bounds.size {
                                    window.request_animation_frame();
                                }
                                asks.update(cx, |this, _| this.fit(window));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        h_flex()
                            .size_full()
                            .justify_center()
                            .when(shown, |this| this.child(picture)),
                    )
                    .when(!shown, |this| {
                        this.child(div().absolute().inset_0().child(self.starting(cx)))
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .h(px(32.))
                    .pb_2()
                    .justify_center()
                    .gap_4()
                    .child(button(
                        "android-key-back",
                        IconName::ChevronLeft,
                        "Back",
                        "back",
                    ))
                    .child(button("android-key-home", IconName::Circle, "Home", "home"))
                    .child(button(
                        "android-key-recent",
                        IconName::Square,
                        "Recent",
                        "recents",
                    )),
            )
            .into_any_element()
    }

    fn is_stopping(&self) -> bool {
        let screen = self.screen.as_ref();
        screen.is_some_and(|screen| screen.phase == Phase::Stopping)
    }

    fn starting(&self, cx: &App) -> AnyElement {
        let p = palette(cx);
        let (title, text) = match self.is_stopping() {
            true => ("Stopping the emulator", ""),
            false => (
                "Starting the emulator",
                "The first start can take a few minutes.",
            ),
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .child(busy(px(20.), p.soft))
            .child(div().font_medium().child(title))
            .child(
                div()
                    .text_center()
                    .text_size(scaled(13.))
                    .text_color(p.soft)
                    .child(text),
            )
            .into_any_element()
    }

    fn failed(&self, reason: &str, cx: &mut Context<Self>) -> AnyElement {
        let avd = self.screen.as_ref().map(|screen| screen.avd.clone());
        blank(
            IconName::TriangleAlert,
            "This emulator cannot be used now",
            visible(reason),
            cx,
        )
        .child(
            h_flex()
                .pt_2()
                .gap_2()
                .child(
                    solid("android-again", cx)
                        .label("Try again")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(avd) = avd.clone() {
                                this.open(avd, cx);
                            }
                        })),
                )
                .child(
                    quiet("android-all", cx)
                        .label("Show all devices")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.hub.leave(&this.session);
                            this.hub.look();
                            this.sync(cx);
                        })),
                ),
        )
        .into_any_element()
    }

    /// What is there, or what is missing.
    fn devices(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let Some(overview) = &self.overview else {
            return h_flex()
                .size_full()
                .justify_center()
                .child(busy(px(20.), p.soft))
                .into_any_element();
        };
        let row = |id: SharedString| h_flex().id(id).w_full().h(px(26.)).px_3().gap_2();
        let sign = |good: bool| {
            let (icon, color) = if good {
                (IconName::Check, p.green)
            } else {
                (IconName::X, p.red)
            };
            Icon::new(icon).small().text_color(color)
        };
        let how = |id: &'static str, url: &'static str| {
            link(id, "How to", cx)
                .tooltip(url)
                .on_click(move |_, _, cx| cx.open_url(url))
        };
        let sdk = &overview.sdk;
        let path = |path: &std::path::PathBuf| visible(&path.to_string_lossy());
        let missing = sdk.root.is_none()
            || sdk.adb.is_none()
            || sdk.emulator.is_none()
            || overview.obstacle.is_some()
            || overview.devices.is_empty();
        let mut checks: Vec<AnyElement> = vec![];
        if missing {
            for (name, lost, place) in [
                ("Android SDK", "The Android SDK is not installed", &sdk.root),
                ("adb", "adb is missing in the SDK", &sdk.adb),
                (
                    "Emulator",
                    "The emulator is missing in the SDK",
                    &sdk.emulator,
                ),
            ] {
                let line = row(name.into()).child(sign(place.is_some()));
                checks.push(
                    match place {
                        Some(place) => line.child(div().flex_none().child(name)).child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.faint)
                                .child(path(place)),
                        ),
                        None => line
                            .child(div().flex_1().min_w_0().truncate().child(lost))
                            .child(how(name, GET_SDK)),
                    }
                    .into_any_element(),
                );
            }
            if let Some(obstacle) = &overview.obstacle {
                let line = row("obstacle".into()).child(sign(false));
                let text = div().flex_1().min_w_0().truncate().child(visible(obstacle));
                checks.push(
                    line.child(text)
                        .child(how("how-kvm", GET_KVM))
                        .into_any_element(),
                );
            }
            if overview.devices.is_empty() && sdk.root.is_some() {
                let line = row("no-device".into()).child(sign(false));
                let text = div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child("There is no virtual device yet");
                checks.push(
                    line.child(text)
                        .child(how("how-device", GET_DEVICE))
                        .into_any_element(),
                );
            }
        }
        let startable = overview.obstacle.is_none() && sdk.emulator.is_some();
        let devices = overview.devices.iter().map(|device| {
            let (avd, id) = (device.avd.clone(), device.avd.id.clone());
            let ending = self.hub.is_ending(&id);
            let usable = !ending && (device.on || startable);
            let action = if device.on { "Open" } else { "Start" };
            row(format!("device-{id}").into())
                .role(Role::Button)
                .aria_label(format!("{action} {}", title(&avd)))
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .child(dot(if device.on { p.green } else { p.edge }))
                .child(div().flex_1().min_w_0().truncate().child(title(&avd)))
                .when(ending, |this| {
                    this.child(div().text_color(p.soft).child("stopping"))
                })
                .when(device.on && !ending, |this| {
                    this.child(div().text_color(p.soft).child("running")).child(
                        quiet(SharedString::from(format!("stop-{id}")), cx)
                            .xsmall()
                            .label("Stop")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.hub.stop(&id);
                            })),
                    )
                })
                .when(usable, |this| {
                    this.cursor_pointer()
                        .hover(|style| style.bg(p.fill))
                        .child(div().text_color(p.blue).child(action))
                        .on_click(cx.listener(move |this, _, _, cx| this.open(avd.clone(), cx)))
                })
        });
        let devices: Vec<_> = devices.collect();
        let caption = |text: &'static str| {
            div()
                .px_3()
                .pt_3()
                .pb_1()
                .text_size(scaled(12.))
                .text_color(p.soft)
                .child(text)
        };
        v_flex()
            .id("android-devices")
            .size_full()
            .overflow_y_scroll()
            .when(missing, |this| {
                this.child(caption("What an emulator needs"))
                    .children(checks)
            })
            .when(!devices.is_empty(), |this| {
                this.child(caption("Emulators")).children(devices)
            })
            .child(
                h_flex().px_1().pt_2().child(
                    link("android-look", "Look again", cx)
                        .on_click(cx.listener(|this, _, _, _| this.hub.look())),
                ),
            )
            .into_any_element()
    }

    fn log_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let view = cx.weak_entity();
        let (level, all) = (self.level, self.all_apps);
        let count = self.crashes.len();
        let tab = |id: &'static str, crashes: bool, cx: &mut Context<Self>| {
            quiet(id, cx)
                .xsmall()
                .selected(self.only_crashes == crashes)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.only_crashes = crashes;
                    if crashes {
                        this.dismiss();
                    }
                    cx.notify();
                }))
        };
        let crashes = h_flex().gap_1().child("Crashes").when(count > 0, |this| {
            this.child(div().text_color(p.red).child(count.to_string()))
        });
        let lines = !self.only_crashes;
        let narrow = self.room.get().width * self.beside().unwrap_or(1.) < NARROW_LOG;
        let what = quiet("log-what", cx).xsmall();
        let what = match narrow {
            true => what.icon(IconName::ListFilter).tooltip("What is shown"),
            false => what
                .label(if all { "All apps" } else { "Your apps" })
                .dropdown_caret(true),
        };
        let filters = lines && (!narrow || !self.filter.read(cx).value().is_empty());
        let header = h_flex()
            .flex_none()
            .w_full()
            .h(HEADER)
            .px_2()
            .gap_1()
            .bg(p.bar)
            .border_b_1()
            .border_color(p.line)
            .child(tab("log-lines", false, cx).label("Log"))
            .child(
                tab("log-crashes", true, cx)
                    .accessibility_label(format!("Crashes: {count}"))
                    .child(crashes),
            )
            .child(div().flex_1().when(filters, |this| {
                this.child(
                    Input::new(&self.filter)
                        .xsmall()
                        .aria_label("Filter the log"),
                )
            }))
            .when(lines, |this| {
                this.child(what.dropdown_menu(move |mut menu, _, _| {
                    for (every, label) in [(false, "Your apps"), (true, "All apps and Android")] {
                        let view = view.clone();
                        menu = menu.item(PopupMenuItem::new(label).checked(all == every).on_click(
                            move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.all_apps = every;
                                    this.refilter(cx);
                                });
                            },
                        ));
                    }
                    menu = menu.separator();
                    for (least, label) in LEVELS {
                        let view = view.clone();
                        menu =
                            menu.item(PopupMenuItem::new(label).checked(level == least).on_click(
                                move |_, _, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.level = least;
                                        this.refilter(cx);
                                    });
                                },
                            ));
                    }
                    menu
                }))
                .child(
                    quiet("log-pause", cx)
                        .xsmall()
                        .icon(if self.paused {
                            IconName::Play
                        } else {
                            IconName::Pause
                        })
                        .tooltip(if self.paused { "Go on" } else { "Pause" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.paused = !this.paused;
                            cx.notify();
                        })),
                )
                .child(
                    quiet("log-chat", cx)
                        .xsmall()
                        .icon(IconName::MessageSquarePlus)
                        .tooltip("Add to message")
                        .disabled(self.lines.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| this.send_log(window, cx))),
                )
            })
            .child(
                quiet("log-clear", cx)
                    .xsmall()
                    .icon(IconName::Ban)
                    .tooltip("Clear")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.clear_log(&this.session);
                        this.refilter(cx);
                    })),
            );
        let body = if self.only_crashes {
            self.crash_list(cx)
        } else {
            self.log_lines(cx)
        };
        v_flex()
            .size_full()
            .bg(p.page)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(scaled(12.))
                    .child(body),
            )
            .into_any_element()
    }

    fn send_log(&self, window: &mut Window, cx: &mut App) {
        let newest = self.lines.len().saturating_sub(100);
        let text: String = self.lines[newest..]
            .iter()
            .map(|line| format!("{} {} {}: {}\n", line.time, line.level, line.tag, line.text))
            .collect();
        (self.to_chat.clone())(
            format!("Log of the emulator:\n```\n{text}```\n").into(),
            window,
            cx,
        );
    }

    fn log_lines(&self, cx: &App) -> AnyElement {
        let p = palette(cx);
        if self.lines.is_empty() {
            let text = match (
                self.filter.read(cx).value().is_empty() && self.level == 'V',
                self.all_apps,
            ) {
                (false, _) => "No line fits.",
                (_, true) => "The log is empty.",
                _ => {
                    "The apps you installed have logged nothing. The menu above also shows the log of Android itself."
                }
            };
            return div()
                .p_3()
                .font_family(crate::theme::SANS)
                .text_color(p.soft)
                .child(text)
                .into_any_element();
        }
        let lines = self.lines.clone();
        uniform_list("android-lines", lines.len(), move |range, _, _| {
            let row = |index: usize| {
                let line = &lines[index];
                let color = match line.level {
                    'E' | 'F' => p.red,
                    'W' => p.orange,
                    _ => p.text,
                };
                let time = line
                    .time
                    .split([' ', '.'])
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                h_flex()
                    .id(index)
                    .w_full()
                    .h(px(20.))
                    .px_3()
                    .gap_2()
                    .when(matches!(line.level, 'E' | 'F'), |this| this.bg(p.removed))
                    .child(div().flex_none().text_color(p.faint).child(time))
                    .child(
                        div()
                            .flex_none()
                            .text_color(color)
                            .child(line.level.to_string()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(104.))
                            .truncate()
                            .text_color(p.soft)
                            .child(visible(&line.tag)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(color)
                            .child(visible(&line.text)),
                    )
                    .tooltip(tip(visible(&line.text)))
            };
            range.map(row).collect()
        })
        .track_scroll(&self.scroll)
        .size_full()
        .into_any_element()
    }

    fn crash_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        if self.crashes.is_empty() {
            let text = "No app has crashed.";
            return div()
                .p_3()
                .font_family(crate::theme::SANS)
                .text_color(p.soft)
                .child(text)
                .into_any_element();
        }
        let crashes = self.crashes.iter().enumerate().rev().map(|(index, crash)| {
            let sent = crash.clone();
            let head = h_flex()
                .w_full()
                .gap_2()
                .child(div().flex_none().font_medium().child(visible(&crash.app)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.faint)
                        .child(crash.time.clone()),
                )
                .child(
                    quiet(("crash", index), cx)
                        .xsmall()
                        .icon(IconName::MessageSquarePlus)
                        .tooltip("Add to message")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.send_crash(&sent, window, cx)
                        })),
                );
            v_flex()
                .w_full()
                .px_3()
                .py_2()
                .gap_1()
                .border_b_1()
                .border_color(p.line)
                .child(head)
                .child(div().text_color(p.red).child(visible(&crash.title)))
                .child(
                    div()
                        .text_color(p.soft)
                        .child(visible_lines(&crash.lines.join("\n"))),
                )
        });
        let crashes: Vec<_> = crashes.collect();
        div()
            .id("android-crashes")
            .size_full()
            .overflow_y_scroll()
            .children(crashes)
            .into_any_element()
    }
}

impl Drop for AndroidView {
    fn drop(&mut self) {
        self.hub.let_go(&self.session);
        self.hub.view(&self.session, self.viewer, None);
    }
}

impl EntityInputHandler for AndroidView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        if !text.is_empty() {
            self.hub.input(&self.session, Touch::Text(text.into()));
        }
    }

    // The device shows only what is finished.
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(Bounds::new(bounds.center(), size(px(1.), px(20.))))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for AndroidView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.unseen = 0;
        self.draw(cx);
        self.read_log(cx);
        let p = palette(cx);
        let phase = self.screen.as_ref().map(|screen| screen.phase.clone());
        let content = match &phase {
            None => self.devices(cx),
            Some(Phase::Failed(reason)) => self.failed(reason, cx),
            Some(_) => self.device(cx),
        };
        let log = self.log && matches!(phase, Some(Phase::Ready | Phase::Booting));
        let beside = self.beside();
        let room = self.room.clone();
        let content = div()
            .flex()
            .when(beside.is_none(), |this| this.flex_col())
            .flex_1()
            .min_h_0()
            .w_full()
            .child(div().flex_1().min_w_0().min_h_0().child(content))
            .when(log, |this| {
                this.child(
                    div()
                        .flex_none()
                        .border_color(p.line)
                        .map(|this| match beside {
                            Some(part) => this.w(relative(part)).h_full().border_l_1(),
                            None => this.w_full().h(relative(0.32)).border_t_1(),
                        })
                        .child(self.log_panel(cx)),
                )
            });
        v_flex()
            .relative()
            .size_full()
            .key_context("Android")
            .child(
                canvas(
                    move |bounds, window, _| {
                        if room.replace(bounds.size) != bounds.size {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(self.header(cx))
            .child(content)
            .children(self.notes(cx))
    }
}
