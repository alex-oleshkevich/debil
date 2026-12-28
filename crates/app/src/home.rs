//! The page a session starts from: the message box, where to work and recent sessions.

use crate::arena::{MAX_RIVALS, Rival};
use crate::composer::{Composer, ComposerEvent, Target, place_text};
use crate::model::{Fetch, Model, ModelEvent, Place, ago};
use crate::shell::{Page, Shell};
use crate::theme::palette;
use crate::ui::*;
use debil_core::config::{Appearance, Backend, home};
use debil_core::container::Build;
use debil_core::event::{Level, Mode, Prompt};
use debil_core::server::Ask;
use debil_core::session::workspace_name;
use debil_core::store::Team;
use debil_core::{container, customize, git, host};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub struct Home {
    model: Entity<Model>,
    shell: WeakEntity<Shell>,
    pub composer: Entity<Composer>,
    /// The folder is a git repository with at least one commit.
    git: bool,
    worktrees: Vec<git::Worktree>,
    /// The folder brings hooks or servers and has not been trusted yet.
    asks_trust: bool,
    /// The file that describes a dev container for the folder.
    container: Option<PathBuf>,
    error: Option<String>,
    _check: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// What a person who is new to a project may want to ask.
const IDEAS: [(IconName, &str); 4] = [
    (
        IconName::Waypoints,
        "Explore my codebase and draw a diagram of how it works",
    ),
    (
        IconName::Bug,
        "Look for a bug in this project and explain it before you change anything",
    ),
    (
        IconName::FlaskConical,
        "Find code without tests and write the most useful ones",
    ),
    (
        IconName::BookOpen,
        "Write a README that tells a newcomer how to start",
    ),
];

/// `~/x` typed by a person.
pub fn typed_path(text: &str) -> PathBuf {
    let text = text.trim();
    match text.strip_prefix('~') {
        Some(rest) => home().join(rest.trim_start_matches('/')),
        None => PathBuf::from(text),
    }
}

impl Home {
    pub fn new(
        model: Entity<Model>,
        shell: WeakEntity<Shell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| Composer::new(Target::Home, model.clone(), window, cx));
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe(&model, |this, _, event, cx| {
                if let ModelEvent::Reached(host, _) = event
                    && let Some(dir) = this.model.read(cx).draft.dir.clone()
                    && host::of(&dir).as_ref() == Some(host)
                {
                    this.load_models(cx);
                    this.check(cx);
                }
            }),
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event: &ComposerEvent, window, cx| {
                    if let ComposerEvent::Send { prompt, .. } = event {
                        this.start(prompt.clone(), window, cx);
                    }
                },
            ),
        ];
        let mut view = Self {
            model,
            shell,
            composer,
            git: false,
            worktrees: vec![],
            asks_trust: false,
            container: None,
            error: None,
            _check: Task::ready(()),
            _subscriptions: subscriptions,
        };
        view.check(cx);
        view.load_models(cx);
        view
    }

    /// Called whenever the page comes up; settings may have changed since.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_models(cx);
        self.check(cx);
        self.composer.update(cx, |c, cx| {
            c.forget_files();
            c.focus(window, cx);
        });
    }

    pub fn set_dir(&mut self, dir: &Path, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            cx.emit(ModelEvent::Draft);
            model.draft.dir = Some(dir.into());
            model.meet(dir);
            model.draft.extra.clear();
            model.draft.place = Place::Local;
            model.draft.parent = None;
            model.tell(Ask::AddSpace(dir.into()));
            // The editor works without a session, so this is worth keeping by itself.
            if model.settings.last_dir.as_deref() != Some(dir) {
                model.settings.last_dir = Some(dir.into());
                model.save_settings(cx);
            }
        });
        self.load_models(cx);
        self.check(cx);
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let dir = self.model.read(cx).draft.dir.clone();
        self.asks_trust = false;
        self.container = None;
        let settings = &self.model.read(cx).settings;
        let offer = dir
            .as_ref()
            .is_some_and(|d| host::of(d).is_none() && !settings.without_container.contains(d));
        let store = &self.model.read(cx).store;
        let trusted = dir.as_ref().is_some_and(|d| store.is_trusted(d));
        let work = cx.background_spawn(async move {
            let Some(dir) = dir else {
                return Ok((false, None, false, vec![]));
            };
            let settings = match offer && container::is_installed() {
                true => container::settings(&dir).into_iter().next(),
                false => None,
            };
            let there = host::folder(&dir)?;
            let asks = !trusted && customize::load(&dir, false).needs_trust;
            anyhow::Ok(match there && git::head(&dir).is_some() {
                true => {
                    let trees = git::worktrees(&dir).unwrap_or_default();
                    (asks, settings, true, trees)
                }
                false => (asks, settings, false, vec![]),
            })
        });
        self._check = cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                let (asks, container, git, worktrees) = match found {
                    Ok(found) => found,
                    // Nothing is known, so what was chosen stays.
                    Err(error) => {
                        this.error = Some(format!("{error:#}"));
                        return cx.notify();
                    }
                };
                this.git = git;
                this.asks_trust = asks;
                this.container = container;
                this.worktrees = worktrees;
                if !git {
                    this.model.update(cx, |model, _| {
                        model.draft.place = Place::Local;
                        model.draft.rivals.clear();
                    });
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// ACP agents only tell their models once a session runs, and starting one may download it.
    fn load_models(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            let id = model.draft.agent.clone();
            if model
                .agent(&id)
                .is_some_and(|a| a.backend != Backend::Acp && !model.is_missing(a))
            {
                let dir = model.draft.dir.clone();
                model.load_models(&id, dir.as_deref(), cx);
            }
        });
    }

    fn start(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let agent = model.agent(&model.draft.agent);
        if agent.is_some_and(|a| a.backend == Backend::OpenAi && a.model.is_none())
            && model.draft.model.is_none()
            && !matches!(model.draft.team, Team::Fusion { .. })
        {
            self.error = Some("Choose a model first.".into());
            return cx.notify();
        }
        if model.draft.dir.is_none() {
            return self.browse(window, cx);
        }
        self.error = None;
        let mode = self.composer.update(cx, |c, cx| {
            c.starting = true;
            let mode = c.end_plan_word();
            c.clear(window, cx);
            mode
        });
        let created = self
            .model
            .update(cx, |model, cx| model.create(prompt.clone(), mode, cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = created.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let before = this.composer.update(cx, |c, _| {
                    c.starting = false;
                    c.mode_before.take()
                });
                if let Some(mode) = before {
                    this.model.update(cx, |model, _| model.draft.mode = mode);
                }
                match result {
                    // Whoever went on to something else finds it in the list.
                    Ok(ids) => drop(this.shell.update(cx, |shell, cx| {
                        if *shell.page() == Page::Home {
                            shell.open(Page::Sessions(ids), window, cx)
                        }
                    })),
                    Err(error) => {
                        this.composer.update(cx, |c, cx| c.put(prompt, window, cx));
                        let here = this.shell.read_with(cx, |s, _| *s.page() == Page::Home);
                        if !here.unwrap_or(true) {
                            let text = format!("The session did not start: {error}");
                            this.model
                                .update(cx, |model, cx| model.message(Level::Error, text, cx));
                        }
                        this.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(dir) = paths.first() {
                        this.set_dir(dir, cx);
                    }
                }
                // Without a dialog service, such as on a bare window manager, a path can be typed.
                Ok(Err(_)) => this.type_path(window, cx),
                _ => {}
            });
        })
        .detach();
    }

    fn type_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        crate::question::Question::new("Open folder", "Folder, such as ~/projects/app", "Open")
            .check(crate::question::no_folder)
            .ask(window, cx, move |text, _, cx| {
                if let Ok(dir) = typed_path(&text).canonicalize() {
                    let _ = view.update(cx, |this, cx| this.set_dir(&dir, cx));
                }
            });
    }

    /// Asks for the address of a repository and for a folder to put it in.
    /// Works in the folder that is chosen next.
    fn picker(&self, cx: &mut Context<Self>) -> Pick<PathBuf> {
        let view = cx.weak_entity();
        Rc::new(move |dir, _, cx| {
            let _ = view.update(cx, |this, cx| this.set_dir(&dir, cx));
        })
    }

    pub fn browse_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::remote::choose(self.picker(cx), window, cx);
    }

    pub fn browse_container(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::remote::choose_container(self.picker(cx), window, cx);
    }

    pub fn clone_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        crate::question::prompt_text(
            "Clone repository",
            "Address, such as https://github.com/name/project.git",
            "Next",
            String::new(),
            window,
            cx,
            move |address, window, cx| {
                // Next to the folder in use, if no dialog can ask.
                let dir = view.read_with(cx, |this, cx| this.model.read(cx).draft.dir.clone());
                let dir = dir.ok().flatten().filter(|dir| host::of(dir).is_none());
                let beside = dir.and_then(|d| d.parent().map(host::short));
                let beside = beside.unwrap_or_default();
                let picked = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Clone into this folder".into()),
                });
                let view = view.clone();
                window
                    .spawn(cx, async move |cx| {
                        let picked = picked.await;
                        let _ = cx.update(|window, cx| match picked {
                            Ok(Ok(Some(paths))) => {
                                if let Some(parent) = paths.first() {
                                    let _ =
                                        view.update(cx, |this, cx| this.fetch(address, parent, cx));
                                }
                            }
                            Ok(Err(_)) => crate::question::prompt_text(
                                "Clone into",
                                "Folder, such as ~/projects",
                                "Clone",
                                beside,
                                window,
                                cx,
                                move |text, _, cx| {
                                    let (address, parent) = (address.clone(), typed_path(&text));
                                    let _ = view
                                        .update(cx, |this, cx| this.fetch(address, &parent, cx));
                                },
                            ),
                            _ => {}
                        });
                    })
                    .detach();
            },
        );
    }

    fn fetch(&mut self, address: String, parent: &Path, cx: &mut Context<Self>) {
        self.error = None;
        let parent = parent.to_owned();
        self.model.update(cx, |model, cx| {
            let text = format!("Cloning {} …", visible(&address));
            model.message(Level::Info, text, cx);
        });
        let work = cx.background_spawn(async move { git::clone(&address, &parent) });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |this, cx| match done {
                Ok(dir) => {
                    this.model.update(cx, |model, cx| {
                        let text = format!("Cloned into {}", dir.display());
                        model.message(Level::Info, text, cx);
                    });
                    this.set_dir(&dir, cx);
                }
                Err(error) => {
                    this.error = Some(visible(&format!("{error:#}")));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn set_place(&mut self, place: Place, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.draft.place = place;
            cx.notify();
        });
    }

    fn place_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let draft = &self.model.read(cx).draft;
        let place = draft.place.clone();
        let (icon, label) = match draft.rivals.is_empty() {
            true => match (&place, draft.dir.as_deref().and_then(host::of)) {
                (Place::Local, Some(host)) => {
                    (crate::remote::host_icon(&host), visible(host.name()))
                }
                _ => place_text(&place),
            },
            false => (IconName::GitBranchPlus, "A worktree each".into()),
        };
        let compete = !draft.rivals.is_empty();
        let (git, trees, view) = (self.git, self.worktrees.clone(), cx.weak_entity());
        quiet("place", cx)
            .icon(icon)
            .label(label)
            .dropdown_caret(true)
            .disabled(compete)
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                let item = |label: String, icon, value: Place| {
                    let (view, checked) = (view.clone(), value == place);
                    PopupMenuItem::new(label)
                        .icon(icon)
                        .checked(checked)
                        .on_click(move |_, _, cx| {
                            let value = value.clone();
                            let _ = view.update(cx, |this, cx| this.set_place(value, cx));
                        })
                };
                menu = menu.item(item(
                    "In the folder itself".into(),
                    IconName::Folder,
                    Place::Local,
                ));
                menu = menu.item(
                    item(
                        "New worktree".into(),
                        IconName::GitBranchPlus,
                        Place::NewWorktree,
                    )
                    .disabled(!git),
                );
                if !trees.is_empty() {
                    menu = menu.separator().label("Existing worktrees");
                }
                for tree in &trees {
                    let place = Place::Worktree(tree.clone());
                    menu = menu.item(item(place_text(&place).1, IconName::GitBranch, place));
                }
                menu.scrollable(true).max_h(px(360.))
            })
    }

    /// Says that another agent works in the same folder, and how to keep them apart.
    fn company(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let model = self.model.read(cx);
        let draft = &model.draft;
        if !draft.rivals.is_empty() {
            return None;
        }
        let dir = match &draft.place {
            Place::Local => draft.dir.clone()?,
            Place::Worktree(tree) => tree.path.clone(),
            Place::NewWorktree => return None,
        };
        let other = model.sessions.at_work(&[dir], "")?;
        let text = format!(
            "“{}” is at work in this folder. Two agents there can undo each other's changes.",
            visible(&other)
        );
        let row = h_flex()
            .pt_3()
            .px(px(10.))
            .gap_2()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .small()
                    .text_color(p.orange),
            )
            .child(div().flex_1().min_w_0().text_color(p.soft).child(text))
            .when(self.git, |this| {
                this.child(
                    Button::new("apart")
                        .outline()
                        .small()
                        .label("Use a new worktree")
                        .on_click(
                            cx.listener(|this, _, _, cx| this.set_place(Place::NewWorktree, cx)),
                        ),
                )
            });
        Some(row.into_any_element())
    }

    fn folder_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let model = self.model.read(cx);
        let dir = model.draft.dir.clone();
        let spaces = model.spaces.clone();
        let mut label = dir
            .as_deref()
            .map_or("Choose folder".into(), workspace_name);
        for extra in &model.draft.extra {
            label.push_str(&format!(" + {}", workspace_name(extra)));
        }
        let (view, current) = (cx.weak_entity(), dir.clone());
        let model = self.model.clone();
        quiet("folder", cx)
            .icon(IconName::FolderOpen)
            .label(visible(&label))
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                for space in &spaces {
                    let (view, dir) = (view.clone(), space.dir.clone());
                    menu = menu.item(
                        PopupMenuItem::new(space.name.clone())
                            .icon(IconName::Folder)
                            .checked(current.as_ref() == Some(&space.dir))
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| this.set_dir(&dir, cx));
                            }),
                    );
                }
                if !spaces.is_empty() {
                    menu = menu.separator();
                }
                let (open, typed, server) = (view.clone(), view.clone(), view.clone());
                let cloned = view.clone();
                let pick = {
                    let view = view.clone();
                    let pick: Pick<PathBuf> = Rc::new(move |dir, _, cx| {
                        let _ = view.update(cx, |this, cx| this.set_dir(&dir, cx));
                    });
                    pick
                };
                let project = current.clone().filter(|dir| host::of(dir).is_none());
                let settings = project.as_deref().map(container::settings);
                let settings = settings.unwrap_or_default();
                let several = settings.len() > 1;
                for (file, project) in settings.into_iter().zip(project.iter().cycle()) {
                    let near = file.strip_prefix(project).unwrap_or(&file);
                    let label = match several {
                        true => format!("Open in {}…", visible(&near.display().to_string())),
                        false => "Open in its dev container…".into(),
                    };
                    let (project, model, pick) = (project.clone(), model.clone(), pick.clone());
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .icon(IconName::Container)
                            .on_click(move |_, window, cx| {
                                let (project, file) = (project.clone(), file.clone());
                                let (model, pick) = (model.clone(), pick.clone());
                                let how = Build::Keep;
                                crate::remote::build(project, file, how, model, pick, window, cx);
                            }),
                    );
                }
                menu.item(
                    PopupMenuItem::new("Open folder…")
                        .icon(IconName::FolderPlus)
                        .on_click(move |_, window, cx| {
                            let _ = open.update(cx, |this, cx| this.browse(window, cx));
                        }),
                )
                .item(
                    PopupMenuItem::new("Type a path…")
                        .icon(IconName::Keyboard)
                        .on_click(move |_, window, cx| {
                            let _ = typed.update(cx, |this, cx| this.type_path(window, cx));
                        }),
                )
                .item(
                    PopupMenuItem::new("Clone repository…")
                        .icon(IconName::GitBranch)
                        .on_click(move |_, window, cx| {
                            let _ = cloned.update(cx, |this, cx| this.clone_repository(window, cx));
                        }),
                )
                .item(
                    PopupMenuItem::new("Folder on a server…")
                        .icon(IconName::Server)
                        .on_click(move |_, window, cx| {
                            let _ = server.update(cx, |this, cx| this.browse_server(window, cx));
                        }),
                )
                .item(
                    PopupMenuItem::new("Folder in a container…")
                        .icon(IconName::Container)
                        .on_click(move |_, window, cx| {
                            crate::remote::choose_container(pick.clone(), window, cx);
                        }),
                )
                .scrollable(true)
                .max_h(px(420.))
            })
    }

    fn pick_agent(&mut self, id: String, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.draft.agent = id.clone();
            model.draft.model = None;
            model.draft.team = Team::Single;
            model.draft.tuning = model.last_tuning(&id, None, &Team::Single);
            if model.draft.mode == Mode::Bypass {
                model.draft.mode = Mode::Code;
            }
            model.settings.default_agent = id;
            model.save_settings(cx);
        });
        self.load_models(cx);
    }

    fn agent_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let model = self.model.read(cx);
        let (agents, current) = (model.enabled_agents(), model.draft.agent.clone());
        let agent = model.agent(&current);
        let far = model.draft.dir.as_deref().and_then(host::of).is_some();
        let view = cx.weak_entity();
        quiet("agent", cx)
            .icon(agent_icon(agent.map(|a| a.backend)))
            .label(agent.map_or("Choose an agent".into(), |a| visible(&a.name)))
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                let view = view.clone();
                let pick: Pick<String> = Rc::new(move |id, _, cx| {
                    let _ = view.update(cx, |this, cx| this.pick_agent(id, cx));
                });
                agent_menu(menu, &agents, &current, &pick, far)
            })
    }

    /// Adds agents that try the same task next to the chosen one.
    fn rival_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let model = self.model.read(cx);
        let (rivals, blind) = (model.draft.rivals.clone(), model.draft.blind);
        let agents: Vec<_> = model
            .enabled_agents()
            .into_iter()
            .filter(|a| !model.is_missing(a))
            .map(|agent| {
                let models = model.models_of(&agent.id, model.draft.dir.as_deref());
                // Only what the agent itself did not list. An API agent cannot start without a model.
                let default = models.is_empty()
                    && (agent.backend != Backend::OpenAi || agent.model.is_some());
                (agent, models, default)
            })
            .collect();
        let names: Vec<String> = rivals
            .iter()
            .map(|r| model.rival_name(&r.agent, r.model.as_deref()))
            .collect();
        let votes = model.votes();
        let git = self.git;
        let full = rivals.len() >= MAX_RIVALS;
        let label = match names.len() {
            0 => "Arena".into(),
            1 => format!("vs {}", names[0]),
            n => format!("vs {n} others"),
        };
        let label = match blind && !names.is_empty() {
            true => label + ", names hidden",
            false => label,
        };
        let view = cx.weak_entity();
        div()
            .id("rivals-area")
            // The models should be there by the time of the click.
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if *over {
                    this.model.update(cx, |model, cx| {
                        let dir = model.draft.dir.clone();
                        for agent in model.enabled_agents() {
                            if agent.backend != Backend::Acp && !model.is_missing(&agent) {
                                model.load_models(&agent.id, dir.as_deref(), cx);
                            }
                        }
                    });
                }
            }))
            .child(
                quiet("rivals", cx)
                    .icon(IconName::Swords)
                    .label(visible(&label))
                    .tooltip(if git {
                        "Let other agents try the same task, then keep one result"
                    } else {
                        "Arena needs a git repository with a commit, so that each agent gets a worktree"
                    })
                    .disabled(!git)
                    .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                        let change = |run: Rc<dyn Fn(&mut Model)>| {
                            let view = view.clone();
                            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                                let _ = view.update(cx, |this, cx| {
                                    this.model.update(cx, |model, cx| {
                                        run(model);
                                        cx.notify();
                                    })
                                });
                            }
                        };
                        for (n, name) in names.iter().enumerate() {
                            menu = menu.item(
                                PopupMenuItem::new(visible(&format!("Leave out {name}")))
                                    .icon(IconName::X)
                                    .on_click(change(Rc::new(move |model| {
                                        model.draft.rivals.remove(n);
                                    }))),
                            );
                        }
                        if !names.is_empty() {
                            menu = menu.item(
                                PopupMenuItem::new("Hide names until I choose")
                                    .icon(if blind {
                                        IconName::Check
                                    } else {
                                        IconName::EyeOff
                                    })
                                    .on_click(change(Rc::new(|model| {
                                        model.draft.blind = !model.draft.blind;
                                    }))),
                            );
                        }
                        for (agent, models, default) in &agents {
                            menu = menu
                                .separator()
                                .label(format!("Compete with {}", visible(&agent.name)));
                            let all = default
                                .then(|| (None, "Default model".to_string()))
                                .into_iter()
                                .chain(models.iter().map(|m| (Some(m.id.clone()), m.name.clone())));
                            for (id, name) in all {
                                let rival = Rival {
                                    agent: agent.id.clone(),
                                    model: id,
                                };
                                menu = menu.item(
                                    PopupMenuItem::new(visible(&name))
                                        .icon(agent_icon(Some(agent.backend)))
                                        .disabled(full)
                                        .on_click(change(Rc::new(move |model| {
                                            model.draft.rivals.push(rival.clone());
                                        }))),
                                );
                            }
                        }
                        if !votes.is_empty() {
                            menu = menu.separator().label("What you kept so far");
                        }
                        for (name, (kept, all)) in votes.iter().take(8) {
                            let text = format!("{name}: {kept} of {all}");
                            menu = menu.item(PopupMenuItem::new(visible(&text)).disabled(true));
                        }
                        menu.scrollable(true).max_h(px(420.))
                    }),
            )
    }

    /// For the very first session: something to ask, and how the window looks.
    fn first_steps(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        if !self.model.read(cx).sessions.is_empty() {
            return None;
        }
        let rows = IDEAS.map(|(icon, text)| {
            h_flex()
                .id(text)
                .role(Role::Button)
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .aria_label(text)
                .h(px(34.))
                .px_3()
                .gap_2()
                .rounded(px(6.))
                .hover(|style| style.bg(p.fill))
                .child(Icon::new(icon).small().text_color(p.soft))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.composer
                        .update(cx, |c, cx| c.insert(text.into(), window, cx))
                }))
        });
        let now = self.model.read(cx).settings.appearance;
        let looks = [
            (Appearance::System, "Like the system"),
            (Appearance::Light, "Light"),
            (Appearance::Dark, "Dark"),
        ];
        let looks = looks.map(|(look, label)| {
            quiet(label, cx)
                .small()
                .label(label)
                .selected(look == now)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let _ = this.shell.update(cx, |shell, cx| {
                        shell.model.update(cx, |model, cx| {
                            model.settings.appearance = look;
                            model.save_settings(cx);
                        });
                        shell.apply_theme(window, cx);
                    });
                }))
        });
        let rows = rows.map(IntoElement::into_any_element).into();
        let looks = h_flex()
            .px(px(4.))
            .gap_1()
            .children(looks)
            .into_any_element();
        let steps = v_flex()
            .gap(px(20.))
            .child(Self::section("Something to begin with", rows, cx))
            .child(Self::section("Theme", vec![looks], cx));
        Some(steps.into_any_element())
    }

    fn note(&self, cx: &App) -> Option<String> {
        let model = self.model.read(cx);
        let agent = model.agent(&model.draft.agent)?;
        if model.is_missing(agent) {
            return Some(format!(
                "“{}” was not found. Install it, or set its path in Settings.",
                agent.command
            ));
        }
        match model.models_at(&agent.id, model.draft.dir.as_deref()) {
            Some(Fetch::Failed(error)) => Some(format!("Models could not be loaded: {error}")),
            _ => None,
        }
    }

    /// Says that the new session goes below another one.
    fn parent(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = self.model.read(cx);
        let parent = model.session(model.draft.parent.as_ref()?)?;
        let title = visible(&parent.title());
        let p = palette(cx);
        Some(
            h_flex()
                .pt(px(8.))
                .px_3()
                .gap(px(6.))
                .text_color(p.soft)
                .child(Icon::new(IconName::CornerDownRight).small())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("Child of “{title}”")),
                )
                .child(
                    quiet("no-parent", cx)
                        .xsmall()
                        .icon(IconName::X)
                        .tooltip("Start it on its own")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |model, cx| {
                                model.draft.parent = None;
                                cx.notify();
                            })
                        })),
                )
                .into_any_element(),
        )
    }

    fn offer_container(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let file = self.container.clone()?;
        let project = self.model.read(cx).draft.dir.clone()?;
        let p = palette(cx);
        let folder = project.clone();
        let pick: Pick<PathBuf> = {
            let view = cx.weak_entity();
            Rc::new(move |dir, _, cx| {
                let _ = view.update(cx, |this, cx| this.set_dir(&dir, cx));
            })
        };
        Some(
            card(cx)
                .mt_3()
                .p_4()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .child(Icon::new(IconName::Container).small().text_color(p.soft))
                        .child(
                            div()
                                .font_medium()
                                .child("This project has a dev container"),
                        ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(solid("open-container", cx).label("Open in it…").on_click(
                            cx.listener(move |this, _, window, cx| {
                                let (project, file) = (project.clone(), file.clone());
                                let (model, pick) = (this.model.clone(), pick.clone());
                                let how = Build::Keep;
                                crate::remote::build(project, file, how, model, pick, window, cx);
                            }),
                        ))
                        .child(
                            quiet("no-container", cx)
                                .label("Do not ask again")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.container = None;
                                    let folder = folder.clone();
                                    this.model.update(cx, |model, cx| {
                                        model.settings.without_container.insert(folder);
                                        model.save_settings(cx);
                                    });
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    fn trust(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        card(cx)
            .mt_3()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(Icon::new(IconName::ShieldQuestionMark).small().text_color(p.orange))
                    .child(div().font_medium().child("Do you trust this folder?")),
            )
            .child(div().text_color(p.soft).child(
                "It brings hooks or MCP servers of its own, which run programs on this computer. They stay off until you trust it.",
            ))
            .child(
                h_flex().gap_2().child(
                    solid("trust", cx).label("Trust folder").on_click(cx.listener(|this, _, _, cx| {
                        let dir = this.model.read(cx).draft.dir.clone();
                        if let Some(dir) = dir
                            && let Err(error) = this.model.read(cx).store.set_trusted(&dir, true)
                        {
                            this.error = Some(format!("{error:#}"));
                        }
                        this.check(cx);
                    })),
                ),
            )
            .into_any_element()
    }
}

impl Home {
    /// A heading with rows below it.
    fn section(title: impl Into<SharedString>, rows: Vec<AnyElement>, cx: &App) -> AnyElement {
        v_flex()
            .child(
                div()
                    .px(px(10.))
                    .pb(px(4.))
                    .text_size(crate::theme::scaled(12.))
                    .font_medium()
                    .text_color(palette(cx).faint)
                    .child(title.into()),
            )
            .children(rows)
            .into_any_element()
    }

    /// Folders used before, to choose one without a menu.
    fn folders(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let model = self.model.read(cx);
        let current = model.draft.dir.clone();
        let mut spaces: Vec<_> = model
            .spaces
            .iter()
            .map(|space| {
                let of =
                    |s: &&debil_core::session::Session| s.meta.space.as_ref() == Some(&space.id);
                let last = model
                    .sessions
                    .iter()
                    .filter(of)
                    .map(|s| s.meta.updated)
                    .max();
                (last.unwrap_or_default(), space.clone())
            })
            .collect();
        spaces.sort_by_key(|(last, _)| std::cmp::Reverse(*last));
        if spaces.is_empty() {
            return None;
        }
        let rows = spaces
            .into_iter()
            .take(6)
            .enumerate()
            .map(|(n, (last, space))| {
                let on = current.as_ref() == Some(&space.dir);
                let dir = space.dir.clone();
                h_flex()
                    .id(("home-folder", n))
                    .role(Role::Button)
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .aria_label(format!("Work in {}", space.name))
                    .aria_selected(on)
                    .h(px(32.))
                    .px(px(10.))
                    .gap(px(9.))
                    .rounded(px(6.))
                    .when(on, |this| this.bg(p.fill))
                    .hover(|style| style.bg(p.fill))
                    .child(
                        Icon::new(if on {
                            IconName::FolderOpen
                        } else {
                            IconName::Folder
                        })
                        .small()
                        .text_color(if on { p.blue } else { p.soft }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(220.))
                            .truncate()
                            .child(visible(&space.name)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_start()
                            .text_size(crate::theme::scaled(12.5))
                            .text_color(p.faint)
                            .child(visible(&host::short(&space.dir))),
                    )
                    .when(last > 0, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .text_size(crate::theme::scaled(12.))
                                .text_color(p.faint)
                                .child(ago(last)),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_dir(&dir, cx);
                        this.focus(window, cx);
                    }))
                    .test_support()
                    .into_any_element()
            });
        Some(Self::section("Folders", rows.collect(), cx))
    }

    /// Which agents this computer has, until the first session was started.
    fn agents(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let model = self.model.read(cx);
        if !model.sessions.is_empty() {
            return None;
        }
        let current = model.draft.agent.clone();
        let far = model.draft.dir.as_deref().and_then(host::of);
        let agents: Vec<_> = (model.enabled_agents().into_iter())
            .map(|agent| {
                let missing = model.is_missing(&agent);
                let (color, state) = match model.models_at(&agent.id, model.draft.dir.as_deref()) {
                    _ if missing => (p.faint, format!("“{}” is not installed", agent.command)),
                    Some(Fetch::Failed(_)) => (p.orange, "Does not answer".into()),
                    Some(Fetch::Loading) => (p.faint, "Looking…".into()),
                    Some(Fetch::Done(_)) => (p.green, "Ready".into()),
                    // Whether it is signed in shows with the first message.
                    _ if agent.backend == Backend::OpenAi => (p.green, "Ready".into()),
                    _ if far.is_some() => (p.faint, "Looked for when it starts".into()),
                    _ => (p.green, "Installed".into()),
                };
                (agent, color, state, missing)
            })
            .collect();
        let rows = agents
            .into_iter()
            .enumerate()
            .map(|(n, (agent, color, state, missing))| {
                let on = agent.id == current;
                let id = agent.id.clone();
                h_flex()
                    .id(("home-agent", n))
                    .role(Role::Button)
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .aria_label(format!("{}: {state}", agent.name))
                    .aria_selected(on)
                    .h(px(32.))
                    .px(px(10.))
                    .gap(px(9.))
                    .rounded(px(6.))
                    .when(on, |this| this.bg(p.fill))
                    .when(!missing, |this| {
                        this.hover(|style| style.bg(p.fill)).on_click(cx.listener(
                            move |this, _, window, cx| {
                                let id = id.clone();
                                this.pick_agent(id, cx);
                                this.focus(window, cx);
                            },
                        ))
                    })
                    .child(
                        Icon::new(agent_icon(Some(agent.backend)))
                            .small()
                            .text_color(if on { p.blue } else { p.soft }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .when(missing, |this| this.text_color(p.faint))
                            .child(visible(&agent.name)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::scaled(12.5))
                            .text_color(p.faint)
                            .child(visible(&agent.description)),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .max_w(px(280.))
                            .gap(px(6.))
                            .text_size(crate::theme::scaled(12.5))
                            .text_color(p.soft)
                            .child(dot(color))
                            .child(div().min_w_0().truncate().child(visible(&state))),
                    )
                    .test_support()
                    .into_any_element()
            });
        let all = quiet("agent-settings", cx)
            .small()
            .label("Add or set up an agent…")
            .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::OpenSettings), cx));
        let mut rows: Vec<AnyElement> = rows.collect();
        rows.push(h_flex().pt_1().px(px(2.)).child(all).into_any_element());
        let heading = match far {
            Some(host) => format!("Agents on {}", visible(host.name())),
            None => "Agents on this computer".into(),
        };
        Some(Self::section(heading, rows, cx))
    }
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let note = self.note(cx);
        // The eye starts in the upper third, and what comes below does not move the box.
        let above = (window.viewport_size().height * 0.13).max(px(20.));
        div().id("home").size_full().overflow_y_scroll().child(
            v_flex().items_center().px_6().pb_6().pt(above).child(
                v_flex()
                    .w_full()
                    .max_w(px(760.))
                    .child(
                        div()
                            .px(px(2.))
                            .pb(px(12.))
                            .text_size(crate::theme::scaled(20.))
                            .line_height(px(26.))
                            .font_semibold()
                            .child("What should be done?"),
                    )
                    .child(self.composer.clone())
                    .child(
                        h_flex()
                            .flex_wrap()
                            .pt(px(6.))
                            .gap(px(4.))
                            .child(self.folder_button(cx))
                            .child(self.place_button(cx))
                            .child(self.agent_button(cx))
                            .child(self.rival_button(cx)),
                    )
                    .children(self.parent(cx))
                    .children(self.company(cx))
                    .children(
                        note.map(|text| div().pt_3().px(px(10.)).text_color(p.soft).child(text)),
                    )
                    .children(self.error.clone().map(|text| {
                        h_flex()
                            .pt_3()
                            .px(px(10.))
                            .gap_2()
                            .items_start()
                            .text_color(p.red)
                            .child(Icon::new(IconName::CircleX).small().mt(px(2.)))
                            .child(div().flex_1().min_w_0().child(text))
                    }))
                    .when(self.asks_trust, |this| this.child(self.trust(cx)))
                    .children(self.offer_container(cx))
                    .child(
                        v_flex()
                            .pt(px(28.))
                            .gap(px(20.))
                            .children(self.first_steps(cx))
                            .children(self.agents(cx))
                            .children(self.folders(cx)),
                    ),
            ),
        )
    }
}
