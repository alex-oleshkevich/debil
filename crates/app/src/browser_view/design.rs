//! The panel of Design Mode: how the picked element looks, and what was changed so far.

use crate::model::Model;
use crate::theme::{palette, scaled};
use crate::ui::*;
use debil_core::browser::{Draft, PROPERTIES, Step};
use gpui_kit::assets::IconName;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::VecDeque;

pub enum DesignEvent {
    /// The changes should go into the message.
    Send,
    Close,
}

pub struct DesignPanel {
    model: Entity<Model>,
    /// The tab the element is in.
    pub tab: String,
    pub draft: Draft,
    text: Entity<TextareaState>,
    /// One for each of `PROPERTIES`.
    fields: Vec<Entity<InputState>>,
    /// For the text and for what is behind it.
    colors: [Entity<ColorPickerState>; 2],
    /// Why the last change was not made.
    error: Option<String>,
    /// The page does one after the other.
    queue: VecDeque<Step>,
    working: bool,
    /// What the page is at.
    doing: Option<Step>,
    /// The changes go into the message once all of them are made.
    sending: bool,
    /// How many steps wait after which the fields are about something else.
    turning: usize,
    /// Even a field somebody is in gets what the page says.
    refill: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DesignEvent> for DesignPanel {}

const COLORS: [&str; 2] = ["color", "background-color"];

impl DesignPanel {
    pub fn new(
        model: Entity<Model>,
        tab: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 5));
        let fields = PROPERTIES.map(|_| cx.new(|cx| InputState::new(window, cx)));
        let colors = COLORS.map(|_| cx.new(|cx| ColorPickerState::new(window, cx)));
        let mut subscriptions = vec![cx.subscribe_in(
            &text,
            window,
            |this, input, event: &InputEvent, _, cx| {
                // It is seen on the page while it is written.
                let text = input.read(cx).value().to_string();
                let look = this.draft.look.as_ref().and_then(|look| look.text.as_ref());
                // Otherwise it was filled in, not written.
                let asked = this.asked("text").or(look.map(String::as_str));
                if matches!(event, InputEvent::Change)
                    && this.turning == 0
                    && asked.is_some_and(|old| old != text)
                {
                    this.step(Step::Set("text".into(), text), cx);
                }
            },
        )];
        for (name, field) in PROPERTIES.iter().zip(&fields) {
            let taken = |this: &mut Self, input: &Entity<InputState>, event: &InputEvent, _: &mut Window, cx: &mut Context<Self>| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.take(name, input, cx);
                }
            };
            subscriptions.push(cx.subscribe_in(field, window, taken));
        }
        for (name, state) in COLORS.iter().zip(&colors) {
            let taken = |this: &mut Self, _: &Entity<ColorPickerState>, event: &ColorPickerEvent, _: &mut Window, cx: &mut Context<Self>| {
                let look = this.draft.look.as_ref();
                let shown = look.map(|look| look.style(name));
                let old = this.asked(name).or(shown).and_then(color_of).map(css);
                if let ColorPickerEvent::Change(Some(color)) = event
                    && look.is_some()
                    && this.turning == 0
                    && old != Some(css(*color))
                {
                    this.step(Step::Set((*name).into(), css(*color)), cx);
                }
            };
            subscriptions.push(cx.subscribe_in(state, window, taken));
        }
        Self {
            model,
            tab,
            draft: Draft::default(),
            text,
            fields: fields.into(),
            colors,
            error: None,
            queue: VecDeque::new(),
            working: false,
            doing: None,
            sending: false,
            turning: 0,
            refill: false,
            _subscriptions: subscriptions,
        }
    }

    /// Uses what is written in a field, if it is something new.
    fn take(&mut self, name: &str, input: &Entity<InputState>, cx: &mut Context<Self>) {
        let value = input.read(cx).value().trim().to_owned();
        let Some(look) = self.draft.look.as_ref().filter(|_| self.turning == 0) else {
            return;
        };
        if self.asked(name).unwrap_or(look.style(name)) != value {
            self.step(Step::Set(name.into(), value), cx);
        }
    }

    /// The value the page is about to get.
    fn asked(&self, name: &str) -> Option<&str> {
        self.queue.iter().rev().chain(&self.doing).find_map(|step| match step {
            Step::Set(of, value) if of == name => Some(value.as_str()),
            _ => None,
        })
    }

    /// Also what is written in a field and not used yet goes along.
    fn send(&mut self, cx: &mut Context<Self>) {
        for (name, field) in PROPERTIES.iter().zip(self.fields.clone()) {
            self.take(name, &field, cx);
        }
        self.sending = true;
        self.next(cx);
    }

    pub fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        if matches!(step, Step::At(..) | Step::Out) {
            // What is written but not used yet belongs to the element before.
            for (name, field) in PROPERTIES.iter().zip(self.fields.clone()) {
                self.take(name, &field, cx);
            }
        }
        self.turning += usize::from(turns(&step));
        // Only the last word of what is being typed matters, and one look is enough.
        match (self.queue.back(), &step) {
            (Some(Step::Set(a, _)), Step::Set(b, _)) if a == b => {
                self.queue.pop_back();
            }
            (Some(_), Step::Look) => return,
            _ => {}
        }
        self.queue.push_back(step);
        self.next(cx);
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        let Some(step) = self.queue.pop_front() else {
            if std::mem::take(&mut self.sending)
                && self.error.is_none()
                && !self.draft.changes.is_empty()
            {
                cx.emit(DesignEvent::Send);
            }
            return;
        };
        self.doing = Some(step.clone());
        self.working = true;
        let (id, look, turned) = (self.tab.clone(), step == Step::Look, turns(&step));
        let done = self.model.update(cx, |model, cx| {
            model.try_browse(cx, move |hub| async move { hub.design(&id, step).await })
        });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            let _ = this.update(cx, |this, cx| {
                this.working = false;
                this.doing = None;
                this.turning -= usize::from(turned);
                this.refill |= turned;
                match done {
                    Ok(draft) => {
                        if !look {
                            this.error = None;
                        }
                        this.draft = draft;
                    }
                    // A page on its way to another one has nothing to look at.
                    Err(_) if look => {}
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
                this.next(cx);
            });
        })
        .detach();
    }

    /// Writes into the fields what the page says, except where somebody is writing.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let refill = std::mem::take(&mut self.refill);
        let look = self.draft.look.clone().unwrap_or_default();
        let set = |input: &Entity<InputState>, value: &str, window: &mut Window, cx: &mut Context<Self>| {
            let state = input.read(cx);
            if state.value() != value && (refill || !state.focus_handle(cx).is_focused(window)) {
                let value = value.to_owned();
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            }
        };
        let words = look.text.clone().unwrap_or_default();
        let text = self.text.read(cx);
        if text.value() != words && (refill || !text.focus_handle(cx).is_focused(window)) {
            self.text.clone().update(cx, |text, cx| text.set_value(words, window, cx));
        }
        for (n, field) in self.fields.clone().iter().enumerate() {
            set(field, look.styles.get(n).map_or("", String::as_str), window, cx);
        }
        for (name, state) in COLORS.iter().zip(self.colors.clone()) {
            let color = color_of(look.style(name));
            let shown = state.read(cx).value();
            if shown.map(css) != color.map(css) && !state.read(cx).is_open() {
                state.update(cx, |state, cx| match color {
                    Some(color) => state.set_value(color, window, cx),
                    None => state.clear_value(window, cx),
                });
            }
        }
    }

    fn field(&self, name: &'static str, label: &'static str, cx: &mut Context<Self>) -> Div {
        let at = PROPERTIES.iter().position(|p| *p == name).unwrap_or(0);
        let input = self.fields[at].clone();
        let p = palette(cx);
        let changed = self.changed(name);
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .w(px(64.))
                    .truncate()
                    .text_size(scaled(12.))
                    .text_color(if changed { p.blue } else { p.soft })
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    // Numbers go up and down, as in the tools of a browser.
                    .capture_key_down(cx.listener({
                        let input = input.clone();
                        move |this, event: &KeyDownEvent, window, cx| {
                            let by = match event.keystroke.key.as_str() {
                                "up" => 1.,
                                "down" => -1.,
                                _ => return,
                            };
                            let by = if event.keystroke.modifiers.shift { by * 10. } else { by };
                            let value = input.read(cx).value();
                            if let Some(value) = stepped(&value, by, name) {
                                cx.stop_propagation();
                                let text = value.clone();
                                input.update(cx, |input, cx| input.set_value(text, window, cx));
                                this.step(Step::Set(name.into(), value), cx);
                            }
                        }
                    }))
                    .child(Input::new(&input).xsmall().aria_label(name)),
            )
    }

    fn changed(&self, name: &str) -> bool {
        let here = self.draft.look.as_ref().map(|look| &look.selector);
        let mut changes = self.draft.changes.iter();
        changes.any(|change| change.name == name && Some(&change.selector) == here)
    }

    fn color(&self, n: usize, label: &'static str, cx: &mut Context<Self>) -> Div {
        self.field(COLORS[n], label, cx).child(
            ColorPicker::new(&self.colors[n])
                .small()
                .accessibility_label(label),
        )
    }

    /// Four fields around something, such as `padding`.
    fn sides(&self, names: [&'static str; 4], cx: &mut Context<Self>) -> [Div; 2] {
        let [top, right, bottom, left] = names;
        [
            h_flex()
                .gap_3()
                .child(self.field(top, "Top", cx))
                .child(self.field(bottom, "Bottom", cx)),
            h_flex()
                .gap_3()
                .child(self.field(left, "Left", cx))
                .child(self.field(right, "Right", cx)),
        ]
    }

    /// What was changed so far, each with a way back.
    fn changes(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        let rows = self.draft.changes.iter().enumerate().map(|(n, change)| {
            h_flex()
                .gap_2()
                .text_size(scaled(12.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_color(p.soft)
                                .child(visible(short(&change.selector))),
                        )
                        .child(div().truncate().child(visible(&format!(
                            "{}: {} → {}",
                            change.name, change.before, change.after
                        )))),
                )
                .child(
                    quiet(("undo-change", n), cx)
                        .xsmall()
                        .icon(IconName::Undo2)
                        .tooltip("Undo this change")
                        .disabled(self.turning > 0 || self.working || !self.queue.is_empty())
                        .on_click(cx.listener(move |this, _, _, cx| this.step(Step::Undo(n), cx))),
                )
                .into_any_element()
        });
        rows.collect()
    }
}

