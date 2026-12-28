//! Settings: appearance, agents, the ACP registry, permission rules and keys.

use crate::keys::{self, Keys};
use crate::model::{Fetch, Model};
use crate::shell::{Page, Shell, confirm};
use crate::theme::{HEADER, palette};
use crate::ui::*;
use crate::voice;
use debil_core::config::{self, Agent, Appearance, Backend, Pace, Settings};
use debil_core::event::Level;
use debil_core::host;
use debil_core::import;
use debil_core::price::Price;
use debil_core::rules::{EVERYWHERE, Effect, Rule};
use debil_core::sandbox;
use debil_core::server::Ask;
use debil_core::store::SessionMeta;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

const BUILTIN: [&str; 4] = ["claude", "codex", "openai", "local"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Section {
    General,
    Appearance,
    Editor,
    Programs,
    Agents,
    Registry,
    Permissions,
    Keys,
}

impl Section {
    /// What a page without settings of its own to look through is about.
    fn about(self) -> &'static str {
        match self {
            Section::Agents => "Programs and APIs that can work here, their models and keys.",
            Section::Registry => "Agents that speak the Agent Client Protocol, ready to install.",
            Section::Permissions => {
                "Rules for what agents may do without asking, and trusted folders."
            }
            Section::Keys => "The keys of every command.",
            _ => "",
        }
    }
}

const SECTIONS: [(Section, &str, IconName); 8] = [
    (Section::General, "General", IconName::Settings),
    (Section::Appearance, "Appearance", IconName::Palette),
    (Section::Editor, "Editor and terminal", IconName::FileCode),
    (Section::Programs, "Servers and programs", IconName::Server),
    (Section::Agents, "Agents", IconName::Bot),
    (Section::Registry, "ACP registry", IconName::LayoutGrid),
    (Section::Permissions, "Permissions", IconName::ShieldCheck),
    (Section::Keys, "Keyboard shortcuts", IconName::Keyboard),
];

const FONT_SIZES: [f32; 6] = [12., 13., 14., 15., 16., 18.];
const CODE_SIZES: [f32; 9] = [10., 11., 12., 13., 14., 15., 16., 18., 20.];

