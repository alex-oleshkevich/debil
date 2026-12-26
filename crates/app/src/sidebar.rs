//! The list of sessions on the left.

use crate::NewSessionAction;
use crate::model::{Model, ago};
use crate::needs;
use crate::pull_view::state_look;
use crate::session_view::doing_now;
use crate::shell::{Page, Shell};
use crate::theme::palette;
use crate::ui::*;
use debil_core::config::{Filter, Grouping, Sidebar};
use debil_core::session::{Session, State, workspace_name};
use debil_core::store::now;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// The heading of the sessions that are in no folder.
const NO_FOLDER: &str = "No folder";

/// A session on its way from the list to the page, to be shown beside another.
#[derive(Clone)]
pub struct Dragged {
    pub id: String,
    title: String,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        card(cx)
            .w(px(220.))
            .px_3()
            .py_2()
            .shadow_md()
            .child(div().truncate().child(visible(&self.title)))
    }
}

/// Turning circle, orange or blue dot in front of a title, or nothing.
pub fn state_mark(session: &Session, cx: &App) -> Div {
    let mark = mark_if_any(session, cx);
    h_flex()
        .flex_none()
        .size(px(14.))
        .justify_center()
        .children(mark)
}

/// Without room for a mark that is not there.
pub fn mark_if_any(session: &Session, cx: &App) -> Option<AnyElement> {
    let p = palette(cx);
    match session.state() {
        State::Running => Some(busy(px(12.), p.blue).into_any_element()),
        State::Blocked if session.requests.is_empty() => Some(dot(p.red).into_any_element()),
        State::Blocked => Some(dot(p.orange).into_any_element()),
        State::Ready if session.meta.unread => Some(dot(p.blue).into_any_element()),
        State::Ready => None,
    }
}

/// The second line, only there while something is going on.
fn state_text(session: &Session) -> Option<(String, bool)> {
    match session.state() {
        State::Running => Some((doing_now(session), false)),
        State::Blocked if session.requests.is_empty() => {
            Some((session.reason().unwrap_or_default(), true))
        }
        State::Blocked => Some((
            match session.requests.first().map(|r| &r.kind) {
                _ if session.requests[0].is_sign_in() => "Sign in to go on",
                Some(debil_core::event::RequestKind::Questions { .. }) => "Has a question",
                Some(debil_core::event::RequestKind::Plan { .. }) => "Plan ready",
                _ => "Approval required",
            }
            .into(),
            true,
        )),
        State::Ready => None,
    }
}

/// Which group a session belongs to, with a number to sort the groups by.
fn group_of(session: &Session, model: &Model) -> (u64, String, Option<String>) {
    let sidebar = &model.settings.sidebar;
    match sidebar.grouping {
        Grouping::Recent => {
            let time = if sidebar.by_created {
                session.meta.created
            } else {
                session.meta.updated
            };
            let (n, name) = match now().saturating_sub(time) / 86400 {
                _ if session.is_working() => (0, "Working"),
                0 => (1, "Today"),
                1..7 => (2, "Last 7 days"),
                7..30 => (3, "Last 30 days"),
                _ => (4, "Older"),
            };
            (n, name.into(), None)
        }
        Grouping::Workspace => {
            let space = session.meta.space.as_deref().and_then(|id| model.space(id));
            match space {
                Some(space) => {
                    let place = model.spaces.iter().position(|s| s.id == space.id);
                    (
                        place.unwrap_or(0) as u64,
                        space.name.clone(),
                        Some(space.id.clone()),
                    )
                }
                None => (u64::MAX, "No workspace".into(), None),
            }
        }
        Grouping::Status => match session.state() {
            _ if session.meta.archived => (3, "Done".into(), None),
            State::Blocked => (0, "Needs you".into(), None),
            State::Running => (1, "Working".into(), None),
            State::Ready => (2, "Ready".into(), None),
        },
        Grouping::Folder => match &session.meta.folder {
            Some(name) => (0, name.clone(), None),
            None => (1, NO_FOLDER.into(), None),
        },
    }
}

