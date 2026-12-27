//! A page of the user's Chrome drawn in the panel, used together with the agent.

mod design;

use crate::model::{Model, ModelEvent};
use crate::question::Question;
use crate::shell::confirm;
use crate::theme::palette;
use crate::ui::*;
use crate::{FindText, OpenTools, PageBack, PageForward, PrintPage, ReloadPage};
use debil_core::browser::{self, LogLevel, Step, Tab};
use debil_core::event::{Level, Prompt};
use gpui_kit::assets::IconName;
use gpui_kit::base::actions::SelectDown;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use design::{DesignEvent, DesignPanel, short as last_part};
use gpui_kit::*;
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// Sizes of common devices, in CSS pixels.
const DEVICES: [(&str, u32, u32); 4] = [
    ("Phone", 390, 844),
    ("Tablet", 820, 1180),
    ("Laptop", 1280, 800),
    ("Desktop", 1920, 1080),
];

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Use,
    /// The next click picks an element for the chat, and a dragged rectangle everything in it.
    Pick,
    /// The next click picks an element to try out another look.
    Design,
}

/// Puts something into the message box that belongs to these pages.
pub type ToChat = Rc<dyn Fn(Prompt, &mut Window, &mut App)>;

/// An element under the pointer: its place on the page, and what it is.
type Hovered = ([f64; 4], String);

/// What the drawer below the page shows.
#[derive(Clone, Copy, PartialEq)]
enum Drawer {
    Console,
    Network,
}

