//! What stands between the lines: a comment that is being written, one that waits to be sent,
//! and a discussion of the pull request.

use super::drafts::{Place, PlacedDraft, PlacedThread, Segment, edited_note, location, segments};
use super::kit::{Palette, hint, menu_row};
use super::pane::{AddComment, CancelComment, CommentNow, ReviewPane};
use super::{Note, Thread};
use crate::theme::scaled;
use crate::ui::{markdown, quiet, solid, visible, visible_lines};
use debil_core::review::{Anchor as At, DraftId};
use gpui_kit::component::button::Button;
use gpui_kit::component::global_state::GlobalState;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

const CONTENT_MAX_WIDTH: f32 = 760.;
const PADDING_LEFT: f32 = 16.;
const PADDING_RIGHT: f32 = 12.;
const LINE_HEIGHT: f32 = 1.5;
// the kit pads an annotation by this many rems, and tints it
const KIT_PADDING: f32 = 0.75;
// one row shows less, and a whole note would be shaped for it every frame
const FIRST_LINE_CHARS: usize = 200;

#[derive(Clone, Copy)]
pub enum ComposerButtons {
    Local,
    Pull { blocked: Option<&'static str> },
    Field,
    Edit,
}

pub struct ThreadLook {
    pub open: bool,
    pub location: Option<SharedString>,
    // the thread's pending replies and edits, each with whether it is on its way
    pub drafts: Vec<(PlacedDraft, bool)>,
    pub composer: Option<ThreadComposer>,
    pub busy: bool,
}

// a new reply is the field in the thread's last row, an edited one stands among the drafts
pub struct ThreadComposer {
    // the note it edits, in whose place it stands
    pub note_id: Option<Arc<str>>,
    // that note's text when the edit began
    pub quote: Arc<str>,
    pub draft_id: Option<DraftId>,
    pub text: Entity<TextareaState>,
    pub scroll_in: Rc<Cell<bool>>,
    pub buttons: ComposerButtons,
}

/// Does something with the pane. The card can stand in the header of a file, which a click
/// would fold.
fn on_pane(
    pane: &WeakEntity<ReviewPane>,
    act: impl Fn(&mut ReviewPane, &mut Window, &mut Context<ReviewPane>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let pane = pane.clone();
    move |_, window, cx| {
        cx.stop_propagation();
        pane.update(cx, |pane, cx| act(pane, window, cx)).ok();
    }
}

pub fn draft_block(
    placed: &PlacedDraft,
    sending: bool,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let at = lost_line(&placed.draft.anchor, &placed.place);
    let content = draft_content(placed, sending, at, pane, cx);
    block(content, Palette::of(cx).draft, true, cx)
}

// without the block around it, for a reply inside its thread
pub fn draft_content(
    placed: &PlacedDraft,
    sending: bool,
    at: Option<SharedString>,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let palette = Palette::of(cx);
    let mono = cx.theme().mono_font_family.clone();
    let code = scaled(f32::from(cx.theme().mono_font_size));
    let draft_id = placed.draft.draft_id;
    let on_lines = placed.draft.anchor.place().is_some();
    let edit = quiet(("edit-draft", draft_id.0), cx)
        .xsmall()
        .label("Edit")
        .on_click(on_pane(&pane, move |pane, window, cx| {
            pane.edit_draft(draft_id, window, cx)
        }));
    let delete = quiet(("delete-draft", draft_id.0), cx)
        .xsmall()
        .label("Delete")
        .on_click(on_pane(&pane, move |pane, window, cx| {
            pane.delete_draft(draft_id, window, cx)
        }));
    let ask = quiet(("ask-draft", draft_id.0), cx)
        .xsmall()
        .label("Give to agent")
        .tooltip("Puts it into the message to the agent")
        .on_click(on_pane(&pane, move |pane, _, cx| pane.ask(draft_id, cx)));

    let (status, status_color) = match sending {
        true => ("Sending…", palette.muted),
        false => ("Pending", palette.modified),
    };
    let head = h_flex()
        .h(px(28.))
        .gap_2()
        .child(div().font_semibold().child("You"))
        .child(small(status).text_color(status_color))
        .children(at.map(|at| {
            small(at)
                .min_w_0()
                .truncate()
                .when(on_lines, |at| at.font_family(mono.clone()))
        }))
        .child(div().flex_1())
        .when(!sending, |head| {
            head.when(on_lines, |head| head.child(ask))
                .child(edit)
                .child(delete)
        });

    let parts = segments(&placed.draft.body).into_iter();
    let body = v_flex().pb(px(6.)).gap_1().children(parts.map(|segment| {
        let (text, change) = match &segment {
            Segment::Text(text) => (text, false),
            Segment::Suggestion(text) => (text, true),
        };
        let text = SharedString::from(visible_lines(text));
        div()
            .when(change, |this| {
                // an empty suggestion deletes its lines, and still has to show
                this.min_h(rems(1.75))
                    .px_2()
                    .py_1()
                    .rounded(px(3.))
                    .bg(palette.suggestion)
                    .font_family(mono.clone())
                    .text_size(code)
            })
            .child(text)
    }));

    v_flex()
        .id(("draft-block", draft_id.0))
        .max_w(px(CONTENT_MAX_WIDTH))
        .pl(px(PADDING_LEFT))
        .pr(px(PADDING_RIGHT))
        .child(head)
        .child(body)
        .test_support()
        .into_any_element()
}

// as the kit's buttons: a press neither takes the focus nor starts a text selection, whose end
// would give the focus to the diff
fn press_like_a_button(_: &MouseDownEvent, window: &mut Window, cx: &mut App) {
    window.prevent_default();
    GlobalState::suppress_text_selection(cx);
}

pub fn composer_block(
    text: &Entity<TextareaState>,
    scroll_in: Rc<Cell<bool>>,
    buttons: ComposerButtons,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let content = composer_content(text, scroll_in, buttons, pane, cx);
    block(content, Palette::of(cx).draft, false, cx)
}

// without the block around it, for an edited reply inside its thread
fn composer_content(
    text: &Entity<TextareaState>,
    scroll_in: Rc<Cell<bool>>,
    buttons: ComposerButtons,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> Div {
    if matches!(buttons, ComposerButtons::Field) {
        return div()
            .key_context("Reply")
            .relative()
            .w_full()
            // As high as the button that it takes the place of.
            .py(px(1.))
            .child(Textarea::new(text).aria_label("Answer").small())
            .child(autoscroll(scroll_in));
    }
    let (label, name) = match buttons {
        ComposerButtons::Pull { .. } => ("Add to review", "Comment"),
        ComposerButtons::Edit => ("Save", "Edit comment"),
        _ => ("Add comment", "Comment"),
    };
    let now = match buttons {
        ComposerButtons::Pull { blocked } => Some((
            "Comment now",
            blocked.map_or_else(|| hint("Send only this one", &CommentNow, cx), Into::into),
            blocked.is_some(),
        )),
        ComposerButtons::Local => Some((
            "Give to agent",
            hint("Put it into the message to the agent", &CommentNow, cx),
            false,
        )),
        _ => None,
    };
    let add = solid("add-comment", cx)
        .label(label)
        .tooltip(hint(label, &AddComment, cx))
        .on_click(on_pane(&pane, |pane, window, cx| pane.add_comment(window, cx)));
    let now = now.map(|(label, tip, blocked)| {
        Button::new("comment-now")
            .small()
            .outline()
            .label(label)
            .disabled(blocked)
            .tooltip(tip)
            .on_click(on_pane(&pane, |pane, window, cx| pane.comment_now(window, cx)))
    });
    let cancel = quiet("cancel-comment", cx)
        .small()
        .label("Cancel")
        .tooltip(hint("Cancel", &CancelComment, cx))
        .on_click(on_pane(&pane, |pane, window, cx| {
            pane.cancel_comment(window, cx)
        }));

    v_flex()
        .key_context("Composer")
        .relative()
        .max_w(px(CONTENT_MAX_WIDTH))
        .py_2()
        .pl(px(PADDING_LEFT))
        .pr(px(PADDING_RIGHT))
        .gap_2()
        .child(Textarea::new(text).aria_label(name))
        .child(h_flex().gap_1().child(add).children(now).child(cancel))
        .child(autoscroll(scroll_in))
}

// the list honors an autoscroll asked for in prepaint; asked once, the wheel still moves away
fn autoscroll(scroll_in: Rc<Cell<bool>>) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            if scroll_in.take() {
                window.request_autoscroll(bounds);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

// what stands away from where it was made says where it was
pub fn lost_line(anchor: &At, place: &Place) -> Option<SharedString> {
    let (At::Line { .. }, Place::File(_)) = (anchor, place) else {
        return None;
    };
    let whole = location(anchor);
    let name = whole.rsplit_once('/').map_or(&*whole, |(_, name)| name);
    Some(visible(name).into())
}

fn block(content: impl IntoElement, color: Hsla, padded: bool, cx: &App) -> AnyElement {
    let palette = Palette::of(cx);
    // the editor color under the translucent one hides the kit's tint
    div()
        .m(rems(-KIT_PADDING))
        .bg(palette.editor)
        .child(
            div()
                .when(padded, |this| this.py_2())
                .bg(color)
                .font_family(cx.theme().font_family.clone())
                .text_size(scaled(14.))
                .line_height(relative(LINE_HEIGHT))
                .text_color(palette.text)
                .child(content),
        )
        .into_any_element()
}

fn small(text: impl Into<SharedString>) -> Div {
    div().text_size(scaled(12.)).child(text.into())
}

pub fn thread_block(
    item: &PlacedThread,
    look: &ThreadLook,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let palette = Palette::of(cx);
    let mono = cx.theme().mono_font_family.clone();
    let thread = &item.thread;
    let first = &thread.notes[0];
    let resolved = thread.resolved;
    let open = !resolved || look.open || !look.drafts.is_empty() || look.composer.is_some();

    let location = look
        .location
        .clone()
        .map(|at| small(at).font_family(mono).text_color(palette.muted));
    let head_row = || {
        h_flex()
            .h(px(28.))
            .gap_2()
            .pl(px(PADDING_LEFT))
            .pr(px(PADDING_RIGHT))
            .max_w(px(CONTENT_MAX_WIDTH))
    };
    let head = if resolved {
        let who = author(first);
        let thread_id = thread.thread_id.clone();
        let row = head_row()
            .id(SharedString::from(format!("resolved-{thread_id}")))
            .role(Role::Button)
            .aria_label(format!("Resolved discussion by {who}"))
            .aria_expanded(open)
            .tab_index(0)
            .on_any_mouse_down(press_like_a_button)
            .focus_visible(move |row| row.bg(palette.hover))
            .hover(|row| row.bg(palette.hover))
            .child(div().flex_none().font_semibold().child(who))
            .children(location)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(palette.muted)
                    .child(first_line(&first.shown)),
            )
            .child(small("Resolved").flex_none().text_color(palette.muted))
            .on_click(on_pane(&pane, move |pane, _, cx| {
                pane.toggle_thread(&thread_id, cx)
            }))
            .test_support();
        Some(row.into_any_element())
    } else {
        location.map(|location| head_row().child(location).into_any_element())
    };

    let editor = look
        .composer
        .as_ref()
        .filter(|composer| !matches!(composer.buttons, ComposerButtons::Field));
    let edit = |composer: &ThreadComposer| {
        let scroll_in = composer.scroll_in.clone();
        composer_content(&composer.text, scroll_in, composer.buttons, pane.clone(), cx)
            .into_any_element()
    };
    // the drafts of one note, or the replies for `None`
    let pending = |note_id: Option<&Arc<str>>| -> Vec<AnyElement> {
        let drafts = || {
            look.drafts
                .iter()
                .filter(move |(placed, _)| edited_note(&placed.draft.anchor) == note_id)
        };
        let editor = editor.filter(|composer| composer.note_id.as_ref() == note_id);
        let mut rows: Vec<AnyElement> = drafts()
            .map(|(placed, sending)| {
                editor
                    .filter(|composer| composer.draft_id == Some(placed.draft.draft_id))
                    .map_or_else(
                        || draft_content(placed, *sending, None, pane.clone(), cx),
                        edit,
                    )
            })
            .collect();
        // its draft can settle while more text is typed, which leaves a composer without one
        let without_draft = editor.filter(|composer| {
            !drafts().any(|(placed, _)| composer.draft_id == Some(placed.draft.draft_id))
        });
        rows.extend(without_draft.map(edit));
        rows.into_iter()
            .map(|row| div().bg(palette.draft).child(row).into_any_element())
            .collect()
    };

    let notes = open.then(|| {
        thread.notes.iter().enumerate().flat_map(|(ix, note)| {
            // what cannot be changed from here has no name either
            let rows = match note.note_id.is_empty() {
                true => vec![],
                false => pending(Some(&note.note_id)),
            };
            // newer text on the server is never hidden by an edit of the older one
            let of_note = |id: Option<&Arc<str>>| id == Some(&note.note_id);
            let newer = look
                .drafts
                .iter()
                .filter(|(placed, _)| of_note(edited_note(&placed.draft.anchor)))
                .map(|(placed, _)| &placed.draft.quote)
                .chain(
                    editor
                        .filter(|composer| of_note(composer.note_id.as_ref()))
                        .map(|composer| &composer.quote),
                )
                .any(|quote| *quote != note.body);
            let own_buttons = rows.is_empty();
            let shown = (own_buttons || newer)
                .then(|| note_content(note, ix, thread, own_buttons && !look.busy, &pane, cx));
            shown.into_iter().chain(rows)
        })
    });
    let replies = open.then(|| pending(None));
    let acts = open.then(|| actions(thread, look, pane.clone(), cx));

    let content = v_flex()
        .id(SharedString::from(format!("block-{}", thread.thread_id)))
        .children(head)
        .children(notes.into_iter().flatten())
        .children(replies.into_iter().flatten())
        .children(acts)
        .test_support();
    block(content, palette.panel, open, cx)
}

fn note_content(
    note: &Note,
    ix: usize,
    thread: &Thread,
    with_buttons: bool,
    pane: &WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    // the id of a note may be missing, its number never is
    let name = SharedString::from(format!("note-{}-{ix}", thread.thread_id));
    let buttons = (with_buttons && note.own && !note.note_id.is_empty())
        .then(|| note_buttons(note, thread, name.clone(), pane, cx));
    v_flex()
        .group(name.clone())
        .relative()
        .max_w(px(CONTENT_MAX_WIDTH))
        .pl(px(PADDING_LEFT))
        .pr(px(PADDING_RIGHT))
        .py(px(6.))
        .child(div().font_semibold().child(author(note)))
        .child(div().min_w_0().child(markdown(name, note.shown.clone())))
        .children(buttons)
        .into_any_element()
}

// transparent, not hidden: Tab still reaches them
fn note_buttons(
    note: &Note,
    thread: &Thread,
    group: SharedString,
    pane: &WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let (thread_id, note_id) = (thread.thread_id.clone(), note.note_id.clone());
    let edit = quiet(SharedString::from(format!("edit-{group}")), cx)
        .xsmall()
        .label("Edit")
        .on_click(on_pane(pane, move |pane, window, cx| {
            pane.edit_note(&thread_id, note_id.clone(), window, cx)
        }));
    let (pane, thread_id, note_id) =
        (pane.clone(), thread.thread_id.clone(), note.note_id.clone());
    let delete = quiet(SharedString::from(format!("delete-{group}")), cx)
        .xsmall()
        .label("Delete")
        .dropdown_menu_with_anchor(Anchor::TopRight, move |popup, _, _| {
            let (thread_id, note_id) = (thread_id.clone(), note_id.clone());
            popup.item(
                PopupMenuItem::element(|_, cx| {
                    menu_row("Delete for everybody", None, false, cx)
                })
                .accessibility_label("Delete for everybody")
                .on_click(on_pane(&pane, move |pane, window, cx| {
                    pane.delete_note(&thread_id, note_id.clone(), window, cx)
                })),
            )
        });
    h_flex()
        .absolute()
        .top(px(4.))
        .right(px(PADDING_RIGHT))
        .gap_1()
        .opacity(0.)
        .group_hover(group, |this| this.opacity(1.))
        .child(edit)
        .child(delete)
        .into_any_element()
}

fn actions(
    thread: &Thread,
    look: &ThreadLook,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let palette = Palette::of(cx);
    let id = |what: &str| SharedString::from(format!("{what}-{}", thread.thread_id));
    let reply = look
        .composer
        .as_ref()
        .filter(|composer| matches!(composer.buttons, ComposerButtons::Field));
    let field = match reply {
        Some(composer) => composer_content(
            &composer.text,
            composer.scroll_in.clone(),
            composer.buttons,
            pane.clone(),
            cx,
        )
        .into_any_element(),
        None => {
            let thread_id = thread.thread_id.clone();
            h_flex()
                .id(id("reply"))
                .role(Role::Button)
                .aria_label("Answer")
                .tab_index(0)
                .on_any_mouse_down(press_like_a_button)
                .focus_visible(move |field| field.border_color(palette.accent))
                .w_full()
                .h(px(28.))
                .px_2()
                .rounded(px(4.))
                .border_1()
                .border_color(palette.line)
                .bg(palette.editor)
                .text_color(palette.faint)
                .child("Answer")
                .on_click(on_pane(&pane, move |pane, window, cx| {
                    pane.reply(&thread_id, window, cx)
                }))
                .test_support()
                .into_any_element()
        }
    };
    let (thread_id, asked) = (thread.thread_id.clone(), thread.thread_id.clone());
    let resolved = thread.resolved;
    let resolve = thread.resolvable.then(|| {
        quiet(id("resolve"), cx)
            .small()
            .label(if resolved { "Open again" } else { "Resolve" })
            .disabled(look.busy)
            .on_click(on_pane(&pane, move |pane, _, cx| {
                pane.resolve(&thread_id, !resolved, cx)
            }))
    });
    let ask = quiet(id("ask"), cx)
        .small()
        .label("Send to agent")
        .on_click(on_pane(&pane, move |pane, _, cx| pane.ask_thread(&asked, cx)));

    h_flex()
        .max_w(px(CONTENT_MAX_WIDTH))
        .items_end()
        .gap_1()
        .py_1()
        .pl(px(PADDING_LEFT))
        .pr(px(PADDING_RIGHT))
        .child(div().flex_1().min_w_0().child(field))
        .children(resolve)
        .child(ask)
        .into_any_element()
}

fn author(note: &Note) -> SharedString {
    match note.own {
        true => "You".into(),
        false => note.author.clone(),
    }
}

fn first_line(shown: &str) -> SharedString {
    let line = shown.lines().find(|line| !line.trim().is_empty());
    let line = line.unwrap_or_default().chars().take(FIRST_LINE_CHARS);
    line.collect::<String>().into()
}
