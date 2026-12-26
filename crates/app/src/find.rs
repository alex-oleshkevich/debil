//! A bar that looks for text in what is not an editor: a page, or the changes.

use crate::theme::palette;
use crate::ui::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex};
use gpui_kit::*;

pub enum FindEvent {
    /// Other text is looked for.
    Typed,
    /// Another one of the places is looked at.
    Moved,
    Closed,
}

pub struct FindBar {
    input: Entity<InputState>,
    typed: String,
    /// How many places there are, and the one that is looked at.
    count: usize,
    at: usize,
    _typed: Subscription,
}

impl EventEmitter<FindEvent> for FindBar {}

impl FindBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        let typed = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            // Enter counts as a change as well, although the text stays the same.
            InputEvent::Change if this.text(cx) != this.typed => {
                this.typed = this.text(cx);
                cx.emit(FindEvent::Typed);
            }
            InputEvent::PressEnter { shift, .. } => this.step(!shift, cx),
            _ => {}
        });
        Self {
            input,
            typed: String::new(),
            count: 0,
            at: 0,
            _typed: typed,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.focus_handle(cx).focus(window, cx);
    }

    pub fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    #[cfg(all(test, feature = "driver"))]
    pub fn count(&self) -> usize {
        self.count
    }

    pub fn at(&self) -> usize {
        self.at
    }

    /// `first` starts over with the first place.
    pub fn found(&mut self, count: usize, first: bool, cx: &mut Context<Self>) {
        let at = if first { 0 } else { self.at };
        (self.count, self.at) = (count, at.min(count.saturating_sub(1)));
        cx.notify();
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.count > 0 {
            let step = if forward { 1 } else { self.count - 1 };
            self.at = (self.at + step) % self.count;
            cx.emit(FindEvent::Moved);
            cx.notify();
        }
    }
}

impl Render for FindBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let count = match (self.text(cx).is_empty(), self.count) {
            (true, _) => String::new(),
            (_, 0) => "Not found".into(),
            (_, count) => format!("{} of {count}", self.at + 1),
        };
        let step = |id: &'static str, icon, tooltip, forward| {
            quiet(id, cx)
                .xsmall()
                .icon(icon)
                .tooltip(tooltip)
                .disabled(self.count == 0)
                .on_click(cx.listener(move |this, _, _, cx| this.step(forward, cx)))
        };
        h_flex()
            .flex_none()
            .w_full()
            .px_3()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(p.line)
            .font_family(cx.theme().font_family.clone())
            .on_action(cx.listener(|_, _: &Escape, _, cx| cx.emit(FindEvent::Closed)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.input).small().aria_label("Find")),
            )
            .child(
                div()
                    .flex_none()
                    .px_1()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(p.soft)
                    .child(count),
            )
            .child(step(
                "find-before",
                IconName::ChevronUp,
                "The one before",
                false,
            ))
            .child(step(
                "find-after",
                IconName::ChevronDown,
                "The next one",
                true,
            ))
            .child(
                quiet("find-close", cx)
                    .xsmall()
                    .icon(IconName::X)
                    .tooltip("Close")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(FindEvent::Closed))),
            )
    }
}
