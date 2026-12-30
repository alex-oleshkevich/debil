//! Small pieces several views share.

use crate::theme::{self, palette};
use debil_core::config::{Agent, Backend};
use debil_core::event::{Mode, ModelInfo};
use debil_core::provider;
use debil_core::session::workspace_name;
use debil_core::store::Space;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{
    Button, ButtonCustomVariant, ButtonVariant, ButtonVariants as _,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

pub type Pick<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

pub fn agent_icon(backend: Option<Backend>) -> IconName {
    match backend {
        Some(Backend::Claude) => IconName::Asterisk,
        Some(Backend::Codex) => IconName::SquareTerminal,
        Some(Backend::OpenAi) => IconName::Cpu,
        _ => IconName::Bot,
    }
}

pub fn mode_icon(mode: Mode) -> IconName {
    match mode {
        Mode::Code => IconName::CodeXml,
        Mode::Smart => IconName::ShieldCheck,
        Mode::Ask => IconName::MessageCircleQuestionMark,
        Mode::Plan => IconName::Map,
        Mode::Bypass => IconName::TriangleAlert,
    }
}

/// Grey text or icon that gets a round background under the pointer.
pub fn quiet(id: impl Into<ElementId>, cx: &App) -> Button {
    let p = palette(cx);
    let look = ButtonCustomVariant::new(cx)
        .color(transparent_black())
        .foreground(p.soft)
        .hover(p.fill)
        .hover_foreground(p.text)
        .active(p.fill_hover);
    Button::new(id).small().custom(look).rounded(px(4.))
}

/// The main button.
pub fn solid(id: impl Into<ElementId>, _: &App) -> Button {
    Button::new(id).primary().h(px(28.)).rounded(px(5.))
}

/// Blue words that do something.
pub fn link(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let (p, label) = (palette(cx), label.into());
    let look = ButtonCustomVariant::new(cx)
        .color(transparent_black())
        .foreground(p.blue)
        .hover(p.blue.opacity(0.08))
        .hover_foreground(p.blue)
        .active(p.blue.opacity(0.14));
    Button::new(id)
        .small()
        .compact()
        .custom(look)
        .accessibility_label(label.clone())
        .child(div().text_size(crate::theme::scaled(13.)).child(label))
}

/// A key as it is drawn inside a sentence.
pub fn cap(text: impl Into<SharedString>, cx: &App) -> Div {
    let p = palette(cx);
    div()
        .flex_none()
        .px(px(4.))
        .h(px(17.))
        .line_height(px(17.))
        .rounded(px(4.))
        .bg(p.fill)
        .text_size(crate::theme::scaled(11.5))
        .child(text.into())
}

pub fn dot(color: Hsla) -> Div {
    div().size(px(7.)).flex_none().rounded_full().bg(color)
}

/// The app's own mark: three cells around a gap.
pub fn mark(side: Pixels, color: Hsla) -> Div {
    let cell = |x: f32, y: f32| {
        div()
            .absolute()
            .left(side * x)
            .top(side * y)
            .size(side * 0.46)
            .rounded(side * 0.15)
            .bg(color)
    };
    div()
        .relative()
        .flex_none()
        .size(side)
        .child(cell(0., 0.))
        .child(cell(0., 0.54))
        .child(cell(0.54, 0.27))
}

/// The same mark while something happens. It moves in steps, as each one draws the view again.
pub fn working_mark(side: Pixels, color: Hsla) -> impl IntoElement {
    let turn = Animation::new(Duration::from_millis(1400));
    mark(side, color).with_animation("working", turn.repeat_synced().with_steps(10), |this, t| {
        this.opacity(0.35 + 0.65 * (t * std::f32::consts::TAU).cos().abs())
    })
}

/// A turning circle. Unlike the one of the kit it is turned when the window is shown, so an
/// agent that works for an hour does not have the whole window laid out 60 times a second.
pub fn busy(side: Pixels, color: Hsla) -> impl IntoElement {
    let turn = TimedTransformation::rotation(Duration::from_secs(1), Transformation::default());
    svg()
        .path(IconName::LoaderCircle.path())
        .flex_none()
        .size(side)
        .text_color(color)
        .with_timed_transformation(turn.with_max_fps(24.))
}

/// White box with a thin border, for settings and lists.
pub fn card(cx: &App) -> Div {
    let p = palette(cx);
    v_flex()
        .w_full()
        .rounded(px(6.))
        .border_1()
        .border_color(p.line)
        .bg(p.card)
}

/// Header of a full page: 44 px with a title.
pub fn page_header(title: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .w_full()
        .h(theme::HEADER)
        .border_b_1()
        .border_color(palette(cx).line)
        .px_4()
        .gap_2()
        .child(div().font_medium().child(title.into()))
        .text_color(palette(cx).text)
}

/// Big centred words for a page with nothing on it.
pub fn blank(icon: IconName, title: &'static str, text: impl Into<SharedString>, cx: &App) -> Div {
    let p = palette(cx);
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .p_8()
        .child(Icon::new(icon).size(px(24.)).text_color(p.faint))
        .child(div().font_medium().child(title))
        .child(
            div()
                .max_w(px(420.))
                .text_center()
                .text_size(crate::theme::scaled(13.))
                .text_color(p.soft)
                .child(text.into()),
        )
}

/// Picks one of the folders used before.
pub fn dir_button(
    id: &'static str,
    spaces: &[Space],
    current: Option<&Path>,
    pick: Pick<PathBuf>,
    cx: &App,
) -> impl IntoElement + use<> {
    let label = current.map_or("Choose folder".into(), workspace_name);
    let (spaces, current) = (spaces.to_vec(), current.map(Path::to_path_buf));
    quiet(id, cx)
        .icon(IconName::FolderOpen)
        .label(visible(&label))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for space in &spaces {
                let (pick, dir) = (pick.clone(), space.dir.clone());
                menu = menu.item(
                    PopupMenuItem::new(space.name.clone())
                        .icon(IconName::Folder)
                        .checked(current.as_ref() == Some(&space.dir))
                        .on_click(move |_, window, cx| pick(dir.clone(), window, cx)),
                );
            }
            let pick = pick.clone();
            menu.when(!spaces.is_empty(), |menu| menu.separator())
                .item(
                    PopupMenuItem::new("Open folder…")
                        .icon(IconName::FolderOpen)
                        .on_click(move |_, window, cx| open_folder(pick.clone(), window, cx)),
                )
                .scrollable(true)
                .max_h(px(360.))
        })
}

