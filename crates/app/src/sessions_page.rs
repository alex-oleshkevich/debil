//! Every session, to search and to clean up many at once.

use crate::model::{Hit, Model, ModelEvent};
use crate::shell::Shell;
use crate::sidebar::{mark_if_any, place_and_time};
use crate::theme::palette;
use crate::ui::*;
use debil_core::pull;
use debil_core::server::Do;
use debil_core::session::{Session, State};
use debil_core::store::SessionMeta;
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};

/// Cards in one column of the board.
const MOST: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Column {
    Working,
    NeedsYou,
    Ready,
    Done,
}

const COLUMNS: [(Column, &str); 4] = [
    (Column::Working, "Working"),
    (Column::NeedsYou, "Needs you"),
    (Column::Ready, "Ready"),
    (Column::Done, "Done"),
];

fn column(session: &Session) -> Column {
    if session.meta.archived {
        return Column::Done;
    }
    match session.state() {
        State::Running => Column::Working,
        State::Blocked => Column::NeedsYou,
        State::Ready => Column::Ready,
    }
}

const PULLS: [(Option<pull::State>, &str); 5] = [
    (None, "None"),
    (Some(pull::State::Draft), "Draft"),
    (Some(pull::State::Open), "Open"),
    (Some(pull::State::Merged), "Merged"),
    (Some(pull::State::Closed), "Closed"),
];

/// Everything that is not set lets all sessions through.
#[derive(Clone, Debug, Default, PartialEq)]
struct Filters {
    status: Option<Column>,
    space: Option<String>,
    pull: Option<Option<pull::State>>,
    agent: Option<String>,
}

impl Filters {
    fn pass(&self, meta: &SessionMeta, column: Column) -> bool {
        let pull = meta.pull.as_ref().map(|pull| pull.state);
        self.status.is_none_or(|status| status == column)
            && (self.space.as_ref()).is_none_or(|space| meta.space.as_ref() == Some(space))
            && self.pull.is_none_or(|wanted| wanted == pull)
            && (self.agent.as_ref()).is_none_or(|agent| *agent == meta.agent)
    }
}