pub struct SettingsView {
    model: Entity<Model>,
    shell: WeakEntity<Shell>,
    section: Section,
    /// Looks through the settings of the app and the shortcuts.
    find: Entity<InputState>,
    search: Entity<InputState>,
    browser: Entity<InputState>,
    terminal_shell: Entity<InputState>,
    containers: Entity<InputState>,
    /// Installed fonts, with an empty name for the one that comes with the app.
    fonts: Vec<String>,
    /// Whether the program of a registry agent is there. Asked once per command.
    installed: HashMap<String, bool>,
    rule: Entity<InputState>,
    rule_effect: Effect,
    /// The place in `ABOUTS`.
    rule_about: usize,
    /// The project a new rule is for; none means all of them.
    rule_dir: Option<PathBuf>,
    rule_error: Option<String>,
    at_login: bool,
    /// Language servers and debuggers that were downloaded.
    fetched: Vec<debil_core::programs::Fetched>,
    /// The shortcut that waits for its new key.
    catching: Option<(&'static str, Subscription)>,
    key_focus: FocusHandle,
    /// Why a key was not taken, by the name of the action.
    key_error: Option<(&'static str, String)>,
    _subscriptions: Vec<Subscription>,
}

fn heading(title: &'static str, text: impl Into<SharedString>, cx: &App) -> Div {
    let text = text.into();
    v_flex()
        .pt_4()
        .pb_2()
        .child(div().font_semibold().child(title))
        .when(!text.is_empty(), |this| {
            this.child(
                div()
                    .text_size(crate::theme::scaled(13.))
                    .text_color(palette(cx).soft)
                    .child(text),
            )
        })
}

fn rows(list: impl IntoIterator<Item = AnyElement>, cx: &App) -> Div {
    let line = palette(cx).line;
    let rows = list.into_iter().map(|row| div().border_t_1().border_color(line).child(row));
    v_flex().w_full().children(rows)
}

/// Label and explanation on the left, control on the right.
fn row(
    label: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let detail = detail.into();
    h_flex()
        .w_full()
        .py_3()
        .gap_4()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(label.into())
                .when(!detail.is_empty(), |this| {
                    this.child(
                        div()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(palette(cx).soft)
                            .child(detail),
                    )
                }),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// One of many: a label, what went wrong with it, and its control on the right.
fn short_row(
    label: &'static str,
    error: String,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    h_flex()
        .w_full()
        .min_h(px(40.))
        .py_1()
        .gap_4()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(label)
                .when(!error.is_empty(), |this| {
                    this.child(
                        div()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(cx.theme().danger)
                            .child(error),
                    )
                }),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// What a rule can be about.
struct About {
    /// The rule reads as a sentence: "Allow commands that begin with git push".
    words: &'static str,
    /// How the pattern begins, up to what is typed. Empty for a pattern typed as a whole.
    start: &'static str,
    example: &'static str,
    note: &'static str,
}

const FILES: &str = "Without / or ~ in front it counts from the folders of the session. A folder covers all that is in it, and * and ** stand for anything.";

const ABOUTS: [About; 9] = [
    About {
        words: "commands that begin with",
        start: "Exec(",
        example: "cargo test",
        note: "Allowed commands may not bring others along, as in “git status; rm x”. Denied ones are found inside of longer commands too.",
    },
    About {
        words: "exactly the command",
        start: "Exec(=",
        example: "npm run build",
        note: "Only if it is written the same way.",
    },
    About {
        words: "changes to files in",
        start: "Edit(",
        example: "src",
        note: FILES,
    },
    About {
        words: "reading files in",
        start: "Read(",
        example: "~/notes",
        note: FILES,
    },
    About {
        words: "fetching pages of",
        start: "Fetch(",
        example: "docs.rs",
        note: "A host, or an address with a path.",
    },
    About {
        words: "using the browser tab on",
        start: "BrowserTab(",
        example: "localhost",
        note: "A host.",
    },
    About {
        words: "the tool",
        start: "Tool(",
        example: "mcp__github__get_me",
        note: "Tools of MCP servers begin with mcp__ and the name of the server, and a * at the end stands for the rest. Computer is the mouse and the screen, and Android the emulators.",
    },
    About {
        words: "outside the sandbox, commands that begin with",
        start: "Outside(",
        example: "docker",
        note: "Counts once the sandbox of an agent is on.",
    },
    About {
        words: "what this pattern describes:",
        start: "",
        example: "Exec(git push)",
        note: "The way rules are written in files and in the settings of Devin and Claude Code.",
    },
];

/// What a pattern is about in words, and what is left of it.
fn in_words(pattern: &str) -> (&'static str, &str) {
    // The longest start fits best.
    let known = ABOUTS.iter().filter(|a| !a.start.is_empty());
    let found = known
        .filter_map(|a| Some((a, pattern.strip_prefix(a.start)?.strip_suffix(')')?)))
        .max_by_key(|(a, _)| a.start.len());
    match found {
        Some((about, "*" | "**")) => match about.start {
            "Exec(" => ("all commands", ""),
            "Edit(" => ("changes to all files", ""),
            "Read(" => ("reading any file", ""),
            "Fetch(" => ("all web pages", ""),
            "BrowserTab(" => ("using the browser tab", ""),
            "Outside(" => ("all commands outside the sandbox", ""),
            _ => (about.words, "*"),
        },
        Some((about, rest)) => (about.words, rest),
        None => ("", pattern),
    }
}

/// One setting of the app.
struct Entry {
    label: &'static str,
    detail: String,
    control: AnyElement,
}

impl Entry {
    fn new(label: &'static str, detail: impl Into<String>, control: impl IntoElement) -> Self {
        Self {
            label,
            detail: detail.into(),
            control: control.into_any_element(),
        }
    }

    fn has(&self, words: &str) -> bool {
        has_words(&format!("{} {}", self.label, self.detail), words)
    }
}

/// Whether each word is somewhere in the text.
fn has_words(text: &str, words: &str) -> bool {
    let text = text.to_lowercase();
    words
        .split_whitespace()
        .all(|w| text.contains(&w.to_lowercase()))
}

fn effect_name(effect: Effect) -> &'static str {
    match effect {
        Effect::Allow => "Allow",
        Effect::Ask => "Ask",
        Effect::Deny => "Deny",
    }
}

impl SettingsView {
    pub fn new(
        model: Entity<Model>,
        shell: WeakEntity<Shell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search agents"));
        let rule = cx.new(|cx| InputState::new(window, cx).placeholder(ABOUTS[0].example));
        let program = model.read(cx).settings.browser.clone();
        let browser = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Found by itself")
                .default_value(program)
        });
        let program = model.read(cx).settings.shell.clone();
        let terminal_shell = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Your own shell")
                .default_value(program)
        });
        let program = model.read(cx).settings.container_program.clone();
        let containers = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("docker or podman, found by itself")
                .default_value(program)
        });
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
        let key_focus = cx.focus_handle();
        let subscriptions = vec![
            cx.subscribe(&terminal_shell, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    let program = input.read(cx).value().trim().to_owned();
                    this.change(cx, |s| s.shell = program);
                }
            }),
            cx.on_blur(&key_focus, window, |this, _, cx| {
                this.catching = None;
                cx.notify();
            }),
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe(&find, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &rule,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.add_rule(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe(&containers, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    let program = input.read(cx).value().trim().to_owned();
                    debil_core::container::use_program(&program);
                    this.change(cx, |s| s.container_program = program);
                }
            }),
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&browser, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    let program = input.read(cx).value().trim().to_owned();
                    this.change(cx, |s| s.browser = program);
                }
            }),
        ];
        Self {
            model,
            shell,
            section: Section::General,
            find,
            search,
            browser,
            terminal_shell,
            containers,
            installed: HashMap::new(),
            rule,
            rule_effect: Effect::Allow,
            rule_about: 0,
            at_login: crate::login::is_on(),
            fetched: vec![],
            fonts: std::iter::once(String::new())
                .chain(cx.text_system().all_font_names())
                .collect(),
            rule_dir: None,
            rule_error: None,
            catching: None,
            key_focus,
            key_error: None,
            _subscriptions: subscriptions,
        }
    }

    fn change(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        self.model.update(cx, |model, cx| {
            change(&mut model.settings);
            model.save_settings(cx);
        });
    }

    /// Text on a button that opens a list of choices.
    fn choice<T: Clone + PartialEq + 'static>(
        &self,
        id: &'static str,
        current: &T,
        choices: Vec<(T, String)>,
        pick: impl Fn(&mut Self, T, &mut Window, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = choices
            .iter()
            .find(|c| c.0 == *current)
            .map(|c| c.1.clone());
        let (view, current) = (cx.weak_entity(), current.clone());
        Button::new(id)
            .small()
            .outline()
            .label(label.unwrap_or_else(|| "Choose".into()))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for (value, label) in &choices {
                    let (view, value, pick) = (view.clone(), value.clone(), pick.clone());
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(value == current)
                            .on_click(move |_, window, cx| {
                                let (value, pick) = (value.clone(), pick.clone());
                                let _ = view.update(cx, |this, cx| pick(this, value, window, cx));
                            }),
                    );
                }
                menu.scrollable(true).max_h(px(360.))
            })
            .into_any_element()
    }

    /// The settings of the app: those of the section, or those with the words in them.
    fn app(&self, words: &str, cx: &mut Context<Self>) -> Option<Div> {
        let model = self.model.read(cx);
        let settings = model.settings.clone();
        let agents = model.enabled_agents();
        let config = host::short(&model.config_dir);
        let data = host::short(&model.store.root);
        let restyle = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let shell = this.shell.clone();
            // The shell reads the settings, which are being changed right now.
            window.defer(cx, move |window, cx| {
                let _ = shell.update(cx, |shell, cx| shell.apply_theme(window, cx));
            });
        };
        let theme = self.choice(
            "appearance",
            &settings.appearance,
            vec![
                (Appearance::System, "System".into()),
                (Appearance::Light, "Light".into()),
                (Appearance::Dark, "Dark".into()),
            ],
            move |this, value, window, cx| {
                this.change(cx, |s| s.appearance = value);
                restyle(this, window, cx);
            },
            cx,
        );
        let size = self.choice(
            "font-size",
            &settings.font_size,
            FONT_SIZES.map(|n| (n, format!("{n} px"))).to_vec(),
            move |this, value, window, cx| {
                this.change(cx, |s| s.font_size = value);
                restyle(this, window, cx);
            },
            cx,
        );
        let fonts = |default: usize| -> Vec<(String, String)> {
            let name = |font: &String| match font.is_empty() {
                true => format!("{} (built in)", crate::theme::DEFAULT_FONTS[default]),
                false => font.clone(),
            };
            self.fonts.iter().map(|f| (f.clone(), name(f))).collect()
        };
        let font = self.choice(
            "font",
            &settings.font,
            fonts(0),
            move |this, value, window, cx| {
                this.change(cx, |s| s.font = value);
                restyle(this, window, cx);
            },
            cx,
        );
        let code_font = self.choice(
            "code-font",
            &settings.code_font,
            fonts(1),
            move |this, value, window, cx| {
                this.change(cx, |s| s.code_font = value);
                restyle(this, window, cx);
            },
            cx,
        );
        let code_size = self.choice(
            "code-font-size",
            &settings.code_font_size,
            std::iter::once((None, "Follows the text size".into()))
                .chain(CODE_SIZES.map(|n| (Some(n), format!("{n} px"))))
                .collect(),
            move |this, value, window, cx| {
                this.change(cx, |s| s.code_font_size = value);
                restyle(this, window, cx);
            },
            cx,
        );
        let default_agent = self.choice(
            "default-agent",
            &settings.default_agent,
            agents
                .iter()
                .map(|a| (a.id.clone(), visible(&a.name)))
                .collect(),
            |this, value, _, cx| this.change(cx, |s| s.default_agent = value),
            cx,
        );
        let forges = v_flex()
            .items_end()
            .gap_1()
            .when(settings.forges.is_empty(), |this| {
                this.child(div().text_color(palette(cx).soft).child("Not signed in"))
            })
            .children(settings.forges.keys().map(|host| {
                let (name, host) = (visible(host), host.clone());
                h_flex().gap_2().child(name.clone()).child(
                    Button::new(SharedString::from(format!("forge-{host}")))
                        .outline()
                        .small()
                        .label("Sign out")
                        .accessibility_label(format!("Sign out of {name}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.model
                                .update(cx, |model, cx| model.sign_out_forge(&host, cx));
                        })),
                )
            }));
        let limits = crate::overview::LIMITS.into_iter();
        let own = settings.spend_limit;
        let own = own.filter(|l| !crate::overview::LIMITS.contains(&Some(*l)));
        let spend_limit = self.choice(
            "spend-limit",
            &settings.spend_limit,
            limits
                .chain(own.map(Some))
                .map(|l| (l, crate::overview::limit_name(l)))
                .collect(),
            |this, value, _, cx| this.change(cx, |s| s.spend_limit = value),
            cx,
        );
        let apis = agents.iter().filter(|a| a.backend == Backend::OpenAi);
        let tab_agent = self.choice(
            "tab-agent",
            &settings.tab_agent,
            [(String::new(), "Off".to_string())]
                .into_iter()
                .chain(apis.map(|a| (a.id.clone(), visible(&a.name))))
                .collect(),
            |this, value, _, cx| this.change(cx, |s| s.tab_agent = value),
            cx,
        );
        let tab_pace = self.choice(
            "tab-pace",
            &settings.tab_pace,
            vec![
                (Pace::Eager, "Eager".into()),
                (Pace::Normal, "Normal".into()),
                (Pace::Calm, "Calm".into()),
            ],
            |this, value, _, cx| this.change(cx, |s| s.tab_pace = value),
            cx,
        );
        let tab_clipboard = Switch::new("tab-clipboard")
            .checked(settings.tab_clipboard)
            .accessibility_label("Clipboard and terminal for Tab")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(cx, |s| s.tab_clipboard = on);
            }));
        let tab_chat = Switch::new("tab-chat")
            .checked(settings.tab_chat)
            .accessibility_label("Conversation for Tab")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(cx, |s| s.tab_chat = on);
            }));
        let tab_jump = Switch::new("tab-jump")
            .checked(settings.tab_jump)
            .accessibility_label("Tab to other places")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(cx, |s| s.tab_jump = on);
            }));
        let lenses = Switch::new("lenses")
            .checked(settings.lenses)
            .accessibility_label("Buttons above functions")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(cx, |s| s.lenses = on);
            }));
        let tell_edits = Switch::new("tell-edits")
            .checked(settings.tell_edits)
            .accessibility_label("Agents know what you did")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(cx, |s| s.tell_edits = on);
            }));
        let tell_problems = Switch::new("tell-problems")
            .checked(settings.tell_problems)
            .accessibility_label("Agents fix new errors")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(cx, |s| s.tell_problems = on);
            }));
        let notify = Switch::new("notifications")
            .checked(settings.notifications)
            .accessibility_label("Notifications")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(cx, |s| s.notifications = on);
            }));
        let links = Switch::new("links-in-app")
            .checked(settings.links_in_app)
            .accessibility_label("Open links in the browser tab")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(cx, |s| s.links_in_app = on);
            }));
        let agent_left = Switch::new("agent-left")
            .checked(settings.agent_left)
            .accessibility_label("Agent on the left")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(cx, |s| s.agent_left = on);
            }));
        let forward = Switch::new("forward-ssh-agent")
            .checked(settings.forward_ssh_agent)
            .accessibility_label("Use your ssh keys on servers")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                debil_core::host::forward_agent(on);
                this.change(cx, |s| s.forward_ssh_agent = on);
            }));
        let mut programs = vec![(String::new(), "All programs".to_string())];
        let known = &self.model.read(cx).programs;
        let chosen = Some(&settings.computer_program).filter(|p| !p.is_empty());
        programs.extend(
            known
                .iter()
                .chain(chosen.filter(|p| !known.contains(p)))
                .map(|name| (name.clone(), visible(name))),
        );
        let computer_program = self.choice(
            "computer-program",
            &settings.computer_program,
            programs,
            |this, value, _, cx| {
                (this.model).update(cx, |model, cx| model.limit_computer(value, cx));
            },
            cx,
        );
        let computer = Switch::new("computer-use")
            .checked(settings.computer_use)
            .accessibility_label("Computer use")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.model
                    .update(cx, |model, cx| model.let_use_computer(on, cx));
            }));
        let model = self.model.read(cx);
        let voice = match (model.speech_share(), model.speech) {
            (Some(share), _) => quiet("speech-stop", cx)
                .label(format!("{share:.0} %, cancel"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.model.update(cx, |model, cx| model.stop_speech(cx))
                })),
            (None, Some(which)) => quiet("speech-remove", cx)
                .icon(IconName::Trash)
                .label(format!("Remove {}, {} MB", which.name, which.megabytes()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.model.update(cx, |model, cx| model.drop_speech(cx))
                })),
            (None, None) => Button::new("speech-choose")
                .outline()
                .small()
                .label("Set up…")
                .on_click(
                    cx.listener(|this, _, window, cx| voice::set_up(&this.model, window, cx)),
                ),
        };
        let login = Switch::new("at-login")
            .checked(self.at_login)
            .accessibility_label("Open when you log in")
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                match crate::login::set(*on) {
                    Ok(()) => this.at_login = *on,
                    Err(error) => this.model.update(cx, |model, cx| {
                        let text = format!("This could not be changed: {error}");
                        model.message(Level::Error, text, cx);
                    }),
                }
                cx.notify();
            }));
        let editors = import::editors();
        let none = editors.is_empty();
        let view = cx.weak_entity();
        let take = Button::new("import")
            .small()
            .outline()
            .label(if none { "None found" } else { "Choose" })
            .disabled(none)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for (name, dir) in &editors {
                    let (view, name, dir) = (view.clone(), *name, dir.clone());
                    menu = menu.item(PopupMenuItem::new(name).on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.import(name, &dir, window, cx));
                    }));
                }
                menu
            });
        let report = Button::new("report")
            .outline()
            .small()
            .label("Save…")
            .on_click(cx.listener(|this, _, window, cx| {
                let text = crate::report::text(this.model.read(cx));
                let content = move || Ok(text.into_bytes());
                crate::picture::save_as("debil-report.txt".into(), window, cx, content);
            }));
        let folder = |id: &'static str, path: String| {
            Button::new(id)
                .outline()
                .small()
                .label("Open")
                .accessibility_label(format!("Open {path}"))
                .on_click(move |_, _, cx| cx.reveal_path(path.as_ref()))
        };
        let fetched = self.fetched.clone();
        let view = cx.weak_entity();
        let programs = Button::new("fetched")
            .small()
            .outline()
            .label(match fetched.len() {
                0 => "None".into(),
                n => SharedString::from(format!("{n} installed")),
            })
            .disabled(fetched.is_empty())
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for program in &fetched {
                    let (view, id) = (view.clone(), program.offer.id.clone());
                    let label = format!("Remove {} {}", program.offer.name, program.offer.version);
                    menu = menu.item(PopupMenuItem::new(visible(&label)).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.read_fetched(Some(id.clone()), cx));
                    }));
                }
                menu
            });
        use Section::{Appearance as Look, Editor, General, Programs};
        let parts: Vec<(Section, &str, Vec<Entry>)> = vec![
            (
                General,
                "Agents",
                vec![
                    Entry::new(
                        "Default agent",
                        "Starts new sessions, writes commit messages, codemaps and the wiki.",
                        default_agent,
                    ),
                    Entry::new(
                        "Agents know what you did",
                        "With a message goes what you saved in the editor and ran in the terminal since the last one.",
                        tell_edits,
                    ),
                    Entry::new(
                        "Agents fix new errors",
                        "When an agent is done and a language server reports new errors, it gets them once and goes on.",
                        tell_problems,
                    ),
                    Entry::new(
                        "Limit for new sessions",
                        "A session stops once it has cost this much and asks how to go on. Claude tells its costs itself, others are estimated with the prices of models.dev, which are fetched once a day.",
                        spend_limit,
                    ),
                    Entry::new(
                        "Computer use",
                        "Agents may ask to see your screen and to use mouse and keyboard, each time or once for a session.",
                        computer,
                    ),
                    Entry::new(
                        "Programs for computer use",
                        "With one program chosen, agents press its buttons and fill in its fields by name. They get no mouse and no keyboard, and see nothing else.",
                        computer_program,
                    ),
                ],
            ),
            (
                General,
                "This app",
                vec![
                    Entry::new(
                        "Notifications",
                        "When an agent finishes or asks something while you look elsewhere.",
                        notify,
                    ),
                    Entry::new(
                        "Voice input",
                        "The microphone in the message box. Speech becomes text on this computer.",
                        voice,
                    ),
                    Entry::new(
                        "Open links in the browser tab",
                        "Web links in a conversation open next to it. Otherwise your own browser opens them.",
                        links,
                    ),
                    Entry::new("Open when you log in", "", login),
                ],
            ),
            (
                General,
                "Files",
                vec![
                    Entry::new(
                        "Take over from another editor",
                        "Code font and size, light or dark, and keyboard shortcuts of Cursor, VS Code and others like it.",
                        take,
                    ),
                    Entry::new(
                        "Report for a problem",
                        "Versions, agents, settings and the log as a text file. Read it before you share it.",
                        report,
                    ),
                    Entry::new("Settings", config.clone(), folder("open-config", config)),
                    Entry::new(
                        "Sessions and worktrees",
                        data.clone(),
                        folder("open-data", data),
                    ),
                ],
            ),
            (
                Look,
                "Appearance",
                vec![
                    Entry::new("Theme", "", theme),
                    Entry::new("Text size", "", size),
                    Entry::new("Font", "", font),
                    Entry::new("Code font", "Editor, terminal, diffs and code.", code_font),
                    Entry::new("Code size", "", code_size),
                    Entry::new(
                        "Agent on the left",
                        "The conversation and the panels beside it change sides.",
                        agent_left,
                    ),
                ],
            ),
            (
                Editor,
                "Tab completion",
                vec![
                    Entry::new(
                        "Tab completion",
                        "Suggests the next lines while you type in the editor. The text around the cursor goes to the agent chosen here.",
                        tab_agent,
                    ),
                    Entry::new(
                        "Pace of Tab completion",
                        "How soon it suggests something once you stop typing.",
                        tab_pace,
                    ),
                    Entry::new(
                        "Tab to other places",
                        "Tab completion also offers changes elsewhere in the file. The first Tab goes there, the next one makes the change.",
                        tab_jump,
                    ),
                    Entry::new(
                        "Buttons above functions",
                        "Explain, refactor or describe a function, and debug a test. It takes a language server.",
                        lenses,
                    ),
                    Entry::new(
                        "Conversation for Tab",
                        "Tab completion also sends the end of your last conversation in this project, so it knows what you are at.",
                        tab_chat,
                    ),
                    Entry::new(
                        "Clipboard and terminal for Tab",
                        "Tab completion also sends what you copied last and the end of the terminal.",
                        tab_clipboard,
                    ),
                ],
            ),
            (
                Editor,
                "Terminal",
                vec![Entry::new(
                    "Terminal shell",
                    "Program for new terminals on this computer, with its arguments. Your own shell if it is empty.",
                    div().w(px(240.)).child(
                        Input::new(&self.terminal_shell)
                            .small()
                            .aria_label("Terminal shell"),
                    ),
                )],
            ),
            (
                Programs,
                "Servers and programs",
                vec![
                    Entry::new(
                        "GitLab, Gitea and Forgejo",
                        "Pull requests there need a token. The Pull request tab asks for it. GitHub works through its program gh.",
                        forges,
                    ),
                    Entry::new(
                        "Use your ssh keys on servers",
                        "Git and other programs on a server may sign in elsewhere as you, for as long as you are connected. Only for servers you trust. Counts from the next connection.",
                        forward,
                    ),
                    Entry::new(
                        "Downloaded programs",
                        "Language servers and debuggers that were fetched with your consent.",
                        programs,
                    ),
                    Entry::new(
                        "Container program",
                        "Runs containers and dev containers.",
                        div().w(px(240.)).child(
                            Input::new(&self.containers)
                                .small()
                                .aria_label("Container program"),
                        ),
                    ),
                    Entry::new(
                        "Browser program",
                        "Chrome or Chromium for the browser tab. A new path is used when the browser starts the next time.",
                        div().w(px(240.)).child(
                            Input::new(&self.browser)
                                .small()
                                .aria_label("Browser program"),
                        ),
                    ),
                ],
            ),
        ];
        let mut page = None;
        for (section, title, entries) in parts {
            if words.is_empty() && section != self.section {
                continue;
            }
            let found = entries.into_iter().filter(|e| e.has(words));
            let found: Vec<_> = found
                .map(|e| row(e.label, e.detail, e.control, cx))
                .collect();
            if !found.is_empty() {
                let above = page.unwrap_or_else(v_flex);
                page = Some(above.child(heading(title, "", cx)).child(rows(found, cx)));
            }
        }
        page
    }

    fn import(
        &mut self,
        name: &'static str,
        dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = match import::read(dir) {
            Ok(found) => found,
            Err(error) => {
                return self.model.update(cx, |model, cx| {
                    let text = format!("Nothing was taken from {name}: {error:#}");
                    model.message(Level::Error, text, cx);
                });
            }
        };
        let mut taken = vec![];
        let font = (found.code_fonts.iter()).find(|font| self.fonts.contains(font));
        taken.extend(font.cloned());
        taken.extend(
            found
                .code_font_size
                .map(|size| format!("{size} px for code")),
        );
        taken.extend(found.appearance.map(|a| match a {
            Appearance::System => "the theme of the system".into(),
            Appearance::Light => "a light theme".into(),
            Appearance::Dark => "a dark theme".into(),
        }));
        let font = font.cloned();
        let no_font = font.is_none();
        self.change(cx, |s| {
            s.code_font = font.unwrap_or(std::mem::take(&mut s.code_font));
            s.code_font_size = found.code_font_size.or(s.code_font_size);
            s.appearance = found.appearance.unwrap_or(s.appearance);
        });
        let mut problems = vec![];
        if let Some(wanted) = found.code_fonts.first().filter(|_| no_font) {
            problems.push(format!("The font “{wanted}” is not on this computer."));
        }
        let mut unknown = 0;
        for (command, key) in found.keys {
            let Some(action) = keys::from_elsewhere(&command) else {
                unknown += 1;
                continue;
            };
            let Ok(stroke) = Keystroke::parse_with_os(&key, cx.platform_info().os) else {
                continue;
            };
            self.set_key(action, Some(stroke), cx);
            match self.key_error.take() {
                Some((_, problem)) => problems.push(problem),
                None => {
                    let key = keys::shown(action, cx);
                    taken.push(format!("{key} for “{}”", keys::label(action)));
                }
            }
        }
        problems.extend(match unknown {
            0 => None,
            1 => Some("1 shortcut is for something that does not exist here.".into()),
            n => Some(format!(
                "{n} shortcuts are for something that does not exist here."
            )),
        });
        let text = match taken.is_empty() {
            true => format!("{name} has nothing set that is used here."),
            false => format!("From {name}: {}.", taken.join(", ")),
        };
        let text = std::iter::once(text).chain(problems);
        let text = text.collect::<Vec<_>>().join(" ");
        self.model
            .update(cx, |model, cx| model.message(Level::Info, text, cx));
        let shell = self.shell.clone();
        window.defer(cx, move |window, cx| {
            let _ = shell.update(cx, |shell, cx| shell.apply_theme(window, cx));
        });
    }

    fn agents(&self, cx: &mut Context<Self>) -> Div {
        let model = self.model.read(cx);
        let agents = model.settings.agents.clone();
        let sources = model.key_source.clone();
        let list: Vec<AnyElement> = agents
            .into_iter()
            .map(|agent| {
                let theme = cx.theme();
                let (status, bad) = match agent.installed() {
                    Some(true) => (config::find_program(&agent.command).unwrap_or_default().display().to_string(), false),
                    Some(false) => (format!("“{}” was not found", agent.command), true),
                    None => {
                        let key = match sources.get(&agent.id) {
                            Some(source) => format!("key from {source}"),
                            None => "no key".into(),
                        };
                        (format!("{}, {key}", agent.base_url), false)
                    }
                };
                let (toggle, edit) = (agent.clone(), agent.clone());
                let (remove, name) = (agent.id.clone(), agent.name.clone());
                h_flex()
                    .py_3()
                    .gap_3()
                    .child(Icon::new(agent_icon(Some(agent.backend))).text_color(theme.muted_foreground))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .text_sm()
                                    .child(div().font_medium().child(visible(&agent.name)))
                                    .child(div().text_color(theme.muted_foreground).child(agent.backend.label())),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(if bad { theme.warning } else { theme.muted_foreground })
                                    .child(visible(&status)),
                            ),
                    )
                    .when(!BUILTIN.contains(&agent.id.as_str()), |this| {
                        this.child(
                            Button::new(SharedString::from(format!("remove-{}", agent.id)))
                                .small()
                                .ghost()
                                .icon(IconName::Trash)
                                .tooltip(format!("Remove {}", agent.name))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let (model, id) = (this.model.clone(), remove.clone());
                                    let name = visible(&name);
                                    confirm(
                                        format!("Remove {name}?"),
                                        "Its sessions stay readable, but cannot continue until you add it again.",
                                        "Remove",
                                        window,
                                        cx,
                                        move |_, cx| model.update(cx, |model, cx| model.remove_agent(&id, cx)),
                                    );
                                })),
                        )
                    })
                    .child(
                        Button::new(SharedString::from(format!("edit-{}", agent.id)))
                            .small()
                            .outline()
                            .label("Edit")
                            .accessibility_label(format!("Edit {}", agent.name))
                            .on_click(cx.listener(move |this, _, window, cx| this.edit(edit.clone(), window, cx))),
                    )
                    .child(
                        Switch::new(SharedString::from(format!("enable-{}", agent.id)))
                            .checked(agent.enabled)
                            .accessibility_label(format!("Enable {}", agent.name))
                            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                let agent = Agent { enabled: *on, ..toggle.clone() };
                                this.model.update(cx, |model, cx| model.put_agent(agent, cx));
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let view = cx.weak_entity();
        let add = solid("add-agent", cx)
            .icon(IconName::Plus)
            .label("Add agent")
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (label, backend) in [
                    ("ACP agent", Backend::Acp),
                    ("OpenAI-compatible API", Backend::OpenAi),
                ] {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .icon(agent_icon(Some(backend)))
                            .on_click(move |_, window, cx| {
                                let agent = Agent {
                                    id: format!("custom:{}", SessionMeta::default().id),
                                    description: "Added by you".into(),
                                    backend,
                                    enabled: true,
                                    ..Agent::default()
                                };
                                let _ = view.update(cx, |this, cx| this.edit(agent, window, cx));
                            }),
                    );
                }
                menu
            });
        v_flex()
            .child(
                h_flex()
                    .items_end()
                    .pb_2()
                    .child(heading("Agents", "Agents run as programs on this machine with your own login, or through an API you choose.", cx).flex_1().min_w_0())
                    .child(add),
            )
            .child(rows(list, cx))
    }

    fn edit(&mut self, agent: Agent, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        let title = if agent.name.is_empty() {
            "Add agent".to_string()
        } else {
            format!("Edit {}", agent.name)
        };
        let form = cx.new(|cx| AgentForm::new(agent, model, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .w(px(560.))
                .overlay_closable(false)
                // Enter in a field saves; the form closes itself once it is complete.
                .on_ok({
                    let form = form.clone();
                    move |_, window, cx| {
                        form.update(cx, |form, cx| form.save(window, cx));
                        false
                    }
                })
                .child(form.clone())
        });
    }

    /// Removes one of the downloaded programs, and reads which are there.
    fn read_fetched(&self, remove: Option<String>, cx: &mut Context<Self>) {
        let work = cx.background_spawn(async move {
            let removed = remove.map_or(Ok(()), |id| debil_core::programs::remove(&id));
            (removed, debil_core::programs::list())
        });
        cx.spawn(async move |this, cx| {
            let (removed, fetched) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.fetched = fetched;
                if let Err(error) = removed {
                    let text = format!("{error:#}");
                    this.model
                        .update(cx, |model, cx| model.message(Level::Error, text, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads what may have changed while something else was on screen.
    pub fn look_again(&self, cx: &mut Context<Self>) {
        self.read_fetched(None, cx);
        if self.model.read(cx).settings.computer_use {
            self.model.update(cx, |model, cx| model.look_for_programs(cx));
        }
    }

    pub fn show(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        self.look_again(cx);
        if section == Section::Registry {
            // Something may have been installed since.
            self.installed.clear();
            self.model.update(cx, |model, cx| model.load_registry(cx));
        }
        cx.notify();
    }

    fn registry(&mut self, cx: &mut Context<Self>) -> Div {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let model = self.model.read(cx);
        let path = config::local_registry_path(&model.config_dir)
            .display()
            .to_string();
        let enabled: Vec<String> = model
            .settings
            .agents
            .iter()
            .filter(|a| a.enabled)
            .map(|a| a.id.clone())
            .collect();
        let content = match &model.registry {
            Fetch::Idle | Fetch::Loading => h_flex()
                .py_6()
                .gap_2()
                .text_sm()
                .child(busy(px(14.), palette(cx).soft))
                .child("Loading the registry…")
                .into_any_element(),
            Fetch::Failed(error) => h_flex()
                .py_6()
                .gap_3()
                .text_sm()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(cx.theme().danger)
                        .child(format!("The registry could not be loaded: {error}")),
                )
                .child(
                    Button::new("retry")
                        .small()
                        .label("Try again")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |model, cx| model.load_registry(cx));
                        })),
                )
                .into_any_element(),
            Fetch::Done(list) => {
                let found: Vec<Agent> = list
                    .iter()
                    .filter(|a| {
                        query.is_empty()
                            || a.name.to_lowercase().contains(&query)
                            || a.description.to_lowercase().contains(&query)
                    })
                    .cloned()
                    .collect();
                if found.is_empty() {
                    div()
                        .py_6()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("No agent matches.")
                        .into_any_element()
                } else {
                    let list: Vec<AnyElement> = found
                        .into_iter()
                        .map(|agent| self.registry_row(agent, &enabled, cx))
                        .collect();
                    rows(list, cx).into_any_element()
                }
            }
        };
        v_flex()
            .child(heading(
                "ACP registry",
                format!("Agents that speak the Agent Client Protocol. Your own entries go into {path}, in the same format as the public registry."),
                cx,
            ))
            .child(
                h_flex()
                    .pb_3()
                    .gap_2()
                    .child(div().flex_1().child(
                        Input::new(&self.search)
                            .small()
                            .cleanable(true)
                            .aria_label("Search agents")
                            .prefix(Icon::new(IconName::Search).small().text_color(cx.theme().muted_foreground)),
                    ))
                    .child(
                        quiet("registry-reload", cx)
                            .icon(IconName::RefreshCw)
                            .tooltip("Load the registry again")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.installed.clear();
                                this.model.update(cx, |model, cx| model.load_registry(cx));
                            })),
                    ),
            )
            .child(content)
    }

    fn registry_row(
        &mut self,
        agent: Agent,
        enabled: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let installed = *self
            .installed
            .entry(agent.command.clone())
            .or_insert_with(|| agent.installed() == Some(true));
        let theme = cx.theme();
        let on = enabled.contains(&agent.id);
        let runs = format!("{} {}", agent.command, agent.args.join(" "));
        let detail = if installed {
            format!("Runs {runs}")
        } else {
            format!("Needs “{}”, which was not found", agent.command)
        };
        let name = agent.name.clone();
        h_flex()
            .py_3()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_medium().child(visible(&agent.name)))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(visible(&agent.description)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(if installed {
                                theme.muted_foreground
                            } else {
                                theme.warning
                            })
                            .child(visible(&detail)),
                    ),
            )
            .child(
                Switch::new(SharedString::from(format!("registry-{}", agent.id)))
                    .checked(on)
                    .disabled(!installed && !on)
                    .accessibility_label(format!("Enable {name}"))
                    .on_change(cx.listener(move |this, on: &bool, _, cx| {
                        let on = *on;
                        this.model.update(cx, |model, cx| {
                            // Keep what the user changed about an agent they had before.
                            let base = model
                                .agent(&agent.id)
                                .cloned()
                                .unwrap_or_else(|| agent.clone());
                            model.put_agent(
                                Agent {
                                    enabled: on,
                                    ..base
                                },
                                cx,
                            );
                        });
                    })),
            )
            .into_any_element()
    }

    fn add_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.rule.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        let dir = self.rule_dir.clone().unwrap_or(EVERYWHERE.into());
        let about = &ABOUTS[self.rule_about];
        let text = match about.start {
            "" => text,
            start => format!("{start}{})", text.trim()),
        };
        self.rule_error = match Rule::parse(self.rule_effect, &text) {
            Err(error) => Some(error),
            Ok(rule) => match self.model.read(cx).rules.add(&dir, rule) {
                Err(error) => Some(format!("The rule could not be saved: {error:#}")),
                Ok(()) => {
                    self.rule
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    None
                }
            },
        };
        cx.notify();
    }

    fn start_over(&mut self, cx: &mut Context<Self>) {
        let done = self.model.read(cx).rules.start_over();
        let (level, text) = match done {
            Ok(kept) => (
                Level::Info,
                format!("The broken file is now {}.", kept.display()),
            ),
            Err(error) => (
                Level::Error,
                format!("The file could not be moved: {error:#}"),
            ),
        };
        self.model
            .update(cx, |model, cx| model.message(level, text, cx));
        cx.notify();
    }

    fn rule_row(
        &self,
        folder: String,
        index: usize,
        rule: Rule,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let color = match rule.effect {
            Effect::Allow => p.green,
            Effect::Ask => p.orange,
            Effect::Deny => p.red,
        };
        let (words, rest) = in_words(&rule.pattern);
        h_flex()
            .py_2()
            .gap_3()
            .child(
                div()
                    .w(px(48.))
                    .flex_none()
                    .text_color(color)
                    .child(effect_name(rule.effect)),
            )
            .child(
                h_flex()
                    .id(SharedString::from(format!("pattern-{folder}-{index}")))
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_x_2()
                    .tooltip({
                        let pattern = visible(&rule.pattern);
                        move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(pattern.clone())
                                .build(window, cx)
                        }
                    })
                    .when(!words.is_empty(), |this| {
                        this.child(div().text_color(p.soft).child(words))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(crate::theme::scaled(13.))
                            .child(visible(rest)),
                    ),
            )
            .child(
                quiet(SharedString::from(format!("rule-{folder}-{index}")), cx)
                    .xsmall()
                    .icon(IconName::X)
                    .tooltip("Remove rule")
                    .accessibility_label(format!("Remove rule {}", rule.pattern))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let result = this.model.read(cx).rules.remove(&folder, &rule);
                        if let Err(error) = result {
                            let text = format!("The rule could not be removed: {error:#}");
                            this.model
                                .update(cx, |model, cx| model.message(Level::Error, text, cx));
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn permissions(&self, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let model = self.model.read(cx);
        let (all, trusted) = (model.rules.all(), model.store.trusted());
        let problem = model.rules.problem();
        let folders = model
            .spaces
            .iter()
            .map(|s| (Some(s.dir.clone()), s.name.clone()));
        let folders = [(None, "All projects".to_string())]
            .into_iter()
            .chain(folders)
            .collect();
        let groups: Vec<Div> = all
            .into_iter()
            .map(|(folder, list)| {
                let title = if folder == EVERYWHERE {
                    "All projects".into()
                } else {
                    visible(&folder)
                };
                let list: Vec<AnyElement> = list
                    .into_iter()
                    .enumerate()
                    .map(|(n, rule)| self.rule_row(folder.clone(), n, rule, cx))
                    .collect();
                v_flex()
                    .pt_3()
                    .gap_1()
                    .child(
                        div()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(p.soft)
                            .child(title),
                    )
                    .child(rows(list, cx))
            })
            .collect();
        let effect = self.choice(
            "rule-effect",
            &self.rule_effect,
            [Effect::Allow, Effect::Ask, Effect::Deny]
                .map(|e| (e, effect_name(e).to_string()))
                .to_vec(),
            |this, value, _, cx| {
                this.rule_effect = value;
                cx.notify();
            },
            cx,
        );
        let place = self.choice(
            "rule-dir",
            &self.rule_dir,
            folders,
            |this, value, _, cx| {
                this.rule_dir = value;
                cx.notify();
            },
            cx,
        );
        let kind = self.choice(
            "rule-kind",
            &self.rule_about,
            (ABOUTS.iter().enumerate())
                .map(|(n, about)| (n, about.words.to_string()))
                .collect(),
            |this, value, window, cx| {
                this.rule_about = value;
                this.rule_error = None;
                this.rule.update(cx, |input, cx| {
                    input.set_placeholder(ABOUTS[value].example, window, cx);
                    input.focus(window, cx);
                });
                cx.notify();
            },
            cx,
        );
        let has_text = !self.rule.read(cx).value().trim().is_empty();
        let problem = problem.map(|problem| {
            v_flex()
                .pt_3()
                .gap_2()
                .child(div().text_color(p.red).child(visible(&problem)))
                .child("Agents ask about everything until you mend the file. This page notices it by itself.")
                .child(
                    h_flex().child(
                        Button::new("rules-anew")
                            .small()
                            .outline()
                            .label("Start without rules")
                            .tooltip("The broken file is kept beside the new one")
                            .on_click(cx.listener(|this, _, _, cx| this.start_over(cx))),
                    ),
                )
        });
        let none = trusted.is_empty();
        let trusted: Vec<AnyElement> = trusted
            .into_iter()
            .enumerate()
            .map(|(n, dir)| {
                let name = visible(&host::short(&dir));
                let button =
                    quiet(("distrust", n), cx)
                        .label("Stop trusting")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.model.update(cx, |model, _| model.tell(Ask::Distrust(dir.clone())));
                            cx.notify();
                        }));
                row(name, "", button, cx)
            })
            .collect();
        v_flex()
            .child(heading(
                "Permission rules",
                "What agents may do without asking, and what they may never do. Deny wins over everything. Ask wins over Allow, unless what is allowed is named more closely. Claude and API models check every action; Codex and ACP agents only what they ask about by themselves.",
                cx,
            ))
            .child(
                card(cx)
                    .p_4()
                    .gap_3()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(effect)
                            .child(kind)
                            .child(div().flex_1())
                            .child(div().text_color(p.soft).child("in"))
                            .child(place),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .child(Input::new(&self.rule).aria_label("Rule")),
                            )
                            .child(
                                solid("add-rule", cx)
                                    .label("Add rule")
                                    .disabled(!has_text)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.add_rule(window, cx)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(p.soft)
                            .child(ABOUTS[self.rule_about].note),
                    ),
            )
            .children(
                self.rule_error
                    .clone()
                    .map(|e| div().pt_2().text_color(p.red).child(e)),
            )
            .children(problem)
            .children(groups)
            .child(heading(
                "Trusted folders",
                "Hooks and MCP servers that come with these folders may run.",
                cx,
            ))
            .when(none, |this| {
                this.child(div().text_color(p.soft).child("None yet."))
            })
            .when(!none, |this| this.child(rows(trusted, cx)))
    }

    /// The pages of the settings that are about these words.
    fn pages(&self, words: &str, cx: &mut Context<Self>) -> Option<Div> {
        let mut found = Vec::new();
        for (section, label, _) in SECTIONS {
            if !has_words(&format!("{label} {}", section.about()), words) {
                continue;
            }
            let open = Button::new(label)
                .outline()
                .small()
                .label("Open")
                .accessibility_label(format!("Open {label}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.leave_search(window, cx);
                    this.show(section, cx)
                }));
            found.push(row(label, section.about(), open, cx));
        }
        let page = v_flex().child(heading("Pages", "", cx));
        (!found.is_empty()).then(|| page.child(rows(found, cx)))
    }

    fn leave_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.find
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn keys(&self, words: &str, cx: &mut Context<Self>) -> Option<Div> {
        let mut groups = None;
        for (title, list) in &keys::LIST {
            let mut group = Vec::new();
            for (what, key) in *list {
                if !has_words(&format!("{title} {what}"), words) {
                    continue;
                }
                group.push(match key {
                    Keys::Of(name) => self.key_row(what, name, cx),
                    Keys::Fixed(key) => {
                        let text = div().text_color(palette(cx).soft).child(*key);
                        short_row(what, String::new(), text, cx)
                    }
                });
            }
            if group.is_empty() {
                continue;
            }
            let above = groups.unwrap_or_else(v_flex);
            groups = Some(above.child(heading(title, "", cx)).child(rows(group, cx)));
        }
        groups
    }

    fn key_row(
        &self,
        what: &'static str,
        name: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let catching = self.catching.as_ref().is_some_and(|(of, _)| *of == name);
        let changed = self.model.read(cx).settings.keys.contains_key(name);
        let error = self.key_error.as_ref().filter(|(of, _)| *of == name);
        let error = error.map_or(String::new(), |(_, text)| text.clone());
        let first = keys::first(name).unwrap_or_default();
        let first = Kbd::format(&first);
        let button = Button::new(SharedString::from(format!("key-{name}")))
            .outline()
            .small()
            .label(match catching {
                true => "Press the new keys".into(),
                false => keys::shown(name, cx),
            })
            .accessibility_label(format!("Change the keys for {what}"))
            .selected(catching)
            .on_click(cx.listener(move |this, _, window, cx| this.catch(name, window, cx)));
        let control = h_flex()
            .gap_1()
            .when(changed, |this| {
                this.child(
                    quiet(SharedString::from(format!("reset-{name}")), cx)
                        .small()
                        .icon(IconName::Undo2)
                        .tooltip(format!("Back to {first}"))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_key(name, None, cx))),
                )
            })
            .child(
                div()
                    .when(catching, |this| this.track_focus(&self.key_focus))
                    .child(button),
            );
        short_row(what, error, control, cx)
    }

    /// The next key that is pressed becomes the shortcut. Esc leaves it as it is.
    fn catch(&mut self, name: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.key_error = None;
        let view = cx.weak_entity();
        let watch = cx.intercept_keystrokes(move |event, _, cx| {
            cx.stop_propagation();
            let key = event.keystroke.clone();
            let _ = view.update(cx, |this, cx| {
                let leaves = key.key == "escape" && !key.modifiers.modified();
                if !leaves {
                    this.set_key(name, Some(key), cx);
                }
                // After keys that cannot be used, it waits for others.
                if leaves || this.key_error.is_none() {
                    this.catching = None;
                    this.key_error = None;
                }
                cx.notify();
            });
        });
        self.catching = Some((name, watch));
        self.key_focus.focus(window, cx);
        cx.notify();
    }

    /// Without a key it gets the one it had at first.
    fn set_key(&mut self, name: &'static str, key: Option<Keystroke>, cx: &mut Context<Self>) {
        let first = keys::first(name);
        let wanted = key.clone().or(first.clone());
        self.key_error = wanted
            .and_then(|key| keys::problem(name, &key, cx))
            .map(|text| (name, text));
        if self.key_error.is_none() {
            let os = cx.platform_info().os;
            let key = key.map(|key| key.unparse(os));
            let key = key.filter(|key| Some(key) != first.map(|first| first.unparse(os)).as_ref());
            self.change(cx, |s| match key {
                Some(key) => drop(s.keys.insert(name.into(), key)),
                None => drop(s.keys.remove(name)),
            });
            let changed = self.model.read(cx).settings.keys.clone();
            keys::bind(&changed, cx);
        }
        cx.notify();
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let words = self.find.read(cx).value().trim().to_owned();
        let finding = !words.is_empty();
        let content = match self.section {
            _ if finding => {
                let found = [
                    self.pages(&words, cx),
                    self.app(&words, cx),
                    self.keys(&words, cx),
                ];
                let nothing = found.iter().all(Option::is_none);
                v_flex()
                    .children(found.into_iter().flatten())
                    .when(nothing, |this| {
                        this.child(heading(
                            "Nothing found",
                            format!("No setting and no shortcut is about “{words}”."),
                            cx,
                        ))
                    })
            }
            Section::General | Section::Appearance | Section::Editor | Section::Programs => {
                self.app("", cx).unwrap_or_else(v_flex)
            }
            Section::Agents => self.agents(cx),
            Section::Registry => self.registry(cx),
            Section::Permissions => self.permissions(cx),
            Section::Keys => {
                let hint = "Click the keys of a command, then press the new ones. Esc leaves them.";
                v_flex()
                    .child(heading("Keyboard shortcuts", hint, cx))
                    .children(self.keys("", cx))
            }
        };
        let current = SECTIONS.iter().find(|s| s.0 == self.section);
        let title = match finding {
            true => "Search",
            false => current.map_or("", |s| s.1),
        };
        let sections = SECTIONS.map(|(section, label, icon)| {
            h_flex()
                .id(label)
                .role(Role::Button)
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .aria_label(label)
                .h(px(28.))
                .px(px(8.))
                .gap(px(8.))
                .rounded(px(4.))
                .map(|this| match section == self.section && !finding {
                    true => this.bg(p.chosen),
                    false => this.hover(|style| style.bg(p.fill)),
                })
                .child(Icon::new(icon).small().text_color(p.soft))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.leave_search(window, cx);
                    this.show(section, cx)
                }))
                .test_support()
        });
        let shell = self.shell.clone();
        h_flex()
            .size_full()
            .items_start()
            .child(
                v_flex()
                    .flex_none()
                    .w(px(240.))
                    .h_full()
                    .p_2()
                    .bg(p.bar)
                    .border_r_1()
                    .border_color(p.line)
                    .child(
                        h_flex().pb_2().child(
                            quiet("leave", cx)
                                .icon(IconName::ArrowLeft)
                                .label("Back to sessions")
                                .on_click(move |_, window, cx| {
                                    let _ = shell
                                        .update(cx, |shell, cx| shell.open(Page::Home, window, cx));
                                }),
                        ),
                    )
                    .child(
                        div().pb_2().child(
                            Input::new(&self.find)
                                .cleanable(true)
                                .aria_label("Search settings")
                                .prefix(Icon::new(IconName::Search).small()),
                        ),
                    )
                    .children(sections),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        h_flex()
                            .flex_none()
                            .h(HEADER)
                            .border_b_1()
                            .border_color(p.line)
                            .px_4()
                            .gap_2()
                            .child(div().text_color(p.soft).child("Settings"))
                            .child(div().text_color(p.faint).child("/"))
                            .child(title),
                    )
                    .child(
                        div()
                            .id(title)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .w_full()
                                    .max_w(px(688.))
                                    .mx_auto()
                                    .px_6()
                                    .pb_8()
                                    .child(content),
                            ),
                    ),
            )
    }
}