/// Asks for a folder on this computer.
pub fn open_folder(pick: Pick<PathBuf>, window: &mut Window, cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Choose folder".into()),
    });
    window
        .spawn(cx, async move |cx| {
            let picked = picked.await;
            cx.update(|window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(dir) = paths.into_iter().next() {
                        pick(dir, window, cx);
                    }
                }
                // Without a dialog service, such as on a bare window manager, a path can be typed.
                Ok(Err(_)) => crate::question::Question::new(
                    "Open folder",
                    "Folder, such as ~/projects/app",
                    "Open",
                )
                .check(crate::question::no_folder)
                .ask(window, cx, move |text, window, cx| {
                    if let Ok(dir) = crate::home::typed_path(&text).canonicalize() {
                        pick(dir, window, cx);
                    }
                }),
                _ => {}
            })
        })
        .detach_and_log_err(cx);
}

/// Bypass runs anything the agent likes, so turning it on takes a second click.
pub fn confirm_mode(
    mode: Mode,
    backend: Backend,
    apply: Pick<Mode>,
    window: &mut Window,
    cx: &mut App,
) {
    if mode != Mode::Bypass {
        return apply(mode, window, cx);
    }
    let rules = match backend {
        Backend::Claude | Backend::OpenAi => "Only your Deny and Ask rules still apply.",
        Backend::Codex | Backend::Acp => {
            "Your rules do not apply either, because this agent no longer asks."
        }
    };
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let apply = apply.clone();
        dialog
            .title("Bypass permissions?")
            .description(format!("The agent will run commands and change files anywhere on this computer without asking. {rules}"))
            .ok_text("Bypass permissions")
            .ok_variant(ButtonVariant::Danger)
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                apply(mode, window, cx);
                true
            })
    });
}

