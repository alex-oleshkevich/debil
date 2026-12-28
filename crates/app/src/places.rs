//! The places of the app, and the edges of the window that lead to them and tell how it is.

use crate::model::Model;
use crate::needs;
use crate::editor::Side;
use crate::pane::Kind;
use crate::session_view::SessionView;
use crate::shell::{Page, Shell};
use crate::theme::{STATUS_BAR, palette};
use crate::ui::*;
use crate::*;
use debil_core::host;
use debil_core::session::{Session, State, workspace_name};
use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, StyledExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;

/// In the order of Ctrl+1, Ctrl+2 and so on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Agents,
    Editor,
    Wiki,
    Codemaps,
    Automations,
    Customize,
    Settings,
}

impl Place {
    pub const ALL: [Place; 7] = [
        Place::Agents,
        Place::Editor,
        Place::Wiki,
        Place::Codemaps,
        Place::Automations,
        Place::Customize,
        Place::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Place::Agents => "Agents",
            Place::Editor => "Editor",
            Place::Wiki => "Wiki",
            Place::Codemaps => "Codemaps",
            Place::Automations => "Automations",
            Place::Customize => "Customize",
            Place::Settings => "Settings",
        }
    }
}

/// What the column on the left lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum List {
    #[default]
    Sessions,
    /// Of the session in front.
    Files,
    Search,
}

/// A small word or number in the status bar that does something.
fn cell(id: &'static str, tip: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let (p, tip) = (palette(cx), tip.into());
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(tip.clone())
        .h_full()
        .px(px(7.))
        .gap(px(5.))
        .hover(|style| style.bg(p.fill_hover).text_color(p.text))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
}

/// A picture in the status bar that shows or hides a part of the window.
fn sign(id: &'static str, icon: IconName, tip: &'static str, on: bool, cx: &App) -> Stateful<Div> {
    let p = palette(cx);
    cell(id, tip, cx)
        .aria_selected(on)
        .h(px(22.))
        .rounded(px(4.))
        .when(on, |this| this.bg(p.fill_hover).text_color(p.blue))
        .child(Icon::new(icon).size(px(14.)))
}

impl Shell {
    pub fn place(&self) -> Place {
        match self.page() {
            _ if self.ide => Place::Editor,
            Page::Home | Page::Sessions(_) | Page::All => Place::Agents,
            Page::Wiki => Place::Wiki,
            Page::Codemaps => Place::Codemaps,
            Page::Automations => Place::Automations,
            Page::Customize => Place::Customize,
            Page::Settings => Place::Settings,
        }
    }

    pub fn go(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let page = match place {
            Place::Editor => return self.set_ide(true, window, cx),
            Place::Agents if self.ide => return self.set_ide(false, window, cx),
            // Back to the session that was open, not to an empty message box.
            Place::Agents => self.last_work.clone(),
            Place::Wiki => Page::Wiki,
            Place::Codemaps => Page::Codemaps,
            Place::Automations => Page::Automations,
            Place::Customize => Page::Customize,
            Place::Settings => Page::Settings,
        };
        self.open(page, window, cx);
    }

    /// What the column on the left shows, if it is there. The other places need the room for
    /// lists of their own.
    pub fn column(&self) -> Option<List> {
        let there = self.sidebar_open && self.place() == Place::Agents;
        there.then_some(match self.front() {
            Some(_) => self.list,
            None => List::Sessions,
        })
    }

    pub fn show_list(&mut self, list: List, window: &mut Window, cx: &mut Context<Self>) {
        (self.list, self.sidebar_open) = (list, true);
        self.point_column(window, cx);
        cx.notify();
    }

    /// Shows a list, or hides the column if it is there already.
    pub fn toggle_list(&mut self, list: List, window: &mut Window, cx: &mut Context<Self>) {
        if self.place() != Place::Agents {
            self.go(Place::Agents, window, cx);
            return self.show_list(list, window, cx);
        }
        match self.column() == Some(list) {
            true => {
                self.sidebar_open = false;
                self.point_column(window, cx);
                cx.notify();
            }
            false => self.show_list(list, window, cx),
        }
    }

    /// The files behind the column. They show no list of their own then.
    fn listed(&self) -> Option<Entity<SessionView>> {
        let files = matches!(self.column(), Some(List::Files | List::Search));
        self.front().filter(|_| files)
    }