/// Everything about one agent, saved as a whole.
struct AgentForm {
    agent: Agent,
    model: Entity<Model>,
    name: Entity<InputState>,
    command: Entity<InputState>,
    args: Entity<TextareaState>,
    env: Entity<TextareaState>,
    base_url: Entity<InputState>,
    key_env: Entity<InputState>,
    key: Entity<InputState>,
    headers: Entity<TextareaState>,
    prices: Entity<TextareaState>,
    window: Entity<InputState>,
    default_model: Entity<InputState>,
    review_model: Entity<InputState>,
    fast_model: Entity<InputState>,
    sandbox_folders: Entity<TextareaState>,
    error: Option<String>,
    _address: Subscription,
}

fn pairs(map: &BTreeMap<String, String>, separator: &str) -> String {
    map.iter()
        .map(|(k, v)| format!("{k}{separator}{v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_pairs(
    text: &str,
    separator: char,
    what: &str,
) -> Result<BTreeMap<String, String>, String> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| match line.split_once(separator) {
            Some((k, v)) if !k.trim().is_empty() => Ok((k.trim().to_owned(), v.trim().to_owned())),
            _ => Err(format!("{what}: “{line}” has no “{separator}”")),
        })
        .collect()
}

/// Names of models can have a colon themselves, as with Ollama.
fn own_prices(text: &str) -> Result<BTreeMap<String, Price>, String> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let wrong = |why: &str| format!("Prices: “{line}”: {why}");
            let (model, price) = (line.trim().rsplit_once(": "))
                .ok_or_else(|| wrong("write the model, a colon and a space first"))?;
            let price = Price::parse(price).map_err(|why| wrong(&why))?;
            Ok((model.trim().to_owned(), price))
        })
        .collect()
}

