//! Sessions that start by themselves on a schedule.

use crate::model::{Model, ago, uuid};
use crate::shell::{Page, Shell, confirm};
use crate::theme::palette;
use crate::ui::*;
use debil_core::automation::{Automation, Schedule, local};
use debil_core::event::{Mode, TurnEnd};
use debil_core::provider::supported_modes;
use debil_core::session::workspace_name;
use debil_core::store::now;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::rc::Rc;

/// Name, schedule, what to do.
const IDEAS: [(&str, &str, &str); 4] = [
    (
        "Morning summary",
        "workdays 09:00",
        "Summarize what changed in this repository since yesterday, from the commits and the uncommitted files. Do not change anything.",
    ),
    (
        "Look for bugs",
        "daily 18:00",
        "Review the commits of the last 24 hours for bugs. Report each one with file, line and a failing case. Do not change anything.",
    ),
    (
        "Keep docs current",
        "fri 16:00",
        "Compare the README and docs with the code and fix what is out of date.",
    ),
    (
        "Outdated dependencies",
        "mon 09:00",
        "List dependencies with newer versions and say which updates are risky. Do not change anything.",
    ),
];

pub struct AutomationsView {
    model: Entity<Model>,
    shell: WeakEntity<Shell>,
    _observe: Subscription,
}

impl AutomationsView {
    pub fn new(model: Entity<Model>, shell: WeakEntity<Shell>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&model, |_, _, cx| cx.notify());
        Self {
            model,
            shell,
            _observe: observe,
        }
    }

    fn blank(&self, cx: &App) -> Automation {
        let model = self.model.read(cx);
        let first = model.spaces.first().map(|s| s.dir.clone());
        Automation {
            id: uuid(),
            dir: model.draft.dir.clone().or(first).unwrap_or_default(),
            agent: model.settings.default_agent.clone(),
            enabled: true,
            ..Automation::default()
        }
    }

    fn edit(&mut self, job: Automation, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        let title = if job.name.is_empty() {
            "New automation"
        } else {
            "Automation"
        };
        let form = cx.new(|cx| Form::new(job, model, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title)
                .w(px(560.))
                .overlay_closable(false)
                // Enter in the name saves; the form closes itself once it is complete.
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

    fn row(&self, job: Automation, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let id = job.id.clone();
        let (run, toggle, remove) = (id.clone(), id.clone(), id.clone());
        let last = match job.last_session.clone() {
            Some(session) if self.model.read(cx).session(&session).is_some() => Some(session),
            _ => None,
        };
        let model = self.model.read(cx);
        let backend = model.agent(&job.agent).map(|a| a.backend);
        let mode = match backend.is_some_and(|b| supported_modes(b).contains(&job.mode)) {
            true => format!(" · {}", job.mode.label()),
            false => String::new(),
        };
        let next = job.next(now()).map(|time| {
            let time = local(time);
            let today = local(now()).date_naive() == time.date_naive();
            let time = time.format(if today { "%H:%M" } else { "%a %H:%M" });
            format!(", next at {time}")
        });
        let details = format!(
            "{}{} · {} · {}{mode}{}",
            job.schedule.label(),
            next.unwrap_or_default(),
            workspace_name(&job.dir),
            model.agent_name(&job.agent),
            if job.worktree { " · new worktree" } else { "" }
        );
        h_flex()
            .p_4()
            .gap_3()
            .child(
                v_flex()
                    .id(SharedString::from(format!("job-{id}")))
                    .role(Role::Button)
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .aria_label(format!("Edit {}", job.name))
                    .flex_1()
                    .min_w_0()
                    .child(div().font_medium().child(visible(&job.name)))
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(p.soft)
                            .child(visible(&job.prompt)),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(p.faint)
                            .child(visible(&details)),
                    )
                    .children(job.error.as_ref().map(|error| {
                        let when = ago(job.last_run);
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(p.red)
                            .child(visible(&format!("Did not start {when}: {error}")))
                    }))
                    .on_click({
                        let job = job.clone();
                        cx.listener(move |this, _, window, cx| this.edit(job.clone(), window, cx))
                    }),
            )
            .children(last.map(|session| {
                let label = match self.model.read(cx).session(&session) {
                    Some(s) if !s.requests.is_empty() => "Waits for you".to_owned(),
                    Some(s) if s.is_running() => "Running".to_owned(),
                    Some(s) if matches!(s.meta.last_end, Some(TurnEnd::Failed(_))) => {
                        format!("Failed {}", ago(job.last_run))
                    }
                    _ => format!("Ran {}", ago(job.last_run)),
                };
                quiet(SharedString::from(format!("last-{id}")), cx)
                    .label(label)
                    .tooltip("Open the last session")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let page = Page::Sessions(vec![session.clone()]);
                        let _ = this
                            .shell
                            .update(cx, |shell, cx| shell.open(page, window, cx));
                    }))
            }))
            .child(
                quiet(SharedString::from(format!("run-{id}")), cx)
                    .icon(IconName::Play)
                    .tooltip("Run now")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model
                            .update(cx, |model, cx| model.run_automation(&run, cx))
                    })),
            )
            .child(
                quiet(SharedString::from(format!("remove-{id}")), cx)
                    .icon(IconName::Trash)
                    .tooltip("Delete")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let (model, id) = (this.model.clone(), remove.clone());
                        let name = &this.model.read(cx).automations;
                        let name = name.iter().find(|a| a.id == id);
                        let name = name.map(|a| a.name.clone()).unwrap_or_default();
                        confirm(
                            format!("Delete “{}”?", visible(&name)),
                            "Sessions it started stay.",
                            "Delete",
                            window,
                            cx,
                            move |_, cx| {
                                model.update(cx, |model, cx| {
                                    model.automations.retain(|a| a.id != id);
                                    model.save_automations(cx);
                                })
                            },
                        );
                    })),
            )
            .child(
                Switch::new(SharedString::from(format!("on-{id}")))
                    .checked(job.enabled)
                    .accessibility_label(format!("Enable {}", job.name))
                    .on_change(cx.listener(move |this, on: &bool, _, cx| {
                        let on = *on;
                        this.model.update(cx, |model, cx| {
                            if let Some(job) = model.automations.iter_mut().find(|a| a.id == toggle)
                            {
                                job.enabled = on;
                                // An interval starts to count now.
                                job.from = now();
                            }
                            model.save_automations(cx);
                        });
                    })),
            )
            .into_any_element()
    }
}