/// How long something took: `4s`, `2m 05s`.
pub fn duration(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

/// The time of day, with the date unless it is today.
pub fn moment(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let time = debil_core::automation::local(ms / 1000);
    let today = debil_core::automation::local(debil_core::store::now());
    let same = time.date_naive() == today.date_naive();
    let format = if same { "%H:%M" } else { "%-d %b %Y, %H:%M" };
    time.format(format).to_string()
}

pub fn dollars(cost: f64) -> String {
    match cost {
        c if c < 0.01 => "under $0.01".into(),
        c => format!("${c:.2}"),
    }
}

/// What something cost, and how sure that is.
pub fn cost_of(usage: &debil_core::event::Usage) -> Option<String> {
    let cost = usage.cost.filter(|c| *c > 0.)?;
    let text = dollars(cost);
    Some(match (usage.unpriced, usage.estimated) {
        // Some models are not in the sum.
        (true, _) => format!("≥ ${:.2}", (cost * 100.).floor() / 100.),
        (false, true) => format!("≈ {text}"),
        (false, false) => text,
    })
}

/// The same, or that nobody knows the price.
pub fn cost_or_blind(usage: &debil_core::event::Usage) -> Option<String> {
    cost_of(usage).or(usage.unpriced.then(|| "no price known".into()))
}

/// A price for a million tokens, as short as it can be.
pub fn rate(price: &debil_core::price::Price) -> String {
    let short = |n: f64| {
        let text = format!("{n:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    format!("${} / ${}", short(price.input), short(price.output))
}

/// What a turn took, below its answer.
pub fn turn_numbers(seconds: u64, usage: &debil_core::event::Usage) -> String {
    let mut parts = Vec::new();
    if seconds > 0 {
        parts.push(duration(seconds));
    }
    if usage.input > 0 {
        let cached = match usage.cached {
            0 => String::new(),
            n => format!(" ({} cached)", tokens(n)),
        };
        parts.push(format!("{} tokens in{cached}", tokens(usage.input)));
    }
    if usage.output > 0 {
        parts.push(format!("{} out", tokens(usage.output)));
    }
    parts.extend(cost_or_blind(usage));
    parts.join(" · ")
}

/// Whether a window has little room for things beside each other.
pub fn is_small(window: &Window) -> bool {
    window.viewport_size().width < px(1000.)
}

/// Shows characters that could hide part of a command from the reader.
pub fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let hidden = matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{00ad}' | '\u{061c}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{3164}' | '\u{ffa0}' | '\u{e0000}'..='\u{e007f}');
        if hidden || (c.is_control() && c != '\n' && c != '\t') {
            out.push_str(&format!("⟨U+{:04X}⟩", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// The same for a text of several lines, whose ends may be those of Windows.
pub fn visible_lines(text: &str) -> String {
    visible(&text.replace("\r\n", "\n"))
}

pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| {
        // It would cover the menu of what is under the pointer.
        if window.context_stack().iter().any(|context| context.contains("PopupMenu")) {
            return cx.new(|_| Empty).into();
        }
        Tooltip::new(text.clone()).build(window, cx)
    }
}

/// A picture on this computer that text in `cwd` refers to.
pub fn local_picture(url: &str, cwd: &Path) -> Option<PathBuf> {
    let path = url.strip_prefix("file://").unwrap_or(url);
    let path = cwd.join(path.replace("%20", " "));
    (is_picture(&path) && path.is_file()).then_some(path)
}

pub fn is_picture(path: &Path) -> bool {
    let extension = path.extension().and_then(|e| e.to_str());
    extension.is_some_and(|e| {
        let e = e.to_ascii_lowercase();
        matches!(
            e.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg"
        )
    })
}

/// Agent text. It can repeat anything the agent read, so pictures from the web are never
/// loaded and only web links open, with their real address in the tooltip.
pub fn markdown(id: impl Into<ElementId>, text: impl Into<SharedString>) -> TextView {
    document(id, keep_line_breaks(&text.into()))
}

/// The same for a file, where a new line in a paragraph means nothing.
pub fn document(id: impl Into<ElementId>, text: impl Into<SharedString>) -> TextView {
    dressed(TextView::markdown(id, text))
}

pub fn dressed(view: TextView) -> TextView {
    crate::diagram::with_diagrams(view)
        .selectable(true)
        .image_source(|_| ImageSource::from("icons/image-off.svg"))
        .on_link_click(|url, click, _, cx| {
            if is_web_link(url) && !click.is_right_click() {
                cx.open_url(url);
            }
        })
        .link_tooltip(|url, window, cx| {
            let text = if is_web_link(url) {
                visible(url)
            } else if url.starts_with(SESSION_LINK) {
                "Open this session. Ctrl: in a new tab, Alt: beside this one".into()
            } else if let Some(file) = url.strip_prefix("file:") {
                format!("Open {}", visible(&file.replace("%20", " ")))
            } else if url
                .split_once(':')
                .is_none_or(|(_, rest)| rest.starts_with(|c: char| c.is_ascii_digit()))
            {
                // A file, perhaps with its line.
                visible(&url.replace("%20", " "))
            } else {
                format!("{} (not a web link, does not open)", visible(url))
            };
            Tooltip::new(text).build(window, cx)
        })
}

/// Markdown joins neighbouring lines, but in a chat a new line is meant as one.
fn keep_line_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut fence: Option<&str> = None;
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        out.push_str(line);
        let start = line.trim_start();
        let marker = ["```", "~~~"].into_iter().find(|m| start.starts_with(m));
        match (fence, marker) {
            (None, Some(marker)) => fence = Some(marker),
            (Some(open), Some(marker)) if open == marker => fence = None,
            (None, None)
                if !start.is_empty()
                    && lines.peek().is_some_and(|next| !next.trim().is_empty()) =>
            {
                out.push_str("  ")
            }
            _ => {}
        }
        if lines.peek().is_some() {
            out.push('\n');
        }
    }
    out
}

/// Links to sessions begin with this. They only work on the computer they were made on.
pub const SESSION_LINK: &str = "debil://session/";

pub fn is_web_link(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// A few lines of a unified diff, coloured. Long ones are cut; the Changes panel shows all.
pub fn diff_lines(diff: &str, max: usize, cx: &App) -> Div {
    let theme = cx.theme();
    let shown = |l: &&str| {
        ![
            "diff --git",
            "index ",
            "--- ",
            "+++ ",
            "new file",
            "deleted file",
            "similarity",
            "\\ No newline",
        ]
        .iter()
        .any(|p| l.starts_with(p))
    };
    let mut lines: Vec<&str> = diff.lines().filter(shown).collect();
    // Where the only place is says nothing without the rest of the file.
    if lines.iter().filter(|l| l.starts_with("@@ ")).count() == 1 {
        lines.retain(|l| !l.starts_with("@@ "));
    }
    let more = lines.len().saturating_sub(max);
    v_flex()
        .w_full()
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .children(lines.into_iter().take(max).map(|line| {
            let (bg, fg) = match line.as_bytes().first() {
                Some(b'+') => (palette(cx).added, theme.foreground),
                Some(b'-') => (palette(cx).removed, theme.foreground),
                Some(b'@') => (theme.muted.opacity(0.5), theme.muted_foreground),
                _ => (theme.transparent, theme.muted_foreground),
            };
            div()
                .w_full()
                .px_3()
                .bg(bg)
                .text_color(fg)
                .whitespace_nowrap()
                .child(SharedString::from(visible(line).replace('\t', "    ")))
        }))
        .when(more > 0, |this| {
            this.child(
                div()
                    .px_3()
                    .py_1()
                    .text_color(theme.muted_foreground)
                    .child(format!("{more} more lines, see Changes")),
            )
        })
}

pub fn two_lines(icon: Option<IconName>, title: String, detail: String) -> PopupMenuItem {
    let name = title.clone();
    PopupMenuItem::element(move |_, cx| {
        let text = v_flex()
            .py(px(3.))
            .child(title.clone())
            .when(!detail.is_empty(), |this| {
                this.child(
                    div()
                        .max_w(px(320.))
                        .truncate()
                        .text_size(crate::theme::scaled(13.))
                        .text_color(cx.theme().muted_foreground)
                        .child(detail.clone()),
                )
            });
        h_flex()
            .items_start()
            .gap_2()
            .children(icon.map(|i| Icon::new(i).small().mt(px(6.))))
            .child(text)
    })
    .accessibility_label(name)
}

pub fn mode_menu(
    mut menu: PopupMenu,
    backend: Backend,
    current: Mode,
    pick: &Pick<Mode>,
) -> PopupMenu {
    for mode in provider::supported_modes(backend).iter().copied() {
        let pick = pick.clone();
        menu = menu.item(
            two_lines(
                Some(mode_icon(mode)),
                mode.label().into(),
                mode.description().into(),
            )
            .checked(mode == current)
            .on_click(move |_, window, cx| pick(mode, window, cx)),
        );
    }
    menu
}

pub fn info_menu(
    menu: PopupMenu,
    list: &[ModelInfo],
    current: Option<&str>,
    pick: &Pick<Option<String>>,
) -> PopupMenu {
    let mut menu = menu.scrollable(true).max_h(px(420.));
    for model in list {
        let (id, pick) = (model.id.clone(), pick.clone());
        menu = menu.item(
            two_lines(None, model.name.clone(), model.description.clone())
                .checked(current == Some(&model.id))
                .on_click(move |_, window, cx| pick(Some(id.clone()), window, cx)),
        );
    }
    menu
}

pub fn agent_menu(
    mut menu: PopupMenu,
    agents: &[Agent],
    current: &str,
    pick: &Pick<String>,
    // Nobody looks for programs on another computer.
    far: bool,
) -> PopupMenu {
    for agent in agents {
        let (id, pick) = (agent.id.clone(), pick.clone());
        let missing = !far && agent.installed() == Some(false);
        let detail = if missing {
            format!("“{}” was not found", agent.command)
        } else {
            agent.description.clone()
        };
        menu = menu.item(
            two_lines(
                Some(agent_icon(Some(agent.backend))),
                agent.name.clone(),
                detail,
            )
            .checked(agent.id == current)
            .disabled(missing)
            .on_click(move |_, window, cx| pick(id.clone(), window, cx)),
        );
    }
    menu
}

/// Name of the picked model as the backend calls it.
pub fn model_label(models: &[ModelInfo], id: Option<&str>) -> String {
    match id {
        Some(id) => models
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| id.into()),
        None => "Default model".into(),
    }
}

pub fn tokens(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..100_000 => format!("{:.1}k", n as f64 / 1000.),
        100_000..1_000_000 => format!("{}k", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// `+12 −3`, without the zeros
pub fn counts(added: usize, removed: usize, cx: &App) -> Div {
    h_flex()
        .gap_1()
        .text_size(crate::theme::scaled(13.))
        .when(added > 0, |this| {
            this.child(
                div()
                    .text_color(palette(cx).green)
                    .child(format!("+{added}")),
            )
        })
        .when(removed > 0, |this| {
            this.child(
                div()
                    .text_color(palette(cx).red)
                    .child(format!("−{removed}")),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn numbers_of_a_turn_leave_out_what_is_not_known() {
        let mut usage = debil_core::event::Usage::default();
        assert_eq!(turn_numbers(0, &usage), "");
        usage.cost = Some(0.123);
        assert_eq!(turn_numbers(75, &usage), "1m 15s · $0.12");
        (usage.input, usage.cached, usage.output) = (12_300, 10_000, 900);
        let text = "12.3k tokens in (10.0k cached) · 900 out · $0.12";
        assert_eq!(turn_numbers(0, &usage), text);
        usage.estimated = true;
        assert_eq!(cost_of(&usage).unwrap(), "≈ $0.12");
        usage.unpriced = true;
        assert_eq!(cost_of(&usage).unwrap(), "≥ $0.12");
        usage.cost = None;
        assert!(turn_numbers(0, &usage).ends_with("no price known"));
    }

    #[::core::prelude::v1::test]
    fn line_breaks_survive_outside_code() {
        assert_eq!(keep_line_breaks("one\ntwo\n\nthree"), "one  \ntwo\n\nthree");
        assert_eq!(
            keep_line_breaks("a\n```\nx\ny\n```\nb\nc"),
            "a  \n```\nx\ny\n```\nb  \nc"
        );
    }

    #[::core::prelude::v1::test]
    fn hidden_characters_are_spelled_out() {
        assert_eq!(visible("ls\u{202e}x\n"), "ls⟨U+202E⟩x\n");
        assert_eq!(visible("a\rb\u{1b}[0m"), "a⟨U+000D⟩b⟨U+001B⟩[0m");
        assert_eq!(visible("a\u{61c}b\u{2028}\u{e0041}"), "a⟨U+061C⟩b⟨U+2028⟩⟨U+E0041⟩");
    }

    #[::core::prelude::v1::test]
    fn only_web_links_open() {
        assert!(is_web_link("https://x.dev") && is_web_link(" HTTP://x"));
        assert!(
            !is_web_link("file:///etc/passwd")
                && !is_web_link("javascript:x")
                && !is_web_link("vscode://x")
        );
    }
}
