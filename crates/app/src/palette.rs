//! Ctrl/Cmd+K: commands, sessions and messages. Ctrl/Cmd+P: files by name.

use crate::model::{Hit, Link, Model};
use crate::pane::Kind;
use crate::settings_view::Section;
use crate::shell::{Page, Shell};
use crate::theme::palette as colors;
use crate::ui::{agent_icon, visible};
use crate::*;
use debil_core::container::Build;
use debil_core::session::first_line;
use debil_core::search;
use gpui_kit::assets::IconName;

use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::{Icon, WindowExt as _, h_flex};
use std::path::PathBuf;
use std::rc::Rc;

type Run = Rc<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>)>;

struct Entry {
    label: String,
    icon: IconName,
    /// The name of the action, whose key is shown.
    key: Option<&'static str>,
    run: Run,
}

fn entry(
    label: impl Into<String>,
    icon: IconName,
    run: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) -> Entry {
    Entry {
        label: label.into(),
        icon,
        key: None,
        run: Rc::new(run),
    }
}

fn page(label: &str, icon: IconName, page: Page) -> Entry {
    entry(label, icon, move |shell, window, cx| {
        shell.open(page.clone(), window, cx)
    })
}

/// A tab beside the session.
fn beside(kind: Kind) -> Entry {
    let label = format!("{} of this session", kind.label());
    entry(label, kind.icon(), move |shell, window, cx| {
        shell.show_beside(kind, window, cx)
    })
}

fn action(label: &str, icon: IconName, action: impl Action + Clone) -> Entry {
    Entry {
        key: Some(action.name()),
        ..entry(label, icon, move |_, window, cx| {
            window.dispatch_action(Box::new(action.clone()), cx)
        })
    }
}

/// An entry that also shows the key for the same.
fn with_key(label: String, icon: IconName, key: String) -> CommandItem {
    let item = CommandItem::new().label(label.clone());
    item.child(move |_, cx| {
        let faint = colors(cx).faint;
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(Icon::new(icon).size_4().text_color(faint))
            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
            .child(div().text_xs().text_color(faint).child(key.clone()))
    })
}

/// A list to choose from, with search.
pub fn choose(
    placeholder: &'static str,
    list: Vec<(String, IconName)>,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(usize, &mut Window, &mut App) + 'static,
) {
    let state = cx.new(|cx| CommandState::new(window, cx));
    let (shown, done) = (state.clone(), Rc::new(done));
    window.open_dialog(cx, move |dialog, _, _| {
        let items = list.iter().map(|(label, icon)| {
            let item = CommandItem::new().label(label.clone());
            item.icon(*icon)
        });
        let done = done.clone();
        let command = Command::new(&shown)
            .bordered(false)
            .max_h(px(440.))
            .placeholder(placeholder)
            .items(items)
            .on_confirm(move |path, window, cx| {
                window.close_dialog(cx);
                done(path.row, window, cx);
            });
        dialog.w(px(600.)).p_0().close_button(false).child(command)
    });
    state.update(cx, |state, cx| state.focus(window, cx));
}