pub struct BrowserView {
    session: String,
    model: Entity<Model>,
    to_chat: ToChat,
    tab: Option<Tab>,
    /// The pages before and after the open one: how far away, title and address.
    visited: Vec<(i64, String, String)>,
    image: Option<Arc<RenderImage>>,
    /// The frame that came while another one was decoded.
    next: Option<Option<Arc<Vec<u8>>>>,
    decode: Option<Task<()>>,
    /// The answer to what the page asks.
    answer: Entity<InputState>,
    asked_for: Option<browser::Dialog>,
    /// What an input method is writing, before it is accepted.
    marked: String,
    /// Pages of links, to tell new ones from those that were there.
    known: Vec<String>,
    address: Entity<InputState>,
    find: Entity<InputState>,
    finding: bool,
    drawer: Option<Drawer>,
    script: Entity<InputState>,
    scroll: ScrollHandle,
    /// Lines in the drawer at the last look, to follow new ones.
    lines: usize,
    tool: Tool,
    drag: Option<(Point<f64>, Point<f64>)>,
    /// While the next click picks something.
    hovered: Option<Hovered>,
    /// Asks for one place at a time, and then for the last one meanwhile.
    hovering: Option<Task<()>>,
    hover_next: Option<Point<f64>>,
    design: Option<(Entity<DesignPanel>, Subscription, Subscription)>,
    /// The page has moved, so the picked element may be somewhere else.
    follow: Option<Task<()>>,
    /// The button went down on the page.
    pressed: bool,
    /// Where the last click was.
    last: Point<f64>,
    /// Where the pointer of the agent was before.
    came_from: Point<f64>,
    /// Where the menu of the page was opened.
    menu_at: Point<f64>,
    device: Option<(u32, u32)>,
    zoom: f64,
    /// Where the page is drawn, and how much smaller than its CSS size.
    bounds: Bounds<Pixels>,
    /// The size each page was last given.
    asked: HashMap<String, (u32, u32, bool)>,
    opening: bool,
    /// The open list of choices of a field, and what it was made from.
    choices: Option<(browser::Choice, Entity<PopupMenu>, Subscription)>,
    /// The page is waiting for these files, and the person is choosing them.
    wish: Option<browser::FileWish>,
    /// The page that could not be opened, and why. Stays until the next try.
    failed: Option<(String, String)>,
    /// Another page was chosen, so the address has to follow.
    renew: bool,
    /// How wide all of it was drawn last.
    width: Rc<Cell<Pixels>>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

fn size_label(bytes: u64) -> String {
    match bytes {
        0 => String::new(),
        1..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{} KB", bytes / 1_000),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

fn decode(jpeg: &[u8]) -> Option<Arc<RenderImage>> {
    let mut pixels = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .ok()?
        .into_rgba8();
    // The window wants blue first.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let frame = image::Frame::new(pixels);
    Some(Arc::new(RenderImage::new(vec![frame])))
}

impl BrowserView {
    pub fn new(
        session: String,
        model: Entity<Model>,
        folder: Option<&Path>,
        to_chat: ToChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(folder) = folder {
            model.read(cx).hub.belongs(&session, folder);
        }
        let address =
            cx.new(|cx| InputState::new(window, cx).placeholder("localhost:3000 or any address"));
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("Find on this page"));
        let script = cx.new(|cx| InputState::new(window, cx).placeholder("Run JavaScript"));
        let subscriptions = vec![
            cx.subscribe_in(&script, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.run_script(window, cx);
                }
            }),
            cx.subscribe_in(&model, window, |this, _, event, window, cx| {
                if matches!(event, ModelEvent::Browser) {
                    this.sync(window, cx);
                }
            }),
            cx.subscribe_in(
                &address,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.go(window, cx);
                    }
                },
            ),
            cx.subscribe(&find, |this, _, event: &InputEvent, cx| {
                if let InputEvent::PressEnter { shift, .. } = event {
                    this.search(*shift, cx);
                }
            }),
        ];
        let mut this = Self {
            session,
            model,
            to_chat,
            tab: None,
            visited: vec![],
            image: None,
            next: None,
            decode: None,
            answer: cx.new(|cx| InputState::new(window, cx).placeholder("Your answer")),
            asked_for: None,
            marked: String::new(),
            known: vec![],
            address,
            find,
            finding: false,
            drawer: None,
            script,
            scroll: ScrollHandle::new(),
            lines: 0,
            tool: Tool::Use,
            drag: None,
            hovered: None,
            hovering: None,
            hover_next: None,
            design: None,
            follow: None,
            pressed: false,
            last: Point::default(),
            came_from: Point::default(),
            menu_at: Point::default(),
            device: None,
            zoom: 1.,
            bounds: Bounds::default(),
            asked: HashMap::new(),
            opening: false,
            choices: None,
            wish: None,
            failed: None,
            renew: false,
            width: Rc::default(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    /// What the open page is called.
    pub fn title(&self) -> Option<String> {
        let tab = self.tab.as_ref().filter(|tab| tab.url != "about:blank")?;
        Some(match tab.title.is_empty() {
            true => tab.url.clone(),
            false => tab.title.clone(),
        })
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        if self.tab.is_none() {
            self.address.focus_handle(cx).focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
    }

    /// Takes over what the browser shows now.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.model.read(cx).hub.clone();
        let mut tabs = hub.tabs(&self.session);
        let current = self.tab.as_ref().map(|t| t.id.clone());
        // A link of the open page made another one, which is what the person wants to see.
        let from_here = |t: &&Tab| {
            !self.known.contains(&t.id) && current.is_some() && t.opener == current && !t.agent
        };
        if let Some(id) = tabs.iter().find(from_here).map(|t| t.id.clone()) {
            self.known.push(id.clone());
            self.select(&id, cx);
            return self.sync(window, cx);
        }
        self.known = tabs.iter().map(|t| t.id.clone()).collect();
        let new = match tabs.iter().position(|t| Some(&t.id) == current.as_ref()) {
            Some(index) => Some(tabs.swap_remove(index)),
            None => tabs.pop(),
        };
        let renew = std::mem::take(&mut self.renew);
        let place = |tab: &Option<Tab>| tab.as_ref().map(|t| (t.url.clone(), t.wanted.clone()));
        let same = place(&new) == place(&self.tab);
        let moved = renew || !same;
        let ids: Vec<String> = tabs.iter().chain(&new).map(|t| t.id.clone()).collect();
        self.asked.retain(|id, _| ids.contains(id));
        let drawn =
            new.as_ref().map(|t| (&t.id, t.frames)) != self.tab.as_ref().map(|t| (&t.id, t.frames));
        if drawn {
            self.draw(new.as_ref().and_then(|t| t.frame.clone()), cx);
            self.follow(cx);
        }
        // What was picked is on another page.
        if let Some((panel, ..)) = &self.design
            && new.as_ref().is_none_or(|t| t.id != panel.read(cx).tab)
        {
            self.end_design(cx);
        }
        if let Some(tab) = new.as_ref().filter(|_| moved)
            && !self.address.focus_handle(cx).is_focused(window)
        {
            let url = match tab.url == "about:blank" {
                true => tab.wanted.clone(),
                false => tab.url.clone(),
            };
            self.address
                .update(cx, |input, cx| input.set_value(url, window, cx));
        }
        // What did not open can be put right there.
        if let Some((url, _)) = self.failed.as_ref().filter(|_| renew && new.is_none()) {
            let url = url.clone();
            self.address
                .update(cx, |input, cx| input.set_value(url, window, cx));
        }
        let page = |tab: &Option<Tab>| {
            tab.as_ref()
                .map(|t| (t.id.clone(), t.url.clone(), t.title.clone(), t.loading))
        };
        let look = page(&new) != page(&self.tab) || renew;
        let place = |tab: &Option<Tab>| tab.as_ref().and_then(|tab| tab.pointer);
        if let (Some(old), Some(new)) = (place(&self.tab), place(&new))
            && old != new
        {
            self.came_from = point(old.x, old.y);
        }
        self.tab = new;
        let asked = self.tab.as_ref().and_then(|t| t.dialog.clone());
        if asked != self.asked_for {
            if let Some(dialog) = asked.as_ref().filter(|d| d.kind == "prompt") {
                let text = dialog.answer.clone();
                (self.answer).update(cx, |input, cx| input.set_value(text, window, cx));
            }
            self.asked_for = asked;
        }
        let choice = self.tab.as_ref().and_then(|t| t.choice.clone());
        if choice.as_ref() != self.choices.as_ref().map(|c| &c.0) {
            self.choices = None;
            if let Some(choice) = choice {
                self.open_choices(choice, window, cx);
            }
        }
        let wish = self.tab.as_ref().and_then(|t| t.files.clone());
        if wish != self.wish {
            self.wish = wish;
            self.choose_files(window, cx);
        }
        if look {
            self.look_back(cx);
        }
        cx.notify();
    }

    /// Shows the choices of a field as a menu, as the browser's own list is not in its picture.
    fn open_choices(
        &mut self,
        choice: browser::Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (view, list) = (cx.weak_entity(), choice.clone());
        let width = px((choice.place[2] * self.scale().x) as f32);
        let menu = PopupMenu::build(window, cx, move |mut menu, _, _| {
            menu = menu
                .min_w(width.max(px(120.)))
                .max_h(px(320.))
                .scrollable(true);
            let mut group = "";
            for (index, option) in list.options.iter().enumerate() {
                if option.group != group {
                    group = &option.group;
                    menu = match group {
                        "" => menu.separator(),
                        name => menu.label(visible(name)),
                    };
                }
                let view = view.clone();
                let item = PopupMenuItem::new(visible(&option.text))
                    .checked(option.chosen)
                    .disabled(option.disabled)
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.end_choices(Some(index), window, cx);
                        });
                    });
                menu = menu.item(item);
            }
            menu
        });
        let ended = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.end_choices(None, window, cx);
        });
        menu.focus_handle(cx).focus(window, cx);
        // The arrow keys go on from the chosen one, as in any browser.
        let usable = choice.options.iter().filter(|o| !o.disabled);
        if let Some(steps) = usable.clone().position(|o| o.chosen) {
            window.on_next_frame(move |window, cx| {
                for _ in 0..=steps {
                    window.dispatch_action(Box::new(SelectDown), cx);
                }
            });
        }
        self.choices = Some((choice, menu, ended));
    }

    fn end_choices(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((choice, ..)) = self.choices.take() else {
            return;
        };
        self.focus.focus(window, cx);
        if let Some(id) = self.tab.as_ref().map(|t| t.id.clone()) {
            self.run(cx, move |hub| async move {
                hub.choose(&id, &choice, index).await
            });
        }
        cx.notify();
    }

    /// The list of choices under its field.
    fn choices(&self) -> Option<AnyElement> {
        let (choice, menu, _) = self.choices.as_ref()?;
        let scale = self.scale();
        let [x, y, _, height] = choice.place;
        let at = point(
            self.bounds.origin.x + px((x * scale.x) as f32),
            self.bounds.origin.y + px(((y + height) * scale.y) as f32),
        );
        let menu = anchored()
            .position(at)
            .snap_to_window_with_margin(px(8.))
            .child(menu.clone());
        Some(deferred(menu).with_priority(1).into_any_element())
    }

    /// Asks for the files that a page wants.
    fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(wish), Some(tab)) = (self.wish.clone(), &self.tab) else {
            return;
        };
        let id = tab.id.clone();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: wish.many,
            prompt: Some("Give to the page".into()),
        });
        let give = move |this: &mut Self, files: Vec<PathBuf>, cx: &mut Context<Self>| {
            let (id, wish) = (id.clone(), wish.clone());
            this.run(
                cx,
                move |hub| async move { hub.give(&id, &wish, &files).await },
            );
        };
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(files)) => give(this, files.unwrap_or_default(), cx),
                // Without a dialog service, such as on a bare window manager, a path can be typed.
                Ok(Err(_)) => {
                    give(this, vec![], cx);
                    let view = cx.weak_entity();
                    Question::new("Give a file to the page", "File, such as ~/a.pdf", "Give")
                        .check(|text| match crate::home::typed_path(text).is_file() {
                            true => None,
                            false => Some("There is no such file.".into()),
                        })
                        .ask(window, cx, move |text, _, cx| {
                            let file = crate::home::typed_path(&text);
                            let _ = view.update(cx, |this, cx| give(this, vec![file], cx));
                        });
                }
                Err(_) => give(this, vec![], cx),
            });
        })
        .detach();
    }

    /// Asks which pages are before and after this one.
    fn look_back(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.tab.as_ref().map(|t| t.id.clone()) else {
            return self.visited.clear();
        };
        let asked = id.clone();
        let list = self.model.update(cx, |model, cx| {
            // A page that is just closing has no list, which needs no message.
            model.browse(cx, move |hub| async move {
                Ok(hub.visited(&asked).await.unwrap_or_default())
            })
        });
        cx.spawn(async move |this, cx| {
            let list = list.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if this.tab.as_ref().is_some_and(|t| t.id == id) {
                    this.visited = list;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A step button; its context menu lists the pages in that direction.
    fn step(&self, back: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = self.tab.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        let by = if back { -1 } else { 1 };
        let mut pages: Vec<_> = self
            .visited
            .iter()
            .filter(|(at, _, url)| at.signum() == by && url != "about:blank")
            .cloned()
            .collect();
        pages.sort_by_key(|(at, ..)| at.abs());
        pages.truncate(15);
        let (name, icon, tip) = match back {
            true => (
                "page-back",
                IconName::ArrowLeft,
                "Back (Alt+←); right-click for the list",
            ),
            false => (
                "page-forward",
                IconName::ArrowRight,
                "Forward (Alt+→); right-click for the list",
            ),
        };
        let button = quiet(name, cx)
            .icon(icon)
            .tooltip(tip)
            .disabled(pages.is_empty())
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _: &ClickEvent, _, cx| {
                    let id = id.clone();
                    this.run(cx, move |hub| async move { hub.history(&id, by).await });
                }
            }));
        if pages.is_empty() {
            return button.into_any_element();
        }
        let view = cx.weak_entity();
        div()
            .id((name, 1usize))
            .child(button)
            .context_menu(move |mut menu, _, _| {
                for (at, title, url) in &pages {
                    let label = if title.trim().is_empty() { url } else { title };
                    let (view, id, at) = (view.clone(), id.clone(), *at);
                    menu =
                        menu.item(
                            PopupMenuItem::new(crate::session_view::cut_middle(label, 60))
                                .on_click(move |_, _, cx| {
                                    let id = id.clone();
                                    let _ = view.update(cx, |this, cx| {
                                        this.run(cx, move |hub| async move {
                                            hub.history(&id, at).await
                                        })
                                    });
                                }),
                        );
                }
                menu
            })
            .into_any_element()
    }

    fn end_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = false;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.model.read(cx).hub.tab(id) else {
            return;
        };
        if self.tab.as_ref().is_some_and(|t| t.id == tab.id) {
            return;
        }
        // The last page must not stand under the address of this one.
        if let Some(old) = self.image.take() {
            cx.drop_image(old, None);
        }
        self.draw(tab.frame.clone(), cx);
        self.tab = Some(tab);
        let id = id.to_owned();
        self.run(cx, move |hub| async move { hub.show(&id).await });
        // Fills in the address.
        self.renew = true;
        cx.notify();
    }

    /// Looks again where the picked element is, now and then while the page moves.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.design.is_none() || self.follow.is_some() {
            return;
        }
        self.follow = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let _ = this.update(cx, |this, cx| {
                this.follow = None;
                if let Some((panel, ..)) = &this.design {
                    panel.update(cx, |panel, cx| panel.step(Step::Look, cx));
                }
            });
        }));
    }

    fn start_design(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab.as_ref().filter(|t| !t.is_tools()) else {
            return;
        };
        let (model, id) = (self.model.clone(), tab.id.clone());
        let panel = cx.new(|cx| DesignPanel::new(model, id, window, cx));
        let told = cx.subscribe_in(&panel, window, |this, _, event, window, cx| match event {
            DesignEvent::Send => this.send_design(window, cx),
            DesignEvent::Close => this.end_design(cx),
        });
        let seen = cx.observe(&panel, |_, _, cx| cx.notify());
        // What was changed before is still on the page.
        panel.update(cx, |panel, cx| panel.step(Step::Look, cx));
        self.design = Some((panel, told, seen));
        self.tool = Tool::Design;
        cx.notify();
    }

    fn end_design(&mut self, cx: &mut Context<Self>) {
        self.design = None;
        self.tool = Tool::Use;
        self.hovered = None;
        cx.notify();
    }

    /// Asks the agent to make the changes for good, with a picture of how it should look.
    fn send_design(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((panel, ..)), Some(tab)) = (&self.design, &self.tab) else {
            return;
        };
        let draft = panel.read(cx).draft.clone();
        let text = browser::wish(&tab.url, &draft.changes);
        let mut places: Vec<_> = draft.changes.iter().map(|c| &c.selector).collect();
        places.dedup();
        // One element fills the picture. Several are seen on the page as a whole.
        let one = draft.look.filter(|look| places == [&look.selector]);
        self.snap(tab.id.clone(), one.map(|look| look.rect), text, window, cx);
        self.end_design(cx);
    }

    /// Finds out what is under the pointer while something is being picked.
    fn hover(&mut self, at: Point<f64>, cx: &mut Context<Self>) {
        self.hover_next = Some(at);
        if self.hovering.is_none() {
            self.hover_now(cx);
        }
    }

    fn hover_now(&mut self, cx: &mut Context<Self>) {
        let (Some(at), Some(tab)) = (self.hover_next.take(), &self.tab) else {
            return self.hovering = None;
        };
        let id = tab.id.clone();
        let found = self.model.update(cx, |model, cx| {
            model.try_browse(cx, move |hub| async move { hub.element_at(&id, at.x, at.y).await })
        });
        self.hovering = Some(cx.spawn(async move |this, cx| {
            let found = found.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                let picking = this.tool != Tool::Use;
                this.hovered = found.filter(|_| picking).map(|element| {
                    let [.., width, height] = element.rect;
                    let name = match element.components.last() {
                        Some(component) => component.clone(),
                        None => last_part(&element.selector).to_owned(),
                    };
                    (element.rect, format!("{name}  {width:.0} × {height:.0}"))
                });
                cx.notify();
                this.hover_now(cx);
            });
        }));
    }

    /// Shows the browser's own developer tools, at the element of a place if there is one.
    fn open_tools(&mut self, at: Option<Point<f64>>, cx: &mut Context<Self>) {
        let Some(tab) = self.tab.as_ref().filter(|t| !t.is_tools()) else {
            return;
        };
        let (id, dark) = (tab.id.clone(), cx.theme().is_dark());
        let opened = self.model.update(cx, |model, cx| {
            model.browse(cx, move |hub| async move {
                hub.open_tools(&id, at.map(|at| (at.x, at.y)), dark).await
            })
        });
        cx.spawn(async move |this, cx| {
            let Some(id) = opened.await else { return };
            let _ = this.update(cx, |this, cx| this.select(&id, cx));
        })
        .detach();
    }

    /// Decodes a frame first and then swaps it in, so the page never flickers. One after the
    /// other, or a page that changes faster than that would never be drawn.
    fn draw(&mut self, frame: Option<Arc<Vec<u8>>>, cx: &mut Context<Self>) {
        self.next = Some(frame);
        if self.decode.is_none() {
            self.draw_next(cx);
        }
    }

    fn draw_next(&mut self, cx: &mut Context<Self>) {
        let Some(frame) = self.next.take() else {
            return self.decode = None;
        };
        let work = cx.background_spawn(async move { decode(&frame?) });
        self.decode = Some(cx.spawn(async move |this, cx| {
            let image = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(old) = std::mem::replace(&mut this.image, image) {
                    cx.drop_image(old, None);
                }
                cx.notify();
                this.draw_next(cx);
            });
        }));
    }

    fn run<F>(
        &self,
        cx: &mut Context<Self>,
        work: impl FnOnce(Arc<browser::Hub>) -> F + Send + 'static,
    ) where
        F: Future<Output = anyhow::Result<()>> + 'static,
    {
        self.model
            .update(cx, |model, cx| model.browse(cx, work))
            .detach();
    }

    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.address.read(cx).value().trim().to_owned();
        if url.is_empty() {
            return;
        }
        let url = browser::address(&url);
        self.focus.focus(window, cx);
        match self.tab.as_ref().map(|t| t.id.clone()) {
            Some(id) => self.run(cx, move |hub| async move { visit(&hub, &id, &url).await }),
            None => self.open(url, cx),
        }
    }

    /// Opens a page to look at, rather than an empty one to type an address for.
    pub fn show(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.open(url, cx);
    }

    fn open(&mut self, url: String, cx: &mut Context<Self>) {
        self.opening = true;
        self.failed = None;
        let session = self.session.clone();
        let wanted = url.clone();
        let opened = self.model.update(cx, |model, cx| {
            model.try_browse(cx, move |hub| async move { hub.open(&session, &url).await })
        });
        cx.spawn(async move |this, cx| {
            let opened = opened.await;
            let _ = this.update(cx, |this, cx| {
                this.opening = false;
                match opened {
                    Ok(id) => this.select(&id, cx),
                    Err(error) => {
                        this.failed = Some((wanted, error));
                        this.renew = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn search(&mut self, back: bool, cx: &mut Context<Self>) {
        let (Some(tab), text) = (&self.tab, self.find.read(cx).value().to_string()) else {
            return;
        };
        let id = tab.id.clone();
        let found = self.model.update(cx, |model, cx| {
            model.browse(
                cx,
                move |hub| async move { hub.find(&id, &text, back).await },
            )
        });
        cx.spawn(async move |this, cx| {
            if found.await == Some(false) {
                let _ = this.update(cx, |this, cx| {
                    this.model.update(cx, |model, cx| {
                        model.message(Level::Info, "Not found on this page.", cx)
                    })
                });
            }
        })
        .detach();
    }

    /// Pixels in the panel per CSS pixel of the page, across and down.
    fn scale(&self) -> Point<f64> {
        let size = self.tab.as_ref().map_or((1, 1), |t| t.size);
        let part = |shown: Pixels, all: u32| {
            (f64::from(f32::from(shown)) / f64::from(all.max(1))).max(0.01)
        };
        let shown = self.bounds.size;
        point(part(shown.width, size.0), part(shown.height, size.1))
    }

    fn place(&self, at: Point<Pixels>) -> Point<f64> {
        let scale = self.scale();
        let at = at - self.bounds.origin;
        point(
            f64::from(f32::from(at.x)) / scale.x,
            f64::from(f32::from(at.y)) / scale.y,
        )
    }

    fn send(&self, input: browser::Input, cx: &App) {
        if let Some(tab) = &self.tab {
            self.model.read(cx).hub.input(&tab.id, input);
        }
    }

    /// Gives the page the size of the panel, or of the chosen device.
    fn fit(&mut self, bounds: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(tab) = &self.tab else { return };
        self.bounds = bounds;
        // The tools always fill the panel.
        let device = self.device.filter(|_| !tab.is_tools());
        let zoom = self.zoom as f32;
        // A page that is zoomed in has fewer, larger pixels, which also moves its breakpoints.
        let shown = |side: Pixels| (f32::from(side).max(200.) / zoom).round() as u32;
        let zoomed = |side: u32| (side as f32 / zoom).round() as u32;
        let size = match device {
            Some((width, height)) => (zoomed(width), zoomed(height)),
            None => (shown(bounds.size.width), shown(bounds.size.height)),
        };
        let mobile = device.is_some_and(|d| d.0 < 900);
        let (id, scale) = (tab.id.clone(), window.scale_factor() * zoom);
        let asked = (size.0, size.1, mobile);
        if self.asked.insert(id.clone(), asked) == Some(asked) {
            return;
        }
        // It may be closed by now, and nobody asked for this.
        let work = move |hub: Arc<browser::Hub>| async move { hub.resize(&id, size, scale, mobile).await };
        self.model.update(cx, |model, cx| model.try_browse(cx, work)).detach();
    }

    fn pressed(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.pressed = true;
        self.focus.focus(window, cx);
        let at = self.place(event.position);
        self.last = at;
        match self.tool {
            Tool::Use => self.send(
                browser::Input::Down {
                    x: at.x,
                    y: at.y,
                    clicks: event.click_count as u32,
                },
                cx,
            ),
            Tool::Pick => self.drag = Some((at, at)),
            Tool::Design => {
                if let Some((panel, ..)) = &self.design {
                    panel.update(cx, |panel, cx| panel.step(Step::At(at.x, at.y), cx));
                }
            }
        }
        cx.notify();
    }

    fn released(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.pressed = false;
        let at = self.place(event.position);
        if self.tool == Tool::Use {
            return self.send(
                browser::Input::Up {
                    x: at.x,
                    y: at.y,
                    clicks: event.click_count as u32,
                },
                cx,
            );
        }
        if let Some((from, _)) = self.drag.take() {
            let area = [
                from.x.min(at.x),
                from.y.min(at.y),
                (from.x - at.x).abs(),
                (from.y - at.y).abs(),
            ];
            match area[2] > 4. && area[3] > 4. {
                true => self.pick_area(area, window, cx),
                false => self.pick(at, window, cx),
            }
        }
    }

    fn pick(&mut self, at: Point<f64>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = &self.tab else { return };
        let (id, url) = (tab.id.clone(), tab.url.clone());
        let found = self.model.update(cx, |model, cx| {
            model.browse(cx, move |hub| async move {
                hub.element_at(&id, at.x, at.y).await
            })
        });
        (self.tool, self.hovered) = (Tool::Use, None);
        let tab = tab.id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Some(Some(element)) = found.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let within = match element.components.is_empty() {
                    true => String::new(),
                    false => format!(" in the component {}", element.components.join(" > ")),
                };
                let text = format!(
                    "Element `{}`{within} on {url}:\n```html\n{}\n```\n",
                    element.selector, element.html
                );
                this.snap(tab, Some(element.rect), text, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Sends a part of the page with the elements in it.
    fn pick_area(&mut self, area: [f64; 4], window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = &self.tab else { return };
        let (id, url) = (tab.id.clone(), tab.url.clone());
        let found = self.model.update(cx, |model, cx| {
            model.browse(
                cx,
                move |hub| async move { hub.elements_in(&id, area).await },
            )
        });
        (self.tool, self.hovered) = (Tool::Use, None);
        let tab = tab.id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await.unwrap_or_default();
            let _ = this.update_in(cx, |this, window, cx| {
                let text = match found.is_empty() {
                    true => format!("A part of {url}\n"),
                    false => format!(
                        "These elements on {url}:\n```html\n{}\n```\n",
                        found.join("\n")
                    ),
                };
                this.snap(tab, Some(area), text, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Saves the page as a PDF and opens it, since only another program knows the printers.
    fn print(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = &self.tab else { return };
        let (id, name) = (tab.id.clone(), format!("{}.pdf", tab.title));
        let saved = self.model.update(cx, |model, cx| {
            model.browse(cx, move |hub| async move {
                let pdf = hub.print(&id).await?;
                browser::save_download(&pdf, &name)
            })
        });
        cx.spawn(async move |this, cx| {
            let Some(path) = saved.await else { return };
            let _ = this.update(cx, |this, cx| {
                let text = format!(
                    "Saved as {}. Print it from the program that opens.",
                    path.display()
                );
                (this.model).update(cx, |model, cx| model.message(Level::Info, text, cx));
                cx.open_with_system(&path);
            });
        })
        .detach();
    }

    /// Puts a picture of a part of the page into the message box.
    fn snap(
        &mut self,
        id: String,
        area: Option<[f64; 4]>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = self.model.read(cx).store.root.join("attachments");
        let path = dir.join(format!("{}.png", crate::model::uuid()));
        let file = path.clone();
        let saved = self.model.update(cx, |model, cx| {
            model.browse(cx, move |hub| async move {
                let png = hub.picture(&id, area).await?;
                std::fs::create_dir_all(&dir)?;
                std::fs::write(&file, png)?;
                Ok(())
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            if saved.await.is_none() {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                let prompt = Prompt {
                    text,
                    images: vec![path],
                    ..Prompt::default()
                };
                (this.to_chat.clone())(prompt, window, cx);
            });
        })
        .detach();
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let m = stroke.modifiers;
        // Text comes through the input method, see `replace_text_in_range`.
        if !self.marked.is_empty() {
            return;
        }
        let key = match stroke.key.as_str() {
            "enter" => "Enter",
            "tab" => "Tab",
            "backspace" => "Backspace",
            "delete" => "Delete",
            "escape" => "Escape",
            "left" => "ArrowLeft",
            "right" => "ArrowRight",
            "up" => "ArrowUp",
            "down" => "ArrowDown",
            "home" => "Home",
            "end" => "End",
            "pageup" => "PageUp",
            "pagedown" => "PageDown",
            "=" | "+" | "-" | "0" if m.secondary(cx) => {
                let factor = match stroke.key.as_str() {
                    "-" => 1. / 1.1,
                    "0" => 0.,
                    _ => 1.1,
                };
                self.zoom_by(factor, cx);
                return cx.stop_propagation();
            }
            // Only what edits text; the rest belongs to the app.
            key @ ("a" | "c" | "v" | "x" | "z") if m.secondary(cx) => key,
            _ => return,
        };
        let modifiers = u32::from(m.alt)
            | u32::from(m.control) << 1
            | u32::from(m.platform) << 2
            | u32::from(m.shift) << 3;
        if key == "v"
            && let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
        {
            self.send(browser::Input::Text(text), cx);
        } else {
            self.send(
                browser::Input::Key {
                    key: key.into(),
                    modifiers,
                },
                cx,
            );
        }
        cx.stop_propagation();
    }

    fn travel(&self, by: i64, cx: &mut Context<Self>) {
        if let Some(id) = self.tab.as_ref().map(|t| t.id.clone()) {
            self.run(cx, move |hub| async move { hub.history(&id, by).await });
        }
    }

    fn reload(&self, cx: &mut Context<Self>) {
        if let Some(id) = self.tab.as_ref().map(|t| t.id.clone()) {
            self.run(cx, move |hub| async move { hub.reload(&id).await });
        }
    }

    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = true;
        // Without this the text would go into the message box.
        self.find.update(cx, |find, cx| find.focus(window, cx));
        cx.notify();
    }

    fn zoom_by(&mut self, factor: f64, cx: &mut Context<Self>) {
        self.zoom = (self.zoom * factor).clamp(0.25, 4.);
        if factor == 0. {
            self.zoom = 1.;
        }
        cx.notify();
    }

    /// The tools have no address, only the page they are for.
    fn tools_bar(&self, page: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let title = match self.model.read(cx).hub.tab(page) {
            Some(tab) if !tab.title.is_empty() => tab.title,
            Some(tab) => tab.url,
            None => String::new(),
        };
        let page = page.to_owned();
        let own = self.tab.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        h_flex()
            .flex_none()
            .h(px(40.))
            .px_2()
            .gap_2()
            .child(
                quiet("tools-back", cx)
                    .icon(IconName::ArrowLeft)
                    .tooltip("Back to the page")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select(&page, cx);
                        this.sync(window, cx);
                    })),
            )
            .child(div().flex_none().child("Developer tools"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.soft)
                    .child(visible(&title)),
            )
            .child(
                quiet("tools-close", cx)
                    .icon(IconName::X)
                    .tooltip("Close the tools")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = own.clone();
                        this.run(cx, move |hub| async move { hub.close(&id).await });
                    })),
            )
            .into_any_element()
    }

    fn bar(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(page) = self.tab.as_ref().and_then(|t| t.inspects.clone()) {
            return self.tools_bar(&page, cx);
        }
        let p = palette(cx);
        let none = self.tab.is_none();
        let id = self.tab.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        let reload = id.clone();
        let (view, device, zoom) = (cx.weak_entity(), self.device, self.zoom);
        let loading = self.opening || self.tab.as_ref().is_some_and(|t| t.loading);
        h_flex()
            .flex_none()
            .h(px(40.))
            .px_2()
            .gap(px(2.))
            .child(self.step(true, cx))
            .child(self.step(false, cx))
            .child(
                quiet("page-reload", cx)
                    .icon(match loading {
                        true => IconName::X,
                        false => IconName::RotateCw,
                    })
                    .tooltip(if loading {
                        "Stop loading"
                    } else {
                        "Reload (F5)"
                    })
                    .disabled(none)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = reload.clone();
                        this.run(cx, move |hub| async move {
                            match loading {
                                true => hub.stop(&id).await,
                                false => hub.reload(&id).await,
                            }
                        });
                    })),
            )
            .child(
                div().flex_1().min_w_0().px_1().child(
                    Input::new(&self.address)
                        .small()
                        .rounded(px(6.))
                        .aria_label("Address"),
                ),
            )
            .child(
                quiet("pick", cx)
                    .icon(IconName::SquareMousePointer)
                    .selected(self.tool == Tool::Pick)
                    .tooltip(
                        "Select for the chat: click an element, or drag over a part of the page",
                    )
                    .disabled(none)
                    .on_click(cx.listener(|this, _, _, cx| this.choose(Tool::Pick, cx))),
            )
            .child(
                quiet("design", cx)
                    .icon(IconName::Paintbrush)
                    .selected(self.design.is_some())
                    .tooltip("Design Mode: change an element on the page and send the edit to the agent")
                    .disabled(none)
                    .on_click(cx.listener(|this, _, window, cx| match &this.design {
                        Some(_) => this.end_design(cx),
                        None => this.start_design(window, cx),
                    })),
            )
            .child({
                let errors = self.model.read(cx).hub.errors(&id);
                quiet("drawer", cx)
                    .icon(IconName::SquareTerminal)
                    .selected(self.drawer.is_some())
                    .when(errors > 0, |this| {
                        this.child(div().text_color(p.red).child(errors.to_string()))
                    })
                    .tooltip(match errors {
                        0 => "Console and requests".to_owned(),
                        1 => "Console and requests: 1 error".into(),
                        n => format!("Console and requests: {n} errors"),
                    })
                    .disabled(none)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.drawer = match this.drawer {
                            None => Some(Drawer::Console),
                            Some(_) => None,
                        };
                        this.lines = 0;
                        cx.notify();
                    }))
            })
            .child(
                quiet("page-menu", cx)
                    .icon(IconName::Ellipsis)
                    .accessibility_label("More")
                    .disabled(none)
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                        type Run = fn(&mut BrowserView, &mut Window, &mut Context<BrowserView>);
                        let item = |label: String, icon, run: Run| {
                            let view = view.clone();
                            PopupMenuItem::new(label)
                                .icon(icon)
                                .on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| run(this, window, cx));
                                })
                        };
                        menu = menu
                            .item(item(
                                "New page".into(),
                                IconName::Plus,
                                |this, window, cx| {
                                    this.open("about:blank".into(), cx);
                                    this.address.update(cx, |input, cx| {
                                        input.set_value("", window, cx);
                                        input.focus(window, cx);
                                    });
                                },
                            ))
                            .item(item(
                                "Find on page".into(),
                                IconName::Search,
                                |this, window, cx| this.open_find(window, cx),
                            ))
                            .item(item("Zoom in".into(), IconName::ZoomIn, |t, _, cx| {
                                t.zoom_by(1.1, cx)
                            }))
                            .item(item("Zoom out".into(), IconName::ZoomOut, |t, _, cx| {
                                t.zoom_by(1. / 1.1, cx)
                            }))
                            .item(item(
                                format!("Reset zoom ({:.0}%)", zoom * 100.),
                                IconName::Scan,
                                |t, _, cx| t.zoom_by(0., cx),
                            ))
                            .item(item(
                                "Open in your own browser".into(),
                                IconName::ExternalLink,
                                |this, _, cx| {
                                    if let Some(tab) =
                                        this.tab.as_ref().filter(|t| is_web_link(&t.url))
                                    {
                                        cx.open_url(&tab.url);
                                    }
                                },
                            ))
                            .item(item(
                                "Add a picture of the page to the message".into(),
                                IconName::Camera,
                                |this, window, cx| {
                                    let id = this.tab.as_ref().map(|tab| tab.id.clone());
                                    if let Some(id) = id {
                                        this.snap(id, None, String::new(), window, cx);
                                    }
                                },
                            ))
                            .item(item(
                                "Developer tools (F12)".into(),
                                IconName::Wrench,
                                |this, _, cx| this.open_tools(None, cx),
                            ))
                            .item(item(
                                "Print (Ctrl+P)".into(),
                                IconName::Printer,
                                |this, _, cx| this.print(cx),
                            ))
                            .item(item(
                                "Clear data of all sites…".into(),
                                IconName::Trash,
                                |this, window, cx| this.clear_data(window, cx),
                            ))
                            .separator()
                            .label("Page size");
                        let sizes = [("Same as the panel", None)]
                            .into_iter()
                            .chain(DEVICES.map(|(name, w, h)| (name, Some((w, h)))));
                        for (name, size) in sizes {
                            let view = view.clone();
                            let label = match size {
                                Some((w, h)) => format!("{name}, {w} × {h}"),
                                None => name.into(),
                            };
                            menu = menu.item(
                                PopupMenuItem::new(label).checked(size == device).on_click(
                                    move |_, _, cx| {
                                        let _ = view.update(cx, |this, cx| {
                                            this.device = size;
                                            cx.notify();
                                        });
                                    },
                                ),
                            );
                        }
                        menu
                    }),
            )
            .text_color(p.text)
            .into_any_element()
    }

    fn clear_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        confirm(
            "Clear the data of all sites?",
            "Cookies, everything that sites have stored and the list of recent pages are deleted, so you are signed out everywhere. All open pages are loaded again, also those of other sessions, and what you typed there is gone.",
            "Clear data",
            window,
            cx,
            move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.run(cx, move |hub| async move { hub.clear_data().await })
                });
            },
        );
    }

    /// What the page asks, above the page, which stands still until it is answered.
    fn dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tab = self.tab.as_ref()?;
        let dialog = tab.dialog.clone()?;
        let p = palette(cx);
        let leave = dialog.kind == "beforeunload";
        let text = match (leave, dialog.text.is_empty()) {
            (true, _) => "Leave this page? What you typed may not be saved.".to_owned(),
            (_, true) => "The page asks for an answer.".into(),
            _ => dialog.text.clone(),
        };
        let prompt = dialog.kind == "prompt";
        let button = |yes: bool| {
            let id = tab.id.clone();
            cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                let id = id.clone();
                let text = (prompt && yes).then(|| this.answer.read(cx).value().to_string());
                this.run(cx, move |hub| async move {
                    hub.answer(&id, yes, text.as_deref()).await
                });
                this.focus.focus(window, cx);
            })
        };
        Some(
            v_flex()
                .flex_none()
                .w_full()
                .p_3()
                .gap_2()
                .border_t_1()
                .border_color(p.line)
                .bg(p.card)
                .child(
                    div()
                        .id("page-asks")
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .child(visible(&text)),
                )
                .when(prompt, |this| {
                    this.child(Input::new(&self.answer).small().aria_label("Your answer"))
                })
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .when(dialog.kind != "alert", |this| {
                            this.child(
                                Button::new("page-cancel")
                                    .small()
                                    .label(if leave { "Stay" } else { "Cancel" })
                                    .on_click(button(false)),
                            )
                        })
                        .child(
                            solid("page-ok", cx)
                                .label(if leave { "Leave" } else { "OK" })
                                .on_click(button(true)),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Pages from before, while no page is open.
    fn recent(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let pages = self.model.read(cx).hub.recent().into_iter().take(12);
        let rows = pages.enumerate().map(|(n, page)| {
            let url = page.url.clone();
            h_flex()
                .id(("recent", n))
                .role(Role::Link)
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .w_full()
                .px_2()
                .h(px(30.))
                .gap_2()
                .rounded(px(6.))
                .hover(|style| style.bg(p.fill))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(260.))
                        .truncate()
                        .child(visible(&page.title)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(p.faint)
                        .child(visible(&page.url)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    match this.tab.as_ref().map(|t| t.id.clone()) {
                        Some(id) => {
                            let url = url.clone();
                            this.run(cx, move |hub| async move { visit(&hub, &id, &url).await })
                        }
                        None => this.open(url.clone(), cx),
                    }
                }))
        });
        let rows: Vec<_> = rows.collect();
        if rows.is_empty() {
            return blank(
                IconName::Globe,
                "Open a page",
                "Type an address above. The agent sees and uses the same pages, and asks before it opens a site that is not on this computer.",
                cx,
            )
            .into_any_element();
        }
        v_flex()
            .id("recent-pages")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .gap(px(2.))
            .child(div().pb_1().text_color(p.soft).child("Recent pages"))
            .children(rows)
            .into_any_element()
    }

    fn run_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let script = self.script.read(cx).value().trim().to_owned();
        let Some(id) = self.tab.as_ref().map(|t| t.id.clone()) else {
            return;
        };
        if script.is_empty() {
            return;
        }
        self.script
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.run(
            cx,
            move |hub| async move { hub.console(&id, &script).await },
        );
    }

    /// What the page logged and loaded.
    fn drawer(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (drawer, id) = (self.drawer?, self.tab.as_ref()?.id.clone());
        let here = self.tab.as_ref()?.url.clone();
        let p = palette(cx);
        let record = self.model.read(cx).hub.recorded(&id);
        let row = |n: usize| {
            div()
                .id(n)
                .w_full()
                .px_3()
                .py(px(3.))
                .border_b_1()
                .border_color(p.line)
        };
        let mut text = String::new();
        let rows: Vec<AnyElement> = match drawer {
            Drawer::Console => record
                .lines
                .iter()
                .enumerate()
                .map(|(n, line)| {
                    text.push_str(&format!("{:?}: {} {}\n", line.level, line.text, line.place));
                    let color = match line.level {
                        LogLevel::Info => p.text,
                        LogLevel::Warning => p.orange,
                        LogLevel::Error => p.red,
                    };
                    row(n)
                        .flex()
                        .gap_3()
                        .text_color(color)
                        .child(div().flex_1().min_w_0().child(visible(&line.text)))
                        .child(
                            div()
                                .flex_none()
                                .text_color(p.faint)
                                .child(visible(&line.place)),
                        )
                        .into_any_element()
                })
                .collect(),
            Drawer::Network => record
                .loads
                .iter()
                .enumerate()
                .map(|(n, load)| {
                    let bad = !load.failure.is_empty() || load.status >= 400;
                    let state = match load.status {
                        _ if !load.failure.is_empty() => load.failure.clone(),
                        0 => "…".into(),
                        status => status.to_string(),
                    };
                    text.push_str(&format!("{state} {} {}\n", load.method, load.url));
                    let cell = |width: f32, text: String| {
                        div().flex_none().w(px(width)).truncate().child(text)
                    };
                    let whole = load.url.clone();
                    row(n)
                        .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx))
                        .flex()
                        .gap_3()
                        .text_color(if bad { p.red } else { p.text })
                        .child(cell(
                            if load.failure.is_empty() { 32. } else { 150. },
                            state,
                        ))
                        .child(cell(44., load.method.clone()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(visible(short(&load.url, &here))),
                        )
                        .child(cell(72., load.kind.clone()).text_color(p.faint))
                        .child(cell(64., size_label(load.bytes)).text_color(p.faint))
                        .child(
                            cell(
                                56.,
                                load.time.map(|t| format!("{t} ms")).unwrap_or_default(),
                            )
                            .text_color(p.faint),
                        )
                        .into_any_element()
                })
                .collect(),
        };
        if std::mem::replace(&mut self.lines, rows.len()) != rows.len() {
            self.scroll.scroll_to_bottom();
        }
        let choice = |which: Drawer, label: &'static str, cx: &mut Context<Self>| {
            quiet(label, cx)
                .xsmall()
                .label(label)
                .selected(drawer == which)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.drawer = Some(which);
                    this.lines = 0;
                    cx.notify();
                }))
        };
        let none = rows.is_empty();
        let forget = id.clone();
        let header = h_flex()
            .flex_none()
            .h(px(32.))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(p.line)
            .child(choice(Drawer::Console, "Console", cx))
            .child(choice(Drawer::Network, "Network", cx))
            .child(div().flex_1())
            .child(
                quiet("drawer-chat", cx)
                    .xsmall()
                    .icon(IconName::MessageSquarePlus)
                    .tooltip("Add to message")
                    .disabled(none)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let url = this.tab.as_ref().map(|t| t.url.clone());
                        let what = match drawer {
                            Drawer::Console => "Console",
                            Drawer::Network => "Requests",
                        };
                        let skip = text.chars().count().saturating_sub(8000);
                        let end: String = text.chars().skip(skip).collect();
                        let note =
                            format!("{what} of {}:\n```\n{end}```\n", url.unwrap_or_default());
                        (this.to_chat.clone())(note.into(), window, cx);
                    })),
            )
            .child(
                quiet("drawer-clear", cx)
                    .xsmall()
                    .icon(IconName::Ban)
                    .tooltip("Clear")
                    .disabled(none)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model.read(cx).hub.forget(&forget);
                        cx.notify();
                    })),
            )
            .child(
                quiet("drawer-close", cx)
                    .xsmall()
                    .icon(IconName::X)
                    .tooltip("Close")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.drawer = None;
                        cx.notify();
                    })),
            );
        let empty = none.then(|| {
            let text = match drawer {
                Drawer::Console => "The page has logged nothing.",
                Drawer::Network => "Nothing was loaded since the page was opened here. Reload it to see everything.",
            };
            div().p_3().text_color(p.faint).child(text)
        });
        Some(
            v_flex()
                .flex_none()
                .h(px(240.))
                .w_full()
                .border_t_1()
                .border_color(p.line)
                .bg(p.card)
                .child(header)
                .child(
                    div()
                        .id("drawer-lines")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(crate::theme::scaled(12.))
                        .children(empty)
                        .children(rows),
                )
                .when(drawer == Drawer::Console, |this| {
                    this.child(
                        div().flex_none().p_1().child(
                            Input::new(&self.script)
                                .small()
                                .font_family(cx.theme().mono_font_family.clone())
                                .aria_label("Run JavaScript"),
                        ),
                    )
                })
                .into_any_element(),
        )
    }

    fn choose(&mut self, tool: Tool, cx: &mut Context<Self>) {
        let next = if self.tool == tool { Tool::Use } else { tool };
        self.end_design(cx);
        self.tool = next;
        cx.notify();
    }

    /// One pill per open page, once there are several.
    fn pages(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let tabs = self.model.read(cx).hub.tabs(&self.session);
        // One page needs a pill only to say that the agent uses it.
        if tabs.len() < 2 && !tabs.iter().any(|t| t.used) {
            return None;
        }
        let current = self.tab.as_ref().map(|t| t.id.clone());
        let pills = tabs.into_iter().map(|tab| {
            let on = Some(&tab.id) == current.as_ref();
            let (open, close) = (tab.id.clone(), tab.id.clone());
            let title = if tab.is_tools() {
                "Developer tools"
            } else if tab.url == "about:blank" {
                "New page"
            } else if tab.title.is_empty() {
                &tab.url
            } else {
                &tab.title
            };
            h_flex()
                .id(SharedString::from(format!("page-{}", tab.id)))
                .role(Role::Tab)
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .aria_selected(on)
                .aria_label(visible(title))
                .test_support()
                .h(px(26.))
                .max_w(px(180.))
                .pl_2()
                .gap_1()
                .rounded(px(6.))
                .text_size(crate::theme::scaled(13.))
                .map(|this| {
                    if on {
                        this.bg(p.fill)
                    } else {
                        this.text_color(p.soft)
                    }
                })
                .when(tab.busy, |this| this.child(dot(p.blue)))
                .when(tab.used && !tab.busy, |this| {
                    this.child(
                        div()
                            .id(SharedString::from(format!("used-{}", tab.id)))
                            .flex_none()
                            .tooltip(|window, cx| {
                                Tooltip::new("The agent used this page").build(window, cx)
                            })
                            .child(Icon::new(IconName::Bot).xsmall()),
                    )
                })
                .child(div().min_w_0().truncate().child(visible(title)))
                .child(
                    quiet(SharedString::from(format!("close-page-{}", tab.id)), cx)
                        .xsmall()
                        .icon(IconName::X)
                        .tooltip("Close page")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let id = close.clone();
                            this.run(cx, move |hub| async move { hub.close(&id).await });
                        })),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select(&open, cx);
                    this.sync(window, cx);
                }))
        });
        Some(
            h_flex()
                .flex_none()
                .px_2()
                .gap_1()
                .overflow_hidden()
                .children(pills)
                .child(
                    quiet("new-page", cx)
                        .xsmall()
                        .icon(IconName::Plus)
                        .tooltip("New page")
                        .on_click(
                            cx.listener(|this, _, _, cx| this.open("about:blank".into(), cx)),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The menu of a right click on the page.
    fn page_menu(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let view = cx.weak_entity();
        let has = |by: i64| {
            (self.visited.iter()).any(|(at, _, u)| at.signum() == by && u != "about:blank")
        };
        let (back, forward) = (has(-1), has(1));
        move |menu, _, _| {
            type Run = fn(&mut BrowserView, String, &mut Window, &mut Context<BrowserView>);
            let item = |label: &'static str, icon, run: Run| {
                let view = view.clone();
                PopupMenuItem::new(label)
                    .icon(icon)
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if let Some(id) = this.tab.as_ref().map(|t| t.id.clone()) {
                                run(this, id, window, cx);
                            }
                        });
                    })
            };
            menu.item(item(
                "Add to chat",
                IconName::MessageSquare,
                |this, _, window, cx| this.pick(this.menu_at, window, cx),
            ))
            .separator()
            .item(
                item("Back", IconName::ArrowLeft, |this, id, _, cx| {
                    this.run(cx, move |hub| async move { hub.history(&id, -1).await })
                })
                .disabled(!back),
            )
            .item(
                item("Forward", IconName::ArrowRight, |this, id, _, cx| {
                    this.run(cx, move |hub| async move { hub.history(&id, 1).await })
                })
                .disabled(!forward),
            )
            .item(item("Reload", IconName::RotateCw, |this, id, _, cx| {
                this.run(cx, move |hub| async move { hub.reload(&id).await })
            }))
            .separator()
            .item(item("Print", IconName::Printer, |this, _, _, cx| {
                this.print(cx)
            }))
            .item(item(
                "Inspect",
                IconName::SquareTerminal,
                |this, _, _, cx| this.open_tools(Some(this.menu_at), cx),
            ))
        }
    }

    /// Shows where the agent clicked or wrote, so that a person can follow it.
    fn agent_pointer(&self, cx: &App) -> Option<AnyElement> {
        let tab = self.tab.as_ref().filter(|tab| tab.used || tab.busy)?;
        let (to, from, scale) = (tab.pointer?, self.came_from, self.scale());
        let p = palette(cx);
        let arrow = h_flex()
            .absolute()
            .items_start()
            .child(Icon::new(IconName::MousePointer2).small().text_color(p.blue))
            .child(
                div()
                    .mt(px(12.))
                    .px(px(6.))
                    .rounded(px(6.))
                    .bg(p.blue)
                    .text_color(white())
                    .text_size(crate::theme::scaled(11.))
                    .child("Agent"),
            );
        let way = Animation::new(Duration::from_millis(280)).with_easing(ease_out_quint());
        let arrow = arrow.with_animation(("agent-pointer", to.turn), way, move |this, part| {
            let part = f64::from(part);
            let x = from.x + (to.x - from.x) * part;
            let y = from.y + (to.y - from.y) * part;
            this.left(px((x * scale.x) as f32)).top(px((y * scale.y) as f32))
        });
        Some(arrow.into_any_element())
    }

    fn page(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let view = cx.entity();
        let picture = self.image.clone();
        let (tool, scale) = (self.tool, self.scale());
        let tools = self.tab.as_ref().is_some_and(|tab| tab.is_tools());
        let area = |[x, y, w, h]: [f64; 4]| {
            div()
                .absolute()
                .left(px((x * scale.x) as f32))
                .top(px((y * scale.y) as f32))
                .w(px((w * scale.x) as f32))
                .h(px((h * scale.y) as f32))
        };
        let label = |text: &str| {
            div()
                .absolute()
                .left(px(-1.))
                .top_full()
                .px_1()
                .whitespace_nowrap()
                .bg(p.blue)
                .text_color(white())
                .text_size(crate::theme::scaled(11.))
                .child(visible(text))
        };
        let hovered = self.hovered.as_ref().filter(|_| self.drag.is_none_or(|(a, b)| a == b));
        let hovered = hovered.map(|(place, text)| {
            area(*place)
                .border_1()
                .border_color(p.blue)
                .bg(p.blue.opacity(0.08))
                .child(label(text))
        });
        let picked = self.design.as_ref().and_then(|(panel, ..)| {
            let look = panel.read(cx).draft.look.as_ref()?;
            Some(area(look.rect).border_2().border_color(p.blue))
        });
        let frame = self.drag.map(|(a, b)| {
            let (x, y) = (a.x.min(b.x) * scale.x, a.y.min(b.y) * scale.y);
            div()
                .absolute()
                .left(px(x as f32))
                .top(px(y as f32))
                .w(px(((a.x - b.x).abs() * scale.x) as f32))
                .h(px(((a.y - b.y).abs() * scale.y) as f32))
                .border_1()
                .border_color(p.blue)
                .bg(p.blue.opacity(0.12))
        });
        let page = div()
            .id("page")
            .relative()
            .overflow_hidden()
            .bg(white())
            .map(|this| match self.device.filter(|_| !tools) {
                // A device keeps its shape, however narrow the panel is.
                Some((w, h)) => {
                    let mut this = this
                        .max_w_full()
                        .max_h_full()
                        .w(px(w as f32))
                        .border_1()
                        .border_color(p.line);
                    this.style().aspect_ratio = Some(w as f32 / h as f32);
                    this
                }
                None => this.size_full(),
            })
            .track_focus(&self.focus)
            .key_context("Page")
            .child(
                canvas(
                    {
                        let view = view.clone();
                        move |bounds, window, cx| {
                            view.update(cx, |this, cx| this.fit(bounds, window, cx))
                        }
                    },
                    // Typed text comes from the system, which also knows dead keys and
                    // languages with more characters than keys.
                    move |bounds, _, window, cx| {
                        let focus = view.read(cx).focus.clone();
                        window.handle_input(&focus, ElementInputHandler::new(bounds, view), cx);
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(picture.map(|image| img(image).size_full().object_fit(ObjectFit::Fill)))
            .children(frame)
            .children(picked)
            .children(hovered)
            .children(self.agent_pointer(cx))
            .cursor(if tool == Tool::Use {
                CursorStyle::Arrow
            } else {
                CursorStyle::Crosshair
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::released))
            // A page that never hears of it goes on dragging.
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    if this.pressed {
                        this.released(event, window, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let at = this.place(event.position);
                if let Some(drag) = &mut this.drag {
                    drag.1 = at;
                    cx.notify();
                } else if this.tool != Tool::Use {
                    this.hover(at, cx);
                } else {
                    let held = event.pressed_button == Some(MouseButton::Left);
                    this.send(
                        browser::Input::Move {
                            x: at.x,
                            y: at.y,
                            held,
                        },
                        cx,
                    );
                }
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over {
                    (this.hover_next, this.hovering, this.hovered) = (None, None, None);
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let at = this.place(event.position);
                let by = event.delta.pixel_delta(px(20.));
                this.send(
                    browser::Input::Wheel {
                        x: at.x,
                        y: at.y,
                        dx: -f64::from(f32::from(by.x)),
                        dy: -f64::from(f32::from(by.y)),
                    },
                    cx,
                );
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key(event, cx)))
            .children(self.choices());
        let page = page
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.menu_at = this.place(event.position);
                }),
            )
            .context_menu(self.page_menu(cx));
        let crashed = self.tab.as_ref().is_some_and(|t| t.crashed);
        let empty = self
            .tab
            .as_ref()
            .is_some_and(|t| t.url == "about:blank" && !t.loading);
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_center()
            .border_t_1()
            .border_color(p.line)
            .map(|this| match (crashed, empty) {
                (true, _) => this.child(blank(
                    IconName::CircleX,
                    "This page has crashed",
                    "Load it again with the button beside the address.",
                    cx,
                )),
                (_, true) => this.child(self.recent(cx)),
                _ => this.child(page),
            })
            .into_any_element()
    }
}