    /// Whether the column is about another session than the one in front.
    pub fn column_is_old(&self, cx: &App) -> bool {
        let listed = self.listed();
        let missing = (listed.as_ref()).is_some_and(|view| view.read(cx).files(cx).is_none());
        missing
            || self.sessions.values().any(|view| {
                let files = view.read(cx).files(cx);
                files.is_some_and(|f| f.read(cx).outside != (Some(view) == listed.as_ref()))
            })
    }

    pub fn point_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let listed = self.listed();
        if let Some(view) = &listed {
            let pane = view.update(cx, |view, cx| view.pane(cx));
            pane.update(cx, |pane, cx| drop(pane.editor(window, cx)));
        }
        for view in self.sessions.values() {
            let on = Some(view) == listed.as_ref();
            if let Some(files) = view.read(cx).files(cx) {
                files.update(cx, |files, cx| {
                    if std::mem::replace(&mut files.outside, on) != on {
                        cx.notify();
                    }
                });
            }
        }
        cx.notify();
    }

    /// The keyboard goes to the words to search for, if they are on screen.
    pub fn write_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.listed().filter(|_| self.list == List::Search);
        if let Some(files) = list.and_then(|view| view.read(cx).files(cx)) {
            files.update(cx, |files, cx| files.write_search(window, cx));
        }
    }

    /// The column on the left: the sessions, or the files of the one in front.
    pub fn left(&mut self, list: List, cx: &mut Context<Self>) -> AnyElement {
        let side = match list {
            List::Sessions => return self.sidebar(cx).into_any_element(),
            List::Files => Side::Explorer,
            List::Search => Side::Search,
        };
        let files = self.listed().and_then(|view| view.read(cx).files(cx));
        let list = files.map(|files| files.update(cx, |files, cx| files.column(side, cx)));
        div()
            .size_full()
            .bg(palette(cx).bar)
            // With the keyboard in it, the key closes the column and not the session.
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.sidebar_open = false;
                this.point_column(window, cx);
                if let Some(view) = this.front() {
                    view.update(cx, |view, cx| view.focus(window, cx));
                }
            }))
            .children(list)
            .into_any_element()
    }

    /// How many sessions wait for an answer, on every page. A click goes to the next one.
    pub fn waiting(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let text = match needs::list(self.model.read(cx)).len() {
            0 => return None,
            1 => "1 waits for you".to_owned(),
            n => format!("{n} wait for you"),
        };
        let key = crate::keys::shown("debil::NextWaiting", cx);
        Some(
            cell("waiting", "Go to the next one", cx)
                .flex_none()
                .h(px(24.))
                .rounded(px(4.))
                .text_size(crate::theme::scaled(13.))
                .text_color(p.orange)
                .font_medium()
                .child(dot(p.orange))
                .child(text)
                .child(cap(key, cx))
                // The title bar would take it for a drag of the window.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| this.next_waiting(window, cx)))
                .test_support()
                .into_any_element(),
        )
    }

    /// The name of the project with its branch, or of the place that has none.
    pub fn whereabouts(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let model = self.model.read(cx);
        let session = self.front_id().and_then(|id| model.session(&id));
        let place = self.place();
        let (name, branch) = match (place, session) {
            (Place::Agents | Place::Editor, Some(session)) => (
                workspace_name(session.meta.project()),
                model.branches.get(&session.meta.id).cloned(),
            ),
            (Place::Agents | Place::Editor, None) => {
                let dir = model.draft.dir.as_deref();
                (dir.map_or_else(String::new, workspace_name), None)
            }
            // The page itself begins with its name.
            _ => Default::default(),
        };
        h_flex()
            .flex_none()
            .max_w(px(420.))
            .pl(px(6.))
            .pr(px(8.))
            .gap(px(14.))
            .text_size(crate::theme::scaled(13.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_medium()
                    .child(visible(&name)),
            )
            .children(branch.map(|branch| {
                h_flex()
                    .min_w_0()
                    .gap(px(5.))
                    .text_color(p.soft)
                    .child(Icon::new(IconName::GitBranch).xsmall().flex_none())
                    .child(div().min_w_0().truncate().child(visible(&branch)))
            }))
            .into_any_element()
    }

    /// Goes to the session that has waited longest, or to the next one after it.
    pub fn next_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let list = needs::list(self.model.read(cx));
        let front = self.front_id();
        let at = front.and_then(|id| list.iter().position(|i| *i == id));
        let next = at.map_or(0, |at| (at + 1) % list.len());
        if let Some(id) = list.get(next).cloned() {
            self.ide = false;
            self.open(Page::Sessions(vec![id]), window, cx);
        }
    }

    pub fn status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let [left, right] = match self.ide {
            true => self
                .editor
                .update(cx, |editor, cx| editor.status(cx))
                .map(Some),
            false => [None, None],
        };
        let model: &Model = self.model.read(cx);
        let session = self.front_id().and_then(|id| model.session(&id));
        let dir = match session {
            Some(session) => Some(session.meta.cwd.clone()),
            None => model.draft.dir.clone(),
        };
        let server = dir
            .as_deref()
            .and_then(host::of)
            .map(|host| (crate::remote::host_icon(&host), host.name().to_owned()));
        let agents = session.filter(|_| !self.ide);
        let tally = session.and_then(|s| model.tallies.get(&s.meta.id)).copied();
        let usage = agents.map(|s| s.meta.usage).filter(|u| u.context > 0);
        let at_work = |s: &&Session| s.state() == State::Running;
        let working = model.sessions.iter().filter(at_work).count();
        let here = matches!(self.place(), Place::Agents | Place::Editor);
        let column = self.column();
        let beside = agents.and_then(|s| self.sessions.get(&s.meta.id));
        let shows = |kind| beside.is_some_and(|v| v.read(cx).shows(kind, cx));
        let terminal = shows(Kind::Terminal);
        let (tests, debugger) = (shows(Kind::Tests), shows(Kind::Debugger));
        let chat = beside.map(|view| view.read(cx).chat_shown());
        h_flex()
            .id("status-bar")
            .flex_none()
            .w_full()
            .h(STATUS_BAR)
            .px(px(4.))
            .bg(p.chrome)
            .border_t_1()
            .border_color(p.line)
            .text_size(crate::theme::scaled(12.))
            .text_color(p.soft)
            .child(
                sign(
                    "status-sessions",
                    IconName::MessagesSquare,
                    "List of sessions",
                    column == Some(List::Sessions),
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_list(List::Sessions, window, cx)
                }))
                .test_support(),
            )
            .when(beside.is_some(), |this| {
                let files = column == Some(List::Files);
                let search = column == Some(List::Search);
                this.child(
                    sign("status-files", IconName::Folder, "Files of the session", files, cx)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_list(List::Files, window, cx)
                        }))
                        .test_support(),
                )
                .child(
                    sign("status-search", IconName::Search, "Search in files", search, cx)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_list(List::Search, window, cx);
                            this.write_search(window, cx);
                        }))
                        .test_support(),
                )
            })
            .children(server.map(|(icon, name)| {
                h_flex()
                    .px(px(7.))
                    .gap(px(5.))
                    .child(Icon::new(icon).xsmall())
                    .child(visible(&name))
            }))
            .children(left)
            .children(tally.filter(|t| t.files > 0).map(|tally| {
                cell("status-changes", "Show the changes", cx)
                    .child(match tally.files {
                        1 => "1 file".to_owned(),
                        n => format!("{n} files"),
                    })
                    .child(
                        counts(tally.added, tally.removed, cx).text_size(crate::theme::scaled(12.)),
                    )
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleChanges), cx))
                    .test_support()
            }))
            .child(div().flex_1())
            .children(right)
            .when(working > 0, |this| {
                this.child(h_flex().px(px(7.)).child(match working {
                    1 => "1 agent working".to_owned(),
                    n => format!("{n} agents working"),
                }))
            })
            .children(usage.map(|usage| {
                let text = match usage.window {
                    0 => format!("{} tokens", tokens(usage.context)),
                    window => format!("Context {}%", usage.context * 100 / window.max(1)),
                };
                h_flex().px(px(7.)).child(text)
            }))
            .when(here, |this| {
                let icon = IconName::SquareTerminal;
                this.child(
                    sign("status-terminal", icon, "Terminal", terminal, cx)
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(ToggleTerminal), cx)
                        })
                        .test_support(),
                )
            })
            .when(beside.is_some(), |this| {
                let panel = |id, kind: Kind, on| {
                    sign(id, kind.icon(), kind.label(), on, cx)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_beside(kind, window, cx)
                        }))
                        .test_support()
                };
                this.child(panel("status-tests", Kind::Tests, tests))
                    .child(panel("status-debugger", Kind::Debugger, debugger))
            })
            .children(chat.map(|on| {
                sign("status-chat", IconName::Bot, "Conversation", on, cx)
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(ToggleConversation), cx)
                    })
                    .test_support()
            }))
            .into_any_element()
    }
}