struct Palette {
    shell: WeakEntity<Shell>,
    model: Entity<Model>,
    state: Entity<CommandState>,
    fixed: Vec<(&'static str, Vec<Entry>)>,
    /// Messages that contain the search text.
    found: Vec<Entry>,
    query: String,
    /// The folder to look for files in, instead of commands.
    files: Option<(PathBuf, Vec<PathBuf>)>,
    _work: Task<()>,
}

const SHOWN_FILES: usize = 60;

impl Palette {
    fn search(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query.trim().to_owned();
        if self.files.is_some() {
            return cx.notify();
        }
        self.found.clear();
        self._work = if self.query.chars().count() < 3 {
            Task::ready(())
        } else {
            let (text, model) = (self.query.clone(), self.model.clone());
            cx.spawn(async move |this, cx| {
                // Wait until the typing stops.
                let pause = std::time::Duration::from_millis(150);
                cx.background_executor().timer(pause).await;
                let found = model
                    .update(cx, |model, cx| model.search(&text, |_| true, cx))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let model = this.model.read(cx);
                    this.found = found
                        .into_iter()
                        .map(
                            |Hit {
                                 session: id,
                                 item,
                                 line,
                             }| {
                                let title = model.session(&id).map(|s| s.title());
                                let title = title.unwrap_or_default();
                                entry(
                                    visible(&format!(
                                        "{} — {}",
                                        first_line(&title, 28),
                                        first_line(
                                            line.trim_start_matches(['-', '*', '#', '>', ' ']),
                                            46
                                        )
                                    )),
                                    IconName::TextSearch,
                                    move |s, window, cx| {
                                        s.open(Page::Sessions(vec![id.clone()]), window, cx);
                                        s.go_to(&item, window, cx);
                                    },
                                )
                            },
                        )
                        .collect();
                    cx.notify();
                });
            })
        };
        cx.notify();
    }

    fn file_entries(&self) -> Vec<Entry> {
        let Some((dir, files)) = &self.files else {
            return vec![];
        };
        crate::composer::matching_files(files, &self.query.to_lowercase(), SHOWN_FILES)
            .into_iter()
            .map(|file| {
                let path = dir.join(&file);
                entry(visible(&file), IconName::File, move |s, window, cx| {
                    s.open_file(path.clone(), window, cx)
                })
            })
            .collect()
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.file_entries();
        let mut runs: Vec<Vec<Run>> = Vec::new();
        let mut command = Command::new(&self.state)
            .bordered(false)
            .max_h(px(440.))
            .filterable(self.files.is_none())
            .placeholder(if self.files.is_some() {
                "Open file by name"
            } else {
                "Search commands, sessions and messages"
            });
        let query = SharedString::from(self.query.clone());
        let fixed = self.fixed.iter().map(|(name, list)| (*name, list));
        let groups = fixed.chain([("Messages", &self.found), ("Files", &files)]);
        for (name, list) in groups.filter(|g| !g.1.is_empty()) {
            runs.push(list.iter().map(|e| e.run.clone()).collect());
            command = command.group(CommandGroup::new().label(name).items(list.iter().map(|e| {
                let key = e.key.map(|name| crate::keys::shown(name, cx));
                let item = match key.filter(|key| !key.is_empty()) {
                    Some(key) => with_key(e.label.clone(), e.icon, key),
                    None => CommandItem::new().label(e.label.clone()).icon(e.icon),
                };
                // Messages were matched already, and their label may be a shortened line.
                if name == "Messages" {
                    item.keywords([query.clone()])
                } else {
                    item
                }
            })));
        }
        let (view, shell) = (cx.weak_entity(), self.shell.clone());
        command
            .on_query(move |text, _, cx| {
                let _ = view.update(cx, |this, cx| this.search(text.to_owned(), cx));
            })
            .on_confirm(move |path, window, cx| {
                let Some(run) = runs.get(path.section).and_then(|g| g.get(path.row)) else {
                    return;
                };
                let run = run.clone();
                window.close_dialog(cx);
                let _ = shell.update(cx, |shell, cx| run(shell, window, cx));
            })
    }
}

fn show(palette: Entity<Palette>, window: &mut Window, cx: &mut App) {
    let state = palette.read(cx).state.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .w(px(600.))
            .p_0()
            .close_button(false)
            .child(palette.clone())
    });
    // After that: the dialog gives the focus back to what had it when it was opened.
    state.update(cx, |state, cx| state.focus(window, cx));
}