/// Whether the fields show something else after it.
fn turns(step: &Step) -> bool {
    !matches!(step, Step::Set(..) | Step::Look)
}

/// The last word of a selector, which is the element itself.
pub fn short(selector: &str) -> &str {
    selector.rsplit(" > ").next().unwrap_or(selector)
}

/// `rgb(1, 2, 3)` or `rgba(1, 2, 3, 0.5)`, as a browser writes most colours.
fn color_of(text: &str) -> Option<Hsla> {
    let inner = text.strip_prefix("rgba(").or(text.strip_prefix("rgb("))?;
    let parts: Option<Vec<f32>> = inner
        .strip_suffix(')')?
        .split([',', ' ', '/'])
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().ok())
        .collect();
    let parts = parts?;
    let part = |n: usize| parts.get(n).map(|value| value / 255.);
    Some(Hsla::from(Rgba {
        r: part(0)?,
        g: part(1)?,
        b: part(2)?,
        a: parts.get(3).copied().unwrap_or(1.),
    }))
}

fn css(color: Hsla) -> String {
    let color = Rgba::from(color);
    let byte = |part: f32| (part * 255.).round() as u8;
    let (r, g, b) = (byte(color.r), byte(color.g), byte(color.b));
    match (color.a * 100.).round() as u32 {
        100.. => format!("rgb({r}, {g}, {b})"),
        part => format!("rgba({r}, {g}, {b}, {})", part as f32 / 100.),
    }
}

