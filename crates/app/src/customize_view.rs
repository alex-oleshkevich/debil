//! What extends the agents: plugins, skills, MCP servers, hooks, rules and subagents.

use crate::model::Model;
use crate::question::Question;
use crate::shell::{Shell, confirm};
use crate::theme::palette;
use crate::ui::*;
use anyhow::Context as _;
use debil_core::config;
use debil_core::customize::{self, Customizations, McpConfig, McpServer, NewPlugin, Plugin, Scope};
use debil_core::event::Level;
use debil_core::host;
use debil_core::mcp::Listed;
use debil_core::server::Ask;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tab {
    Plugins,
    Skills,
    Servers,
    Hooks,
    Rules,
    Subagents,
}

const TABS: [(Tab, &str, IconName); 6] = [
    (Tab::Plugins, "Plugins", IconName::Puzzle),
    (Tab::Skills, "Skills", IconName::Sparkles),
    (Tab::Servers, "MCPs", IconName::Plug),
    (Tab::Hooks, "Hooks", IconName::Webhook),
    (Tab::Rules, "Rules", IconName::ScrollText),
    (Tab::Subagents, "Subagents", IconName::Users),
];

/// Where servers of a project are defined, for its people and for one of them.
const SHARED: &str = "mcp_config.json";
const PERSONAL: &str = "mcp_config.local.json";

/// One line of any tab.
struct Entry {
    name: String,
    detail: String,
    badge: String,
    scope: Scope,
    path: PathBuf,
    /// Index into the servers or plugins, and whether it is on.
    switch: Option<(usize, bool)>,
}

fn entries(tab: Tab, all: &Customizations) -> Vec<Entry> {
    match tab {
        Tab::Plugins => all
            .plugins
            .iter()
            .enumerate()
            .map(|(n, p)| Entry {
                name: p.name.clone(),
                detail: format!("{} {}", p.description, p.note).trim().into(),
                badge: p.version.clone(),
                scope: Scope::User,
                path: p.path.clone(),
                switch: Some((n, !p.disabled)),
            })
            .collect(),
        Tab::Skills => all
            .skills
            .iter()
            .map(|s| Entry {
                name: format!("/{}", s.name),
                detail: s.description.clone(),
                badge: match (s.automatic, s.hidden) {
                    (false, _) => "Only by hand",
                    (_, true) => "Only by the agent",
                    _ => "",
                }
                .into(),
                scope: s.scope.clone(),
                path: s.path.clone(),
                switch: None,
            })
            .collect(),
        Tab::Servers => all
            .servers
            .iter()
            .enumerate()
            .map(|(n, s)| Entry {
                name: s.name.clone(),
                detail: if s.config.url.is_empty() {
                    format!("{} {}", s.config.command, s.config.args.join(" "))
                } else {
                    s.config.url.clone()
                },
                badge: String::new(),
                scope: s.scope.clone(),
                path: s.path.clone(),
                switch: Some((n, !s.config.disabled)),
            })
            .collect(),
        Tab::Hooks => all
            .hooks
            .iter()
            .map(|h| Entry {
                name: h.event.clone(),
                detail: match h.prompt.is_empty() {
                    true => h.command.clone(),
                    false => format!("Asks the model: {}", h.prompt),
                },
                badge: h.matcher.clone(),
                scope: h.scope.clone(),
                path: h.path.clone(),
                switch: None,
            })
            .collect(),
        Tab::Rules => all
            .rules
            .iter()
            .map(|r| Entry {
                name: r.name.clone(),
                detail: if r.description.is_empty() {
                    r.text
                        .lines()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or_default()
                        .into()
                } else {
                    r.description.clone()
                },
                badge: match r.globs.as_slice() {
                    [] => r.trigger.label().into(),
                    globs => globs.join(", "),
                },
                scope: r.scope.clone(),
                path: r.path.clone(),
                switch: None,
            })
            .collect(),
        Tab::Subagents => all
            .subagents
            .iter()
            .map(|s| Entry {
                name: s.name.clone(),
                detail: s.description.clone(),
                badge: s.model.clone().unwrap_or_default(),
                scope: s.scope.clone(),
                path: s.path.clone(),
                switch: None,
            })
            .collect(),
    }
}