impl AgentForm {
    fn new(
        agent: Agent,
        model: Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |value: &str, placeholder: &'static str| {
            let value = value.to_owned();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        let name = input(&agent.name, "Name");
        let command = input(&agent.command, "Program name or path");
        let base_url = input(&agent.base_url, "https://example.com/v1");
        let key_env = input(&agent.key_env, "OPENAI_API_KEY");
        let context = input(
            &agent
                .context_window
                .map(|w| w.to_string())
                .unwrap_or_default(),
            "128000",
        );
        let default_model = input(
            agent.model.as_deref().unwrap_or_default(),
            if agent.backend == Backend::OpenAi {
                "Chosen per session"
            } else {
                "The agent's own default"
            },
        );
        let review_model = input(
            agent.review_model.as_deref().unwrap_or_default(),
            "Same as the session",
        );
        let fast_model = input(
            agent.fast_model.as_deref().unwrap_or_default(),
            "Same as the default model",
        );
        let key = cx.new(|cx| {
            InputState::new(window, cx).masked(true).placeholder(
                match model.read(cx).agent(&agent.id) {
                    Some(_) => "Leave empty to keep the current key",
                    None => "Paste the key",
                },
            )
        });
        let mut area = |value: String, placeholder: &'static str| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 6)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        let args = area(agent.args.join("\n"), "One argument per line");
        let env = area(pairs(&agent.env, "="), "NAME=value, one per line");
        let headers = area(pairs(&agent.headers, ": "), "Header: value, one per line");
        let prices = agent.prices.iter();
        let prices = prices.map(|(model, price)| format!("{model}: {}", price.text()));
        let prices = area(
            prices.collect::<Vec<_>>().join("\n"),
            "model: input, output, cached input",
        );
        let folders: Vec<_> = agent
            .sandbox_folders
            .iter()
            .map(|d| d.display().to_string())
            .collect();
        let sandbox_folders = area(
            folders.join("\n"),
            "Other folders to write to, such as ~/.cargo, one per line",
        );
        let address = cx.subscribe(&base_url, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            agent,
            model,
            name,
            command,
            args,
            env,
            base_url,
            key_env,
            key,
            headers,
            prices,
            window: context,
            default_model,
            review_model,
            fast_model,
            sandbox_folders,
            error: None,
            _address: address,
        }
    }

