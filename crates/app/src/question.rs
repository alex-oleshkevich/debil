//! A question with one line for the answer, in a dialog.

use crate::theme::palette;
use crate::*;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct Question {
    title: SharedString,
    placeholder: &'static str,
    ok: &'static str,
    value: String,
    marked: usize,
    #[allow(clippy::type_complexity)]
    wrong: Rc<dyn Fn(&str) -> Option<String>>,
}

impl Question {
    pub fn new(title: impl Into<SharedString>, placeholder: &'static str, ok: &'static str) -> Self {
        Self {
            title: title.into(),
            placeholder,
            ok,
            value: String::new(),
            marked: 0,
            wrong: Rc::new(|_| None),
        }
    }

    /// What is there already. It is marked, so typing replaces it.
    pub fn value(mut self, value: String) -> Self {
        (self.marked, self.value) = (value.len(), value);
        self
    }

    /// Like `value`, but the ending of the file is not marked.
    pub fn file(self, name: String) -> Self {
        let end = name.rfind('.').filter(|at| *at > 0);
        let marked = end.unwrap_or(name.len());
        Self {
            marked,
            ..self.value(name)
        }
    }

    /// Says what is wrong with an answer. The dialog stays open and shows it.
    pub fn check(mut self, wrong: impl Fn(&str) -> Option<String> + 'static) -> Self {
        self.wrong = Rc::new(wrong);
        self
    }

    pub fn ask(
        self,
        window: &mut Window,
        cx: &mut App,
        done: impl Fn(String, &mut Window, &mut App) + 'static,
    ) {
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .placeholder(self.placeholder)
                .default_value(self.value);
            input.set_selected_range(0..self.marked, cx);
            input
        });
        let done = Rc::new(done);
        let first = Cell::new(true);
        // The answer that was refused, and why.
        let refused: Rc<RefCell<Option<(String, String)>>> = Rc::default();
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let now = input.read(cx).value().trim().to_owned();
            let why = refused.borrow().clone().filter(|(text, _)| *text == now);
            let (done, read) = (done.clone(), input.clone());
            let (wrong, refuse) = (self.wrong.clone(), refused.clone());
            let ok = Rc::new(move |window: &mut Window, cx: &mut App| {
                let text = read.read(cx).value().trim().to_owned();
                if text.is_empty() {
                    return false;
                }
                if let Some(why) = wrong(&text) {
                    *refuse.borrow_mut() = Some((text, why));
                    window.refresh();
                    return false;
                }
                // After the dialog is gone, so that `done` may open another one.
                let done = done.clone();
                window.defer(cx, move |window, cx| done(text, window, cx));
                true
            });
            let (on_ok, on_click) = (ok.clone(), ok);
            let red = palette(cx).red;
            dialog
                .title(self.title.clone())
                .w(px(440.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(Input::new(&input).aria_label(self.title.clone()))
                        .when_some(why, |box_, (_, why)| {
                            box_.child(
                                div()
                                    .id("why")
                                    .role(Role::Alert)
                                    .aria_label(why.clone())
                                    .text_sm()
                                    .text_color(red)
                                    .child(why),
                            )
                        }),
                )
                .on_ok(move |_, window, cx| on_ok(window, cx))
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("ok").primary().label(self.ok).on_click(
                            move |_, window, cx| {
                                if on_click(window, cx) {
                                    window.close_dialog(cx);
                                }
                            },
                        )),
                )
        });
    }
}

/// A question that takes any answer.
pub fn prompt_text(
    title: impl Into<SharedString>,
    placeholder: &'static str,
    ok: &'static str,
    value: String,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let question = Question::new(title, placeholder, ok).value(value);
    question.ask(window, cx, done);
}

/// Why a typed path is not a folder on this computer.
pub fn no_folder(text: &str) -> Option<String> {
    let path = crate::home::typed_path(text);
    match path.canonicalize() {
        Ok(dir) if dir.is_dir() => None,
        Ok(_) => Some("This is a file. A folder is needed.".into()),
        Err(_) => Some(format!("There is no folder {}.", path.display())),
    }
}