/// Where a new file of a tab goes and what it starts with.
fn template(tab: Tab, name: &str, project: bool) -> (PathBuf, String) {
    match tab {
        Tab::Rules => (
            format!("rules/{name}.md").into(),
            "---\ntrigger: always_on\n---\n\nWrite here what agents should always know or do.\n"
                .into(),
        ),
        Tab::Subagents => (
            format!("agents/{name}.md").into(),
            format!(
                "---\nname: {name}\ndescription: When to use this subagent\n---\n\nWrite here how it should work.\n"
            ),
        ),
        // This file has nothing but hooks in it, and the other one has other settings, too.
        Tab::Hooks if project => (
            "hooks.v1.json".into(),
            "{\n  \"PreToolUse\": [\n    { \"matcher\": \"exec\", \"hooks\": [{ \"type\": \"command\", \"command\": \"true\" }] }\n  ]\n}\n".into(),
        ),
        Tab::Hooks => (
            "config.json".into(),
            "{\n  \"hooks\": {\n    \"PreToolUse\": [\n      { \"matcher\": \"exec\", \"hooks\": [{ \"type\": \"command\", \"command\": \"true\" }] }\n    ]\n  }\n}\n".into(),
        ),
        _ => (
            format!("skills/{name}/SKILL.md").into(),
            format!(
                "---\nname: {name}\ndescription: What it does and when to use it\n---\n\nWrite the steps here. $ARGUMENTS stands for what follows the command.\n"
            ),
        ),
    }
}

/// Keeps a name usable as a file name.
fn file_name(text: &str) -> String {
    let name: String = text
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    name.trim_matches('-').to_owned()
}

fn no_name(text: &str) -> Option<String> {
    let none = file_name(text).is_empty();
    none.then(|| "The name needs a letter or digit.".into())
}

/// `https://…` or a program with arguments, optionally with `NAME=value` in front.
fn server_config(text: &str) -> anyhow::Result<McpConfig> {
    let mut config = McpConfig::default();
    if is_web_link(text) {
        config.url = text.trim().into();
        return Ok(config);
    }
    // In a path of Windows a backslash is only a backslash.
    let text = match cfg!(windows) {
        true => text.replace('\\', "\\\\"),
        false => text.to_owned(),
    };
    let words = shlex::split(&text).context("A quotation mark in the command is not closed.")?;
    let mut words = words.into_iter().peekable();
    while let Some((name, value)) = words.peek().and_then(|w| w.split_once('=')) {
        config.env.insert(name.into(), value.into());
        words.next();
    }
    config.command = words.next().unwrap_or_default();
    config.args = words.collect();
    Ok(config)
}

pub struct CustomizeView {
    model: Entity<Model>,
    shell: WeakEntity<Shell>,
    dir: Option<PathBuf>,
    tab: Tab,
    all: Customizations,
    /// The servers as they are used, with their variables filled in.
    ready: Vec<McpServer>,
    search: Entity<InputState>,
    installing: bool,
    _subscriptions: Vec<Subscription>,
}

impl CustomizeView {
    pub fn show_servers(&mut self, cx: &mut Context<Self>) {
        self.tab = Tab::Servers;
        cx.notify();
    }

    pub fn new(
        model: Entity<Model>,
        shell: WeakEntity<Shell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        Self {
            model,
            shell,
            dir: None,
            tab: Tab::Plugins,
            all: Customizations::default(),
            ready: vec![],
            search,
            installing: false,
            _subscriptions: subscriptions,
        }
    }