    fn collect(&self, cx: &App) -> Result<Agent, String> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let optional = |input: &Entity<InputState>| Some(text(input)).filter(|t| !t.is_empty());
        let mut agent = self.agent.clone();
        agent.name = text(&self.name);
        if agent.name.is_empty() {
            return Err("Give the agent a name.".into());
        }
        agent.model = optional(&self.default_model);
        agent.review_model = optional(&self.review_model);
        agent.fast_model = optional(&self.fast_model);
        if agent.backend == Backend::OpenAi {
            agent.base_url = text(&self.base_url).trim_end_matches('/').to_owned();
            if !crate::ui::is_web_link(&agent.base_url) {
                return Err("The base URL has to start with http:// or https://.".into());
            }
            agent.key_env = text(&self.key_env);
            agent.sandbox_folders = (self.sandbox_folders.read(cx).value().lines())
                .filter(|l| !l.trim().is_empty())
                .map(crate::home::typed_path)
                .collect();
            if let Some(dir) = agent.sandbox_folders.iter().find(|d| !d.is_absolute()) {
                return Err(format!("{} is not a full path.", dir.display()));
            }
            agent.headers = parse_pairs(&self.headers.read(cx).value(), ':', "Headers")?;
            agent.prices = own_prices(&self.prices.read(cx).value())?;
            agent.context_window = match optional(&self.window) {
                Some(value) => Some(
                    value
                        .replace([',', '_', ' '], "")
                        .parse()
                        .map_err(|_| "The context window has to be a number.")?,
                ),
                None => None,
            };
        } else {
            agent.command = text(&self.command);
            if agent.command.is_empty() {
                return Err("Enter the program to run.".into());
            }
            agent.args = self
                .args
                .read(cx)
                .value()
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect();
            agent.env = parse_pairs(&self.env.read(cx).value(), '=', "Environment")?;
        }
        Ok(agent)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.collect(cx) {
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
            Ok(agent) => {
                let key = self.key.read(cx).value().trim().to_owned();
                self.model.update(cx, |model, cx| {
                    let id = agent.id.clone();
                    model.put_agent(agent, cx);
                    if !key.is_empty() {
                        model.set_key(&id, key, cx);
                    }
                });
                window.close_dialog(cx);
            }
        }
    }
}

