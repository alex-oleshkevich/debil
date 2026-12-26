//! What a breakpoint does: the menu beside the line numbers, and the dialog.

use super::{EditPoint, SwitchPoint, TogglePoint};
use crate::theme::palette;
use crate::ui::visible;
use debil_core::debug::{Hub, Point};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

pub fn gutter_menu(menu: NativeMenu, point: Option<&Point>) -> NativeMenu {
    let Some(point) = point else {
        return menu
            .menu("Add breakpoint", Box::new(TogglePoint))
            .menu("Add one with a condition or a message…", Box::new(EditPoint));
    };
    let switch = if point.off { "Turn on" } else { "Turn off" };
    menu.menu("Condition or message…", Box::new(EditPoint))
        .menu(switch, Box::new(SwitchPoint))
        .separator()
        .menu("Remove breakpoint", Box::new(TogglePoint))
}

/// What there is to say about a point, in a few words.
pub fn about(point: &Point) -> String {
    let mut parts = Vec::new();
    if !point.message.is_empty() {
        parts.push(format!("prints “{}”", point.message));
    }
    if !point.condition.is_empty() {
        parts.push(format!("if {}", point.condition));
    }
    if !point.hits.is_empty() {
        parts.push(format!("times {}", point.hits));
    }
    visible(&parts.join(", "))
}

/// Asks what a breakpoint of a line does.
pub fn edit_point(hub: Arc<Hub>, file: PathBuf, line: u32, window: &mut Window, cx: &mut App) {
    let points = hub.points(&file);
    let old = points.into_iter().find(|p| p.line == line);
    let old = old.unwrap_or(Point {
        line,
        ..Point::default()
    });
    let mut field = |value: &str, hint: &'static str| {
        let value = value.to_owned();
        cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value))
    };
    let condition = field(&old.condition, "total > 100");
    let hits = field(&old.hits, "5, or >= 5");
    let message = field(&old.message, "total is {total}");
    let first = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            condition.focus_handle(cx).focus(window, cx);
        }
        let done = {
            let (hub, file, off) = (hub.clone(), file.clone(), old.off);
            let fields = [condition.clone(), hits.clone(), message.clone()];
            Rc::new(move |cx: &App| {
                let [condition, hits, message] =
                    fields.clone().map(|f| f.read(cx).value().trim().to_owned());
                let mut points = hub.points(&file);
                points.retain(|p| p.line != line);
                points.push(Point {
                    line,
                    off,
                    condition,
                    hits,
                    message,
                    agent: false,
                });
                hub.set_points(&file, points);
            })
        };
        let soft = palette(cx).soft;
        let part = |label: &'static str, about: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(div().text_sm().child(label))
                .child(Input::new(input).aria_label(label))
                .child(div().text_xs().text_color(soft).child(about))
        };
        let (on_ok, on_click) = (done.clone(), done);
        dialog
            .title(format!("Breakpoint in line {line}"))
            .w(px(460.))
            .child(
                v_flex()
                    .gap_3()
                    .child(part(
                        "Stop only if",
                        "An expression in the language of the program.",
                        &condition,
                    ))
                    .child(part(
                        "Stop only at this pass",
                        "Counts how often the line is reached.",
                        &hits,
                    ))
                    .child(part(
                        "Print this and do not stop",
                        "What is in braces is worked out. It appears in the console.",
                        &message,
                    )),
            )
            .on_ok(move |_, _, cx| {
                on_ok(cx);
                true
            })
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
                    .child(Button::new("ok").primary().label("Save").on_click(
                        move |_, window, cx| {
                            on_click(cx);
                            window.close_dialog(cx);
                        },
                    )),
            )
    });
}