    /// Reads the files again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let first = model.spaces.first().map(|s| s.dir.clone());
        self.dir = self.dir.clone().or(model.draft.dir.clone()).or(first);
        // Without a project only the personal files are left.
        let dir = self.dir.clone().unwrap_or_else(customize::user_dir);
        self.all = model.customizations(&dir);
        self.ready = self.all.servers.clone();
        // Variables of another computer are not known here.
        for server in self.ready.iter_mut().filter(|_| host::of(&dir).is_none()) {
            match server.config.ready(&dir) {
                Ok(config) => server.config = config,
                Err(_) if server.config.disabled => {}
                Err(error) => {
                    let text = format!("The MCP server {} cannot be used: {error:#}", server.name);
                    self.all.problems.push(text);
                }
            }
        }
        cx.notify();
    }

    fn message(&self, level: Level, text: String, cx: &mut Context<Self>) {
        self.model
            .update(cx, |model, cx| model.message(level, text, cx));
    }

    /// Gets a plugin and shows what it brings before anything of it is used.
    fn install(&mut self, source: String, window: &mut Window, cx: &mut Context<Self>) {
        self.installing = true;
        let work = cx.background_spawn(async move { customize::fetch_plugin(&source) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.installing = false;
                match result {
                    Ok(plugin) => this.offer(plugin, window, cx),
                    Err(error) => {
                        this.message(Level::Error, format!("Not installed: {error:#}"), cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn offer(&mut self, plugin: NewPlugin, window: &mut Window, cx: &mut Context<Self>) {
        let title = format!("Install {}?", visible(&plugin.name));
        let about = match plugin.about() {
            text if text.is_empty() => "It brings nothing that works here.".into(),
            text => visible(&text),
        };
        let (view, plugin) = (cx.weak_entity(), Rc::new(Cell::new(Some(plugin))));
        window.open_dialog(cx, move |dialog, _, _| {
            let (view, plugin) = (view.clone(), plugin.clone());
            let install = Rc::new(move |cx: &mut App| {
                let Some(plugin) = plugin.take() else {
                    return;
                };
                let _ = view.update(cx, |this, cx| {
                    match plugin.install() {
                        Ok(name) => {
                            let text = format!("{name} is installed. New sessions use it.");
                            this.message(Level::Info, text, cx);
                        }
                        Err(error) => {
                            this.message(Level::Error, format!("Not installed: {error:#}"), cx)
                        }
                    }
                    this.refresh(cx);
                });
            });
            let on_ok = install.clone();
            dialog
                .title(title.clone())
                .w(px(560.))
                .child(
                    v_flex()
                        .id("about-plugin")
                        .max_h(px(400.))
                        .overflow_y_scroll()
                        .text_size(crate::theme::scaled(13.))
                        .child(about.clone()),
                )
                .on_ok(move |_, _, cx| {
                    on_ok(cx);
                    true
                })
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("ok").primary().label("Install").on_click(
                            move |_, window, cx| {
                                install(cx);
                                window.close_dialog(cx);
                            },
                        )),
                )
        });
    }

    fn base(&self, project: bool) -> PathBuf {
        match &self.dir {
            Some(dir) if project => dir.join(".devin"),
            _ if self.tab == Tab::Rules => config::home().join(".devin"),
            _ => customize::user_dir(),
        }
    }

    fn create(&mut self, project: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (tab, base, view) = (self.tab, self.base(project), cx.weak_entity());
        if tab == Tab::Hooks {
            return self.write(tab, &base, "hooks", project, window, cx);
        }
        let title = match tab {
            Tab::Rules => "New rule",
            Tab::Subagents => "New subagent",
            _ => "New skill",
        };
        Question::new(title, "Name", "Create").check(no_name).ask(
            window,
            cx,
            move |text, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.write(tab, &base, &file_name(&text), project, window, cx)
                });
            },
        );
    }

    fn write(
        &mut self,
        tab: Tab,
        base: &Path,
        name: &str,
        project: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if name.is_empty() {
            return self.message(Level::Error, "The name needs a letter or digit.".into(), cx);
        }
        let (file, text) = template(tab, name, project);
        let path = base.join(file);
        let result = match host::exists(&path) {
            true => Ok(()),
            false => host::write(&path, text),
        };
        match result {
            Ok(()) => {
                self.refresh(cx);
                self.edit(path, window, cx);
            }
            Err(error) => self.message(
                Level::Error,
                format!("{}: {error:#}", host::shown(&path)),
                cx,
            ),
        }
    }

    fn edit(&self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.shell.update(cx, |shell, cx| {
            shell.open_in_ide(path, None, window, cx);
        });
    }

    /// `file` is the one in the folder of the settings that it goes into.
    fn add_server(
        &mut self,
        project: bool,
        file: &'static str,
        line: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let base = self.base(project);
        let view = cx.weak_entity();
        Question::new(
            "Add MCP server",
            "https://example.com/mcp or npx -y @scope/server",
            "Next",
        )
        .value(line)
        .check(|text| Some(server_config(text).err()?.to_string()))
        .ask(window, cx, move |text, window, cx| {
            let Ok(config) = server_config(&text) else {
                return;
            };
            let (view, path) = (view.clone(), base.join(file));
            // Adding is part of the check, so that what was typed is still there if it fails.
            let add = move |name: &str| {
                let mut result = customize::add_server(&path, &file_name(name), &config);
                if result.is_ok() && file == PERSONAL {
                    result = customize::keep_out_of_git(&path);
                }
                Some(format!("{:#}", result.err()?))
            };
            Question::new("Name of the server", "Name", "Add")
                .check(add)
                .ask(window, cx, move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.refresh(cx));
                });
        });
    }

    /// Asks the public registry for servers and shows what it knows.
    fn search_registry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        crate::question::prompt_text(
            "Find an MCP server",
            "Such as postgres. This word is sent to registry.modelcontextprotocol.io",
            "Search",
            String::new(),
            window,
            cx,
            move |words, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    let found = this.model.read(cx).runtime.run({
                        let words = words.clone();
                        move || async move { debil_core::mcp::search(&words).await }
                    });
                    cx.spawn_in(window, async move |this, cx| {
                        let Ok(found) = found.await else { return };
                        let _ = this.update_in(cx, |this, window, cx| match found {
                            Ok(list) if list.is_empty() => {
                                let text = format!("The registry has nothing for “{words}”.");
                                this.message(Level::Info, text, cx);
                            }
                            Ok(list) => this.show_registry(list, window, cx),
                            Err(error) => {
                                let text = format!("The registry could not be asked: {error:#}");
                                this.message(Level::Error, text, cx);
                            }
                        });
                    })
                    .detach();
                });
            },
        );
    }

    fn show_registry(&mut self, list: Vec<Listed>, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let p = palette(cx);
            let rows = list.iter().enumerate().map(|(n, server)| {
                let (view, line) = (view.clone(), server.line.clone());
                let needs = match server.needs.is_empty() {
                    true => String::new(),
                    false => format!(" It needs these headers: {}.", server.needs.join(", ")),
                };
                h_flex()
                    .py_3()
                    .gap_3()
                    .when(n > 0, |this| this.border_t_1().border_color(p.line))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_medium().child(visible(&server.name)))
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(13.))
                                    .text_color(p.soft)
                                    .child(visible(&format!("{}{needs}", server.about))),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(12.))
                                    .text_color(p.faint)
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .child(visible(&server.line)),
                            ),
                    )
                    .child(
                        Button::new(("registry", n))
                            .small()
                            .outline()
                            .label("Add")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                let (view, line) = (view.clone(), line.clone());
                                window.defer(cx, move |window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.add_server(false, SHARED, line, window, cx)
                                    });
                                });
                            }),
                    )
            });
            dialog
                .title("Servers in the MCP registry")
                .w(px(640.))
                .child(
                    v_flex()
                        .id("registry")
                        .max_h(px(480.))
                        .overflow_y_scroll()
                        .child(
                            div()
                                .text_size(crate::theme::scaled(13.))
                                .text_color(p.soft)
                                .child("Anyone can list a server there. Add only what you trust."),
                        )
                        .children(rows.collect::<Vec<_>>()),
                )
        });
    }

    fn add_button(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.tab == Tab::Plugins {
            return solid("add", cx)
                .label("Install plugin")
                .loading(self.installing)
                .on_click(cx.listener(|_, _, window, cx| {
                    let view = cx.weak_entity();
                    crate::question::prompt_text(
                        "Install plugin",
                        "owner/repository, a git address or a folder",
                        "Install",
                        String::new(),
                        window,
                        cx,
                        move |text, window, cx| {
                            let _ = view.update(cx, |this, cx| this.install(text, window, cx));
                        },
                    );
                }))
                .into_any_element();
        }
        let (view, server) = (cx.weak_entity(), self.tab == Tab::Servers);
        let project = self.dir.as_deref().map(debil_core::session::workspace_name);
        solid("add", cx)
            .label("Add")
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                let mut places = Vec::new();
                if let Some(name) = &project {
                    if server {
                        // It may hold a password, so the one that git does not see comes first.
                        places.push((format!("For me in {name}"), true, PERSONAL));
                        places.push((format!("For everyone in {name}"), true, SHARED));
                    } else {
                        places.push((format!("For {name}"), true, SHARED));
                    }
                }
                places.push(("For all my projects".into(), false, SHARED));
                for (label, in_project, file) in places {
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if server {
                                this.add_server(in_project, file, String::new(), window, cx)
                            } else {
                                this.create(in_project, window, cx)
                            }
                        });
                    }));
                }
                if server {
                    let view = view.clone();
                    let item = PopupMenuItem::new("Find in the MCP registry…");
                    menu = menu.item(item.on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.search_registry(window, cx));
                    }));
                }
                menu
            })
            .into_any_element()
    }

    /// Runs something slow with a plugin and shows what came of it.
    fn change_plugin(
        &mut self,
        index: usize,
        change: impl FnOnce(&Plugin) -> anyhow::Result<()> + Send + 'static,
        done: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(plugin) = self.all.plugins.get(index).cloned() else {
            return;
        };
        let name = plugin.name.clone();
        let work = cx.background_spawn(async move { change(&plugin) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        let text = format!("{name} {done}. New sessions follow that.");
                        this.message(Level::Info, text, cx)
                    }
                    Err(error) => this.message(Level::Error, format!("{error:#}"), cx),
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn plugin_menu(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        let name = self.all.plugins.get(index).map(|p| p.name.clone());
        let title = format!("Remove {}?", visible(&name.unwrap_or_default()));
        quiet(("plugin-menu", index), cx)
            .small()
            .icon(IconName::Ellipsis)
            .tooltip("More")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (update, remove) = (view.clone(), view.clone());
                let title = title.clone();
                menu.item(
                    PopupMenuItem::new("Update")
                        .icon(IconName::RefreshCw)
                        .on_click(move |_, _, cx| {
                            let _ = update.update(cx, |this, cx| {
                                this.change_plugin(
                                    index,
                                    customize::update_plugin,
                                    "is up to date",
                                    cx,
                                )
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Remove…")
                        .icon(IconName::Trash)
                        .danger()
                        .on_click(move |_, window, cx| {
                            let view = remove.clone();
                            confirm(
                                title.clone(),
                                "Its folder is deleted, with everything you changed in it.",
                                "Remove",
                                window,
                                cx,
                                move |_, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        let remove = customize::remove_plugin;
                                        this.change_plugin(index, remove, "is gone", cx)
                                    });
                                },
                            );
                        }),
                )
            })
            .into_any_element()
    }

    fn server_menu(&self, index: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let server = self.all.servers.get(index)?.clone();
        let file = server.path.file_name()?.to_str()?;
        // The files of other programs are changed there.
        if ![SHARED, PERSONAL].contains(&file) || matches!(server.scope, Scope::Plugin(_)) {
            return None;
        }
        let view = cx.weak_entity();
        let menu = quiet(("server-menu", index), cx)
            .small()
            .icon(IconName::Ellipsis)
            .tooltip("More")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (view, server) = (view.clone(), server.clone());
                menu.item(
                    PopupMenuItem::new("Remove…")
                        .icon(IconName::Trash)
                        .danger()
                        .on_click(move |_, window, cx| {
                            let (view, server) = (view.clone(), server.clone());
                            confirm(
                                format!("Remove {}?", visible(&server.name)),
                                format!("It is taken out of {}.", host::shown(&server.path)),
                                "Remove",
                                window,
                                cx,
                                move |_, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        if let Err(error) = customize::remove_server(&server) {
                                            let text = format!("{error:#}");
                                            this.message(Level::Error, text, cx);
                                        }
                                        this.refresh(cx);
                                    });
                                },
                            );
                        }),
                )
            });
        Some(menu.into_any_element())
    }

    fn sign_in_button(&self, index: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let server = self.ready.get(index)?.clone();
        let own = |name: &String| name.eq_ignore_ascii_case("authorization");
        if server.config.url.is_empty() || server.config.headers.keys().any(own) {
            return None;
        }
        let model = self.model.read(cx);
        let signed_in = model.signed_in(&server.config.url);
        let waits = model.signing_in.contains_key(&server.config.url);
        let button = Button::new(("sign-in", index))
            .small()
            .outline()
            .label(match (signed_in, waits) {
                (true, _) => "Sign out",
                (_, true) => "Sign in again",
                _ => "Sign in",
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.model.update(cx, |model, cx| match signed_in {
                    true => model.sign_out(&server.config.url, cx),
                    false => model.sign_in(&server, cx),
                });
            }));
        Some(button.into_any_element())
    }

    fn row(&self, n: usize, entry: Entry, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let path = entry.path.clone();
        h_flex()
            .id(("custom", n))
            .role(Role::Button)
            .tab_index(0)
            .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
            .aria_label(entry.name.clone())
            .px_4()
            .py_3()
            .gap_3()
            .when(n > 0, |this| this.border_t_1().border_color(p.line))
            .hover(|style| style.bg(p.fill))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().font_medium().child(visible(&entry.name)))
                            .when(!entry.badge.is_empty(), |this| {
                                this.child(
                                    div()
                                        .px(px(6.))
                                        .rounded(px(6.))
                                        .bg(p.fill)
                                        .text_size(crate::theme::scaled(12.))
                                        .text_color(p.soft)
                                        .child(visible(&entry.badge)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .line_clamp(2)
                            .text_ellipsis()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(p.soft)
                            .when(matches!(self.tab, Tab::Hooks | Tab::Servers), |this| {
                                this.font_family(cx.theme().mono_font_family.clone())
                                    .text_size(crate::theme::scaled(12.))
                            })
                            .child(visible(&entry.detail)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(p.faint)
                    .child(visible(&entry.scope.label())),
            )
            .children(entry.switch.and_then(|(index, _)| match self.tab {
                Tab::Servers => self.sign_in_button(index, cx),
                _ => None,
            }))
            .children(entry.switch.map(|(index, on)| {
                h_flex()
                    .id(("switch", index))
                    .gap_1()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .when(self.tab == Tab::Plugins, |this| {
                        this.child(self.plugin_menu(index, cx))
                    })
                    .when(self.tab == Tab::Servers, |this| {
                        this.children(self.server_menu(index, cx))
                    })
                    .child(
                        Switch::new(("on", index))
                            .checked(on)
                            .accessibility_label(format!("Enable {}", entry.name))
                            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                if this.tab == Tab::Plugins {
                                    let on = *on;
                                    let change =
                                        move |p: &Plugin| customize::set_plugin_disabled(p, !on);
                                    let done = if on { "is on" } else { "is off" };
                                    return this.change_plugin(index, change, done, cx);
                                }
                                let result = this
                                    .all
                                    .servers
                                    .get(index)
                                    .map(|s| customize::set_server_disabled(s, !on));
                                if let Some(Err(error)) = result {
                                    this.message(Level::Error, format!("{error:#}"), cx);
                                }
                                this.refresh(cx);
                            })),
                    )
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if host::of(&path).is_some() || path.is_file() {
                    this.edit(path.clone(), window, cx);
                } else {
                    cx.reveal_path(&path);
                }
            }))
            .into_any_element()
    }
}