/// Plain HTTP to another machine.
fn sends_in_the_clear(url: &str) -> bool {
    let url = url.trim().to_lowercase();
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split(['/', '?']).next().unwrap_or_default();
    let host = host
        .rsplit_once(':')
        .filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit()))
        .map_or(host, |(h, _)| h);
    let own = host.parse::<std::net::Ipv4Addr>();
    !(host == "localhost" || host == "[::1]" || own.is_ok_and(|ip| ip.is_loopback()))
}

fn field(label: &'static str, help: &'static str, control: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .gap_1()
        .child(div().text_sm().font_medium().child(label))
        .child(control)
        .when(!help.is_empty(), |this| {
            this.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(help),
            )
        })
}

impl AgentForm {
    fn sandbox(&self, cx: &mut Context<Self>) -> Div {
        let level = self.agent.sandbox;
        let files = sandbox::problem(sandbox::Level::Files);
        let offline = sandbox::problem(sandbox::Level::Offline);
        let set = |level| {
            cx.listener(move |this: &mut Self, on: &bool, _, cx| {
                this.agent.sandbox = match (level, *on) {
                    (sandbox::Level::Files, false) => sandbox::Level::Off,
                    (_, false) => sandbox::Level::Files,
                    (level, true) => level,
                };
                cx.notify();
            })
        };
        field(
            "Sandbox for commands",
            "Commands can read everything, but not reach services on this computer such as Docker. When a command needs more, the agent has to ask for each one, unless a rule such as Allow Outside(git push) is set below.",
            v_flex()
                .gap_2()
                .child(
                    Switch::new("sandbox-files")
                        .checked(level != sandbox::Level::Off)
                        .disabled(files.is_some() && level == sandbox::Level::Off)
                        .label("Write only in the folders of the session")
                        .on_change(set(sandbox::Level::Files)),
                )
                .child(
                    Switch::new("sandbox-offline")
                        .checked(level == sandbox::Level::Offline)
                        .disabled(offline.is_some() && level != sandbox::Level::Offline)
                        .label(if sandbox::blocks_all() {
                            "No network either, and then run without asking"
                        } else {
                            "No connections either. This kernel cannot block name lookups and local services, so commands still ask"
                        })
                        .on_change(set(sandbox::Level::Offline)),
                )
                .children(
                    files
                        .or(offline)
                        .map(|text| div().text_sm().text_color(cx.theme().warning).child(text)),
                )
                .when(level != sandbox::Level::Off, |this| {
                    this.child(
                        Textarea::new(&self.sandbox_folders)
                            .aria_label("Other folders commands may write to"),
                    )
                }),
            cx,
        )
    }
}