impl Render for AutomationsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let jobs = self.model.read(cx).automations.clone();
        let rows: Vec<AnyElement> = jobs
            .clone()
            .into_iter()
            .map(|job| self.row(job, cx))
            .collect();
        let none = rows.is_empty();
        let known: Vec<String> = jobs.iter().map(|job| job.name.clone()).collect();
        let ideas = IDEAS
            .into_iter()
            .filter(|idea| !known.iter().any(|n| n == idea.0));
        let ideas = ideas.map(|(name, schedule, prompt)| {
            card(cx)
                .id(name)
                .role(Role::Button)
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .aria_label(name)
                .w(px(352.))
                .p_4()
                .gap_1()
                .hover(|style| style.border_color(p.faint))
                .child(div().font_medium().child(name))
                .child(
                    div()
                        .line_clamp(2)
                        .text_ellipsis()
                        .text_size(crate::theme::scaled(13.))
                        .text_color(p.soft)
                        .child(prompt),
                )
                .child(
                    div()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(p.faint)
                        .child(schedule),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    let job = Automation {
                        name: name.into(),
                        prompt: prompt.into(),
                        schedule: Schedule::parse(schedule).unwrap_or_default(),
                        ..this.blank(cx)
                    };
                    this.edit(job, window, cx);
                }))
        });
        v_flex()
            .size_full()
            .child(
                page_header("Automations", cx).child(div().flex_1()).child(
                    solid("new-automation", cx)
                        .label("New automation")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.edit(this.blank(cx), window, cx)
                        })),
                ),
            )
            .child(
                div()
                    .id("automations")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(752.))
                            .mx_auto()
                            .px_4()
                            .pt_5()
                            .pb_8()
                            .gap_4()
                            .child(div().text_color(p.soft).child(
                                "Each run is a session of its own. They only start while debil is open; a missed time is skipped.",
                            ))
                            .when(!none, |this| {
                                this.child(card(cx).children(rows.into_iter().enumerate().map(
                                    |(n, row)| {
                                        div()
                                            .when(n > 0, |this| {
                                                this.border_t_1().border_color(p.line)
                                            })
                                            .child(row)
                                    },
                                )))
                            })
                            .child(div().font_medium().child("Start from an example"))
                            .child(h_flex().flex_wrap().gap_4().children(ideas)),
                    ),
            )
    }
}

struct Form {
    job: Automation,
    model: Entity<Model>,
    name: Entity<InputState>,
    prompt: Entity<TextareaState>,
    schedule: Entity<InputState>,
    error: Option<String>,
}