pub fn open(
    shell: WeakEntity<Shell>,
    model: &Entity<Model>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    let mut commands = vec![
        action("New session", IconName::SquarePen, NewSessionAction),
        action("Open folder…", IconName::FolderOpen, OpenFolder),
        action("Folder on a server…", IconName::Server, OpenOnServer),
        action(
            "Folder in a container…",
            IconName::Container,
            OpenInContainer,
        ),
        action("Clone repository…", IconName::GitBranch, CloneRepository),
        page("All sessions", IconName::MessageSquare, Page::All),
        page("Automations", IconName::Clock, Page::Automations),
        page("Wiki", IconName::BookOpen, Page::Wiki),
        page("Codemaps", IconName::Waypoints, Page::Codemaps),
        page("Customize", IconName::Blocks, Page::Customize),
        action("Settings", IconName::Settings, OpenSettings),
        action("Open file", IconName::File, OpenFile),
        action("Find in files", IconName::TextSearch, FindInFiles),
        action("Go to a symbol in the file", IconName::Hash, GoToSymbol),
        action("Go to a line", IconName::CornerDownRight, GoToLine),
        action(
            "Switch between agents and IDE",
            IconName::FileCode,
            ToggleSurface,
        ),
        action("Toggle terminal", IconName::SquareTerminal, ToggleTerminal),
        action("Toggle changes", IconName::FileDiff, ToggleChanges),
        action("Browser", IconName::Globe, OpenBrowser),
        action("Split to the right", IconName::PanelRight, SplitRight),
        action(
            "Show or hide the panels",
            IconName::LayoutPanelLeft,
            TogglePane,
        ),
        action(
            "Show or hide the conversation",
            IconName::Bot,
            ToggleConversation,
        ),
        action(
            "Change the sides of agent and panels",
            IconName::ArrowLeftRight,
            ToggleAgentSide,
        ),
        action("Reset the layout", IconName::RotateCcw, ResetPanels),
        beside(Kind::Overview),
        beside(Kind::TerminalApp),
        beside(Kind::Android),
        beside(Kind::Files),
        beside(Kind::Tests),
        beside(Kind::Debugger),
        beside(Kind::Pull),
        beside(Kind::Progress),
        beside(Kind::SideChat),
        action("Choose model", IconName::Cpu, OpenModels),
        action("Mark session as done", IconName::CircleCheck, MarkDone),
        entry(
            "Stop all agents",
            IconName::CircleStop,
            |shell: &mut Shell, _, cx| shell.model.update(cx, |model, cx| model.stop_all(cx)),
        ),
        entry(
            "Add workspace",
            IconName::FolderPlus,
            |shell: &mut Shell, window, cx| {
                crate::shell::add_space(shell.model.clone(), window, cx)
            },
        ),
        entry("Agent settings", IconName::Bot, |shell, window, cx| {
            shell.open_settings(Section::Agents, window, cx)
        }),
        entry(
            "Open the local ACP registry",
            IconName::LayoutGrid,
            |shell, window, cx| {
                let path = config::local_registry_path(&shell.model.read(cx).config_dir);
                shell.open_file(path, window, cx)
            },
        ),
        entry(
            "Load the ACP registry and agents again",
            IconName::RefreshCw,
            |shell, _, cx| shell.model.update(cx, |model, cx| model.reload_agents(cx)),
        ),
        entry(
            "Dev container: open the project in it",
            IconName::Container,
            |shell, window, cx| shell.dev_container(Build::Keep, window, cx),
        ),
        entry(
            "Dev container: rebuild",
            IconName::Container,
            |shell, window, cx| shell.dev_container(Build::Again, window, cx),
        ),
        entry(
            "Dev container: rebuild without cache",
            IconName::Container,
            |shell, window, cx| shell.dev_container(Build::Clean, window, cx),
        ),
        entry(
            "Log of servers and containers",
            IconName::ScrollText,
            |shell, window, cx| {
                let file = shell.model.read(cx).store.root.join("connections.log");
                match file.is_file() {
                    true => shell.open_file(file, window, cx),
                    false => shell.model.update(cx, |model, cx| {
                        let text = "Nothing was logged yet.";
                        model.message(debil_core::event::Level::Info, text, cx)
                    }),
                }
            },
        ),
        entry(
            "Dev container: back to the folder on this computer",
            IconName::Folder,
            |shell, window, cx| shell.leave_container(window, cx),
        ),
        #[cfg(unix)]
        entry(
            "Install the debil command, to start the app from a terminal",
            IconName::SquareTerminal,
            |shell, window, cx| shell.install_command(window, cx),
        ),
        entry(
            "Save a report for a problem",
            IconName::Download,
            |shell: &mut Shell, window, cx| {
                let text = crate::report::text(shell.model.read(cx));
                let content = move || Ok(text.into_bytes());
                crate::picture::save_as("debil-report.txt".into(), window, cx, content);
            },
        ),
        entry(
            "Switch to the light or dark theme",
            IconName::SunMoon,
            |shell, window, cx| shell.toggle_theme(window, cx),
        ),
    ];
    let list = model.read(cx);
    for host in list.servers() {
        let (icon, name) = (crate::remote::host_icon(&host), visible(host.name()));
        if matches!(list.link(&host), Some(Link::Away(_))) {
            let host = host.clone();
            let label = format!("Connect to {name}");
            commands.push(entry(label, icon, move |shell, _, cx| {
                shell.model.read(cx).connect(&host)
            }));
        }
        let label = format!("Take the sessions on {name} out of the list, they stay there");
        commands.push(entry(label, icon, move |shell, window, cx| {
            shell.forget_server(&host, window, cx)
        }));
    }
    let mut sessions: Vec<_> = list.sessions.iter().filter(|s| !s.meta.archived).collect();
    sessions.sort_by_key(|s| std::cmp::Reverse(s.meta.updated));
    let sessions: Vec<Entry> = sessions
        .into_iter()
        .map(|s| {
            let id = s.meta.id.clone();
            let icon = agent_icon(list.shown_backend(&s.meta));
            entry(visible(&s.title()), icon, move |shell, window, cx| {
                shell.open(Page::Sessions(vec![id.clone()]), window, cx)
            })
        })
        .collect();
    let model = model.clone();
    let palette = cx.new(|cx| Palette {
        shell,
        model,
        state: cx.new(|cx| CommandState::new(window, cx)),
        fixed: vec![("Sessions", sessions), ("Commands", commands)],
        found: vec![],
        query: String::new(),
        files: None,
        _work: Task::ready(()),
    });
    show(palette, window, cx);
}

pub fn open_files(
    shell: WeakEntity<Shell>,
    model: Entity<Model>,
    folders: Vec<PathBuf>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    let palette = cx.new(|cx| {
        let dir = folders.first().cloned().unwrap_or_default();
        let work = cx.background_spawn(async move { search::files_in(&folders, 50_000) });
        Palette {
            shell,
            model,
            state: cx.new(|cx| CommandState::new(window, cx)),
            fixed: vec![],
            found: vec![],
            query: String::new(),
            files: Some((dir, vec![])),
            _work: cx.spawn(async move |this, cx| {
                let list = work.await;
                let _ = this.update(cx, |this: &mut Palette, cx| {
                    if let Some(files) = &mut this.files {
                        files.1 = list;
                    }
                    cx.notify();
                });
            }),
        }
    });
    show(palette, window, cx);
}
