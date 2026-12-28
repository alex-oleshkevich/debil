//! The edges of the window: the rail with the places on the left and the status bar below.

use crate::model::{Link, Model};
use crate::needs;
use crate::shell::{Page, Shell};
use crate::theme::{RAIL, STATUS_BAR, palette};
use crate::ui::*;
use crate::*;
use debil_core::host;
use debil_core::session::{Session, State};
use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

/// The places of the rail, in the order of Ctrl+1, Ctrl+2 and so on.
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

    fn look(self) -> (&'static str, IconName) {
        match self {
            Place::Agents => ("Agents", IconName::Bot),
            Place::Editor => ("Editor", IconName::FileCode),
            Place::Wiki => ("Wiki", IconName::BookOpen),
            Place::Codemaps => ("Codemaps", IconName::Waypoints),
            Place::Automations => ("Automations", IconName::Clock),
            Place::Customize => ("Customize", IconName::Blocks),
            Place::Settings => ("Settings", IconName::Settings),
        }
    }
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

    pub fn rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let waiting = needs::list(self.model.read(cx)).len();
        let here = self.place();
        let item = |place: Place, cx: &mut Context<Self>| {
            let (label, icon) = place.look();
            let on = place == here;
            let badge = (place == Place::Agents && waiting > 0).then(|| {
                div()
                    .absolute()
                    .top(px(-8.))
                    .right(px(-9.))
                    .min_w(px(16.))
                    .h(px(16.))
                    .px(px(4.))
                    .rounded_full()
                    .bg(p.orange)
                    .text_color(p.page)
                    .text_size(px(10.5))
                    .line_height(px(16.))
                    .text_center()
                    .font_semibold()
                    .child(waiting.to_string())
            });
            let name = match waiting {
                n if n > 0 && place == Place::Agents => format!("{label}, {n} waiting for you"),
                _ => label.to_owned(),
            };
            h_flex()
                .id(label)
                .role(Role::Tab)
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .aria_label(name)
                .aria_selected(on)
                .size(px(32.))
                .justify_center()
                .rounded(px(5.))
                .text_color(if on { p.text } else { p.soft })
                .when(on, |this| this.bg(p.fill_hover))
                .hover(|style| style.bg(p.fill_hover).text_color(p.text))
                .tooltip(tip(label))
                .child(
                    div()
                        .relative()
                        .child(Icon::new(icon).size(px(16.)))
                        .children(badge),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.go(place, window, cx)))
                .test_support()
        };
        let [top @ .., settings] = Place::ALL;
        v_flex()
            .id("rail")
            .role(Role::TabList)
            .flex_none()
            .w(RAIL)
            .h_full()
            .items_center()
            .py(px(6.))
            .gap(px(4.))
            .bg(p.chrome)
            .border_r_1()
            .border_color(p.line)
            .children(top.map(|place| item(place, cx)))
            .child(div().flex_1())
            .child(item(settings, cx))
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
            .map(|host| {
                let away = matches!(model.link(&host), Some(Link::Away(_)));
                (crate::remote::host_icon(&host), host, away)
            });
        let agents = session.filter(|_| !self.ide);
        let branch = agents.and_then(|s| model.branches.get(&s.meta.id)).cloned();
        let tally = session.and_then(|s| model.tallies.get(&s.meta.id)).copied();
        let usage = agents.map(|s| s.meta.usage).filter(|u| u.context > 0);
        let waiting = needs::list(model).len();
        let at_work = |s: &&Session| s.state() == State::Running;
        let working = model.sessions.iter().filter(at_work).count();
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
            .children(server.map(|(icon, host, away)| {
                let name = visible(host.name());
                if !away {
                    return h_flex()
                        .px(px(7.))
                        .gap(px(5.))
                        .child(Icon::new(icon).xsmall())
                        .child(name)
                        .into_any_element();
                }
                cell("status-server", "Connect again", cx)
                    .text_color(p.orange)
                    .child(Icon::new(icon).xsmall())
                    .child(format!("{name}, no connection"))
                    .on_click(cx.listener(move |this, _, _, cx| this.model.read(cx).connect(&host)))
                    .test_support()
                    .into_any_element()
            }))
            .children(left)
            .children(branch.map(|branch| {
                h_flex()
                    .px(px(7.))
                    .gap(px(5.))
                    .child(Icon::new(IconName::GitBranch).xsmall())
                    .child(visible(&branch))
            }))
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
            .when(waiting > 0, |this| {
                let text = match waiting {
                    1 => "1 waits for you".to_owned(),
                    n => format!("{n} wait for you"),
                };
                this.child(
                    cell("status-waiting", "Go to the next one", cx)
                        .text_color(p.orange)
                        .font_medium()
                        .child(dot(p.orange))
                        .child(text)
                        .on_click(cx.listener(|this, _, window, cx| this.next_waiting(window, cx)))
                        .test_support(),
                )
            })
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
            .into_any_element()
    }
}