impl Render for CustomizeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let query = self.search.read(cx).value().trim().to_lowercase();
        let rows: Vec<AnyElement> = entries(self.tab, &self.all)
            .into_iter()
            .filter(|e| {
                query.is_empty()
                    || e.name.to_lowercase().contains(&query)
                    || e.detail.to_lowercase().contains(&query)
            })
            .enumerate()
            .map(|(n, entry)| self.row(n, entry, cx))
            .collect();
        let none = rows.is_empty();
        let view = cx.weak_entity();
        let pick: Pick<PathBuf> = Rc::new(move |dir, _, cx| {
            let _ = view.update(cx, |this, cx| {
                this.model.update(cx, |model, _| model.tell(Ask::AddSpace(dir.clone())));
                this.dir = Some(dir);
                this.refresh(cx);
            });
        });
        let spaces = self.model.read(cx).spaces.clone();
        let (what, about) = match self.tab {
            Tab::Plugins => (
                "No plugins",
                "A plugin bundles skills, subagents, hooks and MCP servers. Plugins made for Devin or Claude Code work here.",
            ),
            Tab::Skills => (
                "No skills",
                "Instructions for a kind of task, started with a slash or by the agent when they fit.",
            ),
            Tab::Servers => (
                "No MCP servers",
                "Servers give agents more tools. They are handed to every agent that supports them.",
            ),
            Tab::Hooks => (
                "No hooks",
                "Commands that run at fixed moments and can stop or approve what an API agent does. Claude Code and Codex use their own hooks.",
            ),
            Tab::Rules => (
                "No rules",
                "What agents should know about your projects, always or for some files. AGENTS.md and rules of other tools are read too. Agents over ACP only know what they find themselves.",
            ),
            Tab::Subagents => (
                "No subagents",
                "Helpers with their own instructions and tools that an agent can give a part of the work to. API agents and Claude Code use them.",
            ),
        };
        let tabs = TABS.map(|(tab, label, icon)| {
            let count = entries(tab, &self.all).len();
            quiet(label, cx)
                .icon(icon)
                .label(match count {
                    0 => label.to_string(),
                    n => format!("{label} {n}"),
                })
                .when(tab == self.tab, |this| this.bg(p.fill))
                .when(
                    self.all.problems.iter().any(|t| tab_of(t) == Some(tab)),
                    |this| {
                        this.text_color(p.orange)
                            .tooltip("Something here does not work")
                    },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }))
        });
        let problems: Vec<String> = self
            .all
            .problems
            .iter()
            .filter(|text| tab_of(text).is_none_or(|tab| tab == self.tab))
            .cloned()
            .collect();
        v_flex()
            .size_full()
            .child(
                page_header("Customize", cx)
                    .child(Icon::new(IconName::ChevronRight).xsmall().text_color(p.faint))
                    .child(dir_button("custom-dir", &spaces, self.dir.as_deref(), pick, cx))
                    .child(div().flex_1())
                    .child(
                        quiet("reload", cx)
                            .icon(IconName::RefreshCw)
                            .tooltip("Read the files again")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
            .child(
                div()
                    .id("customize")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(800.))
                            .mx_auto()
                            .px_4()
                            .pt_5()
                            .pb_8()
                            .gap_4()
                            .child(h_flex().flex_wrap().gap_1().children(tabs))
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(
                                        div().flex_1().child(
                                            Input::new(&self.search)
                                                .cleanable(true)
                                                .aria_label("Search")
                                                .prefix(Icon::new(IconName::Search).small()),
                                        ),
                                    )
                                    .child(self.add_button(cx)),
                            )
                            .child(div().text_size(crate::theme::scaled(13.)).text_color(p.soft).child(about))
                            .when(self.all.needs_trust, |this| {
                                this.child(card(cx).p_4().child(
                                    h_flex()
                                        .gap_3()
                                        .child(Icon::new(IconName::ShieldAlert).text_color(p.orange))
                                        .child(div().flex_1().child(
                                            "The hooks and servers of this folder, and what its skills allow, stay off until you trust it.",
                                        ))
                                        .child(solid("trust", cx).label("Trust folder").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                let store = &this.model.read(cx).store;
                                                let result = this
                                                    .dir
                                                    .as_ref()
                                                    .map(|d| store.set_trusted(d, true));
                                                if let Some(Err(error)) = result {
                                                    this.message(Level::Error, format!("{error:#}"), cx);
                                                }
                                                this.refresh(cx);
                                            }),
                                        )),
                                ))
                            })
                            .children(problems.into_iter().map(|text| {
                                div()
                                    .text_size(crate::theme::scaled(13.))
                                    .text_color(p.orange)
                                    .child(visible(&text))
                            }))
                            .map(|this| {
                                if none {
                                    this.child(
                                        card(cx)
                                            .p_8()
                                            .text_center()
                                            .text_color(p.soft)
                                            .child(if query.is_empty() { what } else { "Nothing found" }),
                                    )
                                } else {
                                    this.child(card(cx).overflow_hidden().children(rows))
                                }
                            }),
                    ),
            )
    }
}