fn passes(session: &Session, sidebar: &Sidebar) -> bool {
    if sidebar.space.is_some() && session.meta.space != sidebar.space {
        return false;
    }
    match sidebar.filter {
        Filter::Open => !session.meta.archived,
        Filter::Working => session.state() == State::Running,
        Filter::NeedsYou => session.state() == State::Blocked && !session.meta.archived,
        Filter::Unread => session.meta.unread && !session.meta.archived,
        Filter::Done => session.meta.archived,
    }
}

/// Sessions in the order the sidebar shows them, without the ones below others.
pub fn ordered(model: &Model) -> Vec<&Session> {
    let sidebar = &model.settings.sidebar;
    let mut list: Vec<&Session> = model
        .sessions
        .iter()
        .filter(|s| passes(s, sidebar))
        .filter(|s| {
            let parent = s.meta.parent.as_deref().and_then(|id| model.session(id));
            // It stands on its own when the session it belongs to is not in the list.
            parent.is_none_or(|parent| !passes(parent, sidebar))
        })
        .collect();
    list.sort_by_key(|s| {
        std::cmp::Reverse(if sidebar.by_created {
            s.meta.created
        } else {
            s.meta.updated
        })
    });
    list.sort_by_key(|s| {
        let (n, name, _) = group_of(s, model);
        (n, name)
    });
    list
}

/// The sessions below one, with how deep they are.
pub fn below<'a>(model: &'a Model, id: &str, depth: usize) -> Vec<(usize, &'a Session)> {
    let sidebar = &model.settings.sidebar;
    let children = model.sessions.iter();
    let children = children.filter(|s| s.meta.parent.as_deref() == Some(id) && passes(s, sidebar));
    let mut children: Vec<&Session> = children.collect();
    children.sort_by_key(|s| s.meta.created);
    let mut list = Vec::new();
    for child in children {
        list.push((depth, child));
        list.extend(below(model, &child.meta.id, depth + 1));
    }
    list
}