/// A number with its unit, a step up or down. None if there is no number.
fn stepped(value: &str, by: f64, name: &str) -> Option<String> {
    let value = value.trim();
    let end = value
        .char_indices()
        .find(|(n, c)| !(c.is_ascii_digit() || *c == '.' || *c == '-' && *n == 0))
        .map_or(value.len(), |(n, _)| n);
    let (number, unit) = value.split_at(end);
    let number: f64 = number.parse().ok()?;
    let by = match name {
        "opacity" => by / 10.,
        "font-weight" => by * 100.,
        _ => by,
    };
    let next = number + by;
    // Only what is outside may be less than nothing.
    let next = match name {
        "opacity" => next.clamp(0., 1.),
        "font-weight" => next.clamp(100., 900.),
        name if name.starts_with("margin") || name == "letter-spacing" => next,
        _ => next.max(0.),
    };
    let unit = match (name, unit) {
        ("opacity" | "font-weight", _) => "",
        (_, "") => "px",
        (_, unit) => unit,
    };
    Some(format!("{}{unit}", (next * 100.).round() / 100.))
}

impl Render for DesignPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fill(window, cx);
        let p = palette(cx);
        let look = self.draft.look.clone();
        let none = self.draft.changes.is_empty();
        let mut fields = PROPERTIES.iter().zip(&self.fields);
        let written = look.as_ref().is_some_and(|look| {
            fields.any(|(name, field)| field.read(cx).value().trim() != look.style(name))
        });
        let title = |text: &'static str| {
            div()
                .pt_2()
                .text_size(scaled(12.))
                .font_weight(FontWeight::MEDIUM)
                .child(text)
        };
        let header = h_flex()
            .flex_none()
            .h(px(36.))
            .pl_3()
            .pr_1()
            .gap_1()
            .border_b_1()
            .border_color(p.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(match &look {
                        Some(look) => visible(short(&look.selector)),
                        None => "Design".into(),
                    }),
            )
            .child(
                quiet("design-out", cx)
                    .xsmall()
                    .icon(IconName::CornerLeftUp)
                    .tooltip("Take the element around it")
                    .disabled(!look.as_ref().is_some_and(|look| look.inside))
                    .on_click(cx.listener(|this, _, _, cx| this.step(Step::Out, cx))),
            )
            .child(
                quiet("design-close", cx)
                    .xsmall()
                    .icon(IconName::X)
                    .tooltip("Leave Design Mode")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DesignEvent::Close))),
            );
        let body = look.map(|look| {
            let component = look.components.join(" > ");
            v_flex()
                .gap_1()
                .when(!component.is_empty(), |this| {
                    this.child(
                        div()
                            .truncate()
                            .text_size(scaled(12.))
                            .text_color(p.soft)
                            .child(visible(&component)),
                    )
                })
                .when(look.text.is_some(), |this| {
                    this.child(title("Text"))
                        .child(Textarea::new(&self.text).small().aria_label("Text"))
                })
                .child(title("Font"))
                .child(self.field("font-family", "Family", cx))
                .child(
                    h_flex()
                        .gap_3()
                        .child(self.field("font-size", "Size", cx))
                        .child(self.field("font-weight", "Weight", cx)),
                )
                .child(
                    h_flex()
                        .gap_3()
                        .child(self.field("line-height", "Line", cx))
                        .child(self.field("letter-spacing", "Letters", cx)),
                )
                .child(self.field("text-align", "Align", cx))
                .child(title("Colours"))
                .child(self.color(0, "Text", cx))
                .child(self.color(1, "Behind", cx))
                .child(title("Padding"))
                .children(self.sides(
                    ["padding-top", "padding-right", "padding-bottom", "padding-left"],
                    cx,
                ))
                .child(title("Margin"))
                .children(self.sides(
                    ["margin-top", "margin-right", "margin-bottom", "margin-left"],
                    cx,
                ))
                .child(title("Box"))
                .child(
                    h_flex()
                        .gap_3()
                        .child(self.field("width", "Width", cx))
                        .child(self.field("height", "Height", cx)),
                )
                .child(
                    h_flex()
                        .gap_3()
                        .child(self.field("border-radius", "Corners", cx))
                        .child(self.field("gap", "Gap", cx)),
                )
                .child(self.field("opacity", "Opacity", cx))
        });
        let empty = body.is_none().then(|| {
            div()
                .py_3()
                .text_color(p.soft)
                .child("Click an element on the page to change its text, colours, spacing and font. Only the open page changes until you send it to the agent.")
        });
        let changes = self.changes(cx);
        v_flex()
            .size_full()
            .bg(p.card)
            .child(header)
            .child(
                v_flex()
                    .id("design-fields")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_3()
                    .pb_3()
                    .children(empty)
                    .children(body)
                    .when(!changes.is_empty(), |this| {
                        this.child(title("Changes")).children(changes)
                    }),
            )
            .children(self.error.clone().map(|error| {
                div()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .text_size(scaled(12.))
                    .text_color(p.red)
                    .child(visible(&error))
            }))
            .child(
                h_flex()
                    .flex_none()
                    .p_2()
                    .gap_2()
                    .justify_end()
                    .border_t_1()
                    .border_color(p.line)
                    .child(
                        quiet("design-reset", cx)
                            .small()
                            .label("Undo all")
                            .disabled(none)
                            .on_click(cx.listener(|this, _, _, cx| this.step(Step::UndoAll, cx))),
                    )
                    .child(
                        solid("design-send", cx)
                            .label("Add to message")
                            .disabled(none && !written)
                            .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn numbers_step_with_their_unit() {
        let step = |value: &str, by: f64, name: &str| stepped(value, by, name);
        assert_eq!(step("16px", 1., "font-size").unwrap(), "17px");
        assert_eq!(step("1.5em", -1., "gap").unwrap(), "0.5em");
        assert_eq!(step("0px", -1., "padding-top").unwrap(), "0px");
        assert_eq!(step("0px", -10., "margin-top").unwrap(), "-10px");
        assert_eq!(step("400", 1., "font-weight").unwrap(), "500");
        assert_eq!(step("1", 1., "opacity").unwrap(), "1");
        assert_eq!(step("1", -1., "opacity").unwrap(), "0.9");
        assert_eq!(step("normal", 1., "line-height"), None);
    }

    #[::core::prelude::v1::test]
    fn colours_survive_the_way_there_and_back() {
        for text in ["rgb(255, 0, 10)", "rgba(0, 0, 0, 0)", "rgba(1, 2, 3, 0.5)"] {
            assert_eq!(css(color_of(text).unwrap()), text);
        }
        assert_eq!(color_of("oklch(0.7 0.1 20)"), None);
    }
}