/// The page a problem belongs to. Without one it is shown on every page.
fn tab_of(problem: &str) -> Option<Tab> {
    if problem.contains(" hook never runs") {
        return Some(Tab::Hooks);
    }
    if problem.contains("MCP server") {
        return Some(Tab::Servers);
    }
    let (path, _) = problem.split_once(": ")?;
    // The folder closest to the file decides, as a project can be named anything.
    let mut parts = path.rsplit(['/', '\\']);
    let file = parts.next()?;
    if file.ends_with(".json") && file.contains("hooks") {
        return Some(Tab::Hooks);
    }
    if file.ends_with(".json") && file.contains("mcp") {
        return Some(Tab::Servers);
    }
    if file == "AGENTS.md" {
        return Some(Tab::Rules);
    }
    [file].into_iter().chain(parts).find_map(|part| match part {
        "rules" => Some(Tab::Rules),
        "skills" | "workflows" | "commands" => Some(Tab::Skills),
        "agents" => Some(Tab::Subagents),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn problems_stand_on_their_own_page() {
        let of = |text| tab_of(text);
        assert_eq!(
            of("/p/skills/.devin/rules/typo.md: no trigger"),
            Some(Tab::Rules)
        );
        assert_eq!(
            of("/p/.devin/skills/a/SKILL.md: no YAML"),
            Some(Tab::Skills)
        );
        assert_eq!(of("/p/.devin/agents/a.md: no YAML"), Some(Tab::Subagents));
        assert_eq!(
            of("/p/.devin/hooks.v1.json: this is not valid JSON"),
            Some(Tab::Hooks)
        );
        assert_eq!(
            of("/p/.claude/settings.json: a Stop hook never runs, because"),
            Some(Tab::Hooks)
        );
        assert_eq!(
            of("/p/.mcp.json: this is not valid JSON"),
            Some(Tab::Servers)
        );
        assert_eq!(of("/p/.devin/config.json: this is not valid JSON"), None);
    }

    #[::core::prelude::v1::test]
    fn servers_are_read_from_one_line() {
        let web = server_config("https://example.com/mcp?a=b").unwrap();
        assert_eq!(web.url, "https://example.com/mcp?a=b");
        let program = server_config("TOKEN=x npx -y @a/b --flag=1 'my files'").unwrap();
        assert_eq!(program.env["TOKEN"], "x");
        assert_eq!(program.command, "npx");
        assert_eq!(program.args, ["-y", "@a/b", "--flag=1", "my files"]);
        assert!(server_config("npx 'open").is_err());
    }

    #[::core::prelude::v1::test]
    fn new_files_are_found_again() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().canonicalize().unwrap();
        for tab in [Tab::Skills, Tab::Rules, Tab::Subagents, Tab::Hooks] {
            let (file, text) = template(tab, "my-one", true);
            let path = dir.join(".devin").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let all = customize::load(&dir, true);
        for tab in [Tab::Skills, Tab::Rules, Tab::Subagents, Tab::Hooks] {
            let here = |e: &Entry| e.path.starts_with(&dir);
            assert_eq!(
                entries(tab, &all).iter().filter(|e| here(e)).count(),
                1,
                "{tab:?} {:?}",
                all.problems
            );
        }
    }
}
