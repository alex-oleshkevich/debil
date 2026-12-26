//! Step by step through what the agent did, live or back in time.

use crate::model::Model;
use crate::session_view::{cut_middle, sentence};
use crate::theme::palette;
use crate::ui::*;
use debil_core::event::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub struct Progress {
    id: String,
    model: Entity<Model>,
    /// The step on screen; `None` follows the newest.
    at: Option<usize>,
    slider: Entity<SliderState>,
    steps: usize,
    _subscriptions: Vec<Subscription>,
}

impl Progress {
    pub fn new(id: String, model: Entity<Model>, cx: &mut Context<Self>) -> Self {
        let slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(1.));
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe(&model, |_, _, _, cx| cx.notify()),
            cx.subscribe(&slider, |this, _, event: &SliderEvent, cx| {
                if let SliderEvent::Change(value) = event {
                    this.go(value.end() as usize, cx);
                }
            }),
        ];
        Self {
            id,
            model,
            at: None,
            slider,
            steps: 0,
            _subscriptions: subscriptions,
        }
    }

    fn go(&mut self, step: usize, cx: &mut Context<Self>) {
        self.at = (step + 1 < self.steps).then_some(step);
        cx.notify();
    }

    /// The places of what is worth looking at, in the conversation.
    fn list(&self, cx: &App) -> Vec<usize> {
        let Some(session) = self.model.read(cx).session(&self.id) else {
            return vec![];
        };
        let shown = |item: &Item| match &item.body {
            Body::Tool(_) => true,
            Body::Thought { text } | Body::Assistant { text } => !text.trim().is_empty(),
            Body::User(_) => true,
            Body::Notice { .. } => false,
        };
        let items = session.items.iter().enumerate();
        items
            .filter(|(_, item)| shown(item))
            .map(|(n, _)| n)
            .collect()
    }
}

fn clock(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let time = debil_core::automation::local(ms / 1000);
    time.format("%H:%M:%S").to_string()
}

impl Render for Progress {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.list(cx);
        let p = palette(cx);
        if list.is_empty() {
            return blank(
                IconName::TextSearch,
                "Nothing yet",
                "Every step the agent takes can be looked at here, also while it works.",
                cx,
            )
            .into_any_element();
        }
        let last = list.len() - 1;
        let at = self.at.unwrap_or(last).min(last);
        if self.steps != list.len() || self.slider.read(cx).value().end() as usize != at {
            self.steps = list.len();
            self.slider.update(cx, |slider, cx| {
                slider.set_max((last as f32).max(1.), window, cx);
                slider.set_value(at as f32, window, cx);
            });
        }
        let session = self.model.read(cx).session(&self.id);
        let Some(item) = session.map(|s| s.items[list[at]].clone()) else {
            return div().into_any_element();
        };
        let item = &item;
        let mono = cx.theme().mono_font_family.clone();
        let (icon, title, body) = match &item.body {
            Body::User(prompt) => (
                IconName::User,
                "You wrote".to_string(),
                markdown("progress-text", prompt.text.clone()).into_any_element(),
            ),
            Body::Assistant { text } => (
                IconName::MessageSquare,
                "The agent wrote".into(),
                markdown("progress-text", text.clone()).into_any_element(),
            ),
            Body::Thought { text } => (
                IconName::Brain,
                "The agent thought".into(),
                markdown("progress-text", text.clone()).into_any_element(),
            ),
            Body::Tool(tool) => {
                let mut parts = Vec::new();
                if tool.tool == ToolKind::Execute {
                    parts.push(format!("$ {}", tool.title));
                } else if tool.diff.is_empty() && !tool.input.is_null() {
                    parts.push(serde_json::to_string_pretty(&tool.input).unwrap_or_default());
                }
                parts.push(cut_middle(&tool.output, 40_000));
                let text = visible(parts.join("\n\n").trim());
                let body = v_flex()
                    .font_family(mono)
                    .text_size(crate::theme::scaled(12.5))
                    .when(!tool.diff.is_empty(), |this| {
                        this.child(diff_lines(&tool.diff, 2000, cx))
                    })
                    .child(SharedString::from(text));
                let icon = match tool.tool {
                    ToolKind::Execute => IconName::SquareTerminal,
                    ToolKind::Edit => IconName::FilePen,
                    ToolKind::Read => IconName::FileText,
                    ToolKind::Search => IconName::Search,
                    ToolKind::Fetch => IconName::Globe,
                    ToolKind::Agent => IconName::Bot,
                    ToolKind::Other => IconName::Wrench,
                };
                (icon, sentence(tool), body.into_any_element())
            }
            Body::Notice { text, .. } => (IconName::Info, visible(text), div().into_any_element()),
        };
        let live = self.at.is_none();
        v_flex()
            .size_full()
            .p_3()
            .gap_3()
            .child(
                card(cx)
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .flex_none()
                            .h(px(40.))
                            .px_3()
                            .gap_2()
                            .border_b_1()
                            .border_color(p.line)
                            .child(Icon::new(icon).small().text_color(p.soft))
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(crate::theme::scaled(13.))
                                    .text_color(p.faint)
                                    .child(clock(item.started)),
                            ),
                    )
                    .child(
                        div()
                            .id(("progress-body", at))
                            .flex_1()
                            .min_h_0()
                            .overflow_scroll()
                            .p_3()
                            .child(body),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(
                        quiet("previous", cx)
                            .icon(IconName::ArrowLeft)
                            .tooltip("Previous step")
                            .disabled(at == 0)
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.go(at.saturating_sub(1), cx)
                                }),
                            ),
                    )
                    .child(
                        quiet("next", cx)
                            .icon(IconName::ArrowRight)
                            .tooltip("Next step")
                            .disabled(at == last)
                            .on_click(cx.listener(move |this, _, _, cx| this.go(at + 1, cx))),
                    )
                    .child(div().flex_1().pr_3().child(Slider::new(&self.slider)))
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(p.soft)
                            .child(format!("{} of {}", at + 1, list.len())),
                    )
                    .child(
                        quiet("live", cx)
                            .label(if live { "Live" } else { "Go to live" })
                            .icon(dot_icon(live, p.green, p.faint))
                            .disabled(live)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.at = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

fn dot_icon(on: bool, live: Hsla, past: Hsla) -> Icon {
    Icon::new(IconName::CircleDot).text_color(if on { live } else { past })
}
