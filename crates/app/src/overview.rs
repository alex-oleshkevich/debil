//! Everything about a session at a glance: what it does, its tasks, files and use.

use crate::model::Model;
use crate::pane::Kind;
use crate::session_view::{SessionView, doing_now};
use crate::theme::palette;
use crate::ui::*;
use debil_core::event::*;
use debil_core::server::Do;
use debil_core::session::{Session, State, millis, workspace_name};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::progress::Progress as Bar;
use gpui_kit::component::{Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::Path;

/// What a session may cost, to choose from.
pub const LIMITS: [Option<f64>; 8] = [
    None,
    Some(1.),
    Some(2.),
    Some(5.),
    Some(10.),
    Some(20.),
    Some(50.),
    Some(100.),
];

pub fn limit_name(limit: Option<f64>) -> String {
    limit.map_or("No limit".into(), |limit| format!("${limit}"))
}

pub struct Overview {
    id: String,
    model: Entity<Model>,
    session: WeakEntity<SessionView>,
    _subscriptions: Vec<Subscription>,
}

impl Overview {
    pub fn new(
        id: String,
        model: Entity<Model>,
        session: WeakEntity<SessionView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe(&model, |_, _, _, cx| cx.notify()),
        ];
        Self {
            id,
            model,
            session,
            _subscriptions: subscriptions,
        }
    }

    /// What the session cost, with a menu for how much it may.
    fn cost(&self, text: String, limit: Option<f64>, cx: &App) -> Div {
        let (model, id) = (self.model.clone(), self.id.clone());
        let label = match limit {
            Some(_) => "Limit",
            None => "Set a limit",
        };
        h_flex()
            .gap_x_2()
            .flex_wrap()
            .child(
                div()
                    .flex_none()
                    .w(px(92.))
                    .text_color(palette(cx).faint)
                    .child("Cost"),
            )
            .child(div().flex_1().min_w(px(100.)).child(text))
            .child(
                quiet("limit", cx)
                    .xsmall()
                    .label(label)
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        for choice in LIMITS {
                            let (model, id) = (model.clone(), id.clone());
                            menu = menu.item(
                                PopupMenuItem::new(limit_name(choice))
                                    .checked(choice == limit)
                                    .on_click(move |_, _, cx| {
                                        model.update(cx, |model, _| {
                                            model.to(&id, Do::Limit(choice))
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
            )
    }

    fn state(&self, session: &Session, cx: &App) -> Div {
        let p = palette(cx);
        let since = |start: Option<u64>| {
            let start = start.filter(|s| *s > 0)?;
            Some(duration((millis().saturating_sub(start) / 1000).max(1)))
        };
        let (mark, title, line) = match session.state() {
            State::Running => {
                let user = |i: &Item| matches!(i.body, Body::User(_));
                // From the message on, as in the transcript.
                let first = session.items.iter().rposition(user).unwrap_or(0);
                let waited = session.waited(first..session.items.len(), true);
                let start = session.items.get(first).map(|i| i.started + waited);
                let title = match since(start) {
                    Some(time) => format!("Working for {time}"),
                    None => "Working".into(),
                };
                let mark = busy(px(12.), p.blue).into_any_element();
                (mark, title, Some(doing_now(session)))
            }
            State::Blocked if session.requests.is_empty() => (
                dot(p.red).into_any_element(),
                "Stopped with an error".into(),
                session.reason(),
            ),
            State::Blocked => (
                dot(p.orange).into_any_element(),
                "Waits for you".into(),
                session.reason(),
            ),
            State::Ready if session.meta.limit_hit => (
                dot(p.orange).into_any_element(),
                "Stopped at its limit".into(),
                None,
            ),
            State::Ready => (
                Icon::new(IconName::Check)
                    .xsmall()
                    .text_color(p.green)
                    .into_any_element(),
                if session.items.is_empty() {
                    "Nothing yet".into()
                } else {
                    "Done, write what comes next".into()
                },
                None,
            ),
        };
        h_flex()
            .items_start()
            .gap_2()
            .child(
                h_flex()
                    .flex_none()
                    .size(px(16.))
                    .mt(px(2.))
                    .justify_center()
                    .child(mark),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().font_medium().child(title))
                    .children(line.map(|line| {
                        div()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(p.soft)
                            .child(visible(&line))
                    })),
            )
    }

    fn files(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = palette(cx);
        let files = self.model.read(cx).touched.get(&self.id)?.clone();
        if files.is_empty() {
            return None;
        }
        const SHOWN: usize = 12;
        let more = files.len().saturating_sub(SHOWN);
        let rows: Vec<AnyElement> = files
            .into_iter()
            .take(SHOWN)
            .enumerate()
            .map(|(n, (_, path, added, removed))| {
                let file = Path::new(&path);
                let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
                let folder = file.parent().map(|f| f.display().to_string());
                h_flex()
                    .id(("overview-file", n))
                    .role(Role::Button)
                    .aria_label(format!("Show the changes in {path}"))
                    .test_support()
                    .h(px(26.))
                    .mx(px(-6.))
                    .px(px(6.))
                    .gap_2()
                    .rounded(px(6.))
                    .hover(|style| style.bg(p.fill))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(200.))
                            .truncate()
                            .child(visible(&name.unwrap_or(path.clone()))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(p.faint)
                            .children(folder.map(|f| visible(&f))),
                    )
                    .child(counts(added, removed, cx).text_size(crate::theme::scaled(12.)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let _ = this
                            .session
                            .update(cx, |view, cx| view.show(Kind::Changes, window, cx));
                    }))
                    .test_support()
                    .into_any_element()
            })
            .collect();
        Some(v_flex().children(rows).when(more > 0, |this| {
            this.child(
                div()
                    .text_size(crate::theme::scaled(12.5))
                    .text_color(p.faint)
                    .child(format!("and {more} more")),
            )
        }))
    }
}

/// The task list of the agent.
pub fn tasks(plan: &[PlanEntry], cx: &App) -> Div {
    let p = palette(cx);
    v_flex().gap(px(5.)).children(plan.iter().map(|entry| {
        let (icon, color) = match entry.status {
            PlanStatus::Done => (IconName::CircleCheck, p.green),
            PlanStatus::Active => (IconName::CircleDot, p.blue),
            PlanStatus::Pending => (IconName::Circle, p.faint),
        };
        h_flex()
            .items_start()
            .gap_2()
            .child(Icon::new(icon).small().text_color(color).mt(px(2.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(entry.status == PlanStatus::Done, |this| {
                        this.text_color(p.faint)
                    })
                    .when(entry.status == PlanStatus::Active, |this| {
                        this.font_medium()
                    })
                    .child(visible(&entry.text)),
            )
    }))
}

impl Render for Overview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let files = self.files(cx);
        let model = self.model.read(cx);
        let Some(session) = model.session(&self.id) else {
            return div().into_any_element();
        };
        let meta = &session.meta;
        let part = |title: String, body: AnyElement| {
            v_flex()
                .gap(px(8.))
                .pt(px(14.))
                .border_t_1()
                .border_color(p.line)
                .child(
                    div()
                        .text_size(crate::theme::scaled(12.))
                        .font_medium()
                        .text_color(p.faint)
                        .child(title),
                )
                .child(body)
        };
        let done = (session.plan.iter())
            .filter(|e| e.status == PlanStatus::Done)
            .count();
        let place = match &meta.worktree {
            Some(_) => format!("{}, in its own worktree", workspace_name(meta.project())),
            None => workspace_name(&meta.cwd),
        };
        let mut facts = vec![("Agent", model.worker(meta)), ("Folder", place)];
        facts.extend(model.branches.get(&self.id).map(|b| ("Branch", b.clone())));
        facts.extend(
            meta.pull
                .as_ref()
                .map(|p| ("Pull request", format!("#{}", p.number))),
        );
        let usage = meta.usage;
        let cost = match cost_of(&usage) {
            Some(cost) => cost,
            None if usage.unpriced => "No price known".into(),
            None => "Nothing yet".into(),
        };
        let cost = match meta.limit {
            Some(limit) => format!("{cost} of ${limit}"),
            None => cost,
        };
        let cost = self.cost(cost, meta.limit, cx);
        let blind = (usage.unpriced && meta.limit.is_some()).then(|| {
            div()
                .text_color(p.orange)
                .child(match usage.cost {
                    None => "The model has no price, so the limit cannot stop it. Its price can be set with the agent in the settings.",
                    Some(_) => "Some of the work was done by a model without a price, and does not count towards the limit.",
                })
        });
        v_flex()
            .id("overview")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap(px(14.))
            .child(self.state(session, cx))
            .children(meta.goal.as_ref().map(|goal| {
                let text = div().child(visible(goal)).into_any_element();
                part("Goal".into(), text)
            }))
            .when(!session.plan.is_empty(), |this| {
                this.child(part(
                    format!("Tasks, {done} of {} done", session.plan.len()),
                    tasks(&session.plan, cx).into_any_element(),
                ))
            })
            .children(files.map(|files| part("Changed files".into(), files.into_any_element())))
            .when(usage.context > 0 && usage.window > 0, |this| {
                let share = usage.context as f32 / usage.window as f32 * 100.;
                let text = format!(
                    "{} of {} tokens",
                    tokens(usage.context),
                    tokens(usage.window)
                );
                this.child(part(
                    "Context".into(),
                    v_flex()
                        .gap(px(6.))
                        .child(Bar::new("context-bar").value(share.max(1.)).h(px(4.)))
                        .child(
                            div()
                                .text_size(crate::theme::scaled(12.5))
                                .text_color(if share > 85. { p.orange } else { p.soft })
                                .child(text),
                        )
                        .into_any_element(),
                ))
            })
            .child(part(
                "About this session".into(),
                v_flex()
                    .gap(px(4.))
                    .text_size(crate::theme::scaled(13.))
                    .children(facts.into_iter().map(|(name, value)| {
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(div().flex_none().w(px(92.)).text_color(p.faint).child(name))
                            .child(div().flex_1().min_w_0().child(visible(&value)))
                    }))
                    .child(cost)
                    .children(blind)
                    .into_any_element(),
            ))
            .into_any_element()
    }
}