impl Shell {
    fn sidebar_row(&self, id: &str, depth: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.model.read(cx).session(id)?;
        let p = palette(cx);
        let active = self.shown().iter().any(|i| i == id);
        let title = session.title();
        let line = match (&session.meta.arena, state_text(session)) {
            (None, line) => line,
            (Some(_), None) => Some((self.model.read(cx).worker(&session.meta), false)),
            (Some(_), Some((text, warns))) => {
                let name = self.model.read(cx).worker(&session.meta);
                Some((format!("{name} · {text}"), warns))
            }
        };
        let time = ago(session.meta.updated);
        let tally = self.model.read(cx).tallies.get(id).copied();
        let dragged = Dragged {
            id: id.to_owned(),
            title: title.clone(),
        };
        let (click, menu_id, shell) = (id.to_owned(), id.to_owned(), cx.weak_entity());
        let group = SharedString::from(format!("side-{id}"));
        Some(
            h_flex()
                .id(group.clone())
                .group(group.clone())
                .role(Role::Button)
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .aria_label(title.clone())
                .test_support()
                .items_start()
                .py(px(5.))
                .pl(px(8. + 20. * depth.min(5) as f32))
                .pr(px(10.))
                .gap(px(8.))
                .rounded(px(6.))
                .when(active, |this| this.bg(p.fill_hover))
                .hover(|style| style.bg(p.fill_hover))
                // As high as a line of the title.
                .child(state_mark(session, cx).h(rems(1.25)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .when(session.meta.unread, |this| this.font_medium())
                                        .child(visible(&title)),
                                )
                                .children(session.meta.pull.as_ref().map(|pull| {
                                    let (icon, text, color) =
                                        state_look(pull.state, pull.failing, cx);
                                    let text = format!("#{} {text}", pull.number);
                                    div()
                                        .id("pull")
                                        .flex_none()
                                        .child(Icon::new(icon).xsmall().text_color(color))
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(text.clone()).build(window, cx)
                                        })
                                }))
                                .children(tally.map(|t| {
                                    counts(t.added, t.removed, cx)
                                        .flex_none()
                                        .text_size(crate::theme::scaled(12.))
                                }))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(crate::theme::scaled(12.))
                                        .text_color(p.faint)
                                        .child(time),
                                ),
                        )
                        .children(line.map(|(text, warns)| {
                            div()
                                .truncate()
                                .text_size(crate::theme::scaled(12.5))
                                .line_height(px(18.))
                                .text_color(if warns { p.orange } else { p.faint })
                                .child(visible(&text))
                        })),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 && !event.modifiers().modified() {
                        return this.rename(&click, window, cx);
                    }
                    this.open_session(&click, event.modifiers(), window, cx);
                }))
                .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                .context_menu(move |menu, window, cx| {
                    Self::session_menu(menu, shell.clone(), &menu_id, window, cx)
                })
                .into_any_element(),
        )
    }

    fn group_header(
        &self,
        name: &str,
        space: Option<String>,
        folded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let (toggle, toggle_space) = (name.to_owned(), space.clone());
        let dir = space.as_ref().and_then(|id| {
            let space = self.model.read(cx).space(id)?;
            Some(space.dir.clone())
        });
        let (shell, menu_space) = (cx.weak_entity(), space.clone());
        // Two workspaces may have the same name.
        let key = space.clone().unwrap_or_else(|| name.to_owned());
        let group = SharedString::from(format!("group-{key}"));
        let row = h_flex()
            .id(group.clone())
            .group(group.clone())
            .role(Role::Button)
            .tab_index(0)
            .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
            .aria_label(name.to_owned())
            .test_support()
            .aria_expanded(!folded)
            .h(px(28.))
            .mt(px(6.))
            .pl(px(10.))
            .pr(px(4.))
            .gap_1()
            .text_size(crate::theme::scaled(13.))
            .text_color(p.faint)
            .child(div().min_w_0().truncate().child(visible(name)))
            .child(
                Icon::new(if folded {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .xsmall(),
            )
            .child(div().flex_1())
            .children(dir.map(|dir| {
                quiet(SharedString::from(format!("add-{key}")), cx)
                    .xsmall()
                    .icon(IconName::Plus)
                    .tooltip("New session here")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.new_in(dir.clone(), window, cx);
                    }))
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                match &toggle_space {
                    Some(id) => this
                        .model
                        .update(cx, |model, cx| model.toggle_space(id, cx)),
                    None => {
                        if !this.folded.remove(&toggle) {
                            this.folded.insert(toggle.clone());
                        }
                        cx.notify();
                    }
                }
            }));
        // Sessions are dragged from one folder into another.
        let by_folder = self.model.read(cx).settings.sidebar.grouping == Grouping::Folder;
        let folder = Some(name.to_owned()).filter(|name| name != NO_FOLDER);
        let row = row.when(by_folder, |row| {
            row.rounded(px(6.))
                .drag_over::<Dragged>(move |style, _, _, _| style.bg(p.blue.opacity(0.16)))
                .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                    this.put_into(&dragged.id, folder.clone(), cx);
                }))
        });
        match menu_space {
            None => row.into_any_element(),
            Some(id) => row
                .context_menu(move |menu, _, _| {
                    let (rename, remove) =
                        ((shell.clone(), id.clone()), (shell.clone(), id.clone()));
                    menu.item(
                        PopupMenuItem::new("Rename…")
                            .icon(IconName::Pencil)
                            .on_click(move |_, window, cx| {
                                let _ = rename.0.update(cx, |this, cx| {
                                    this.rename_space(&rename.1, window, cx)
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("Remove workspace, keep sessions")
                            .icon(IconName::X)
                            .on_click(move |_, _, cx| {
                                let _ = remove.0.update(cx, |this, cx| {
                                    this.model
                                        .update(cx, |model, cx| model.remove_space(&remove.1, cx))
                                });
                            }),
                    )
                })
                .into_any_element(),
        }
    }

    fn filter_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let model = self.model.read(cx);
        let sidebar = model.settings.sidebar.clone();
        let spaces: Vec<(String, String)> = (model.spaces.iter())
            .map(|s| (s.id.clone(), s.name.clone()))
            .collect();
        let model = self.model.clone();
        quiet("filter", cx)
            .xsmall()
            .icon(IconName::ListFilter)
            .tooltip("Filter, group and sort")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                let item = |label: &'static str, checked, change: fn(&mut Sidebar)| {
                    let model = model.clone();
                    PopupMenuItem::new(label)
                        .checked(checked)
                        .on_click(move |_, _, cx| {
                            model.update(cx, |model, cx| {
                                change(&mut model.settings.sidebar);
                                model.save_settings(cx);
                            })
                        })
                };
                let f = sidebar.filter;
                let g = sidebar.grouping;
                menu = menu
                    .label("Show")
                    .item(item("All open", f == Filter::Open, |s| {
                        s.filter = Filter::Open
                    }))
                    .item(item("Needs you", f == Filter::NeedsYou, |s| {
                        s.filter = Filter::NeedsYou
                    }))
                    .item(item("Working", f == Filter::Working, |s| {
                        s.filter = Filter::Working
                    }))
                    .item(item("Unread", f == Filter::Unread, |s| {
                        s.filter = Filter::Unread
                    }))
                    .item(item("Done", f == Filter::Done, |s| s.filter = Filter::Done))
                    .separator()
                    .label("Group by")
                    .item(item("Time", g == Grouping::Recent, |s| {
                        s.grouping = Grouping::Recent
                    }))
                    .item(item("Workspace", g == Grouping::Workspace, |s| {
                        s.grouping = Grouping::Workspace
                    }))
                    .item(item("Status", g == Grouping::Status, |s| {
                        s.grouping = Grouping::Status
                    }))
                    .item(item("Folder", g == Grouping::Folder, |s| {
                        s.grouping = Grouping::Folder
                    }))
                    .separator()
                    .label("Sort by");
                menu = menu
                    .item(item("Last change", !sidebar.by_created, |s| {
                        s.by_created = false
                    }))
                    .item(item("Start", sidebar.by_created, |s| s.by_created = true));
                if spaces.is_empty() {
                    return menu;
                }
                menu = menu.separator().label("Workspace").item(item(
                    "All workspaces",
                    sidebar.space.is_none(),
                    |s| s.space = None,
                ));
                for (id, name) in &spaces {
                    let (model, id) = (model.clone(), id.clone());
                    menu = menu.item(
                        PopupMenuItem::new(visible(name))
                            .checked(sidebar.space.as_ref() == Some(&id))
                            .on_click(move |_, _, cx| {
                                model.update(cx, |model, cx| {
                                    model.settings.sidebar.space = Some(id.clone());
                                    model.save_settings(cx);
                                })
                            }),
                    );
                }
                menu.scrollable(true).max_h(px(520.))
            })
    }

    pub fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let model = self.model.read(cx);
        let mut groups: Vec<(String, Option<String>, bool, Vec<String>)> = Vec::new();
        let shown_above = needs::list(model);
        for session in ordered(model) {
            let (_, name, space) = group_of(session, model);
            let id = session.meta.id.clone();
            if shown_above.contains(&id) && below(model, &id, 1).is_empty() {
                continue;
            }
            match groups.last_mut() {
                Some(group) if group.0 == name && group.1 == space => group.3.push(id),
                _ => {
                    let folded = match &space {
                        Some(id) => model.space(id).is_some_and(|s| s.collapsed),
                        None => self.folded.contains(&name),
                    };
                    groups.push((name, space, folded, vec![id]));
                }
            }
        }
        // Workspaces without sessions still offer their plus button.
        if model.settings.sidebar.grouping == Grouping::Workspace {
            let only = model.settings.sidebar.space.as_ref();
            for space in (model.spaces.iter()).filter(|s| only.is_none_or(|id| *id == s.id)) {
                if !groups.iter().any(|g| g.1.as_ref() == Some(&space.id)) {
                    groups.push((space.name.clone(), Some(space.id.clone()), false, vec![]));
                }
            }
        }
        let children = |id: &str| -> Vec<(usize, String)> {
            let list = below(model, id, 1).into_iter();
            list.map(|(depth, s)| (depth, s.meta.id.clone())).collect()
        };
        let with_children: Vec<_> = groups
            .into_iter()
            .map(|(name, space, folded, ids)| {
                let ids: Vec<(String, Vec<(usize, String)>)> = ids
                    .into_iter()
                    .map(|id| {
                        let below = children(&id);
                        (id, below)
                    })
                    .collect();
                (name, space, folded, ids)
            })
            .collect();
        let only = model.settings.sidebar.space.as_deref();
        let only = only.and_then(|id| Some(visible(&model.space(id)?.name)));
        let none = with_children.is_empty();
        let shown = self.shown();
        let mut active = None;
        let mut rows: Vec<AnyElement> = Vec::new();
        for (name, space, folded, ids) in with_children {
            rows.push(self.group_header(&name, space, folded, cx));
            if folded {
                continue;
            }
            for (id, below) in ids {
                for (n, id) in [&id]
                    .into_iter()
                    .chain(below.iter().map(|b| &b.1))
                    .enumerate()
                {
                    if active.is_none() && shown.contains(id) {
                        active = Some(rows.len() + n);
                    }
                }
                rows.extend(self.sidebar_row(&id, 0, cx));
                for (depth, child) in below {
                    rows.extend(self.sidebar_row(&child, depth, cx));
                }
            }
        }
        let waiting = needs::list(self.model.read(cx));
        // The waiting ones and their heading come first.
        let above = waiting.len() + usize::from(!waiting.is_empty());
        let first = waiting.iter().position(|id| shown.contains(id));
        let row = first.map(|n| n + 1).or(active.map(|n| n + above));
        if std::mem::take(&mut self.reveal)
            && let Some(row) = row
        {
            self.list_scroll.scroll_to_item(row);
        }
        let waiting: Vec<AnyElement> = (waiting.iter())
            .filter_map(|id| self.need_card(id, cx))
            .collect();
        let heading = |text: String| {
            div()
                .h(px(28.))
                .px(px(6.))
                .line_height(px(28.))
                .text_size(crate::theme::scaled(12.))
                .font_medium()
                .text_color(p.orange)
                .child(text)
        };
        let none = none && waiting.is_empty();
        let on_home = *self.page() == Page::Home;
        v_flex()
            .size_full()
            .bg(p.bar)
            .child(
                div().flex_none().px(px(10.)).pt(px(10.)).pb(px(6.)).child(
                    Button::new("new-session")
                        .w_full()
                        .h(px(30.))
                        .outline()
                        .selected(on_home)
                        .icon(IconName::Plus)
                        .label("New session")
                        .tooltip_with_action("New session", &NewSessionAction, None)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open(Page::Home, window, cx)),
                        ),
                ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .pl(px(16.))
                    .pr(px(10.))
                    .pt_1()
                    .child(
                        div()
                            .id("all-sessions")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_medium()
                            .child(match only {
                                Some(name) => format!("Sessions in {name}"),
                                None => "Sessions".into(),
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open(Page::All, window, cx)),
                            ),
                    )
                    .child(self.filter_button(cx))
                    .child(
                        quiet("manage", cx)
                            .xsmall()
                            .icon(IconName::ListChecks)
                            .tooltip("All sessions")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open(Page::All, window, cx)),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .id("sessions")
                    .track_scroll(&self.list_scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(10.))
                    .pb_3()
                    .gap_px()
                    .when(!waiting.is_empty(), |this| {
                        this.child(heading(format!("Waiting for you ({})", waiting.len())))
                            .children(waiting)
                    })
                    .children(rows)
                    .when(none, |this| {
                        this.child(
                            div()
                                .px(px(10.))
                                .py_2()
                                .text_size(crate::theme::scaled(13.))
                                .text_color(p.faint)
                                .child("No sessions here"),
                        )
                    }),
            )
    }
}

/// Folder and time of a session, for lists.
pub fn place_and_time(session: &Session) -> String {
    format!(
        "{} · {}",
        workspace_name(session.meta.project()),
        ago(session.meta.updated)
    )
}
