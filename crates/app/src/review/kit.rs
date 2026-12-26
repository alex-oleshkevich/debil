//! Colours and small things the pane is made of.

use gpui_kit::component::h_flex;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::{
    Action, App, Div, Hsla, Keystroke, ParentElement as _, Pixels, SharedString, Styled as _, Window, div, px,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub editor: Hsla,
    pub panel: Hsla,
    pub hover: Hsla,
    pub line: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub add: Hsla,
    pub error: Hsla,
    pub modified: Hsla,
    pub cursor: Hsla,
    pub draft: Hsla,
    pub suggestion: Hsla,
}

impl Palette {
    pub fn of(cx: &App) -> Self {
        let p = crate::theme::palette(cx);
        Self {
            editor: p.page,
            panel: p.bar,
            hover: p.fill,
            line: p.line,
            text: p.text,
            muted: p.soft,
            faint: p.faint,
            accent: p.blue,
            add: p.green,
            error: p.red,
            modified: p.orange,
            cursor: p.blue.opacity(0.10),
            draft: p.orange.opacity(0.07),
            suggestion: p.green.opacity(0.12),
        }
    }
}

/// The size of the code in the diff.
pub fn code_size(window: &Window, cx: &App) -> Pixels {
    window.rem_size() * (f32::from(cx.theme().mono_font_size) / 16.)
}

pub fn key_text(action: &dyn Action, cx: &App) -> Option<SharedString> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let binding = keymap.bindings_for_action(action).next_back()?;
    let shown = binding.keystrokes().iter().map(|keystroke| {
        Kbd::format(&Keystroke {
            modifiers: *keystroke.modifiers(),
            key: keystroke.key().into(),
            key_char: None,
        })
    });
    Some(shown.collect::<Vec<_>>().join(" ").into())
}

/// What a button does, with its key.
pub fn hint(label: &str, action: &dyn Action, cx: &App) -> SharedString {
    match key_text(action, cx) {
        Some(keys) => format!("{label} ({keys})").into(),
        None => label.to_owned().into(),
    }
}

pub fn menu_row(label: &'static str, keys: Option<SharedString>, disabled: bool, cx: &App) -> Div {
    let palette = Palette::of(cx);
    h_flex()
        .w_full()
        .min_w(px(190.))
        .gap_4()
        .child(
            div()
                .flex_1()
                .when(disabled, |this| this.text_color(palette.faint))
                .child(label),
        )
        .children(keys.map(|keys| {
            div()
                .text_size(crate::theme::scaled(12.))
                .text_color(palette.faint)
                .child(keys)
        }))
}