/// What the system types into the page. The page itself is not known to it, only what is being
/// written.
impl EntityInputHandler for BrowserView {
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
        let end = self.marked.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let end = self.marked.encode_utf16().count();
        (end > 0).then_some(0..end)
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.marked).is_empty() {
            self.send(browser::Input::Compose(String::new()), cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked.clear();
        if !text.is_empty() {
            self.send(browser::Input::Text(text.into()), cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = text.into();
        self.send(browser::Input::Compose(text.into()), cx);
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Where the text goes is not known; the last click is near.
        let scale = self.scale();
        let at = point(
            px((self.last.x * scale.x) as f32),
            px((self.last.y * scale.y) as f32),
        );
        Some(Bounds::new(bounds.origin + at, size(px(1.), px(20.))))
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

impl Render for BrowserView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let available = self.model.read(cx).hub.available();
        let content = if !available {
            blank(IconName::Globe, "No browser found", browser::NO_BROWSER, cx).into_any_element()
        } else if self.tab.is_some() {
            self.page(cx)
        } else if self.opening {
            blank(IconName::Globe, "Opening", "The browser is starting.", cx).into_any_element()
        } else if let Some((url, error)) = self.failed.clone() {
            blank(IconName::TriangleAlert, "The page did not open", error, cx)
                .child(
                    h_flex()
                        .pt_2()
                        .gap_2()
                        .child(
                            solid("try-again", cx)
                                .label("Try again")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.show(url.clone(), window, cx)
                                })),
                        )
                        .child(quiet("browser-settings", cx).label("Settings").on_click(
                            |_, window, cx| {
                                window.dispatch_action(Box::new(crate::OpenSettings), cx)
                            },
                        )),
                )
                .into_any_element()
        } else {
            self.recent(cx)
        };
        // Beside the page where there is room, as the page changes with its width.
        let wide = self.width.get() > px(620.);
        let content = match &self.design {
            None => content,
            Some((panel, ..)) => div()
                .flex()
                .when(!wide, |this| this.flex_col())
                .flex_1()
                .min_h_0()
                .w_full()
                .child(v_flex().flex_1().min_w_0().min_h_0().child(content))
                .child(
                    div()
                        .flex_none()
                        .border_color(p.line)
                        .map(|this| match wide {
                            true => this.w(px(300.)).h_full().border_l_1(),
                            false => this.w_full().h(relative(0.45)).border_t_1(),
                        })
                        .child(panel.clone()),
                )
                .into_any_element(),
        };
        let chosen = (self.design.as_ref()).is_some_and(|(panel, ..)| panel.read(cx).draft.look.is_some());
        let hint = match self.tool {
            Tool::Use => None,
            Tool::Pick => {
                Some("Click an element, or drag over a part of the page, to add it to your message")
            }
            Tool::Design if self.hovered.is_none() && !chosen => Some("Click the element to change"),
            Tool::Design => None,
        };
        let width = self.width.clone();
        v_flex()
            .relative()
            .size_full()
            .child(
                canvas(
                    move |bounds, _, _| {
                        // The next drawing knows it.
                        width.set(bounds.size.width);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .key_context("Browser")
            .on_action(cx.listener(|this, _: &PrintPage, _, cx| this.print(cx)))
            .on_action(cx.listener(|this, _: &ReloadPage, _, cx| this.reload(cx)))
            .on_action(cx.listener(|this, _: &OpenTools, _, cx| this.open_tools(None, cx)))
            .on_action(cx.listener(|this, _: &PageBack, _, cx| this.travel(-1, cx)))
            .on_action(cx.listener(|this, _: &PageForward, _, cx| this.travel(1, cx)))
            .on_action(cx.listener(|this, _: &FindText, window, cx| this.open_find(window, cx)))
            .child(self.bar(cx))
            .children(self.pages(cx))
            .when(self.finding, |this| {
                this.child(
                    h_flex()
                        .flex_none()
                        .px_2()
                        .py_1()
                        .gap_1()
                        .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                            this.end_find(window, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.find).small().aria_label("Find on page")),
                        )
                        .child(
                            quiet("end-find", cx)
                                .icon(IconName::X)
                                .tooltip("Close")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.end_find(window, cx)),
                                ),
                        ),
                )
            })
            .children(self.dialog(cx))
            .child(content)
            .children(self.drawer(cx))
            .children(hint.map(|text| {
                // Over the page, so that nothing moves away under the pointer.
                h_flex()
                    .absolute()
                    .bottom(px(12.))
                    .left(px(12.))
                    .px_3()
                    .py_1()
                    .gap_2()
                    .rounded(px(6.))
                    .bg(p.card)
                    .border_1()
                    .border_color(p.line)
                    .shadow_md()
                    .text_size(crate::theme::scaled(13.))
                    .text_color(p.blue)
                    .child(Icon::new(IconName::MousePointerClick).small())
                    .child(text)
            }))
    }
}

/// Goes to an address. That a site is not reachable is told by the page that comes instead.
async fn visit(hub: &browser::Hub, id: &str, url: &str) -> anyhow::Result<()> {
    match hub.navigate(id, url).await {
        Err(error) if error.to_string().contains("net::ERR_") => Ok(()),
        done => done,
    }
}

/// An address as it is read in a list: without the site if that is the one of the page.
fn short<'a>(url: &'a str, page: &str) -> &'a str {
    let site = page
        .match_indices('/')
        .nth(2)
        .map_or(page, |(at, _)| &page[..at]);
    match url.strip_prefix(site) {
        Some(rest) if rest.starts_with('/') => rest,
        _ => url,
    }
}

#[cfg(test)]
mod tests {
    use super::short;

    #[::core::prelude::v1::test]
    fn addresses_of_the_same_site_are_short() {
        let page = "http://a.test:80/x/y.html";
        assert_eq!(short("http://a.test:80/none.json", page), "/none.json");
        assert_eq!(short("http://a.test:8080/z", page), "http://a.test:8080/z");
        assert_eq!(short("data:text/plain,1", page), "data:text/plain,1");
        assert_eq!(short("http://b.test/", ""), "http://b.test/");
    }
}
