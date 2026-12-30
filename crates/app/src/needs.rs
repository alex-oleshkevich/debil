//! Sessions that wait for a person, with an answer right in the list.

use crate::model::Model;
use crate::shell::{Page, Shell};
use crate::theme::palette;
use crate::ui::*;
use debil_core::event::{Answer, Request, RequestKind, TurnEnd};
use debil_core::session::{Remember, Session, workspace_name};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::path::Path;

/// What fits into the list. Nobody should allow a command without having seen all of it.
const SHORT: usize = 160;
const LINES: usize = 4;

pub fn waits(session: &Session) -> bool {
    let failed = matches!(session.meta.last_end, Some(TurnEnd::Failed(_)));
    !session.meta.archived
        && (!session.requests.is_empty() || failed && session.meta.unread && !session.is_running())
}

/// Their ids, the one that waits longest first.
pub fn list(model: &Model) -> Vec<String> {
    let mut list: Vec<&Session> = model.sessions.iter().filter(|s| waits(s)).collect();
    list.sort_by_key(|s| s.meta.updated);
    list.iter().map(|s| s.meta.id.clone()).collect()
}

/// What is asked for, and the whole text of it if that can be answered here.
fn asked(request: &Request, cwd: &Path) -> (&'static str, Option<String>) {
    let (what, text) = match &request.kind {
        _ if request.is_sign_in() => ("Sign in to go on", None),
        RequestKind::Command { command, .. } => ("Run this command?", Some(command.clone())),
        RequestKind::Outside { command, .. } => ("Run outside the sandbox?", Some(command.clone())),
        RequestKind::Read { path } => (
            "Read this?",
            Some(debil_core::diff::display_path(path, cwd)),
        ),
        RequestKind::Link { url } => ("Open this page?", Some(url.clone())),
        RequestKind::Edit { .. } => ("Change files?", None),
        RequestKind::Plan { .. } => ("The plan is ready", None),
        RequestKind::Questions { .. } => ("Has a question", None),
        RequestKind::Other { .. } => ("Asks for permission", None),
    };
    let fits = |text: &String| {
        request.options.is_empty() && text.chars().count() <= SHORT && text.lines().count() <= LINES
    };
    (what, text.filter(fits))
}

/// The text of a request that can be answered without opening the session.
pub fn short(request: &Request, cwd: &Path) -> Option<String> {
    asked(request, cwd).1
}

impl Shell {
    pub fn need_card(&self, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let session = self.model.read(cx).session(id)?;
        let on = self.shown().iter().any(|i| i == id);
        let request = session.requests.first();
        let (what, text) = match request {
            Some(request) => asked(request, &session.meta.cwd),
            None => ("Stopped with an error", None),
        };
        let detail = match (request, &session.meta.last_end) {
            _ if on => None,
            (Some(request), _) if text.is_none() => Some(visible(match &request.kind {
                RequestKind::Questions { questions } => {
                    questions.first().map_or(&request.title, |q| &q.text)
                }
                RequestKind::Edit { paths, .. } => paths.first().unwrap_or(&request.title),
                _ => &request.title,
            })),
            (None, Some(TurnEnd::Failed(error))) => Some(visible(error)),
            _ => None,
        };
        // Next to the session itself, the same buttons would stand there twice.
        let text = text.filter(|_| !on);
        let (title, place) = (
            visible(&session.title()),
            visible(&workspace_name(session.meta.project())),
        );
        let request_id = request.map(|r| r.id.clone());
        let open = {
            let id = id.to_owned();
            move |this: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
                this.open(Page::Sessions(vec![id.clone()]), window, cx)
            }
        };
        let answer = |answer: Answer| {
            let (id, request) = (id.to_owned(), request_id.clone().unwrap_or_default());
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.model.update(cx, |model, _| {
                    model.answer(&id, &request, answer.clone(), Remember::Once)
                });
            })
        };
        let buttons = if text.is_some() {
            h_flex()
                .gap(px(6.))
                .child(
                    solid(SharedString::from(format!("allow-{id}")), cx)
                        .small()
                        .label("Allow")
                        .on_click(answer(Answer::Allow { command: None })),
                )
                .child(
                    Button::new(SharedString::from(format!("reject-{id}")))
                        .small()
                        .outline()
                        .label("Reject")
                        .on_click(answer(Answer::Deny { feedback: None })),
                )
        } else {
            h_flex().child(
                Button::new(SharedString::from(format!("look-{id}")))
                    .small()
                    .outline()
                    .label(match request.map(|r| &r.kind) {
                        Some(RequestKind::Questions { .. }) => "Answer",
                        Some(RequestKind::Plan { .. }) => "Read the plan",
                        _ => "Look at it",
                    })
                    .on_click(cx.listener(open.clone())),
            )
        };
        let (shell, menu_id) = (cx.weak_entity(), id.to_owned());
        Some(
            v_flex()
                .id(SharedString::from(format!("need-{id}")))
                .role(Role::Group)
                .aria_label(format!("{title}: {what}"))
                .mb(px(6.))
                .p(px(10.))
                .gap(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(if on { p.orange } else { p.line })
                .bg(p.card)
                .hover(|style| style.border_color(p.orange))
                .child(
                    v_flex()
                        .child(div().truncate().font_medium().child(title))
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .text_size(crate::theme::scaled(12.))
                                .line_height(px(17.))
                                .child(div().flex_none().text_color(p.orange).child(what))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(p.faint)
                                        .child(format!("in {place}")),
                                ),
                        ),
                )
                .children(text.map(|text| {
                    div()
                        .px(px(7.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .bg(p.fill)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(crate::theme::scaled(12.))
                        .line_height(px(17.))
                        .child(visible(&text))
                }))
                .children(detail.map(|text| {
                    div()
                        .max_h(px(36.))
                        .overflow_hidden()
                        .text_size(crate::theme::scaled(12.5))
                        .line_height(px(18.))
                        .text_color(p.soft)
                        .child(text)
                }))
                .children((!on).then_some(buttons))
                .on_click(cx.listener(open))
                .context_menu(move |menu, window, cx| {
                    Self::session_menu(menu, shell.clone(), &menu_id, window, cx)
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(text: &str) -> Request {
        Request {
            id: "1".into(),
            item: None,
            title: String::new(),
            reason: String::new(),
            kind: RequestKind::Command {
                command: text.into(),
                cwd: "/".into(),
                editable: true,
            },
            options: vec![],
            must_ask: false,
        }
    }

    #[::core::prelude::v1::test]
    fn only_what_is_shown_whole_is_answered_in_the_list() {
        assert!(asked(&command("cargo test"), Path::new("/p")).1.is_some());
        assert!(
            asked(&command(&"x".repeat(200)), Path::new("/p"))
                .1
                .is_none()
        );
        assert!(
            asked(&command("a\nb\nc\nd\nrm -rf /"), Path::new("/p"))
                .1
                .is_none()
        );
    }
}