impl Form {
    fn new(
        job: Automation,
        model: Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Name")
                .default_value(job.name.clone())
        });
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 10)
                .placeholder("What the agent should do")
                .default_value(job.prompt.clone())
        });
        let schedule = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("workdays 09:00")
                .default_value(job.schedule.label())
        });
        Self {
            job,
            model,
            name,
            prompt,
            schedule,
            error: None,
        }
    }

    fn collect(&self, cx: &App) -> Result<Automation, String> {
        let job = Automation {
            name: self.name.read(cx).value().trim().to_owned(),
            prompt: self.prompt.read(cx).value().trim().to_owned(),
            schedule: Schedule::parse(&self.schedule.read(cx).value())?,
            ..self.job.clone()
        };
        if job.name.is_empty() || job.prompt.is_empty() {
            return Err("It needs a name and something to do.".into());
        }
        if !debil_core::host::may_be_dir(&job.dir) {
            return Err("Choose a folder.".into());
        }
        Ok(job)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.collect(cx) {
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
            Ok(mut job) => {
                self.model.update(cx, |model, cx| {
                    job.from = now();
                    match model.automations.iter_mut().find(|a| a.id == job.id) {
                        Some(old) => {
                            // It may have run while the form was open.
                            job.last_run = old.last_run;
                            job.last_session = old.last_session.clone();
                            *old = job;
                        }
                        None => model.automations.push(job),
                    }
                    model.save_automations(cx);
                });
                window.close_dialog(cx);
            }
        }
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let model = self.model.read(cx);
        let (spaces, agents) = (model.spaces.clone(), model.enabled_agents());
        let agent = model.agent(&self.job.agent).cloned();
        let backend = agent.as_ref().map(|a| a.backend);
        let view = cx.weak_entity();
        let set_dir: Pick<PathBuf> = {
            let view = view.clone();
            Rc::new(move |dir, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.job.dir = dir;
                    cx.notify();
                });
            })
        };
        let (current, agent_view) = (self.job.agent.clone(), view.clone());
        let far = debil_core::host::of(&self.job.dir).is_some();
        let agent_button = quiet("job-agent", cx)
            .icon(agent_icon(backend))
            .label(agent.map_or("Choose an agent".into(), |a| visible(&a.name)))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let view = agent_view.clone();
                let pick: Pick<String> = Rc::new(move |id, _, cx| {
                    let _ = view.update(cx, |this: &mut Self, cx| {
                        this.job.agent = id;
                        this.job.mode = Mode::default();
                        cx.notify();
                    });
                });
                agent_menu(menu, &agents, &current, &pick, far)
            });
        let mode = self.job.mode;
        let own = backend.filter(|b| !supported_modes(*b).is_empty());
        let mode_button = own.map(|backend| {
            quiet("job-mode", cx)
                .icon(mode_icon(mode))
                .label(mode.label())
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    let view = view.clone();
                    let pick: Pick<Mode> = Rc::new(move |mode, window, cx| {
                        let view = view.clone();
                        let apply: Pick<Mode> = Rc::new(move |mode, _, cx| {
                            let _ = view.update(cx, |this: &mut Self, cx| {
                                this.job.mode = mode;
                                cx.notify();
                            });
                        });
                        confirm_mode(mode, backend, apply, window, cx);
                    });
                    mode_menu(menu, backend, mode, &pick)
                })
        });
        v_flex()
            .gap_4()
            .child(Input::new(&self.name).aria_label("Name"))
            .child(Textarea::new(&self.prompt).aria_label("Task"))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Input::new(&self.schedule)
                            .aria_label("Schedule")
                            .prefix(Icon::new(IconName::Clock).small()),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(p.faint)
                            .child(
                                "every 30m, every 2h, daily 09:00, workdays 09:00 or mon,thu 18:00",
                            ),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(dir_button(
                        "job-dir",
                        &spaces,
                        Some(&self.job.dir)
                            .filter(|d| !d.as_os_str().is_empty())
                            .map(|d| d.as_path()),
                        set_dir,
                        cx,
                    ))
                    .child(agent_button)
                    .children(mode_button),
            )
            .child(
                Switch::new("job-worktree")
                    .checked(self.job.worktree)
                    .label("Work in a new worktree each time")
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.job.worktree = *on;
                        cx.notify();
                    })),
            )
            .children(self.error.clone().map(|e| div().text_color(p.red).child(e)))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        quiet("cancel", cx)
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        solid("save", cx)
                            .label("Save")
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}