pub struct SessionsPage {
    model: Entity<Model>,
    shell: WeakEntity<Shell>,
    search: Entity<InputState>,
    /// Sessions whose messages contain the search text, with the line.
    found: HashMap<String, Hit>,
    done: bool,
    filters: Filters,
    picked: HashSet<String>,
    /// What the list shows now.
    listed: Vec<String>,
    _search: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl SessionsPage {
    pub fn new(
        model: Entity<Model>,
        shell: WeakEntity<Shell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search titles and messages"));
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.find(cx);
                }
            }),
        ];
        Self {
            model,
            shell,
            search,
            found: HashMap::new(),
            done: false,
            filters: Filters::default(),
            picked: HashSet::new(),
            listed: vec![],
            _search: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value().trim().to_owned();
        self.found.clear();
        self._search = if text.chars().count() < 3 {
            Task::ready(())
        } else {
            let (model, done) = (self.model.clone(), self.done);
            // The board shows both.
            let board = self.model.read(cx).settings.board;
            cx.spawn(async move |this, cx| {
                let pause = std::time::Duration::from_millis(150);
                cx.background_executor().timer(pause).await;
                let found = model.update(cx, |model, cx| {
                    model.search(&text, |m| board || m.archived == done, cx)
                });
                let found = found.await.into_iter();
                let found = found.map(|hit| (hit.session.clone(), hit)).collect();
                let _ = this.update(cx, |this, cx| {
                    this.found = found;
                    cx.notify();
                });
            })
        };
        cx.notify();
    }

    /// Opens a session, at the message that was searched for.
    fn show(&self, id: &str, keys: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.found.get(id).map(|hit| hit.item.clone());
        let _ = self.shell.update(cx, |shell, cx| {
            shell.open_session(id, keys, window, cx);
            if let Some(item) = item {
                shell.go_to(&item, window, cx);
            }
        });
    }

    /// Nothing is done to a session that cannot be seen.
    fn chosen(&self) -> Vec<String> {
        let list = self.listed.iter().filter(|id| self.picked.contains(*id));
        list.cloned().collect()
    }

    fn mark_done(&mut self, cx: &mut Context<Self>) {
        let done = !self.done;
        let ids = self.chosen();
        self.picked.retain(|id| !ids.contains(id));
        self.model.update(cx, |model, cx| {
            for id in &ids {
                model.to(id, Do::Done(done));
            }
            if done && !ids.is_empty() {
                cx.emit(ModelEvent::Done(ids));
            }
        });
        cx.notify();
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.chosen();
        let _ = self
            .shell
            .update(cx, |shell, cx| shell.delete_all(ids, window, cx));
    }

    /// Its last words, or those that were searched for.
    fn line(&self, session: &Session) -> String {
        let found = self.found.get(&session.meta.id);
        let found = found.map(|hit| hit.line.clone());
        found.unwrap_or_else(|| session.preview().unwrap_or_default())
    }

    fn header(&self, board: bool, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let tab = |label: &'static str, done: bool, cx: &mut Context<Self>| {
            quiet(label, cx)
                .label(label)
                .when(self.done == done, |this| this.bg(p.fill))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.done = done;
                    this.find(cx);
                    this.picked.clear();
                    cx.notify();
                }))
        };
        let tabs = (!board).then(|| [tab("Open", false, cx), tab("Done", true, cx)]);
        page_header("Sessions", cx)
            .children(tabs.into_iter().flatten())
            .child(div().flex_1())
            .child(
                quiet("board", cx)
                    .icon(if board {
                        IconName::Rows2
                    } else {
                        IconName::Columns2
                    })
                    .label(if board { "List" } else { "Board" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.picked.clear();
                        this.model.update(cx, |model, cx| {
                            model.settings.board = !board;
                            model.save_settings(cx);
                        });
                        this.find(cx);
                    })),
            )
    }

    /// A button that opens a list of what to let through.
    fn filter<T: Clone + PartialEq + 'static>(
        &self,
        name: &'static str,
        current: &Option<T>,
        choices: Vec<(T, String)>,
        set: fn(&mut Filters, Option<T>),
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<T> {
        let p = palette(cx);
        let chosen = choices.iter().find(|c| Some(&c.0) == current.as_ref());
        let label = match chosen {
            Some((_, choice)) => format!("{name}: {choice}"),
            None => name.into(),
        };
        let (view, current) = (cx.weak_entity(), current.clone());
        quiet(name, cx)
            .label(visible(&label))
            .dropdown_caret(true)
            .when(current.is_some(), |this| this.bg(p.fill))
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                let any = (None, "Any".to_owned());
                let rest = choices
                    .iter()
                    .map(|(value, label)| (Some(value.clone()), label.clone()));
                for (value, label) in std::iter::once(any).chain(rest) {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(visible(&label))
                            .checked(value == current)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    set(&mut this.filters, value.clone());
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu.scrollable(true).max_h(px(360.))
            })
    }

    fn search_and_filters(&self, cx: &mut Context<Self>) -> Div {
        let model = self.model.read(cx);
        let spaces = model.spaces.iter();
        let spaces = spaces.map(|s| (s.id.clone(), s.name.clone())).collect();
        let used = |id: &str| model.sessions.iter().any(|s| s.meta.agent == id);
        let agents = model.settings.agents.iter().filter(|a| used(&a.id));
        let agents = agents.map(|a| (a.id.clone(), a.name.clone())).collect();
        let columns = COLUMNS.iter().filter(|(column, _)| *column != Column::Done);
        let columns = columns
            .map(|(column, name)| (*column, (*name).into()))
            .collect();
        let pulls = PULLS.map(|(state, name)| (state, name.into())).to_vec();
        let f = &self.filters;
        // The board has a column for each.
        let status = (!model.settings.board && !self.done).then(|| {
            self.filter(
                "Status",
                &f.status,
                columns,
                |f, value| f.status = value,
                cx,
            )
        });
        let space = self.filter(
            "Workspace",
            &f.space,
            spaces,
            |f, value| f.space = value,
            cx,
        );
        let pull = self.filter(
            "Pull request",
            &f.pull,
            pulls,
            |f, value| f.pull = value,
            cx,
        );
        let agent = self.filter("Agent", &f.agent, agents, |f, value| f.agent = value, cx);
        v_flex()
            .gap_2()
            .child(
                Input::new(&self.search)
                    .cleanable(true)
                    .aria_label("Search sessions")
                    .prefix(Icon::new(IconName::Search).small()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .children(status)
                    .child(space)
                    .child(pull)
                    .child(agent)
                    .when(self.filters != Filters::default(), |this| {
                        this.child(
                            quiet("clear-filters", cx)
                                .icon(IconName::X)
                                .label("Clear filters")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.filters = Filters::default();
                                    cx.notify();
                                })),
                        )
                    }),
            )
    }

    /// The same sessions in a column for each status.
    fn board(&self, list: &[&Session], cx: &Context<Self>) -> Div {
        let p = palette(cx);
        let columns = COLUMNS.map(|(which, name)| {
            let list: Vec<_> = list.iter().filter(|s| column(s) == which).collect();
            let count = list.len();
            let cards = list.into_iter().take(MOST).map(|s| self.board_card(s, cx));
            v_flex()
                .flex_1()
                .min_w(px(220.))
                .h_full()
                .gap_2()
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .px_1()
                        .child(name)
                        .child(div().text_color(p.faint).child(count.to_string())),
                )
                .child(
                    v_flex()
                        .id(name)
                        .flex_1()
                        .min_h_0()
                        .gap_2()
                        .pb_4()
                        .overflow_y_scroll()
                        .children(cards)
                        .when(count > MOST, |this| {
                            this.child(
                                div()
                                    .px_1()
                                    .text_size(crate::theme::scaled(12.))
                                    .text_color(p.soft)
                                    .child(format!("{} more in the list", count - MOST)),
                            )
                        }),
                )
        });
        div().flex_1().min_h_0().child(
            h_flex()
                .id("board-columns")
                .size_full()
                .items_start()
                .gap_3()
                .px_4()
                .overflow_x_scroll()
                .children(columns),
        )
    }

    fn board_card(&self, session: &Session, cx: &Context<Self>) -> AnyElement {
        let p = palette(cx);
        let id = session.meta.id.clone();
        let (open, menu_id, shell) = (id.clone(), id.clone(), self.shell.clone());
        let line = self.line(session);
        card(cx)
            .id(SharedString::from(format!("card-{id}")))
            .flex_none()
            .role(Role::Button)
            .tab_index(0)
            .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
            .aria_label(session.title())
            .test_support()
            .p_3()
            .hover(|style| style.bg(p.fill))
            .child(
                h_flex().gap_2().children(mark_if_any(session, cx)).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(visible(&session.title())),
                ),
            )
            .when(!line.is_empty(), |this| {
                this.child(
                    div()
                        .truncate()
                        .text_size(crate::theme::scaled(13.))
                        .text_color(p.soft)
                        .child(visible(&line)),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(p.faint)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(visible(&place_and_time(session))),
                    )
                    .children(
                        session
                            .meta
                            .pull
                            .as_ref()
                            .map(|pull| format!("#{}", pull.number)),
                    ),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.show(&open, event.modifiers(), window, cx);
            }))
            .context_menu(move |menu, window, cx| {
                Shell::session_menu(menu, shell.clone(), &menu_id, window, cx)
            })
            .into_any_element()
    }
}