impl Render for AgentForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_key = self.model.read(cx).key_source.get(&self.agent.id).copied();
        let api = self.agent.backend == Backend::OpenAi;
        let id = self.agent.id.clone();
        let unprotected = api && sends_in_the_clear(&self.base_url.read(cx).value());
        let mut form = v_flex()
            .id("agent-form")
            .max_h(px(600.))
            .overflow_y_scroll()
            .pr_2()
            .gap_4()
            .child(field(
                "Name",
                "",
                Input::new(&self.name).aria_label("Name"),
                cx,
            ));
        if api {
            form = form
                .child(field(
                    "Base URL",
                    "The part before /chat/completions. The server has to support tool calls.",
                    Input::new(&self.base_url).aria_label("Base URL"),
                    cx,
                ))
                .when(unprotected, |this| {
                    this.child(div().text_sm().text_color(cx.theme().warning).child(
                        "This address is not encrypted. Your key and code can be read on the way.",
                    ))
                })
                .child(field(
                    "API key",
                    "Kept in the system keyring, never in the settings file.",
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.key).mask_toggle().aria_label("API key")))
                        .when(has_key == Some("keyring") || has_key == Some("this run only"), |this| {
                            this.child(Button::new("forget").label("Forget key").on_click(cx.listener(move |this, _, _, cx| {
                                this.model.update(cx, |model, cx| model.set_key(&id, String::new(), cx));
                                cx.notify();
                            })))
                        }),
                    cx,
                ))
                .child(field(
                    "Key from environment",
                    "Name of a variable that holds the key. It wins over the stored key.",
                    Input::new(&self.key_env).aria_label("Key from environment"),
                    cx,
                ))
                .child(field("Extra headers", "", Textarea::new(&self.headers).aria_label("Extra headers"), cx))
                .child(field(
                    "Context window",
                    "Tokens the model can hold. Old tool output is left out when a conversation gets close to it.",
                    Input::new(&self.window).aria_label("Context window"),
                    cx,
                ))
                .child(field(
                    "Prices",
                    "Dollars for a million tokens, one model per line, such as qwen3:32b: 0.3, 1.2, 0.03. Needed for models that are not on models.dev at this address.",
                    Textarea::new(&self.prices).aria_label("Prices"),
                    cx,
                ))
                .child(self.sandbox(cx))
                .child(field(
                    "Files that Git ignores",
                    "What .gitignore or .devinignore names. Files that look like keys or passwords, such as .env, are always asked about. Its commands can still read them.",
                    Switch::new("ignored-files")
                        .checked(self.agent.ask_ignored)
                        .label("Ask before it reads or edits any of them")
                        .on_change(cx.listener(|this, on: &bool, _, cx| {
                            this.agent.ask_ignored = *on;
                            cx.notify();
                        })),
                    cx,
                ));
        } else {
            form = form
                .child(field(
                    "Program",
                    "",
                    Input::new(&self.command).aria_label("Program"),
                    cx,
                ))
                .child(field(
                    "Arguments",
                    "",
                    Textarea::new(&self.args).aria_label("Arguments"),
                    cx,
                ))
                .child(field(
                    "Environment",
                    "Saved as plain text in the settings file, so do not put secrets here.",
                    Textarea::new(&self.env).aria_label("Environment"),
                    cx,
                ));
        }
        form = form
            .child(field(
                "Default model",
                "",
                Input::new(&self.default_model).aria_label("Default model"),
                cx,
            ))
            .child(field(
                "Review model",
                "Used by quick review.",
                Input::new(&self.review_model).aria_label("Review model"),
                cx,
            ))
            .child(field(
                "Fast model",
                "Writes commit messages, shell commands and Tab suggestions, and answers simple messages with Adaptive, which can be picked once this is set.",
                Input::new(&self.fast_model).aria_label("Fast model"),
                cx,
            ));
        if self.agent.backend == Backend::OpenAi {
            form = form.child(
                Switch::new("subagents")
                    .checked(!self.agent.no_subagents)
                    .label("May give tasks to subagents")
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.agent.no_subagents = !*on;
                        cx.notify();
                    })),
            );
        }
        if self.agent.backend == Backend::Claude || self.agent.backend == Backend::Codex {
            form = form.child(
                Switch::new("clean")
                    .checked(self.agent.clean)
                    .label("Leave out my own MCP servers, hooks and settings")
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.agent.clean = *on;
                        cx.notify();
                    })),
            );
        }
        v_flex()
            .gap_4()
            .child(form)
            .children(
                self.error
                    .clone()
                    .map(|e| div().text_sm().text_color(cx.theme().danger).child(e)),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("save")
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn rules_are_read_as_sentences() {
        assert_eq!(
            in_words("Exec(git push)"),
            ("commands that begin with", "git push")
        );
        assert_eq!(in_words("Exec(=ls *)"), ("exactly the command", "ls *"));
        assert_eq!(in_words("Read(**)"), ("reading any file", ""));
        assert_eq!(in_words("Odd"), ("", "Odd"));
        for about in ABOUTS {
            let pattern = match about.start {
                "" => about.example.to_owned(),
                start => format!("{start}{})", about.example),
            };
            assert!(Rule::parse(Effect::Allow, &pattern).is_ok(), "{pattern}");
        }
    }

    #[::core::prelude::v1::test]
    fn warns_about_plain_http_to_other_machines() {
        for url in [
            "http://localhost:11434/v1",
            "http://127.0.0.1/v1",
            "http://[::1]:80/v1",
            "https://example.com/v1",
        ] {
            assert!(!sends_in_the_clear(url), "{url}");
        }
        assert!(sends_in_the_clear("http://10.0.0.2:8000/v1"));
        assert!(sends_in_the_clear("http://localhost.example.com/v1"));
        assert!(sends_in_the_clear("HTTP://127.example.com/v1"));
    }

    #[::core::prelude::v1::test]
    fn prices_of_models_with_a_colon_are_read() {
        let prices = own_prices("qwen3:32b: 0.3, 1.2\n\nother: $1, 2, 0.1").unwrap();
        assert_eq!(prices["qwen3:32b"].text(), "0.3, 1.2");
        assert_eq!(prices["other"].cache_read, Some(0.1));
        assert!(own_prices("qwen3:32b").is_err() && own_prices("m: free").is_err());
    }

    #[::core::prelude::v1::test]
    fn pairs_round_trip() {
        let map = parse_pairs("A: b:c\n\n X-Y : z ", ':', "Headers").unwrap();
        assert_eq!((map["A"].as_str(), map["X-Y"].as_str()), ("b:c", "z"));
        assert_eq!(pairs(&map, ": "), "A: b:c\nX-Y: z");
        assert!(parse_pairs("nope", ':', "Headers").is_err());
    }
}