impl Render for SessionsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let query = self.search.read(cx).value().trim().to_lowercase();
        let model = self.model.read(cx);
        let board = model.settings.board;
        self.picked.retain(|id| model.session(id).is_some());
        let mut list: Vec<_> = model
            .sessions
            .iter()
            .filter(|s| board || s.meta.archived == self.done)
            .filter(|s| self.filters.pass(&s.meta, column(s)))
            .filter(|s| {
                query.is_empty()
                    || s.title().to_lowercase().contains(&query)
                    || self.found.contains_key(&s.meta.id)
            })
            .collect();
        list.sort_by_key(|s| std::cmp::Reverse(s.meta.updated));
        let ids: Vec<String> = list.iter().map(|s| s.meta.id.clone()).collect();
        if board {
            self.listed.clear();
            let columns = self.board(&list, cx);
            return v_flex()
                .size_full()
                .child(self.header(true, cx))
                .child(self.search_and_filters(cx).px_4().pt_4().pb_3())
                .child(columns);
        }
        self.listed = ids.clone();
        let all = !ids.is_empty() && ids.iter().all(|id| self.picked.contains(id));
        let rows: Vec<AnyElement> = list
            .into_iter()
            .enumerate()
            .map(|(n, session)| {
                let id = session.meta.id.clone();
                let (open, pick, menu_id) = (id.clone(), id.clone(), id.clone());
                let shell = self.shell.clone();
                let line = self.line(session);
                h_flex()
                    .id(SharedString::from(format!("row-{id}")))
                    .role(Role::Button)
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .aria_label(session.title())
                    .test_support()
                    .px_4()
                    .py(px(10.))
                    .gap_3()
                    .when(n > 0, |this| this.border_t_1().border_color(p.line))
                    .hover(|style| style.bg(p.fill))
                    .child(
                        // Clicks on the box must not open the session.
                        div()
                            .id("pick")
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                Checkbox::new(SharedString::from(format!("pick-{id}")))
                                    .checked(self.picked.contains(&id))
                                    .accessibility_label(format!("Select {}", session.title()))
                                    .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                        if *on {
                                            this.picked.insert(pick.clone());
                                        } else {
                                            this.picked.remove(&pick);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .children(mark_if_any(session, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(visible(&session.title())))
                            .when(!line.is_empty(), |this| {
                                this.child(
                                    div()
                                        .truncate()
                                        .text_size(crate::theme::scaled(13.))
                                        .text_color(p.soft)
                                        .child(visible(&line)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(p.faint)
                            .child(visible(&place_and_time(session))),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.show(&open, event.modifiers(), window, cx);
                    }))
                    .context_menu(move |menu, window, cx| {
                        Shell::session_menu(menu, shell.clone(), &menu_id, window, cx)
                    })
                    .into_any_element()
            })
            .collect();
        let none = rows.is_empty();
        let filtered = !query.is_empty() || self.filters != Filters::default();
        let picked = self.chosen().len();
        v_flex().size_full().child(self.header(false, cx)).child(
            div()
                .id("all-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(860.))
                        .mx_auto()
                        .px_4()
                        .pt_5()
                        .pb_8()
                        .gap_3()
                        .child(self.search_and_filters(cx))
                        .child(
                            h_flex()
                                .h(px(30.))
                                .px_4()
                                .gap_2()
                                .child(
                                    Checkbox::new("pick-all")
                                        .checked(all)
                                        .label(match picked {
                                            0 => "Select all".to_string(),
                                            n => format!("{n} selected"),
                                        })
                                        .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                            this.picked = if *on {
                                                ids.iter().cloned().collect()
                                            } else {
                                                HashSet::new()
                                            };
                                            cx.notify();
                                        })),
                                )
                                .child(div().flex_1())
                                .when(picked > 0, |this| {
                                    this.child(
                                        quiet("done-all", cx)
                                            .icon(IconName::CircleCheck)
                                            .label(if self.done {
                                                "Mark not done"
                                            } else {
                                                "Mark as done"
                                            })
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.mark_done(cx)),
                                            ),
                                    )
                                    .child(
                                        quiet("delete-all", cx)
                                            .icon(IconName::Trash)
                                            .label("Delete")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.delete(window, cx)
                                            })),
                                    )
                                }),
                        )
                        .map(|this| {
                            if none {
                                this.child(div().p_8().text_center().text_color(p.soft).child(
                                    match filtered {
                                        true => "No session matches",
                                        false => "No sessions here",
                                    },
                                ))
                            } else {
                                this.child(card(cx).overflow_hidden().children(rows))
                            }
                        }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn filters_are_all_met_or_not_set() {
        let mut meta = SessionMeta {
            agent: "claude".into(),
            ..SessionMeta::default()
        };
        assert!(Filters::default().pass(&meta, Column::Ready));
        let mut filters = Filters {
            agent: Some("claude".into()),
            pull: Some(None),
            ..Filters::default()
        };
        assert!(filters.pass(&meta, Column::Ready));
        meta.pull = Some(pull::Badge::default());
        assert!(!filters.pass(&meta, Column::Ready));
        filters.pull = Some(Some(pull::Badge::default().state));
        assert!(filters.pass(&meta, Column::Ready));
        filters.status = Some(Column::Working);
        assert!(!filters.pass(&meta, Column::Ready));
    }
}
