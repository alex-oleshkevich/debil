//! Colours, fonts and sizes.

use debil_core::config::{Appearance, Settings};
use gpui_kit::component::highlighter::SyntaxColors;
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::*;
use std::borrow::Cow;
use std::sync::Arc;

pub const SANS: &str = "Inter";
pub const MONO: &str = "JetBrains Mono";

/// Width of the transcript and of the message box.
pub const COLUMN: Pixels = px(800.);
pub const TITLE_BAR: Pixels = px(38.);
pub const HEADER: Pixels = px(40.);
pub const RAIL: Pixels = px(80.);
pub const STATUS_BAR: Pixels = px(24.);

/// They come with the app, so that it looks the same everywhere.
pub const FONTS: [&[u8]; 9] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Italic.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Inter-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Italic.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf"),
];

pub fn load_fonts(cx: &App) {
    let fonts = FONTS.into_iter().map(Cow::Borrowed).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        log::error!("bundled fonts: {error:#}");
    }
}

/// A text size that grows with the one in the settings. These are pixels at the usual 14.
pub fn scaled(size: f32) -> Rems {
    rems(size / 16.)
}

/// Colours the kit has no name for.
#[derive(Clone, Copy)]
pub struct Palette {
    /// Title bar, rail and status bar: the window itself.
    pub chrome: Hsla,
    /// Where the work is.
    pub page: Hsla,
    /// Lists beside the page.
    pub bar: Hsla,
    /// Chips, user messages, the outer composer card.
    pub fill: Hsla,
    pub fill_hover: Hsla,
    pub card: Hsla,
    pub line: Hsla,
    pub text: Hsla,
    pub soft: Hsla,
    pub faint: Hsla,
    pub blue: Hsla,
    pub orange: Hsla,
    pub green: Hsla,
    pub red: Hsla,
    pub added: Hsla,
    pub removed: Hsla,
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

impl Palette {
    /// Words on the blue of the main button.
    pub fn on_blue(&self) -> Hsla {
        if self.blue.l > 0.6 {
            hex(0x0d1524)
        } else {
            hex(0xffffff)
        }
    }

    fn light() -> Self {
        Self {
            chrome: hex(0xe6e9ed),
            page: hex(0xfdfdfe),
            bar: hex(0xf2f4f6),
            fill: hex(0xeef0f3),
            fill_hover: hex(0xdfe3e8),
            card: hex(0xffffff),
            line: hex(0xd8dce2),
            text: hex(0x1b2027),
            soft: hex(0x4f5965),
            faint: hex(0x5b6575),
            blue: hex(0x2457c5),
            orange: hex(0xb4500b),
            green: hex(0x18794e),
            red: hex(0xc62a2f),
            added: hex(0xd5f7e3),
            removed: hex(0xfde3e1),
        }
    }

    fn dark() -> Self {
        Self {
            chrome: hex(0x121519),
            page: hex(0x1c2025),
            bar: hex(0x171a1f),
            fill: hex(0x272c33),
            fill_hover: hex(0x323842),
            card: hex(0x22272d),
            line: hex(0x323842),
            text: hex(0xe7eaee),
            soft: hex(0xaeb6c0),
            faint: hex(0x8b95a2),
            blue: hex(0x86acff),
            orange: hex(0xf2a65a),
            green: hex(0x63cf95),
            red: hex(0xf58780),
            added: hex(0x16311f),
            removed: hex(0x3a1d1c),
        }
    }
}

pub fn palette(cx: &App) -> Palette {
    if cx.theme().is_dark() {
        Palette::dark()
    } else {
        Palette::light()
    }
}

/// The colours of code: red keywords, blue names, purple functions.
fn code_colours(dark: bool) -> SyntaxColors {
    let [red, blue, purple, navy, brown, grey, green, text] = if dark {
        [
            "#ff7b72", "#79c0ff", "#d2a8ff", "#a5d6ff", "#ffa657", "#8b949e", "#7ee787", "#ededed",
        ]
    } else {
        [
            "#cf222e", "#0550ae", "#8250df", "#0a3069", "#953800", "#6e7781", "#116329", "#1f2328",
        ]
    };
    let color = |c: &str| serde_json::json!({ "color": c });
    serde_json::from_value(serde_json::json!({
        "keyword": color(red),
        "operator": color(blue),
        "preproc": color(red),
        "attribute": color(blue),
        "boolean": color(blue),
        "constant": color(blue),
        "number": color(blue),
        "property": color(blue),
        "embedded": color(text),
        "function": color(purple),
        "constructor": color(purple),
        "title": { "color": blue, "font_weight": 600 },
        "string": color(navy),
        "string.escape": color(blue),
        "string.regex": color(green),
        "string.special": color(navy),
        "string.special.symbol": color(blue),
        "text.literal": color(blue),
        "link_text": color(navy),
        "link_uri": color(blue),
        "type": color(brown),
        "enum": color(brown),
        "variant": color(blue),
        "variable": color(text),
        "variable.special": color(blue),
        "tag": color(green),
        "label": color(navy),
        "comment": color(grey),
        "comment.doc": color(grey),
        "punctuation": color(text),
        "punctuation.bracket": color(text),
        "punctuation.delimiter": color(text),
        "punctuation.special": color(red),
        "emphasis": { "font_style": "italic" },
        "emphasis.strong": { "font_weight": 600 },
    }))
    .expect("the colours above are valid")
}

/// The fonts that come with the app, for a setting that is empty.
pub const DEFAULT_FONTS: [&str; 2] = [SANS, MONO];

pub fn apply(settings: &Settings, window: &mut Window, cx: &mut App) {
    let font_size = settings.font_size;
    // A font that is not on this computer would be drawn as whatever comes first.
    let installed = match (settings.font.as_str(), settings.code_font.as_str()) {
        ("", "") => vec![],
        _ => cx.text_system().all_font_names(),
    };
    let or = |name: &String, default: &'static str| -> SharedString {
        if installed.contains(name) {
            name.clone().into()
        } else {
            default.into()
        }
    };
    let (sans, mono) = (or(&settings.font, SANS), or(&settings.code_font, MONO));
    match settings.appearance {
        Appearance::System => Theme::sync_system_appearance(Some(window), cx),
        Appearance::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
    }
    let p = palette(cx);
    let dark = cx.theme().is_dark();
    // Switching the mode loads the kit's own colours, so ours go on afterwards.
    Theme::update(cx, |theme| {
        theme.font_family = sans;
        theme.mono_font_family = mono;
        // The kit sizes everything for 16 px and writes most text at 14.
        theme.font_size = px(font_size * 16. / 14.);
        theme.mono_font_size = px(settings.code_font_size.unwrap_or(font_size - 1.5));
        theme.radius = px(6.);
        theme.radius_lg = px(8.);
        theme.shadow = true;
        theme.focus_ring = false;
        // Over the end of the session list, where they hide nothing one works with.
        theme.notification.placement = Anchor::BottomLeft;
        theme.notification.margins.left = RAIL + px(8.);
        theme.notification.margins.bottom = STATUS_BAR + px(8.);
        theme.notification.width = px(272.);
        let mut code = (*theme.highlight_theme).clone();
        code.style.syntax = code_colours(dark);
        code.style.editor_background = Some(p.page);
        code.style.editor_active_line = Some(p.fill.opacity(0.6));
        theme.highlight_theme = Arc::new(code);
        let c = &mut theme.colors;
        c.background = p.page;
        c.foreground = p.text;
        c.border = p.line;
        c.muted = p.fill;
        c.muted_foreground = p.soft;
        c.popover = p.card;
        c.popover_foreground = p.text;
        c.accent = p.fill;
        c.accent_foreground = p.text;
        c.secondary = p.fill;
        c.secondary_hover = p.fill_hover;
        c.secondary_active = p.fill_hover;
        c.secondary_foreground = p.text;
        c.primary = p.blue;
        c.primary_foreground = p.on_blue();
        c.primary_hover = p.blue.opacity(0.88);
        c.primary_active = p.blue.opacity(0.78);
        c.button = p.card;
        c.button_foreground = p.text;
        c.button_hover = p.fill;
        c.button_active = p.fill_hover;
        c.button_primary = p.blue;
        c.button_primary_foreground = p.on_blue();
        c.button_primary_hover = p.blue.opacity(0.88);
        c.button_primary_active = p.blue.opacity(0.78);
        c.button_secondary = p.fill;
        c.button_secondary_foreground = p.text;
        c.button_secondary_hover = p.fill_hover;
        c.button_secondary_active = p.fill_hover;
        c.title_bar = p.chrome;
        c.title_bar_border = p.line;
        c.status_bar = p.chrome;
        c.status_bar_border = p.line;
        c.sidebar = p.bar;
        c.sidebar_foreground = p.text;
        c.sidebar_border = p.line;
        c.sidebar_accent = p.fill_hover;
        c.sidebar_accent_foreground = p.text;
        c.list = p.page;
        c.list_hover = p.fill;
        c.list_active = p.fill_hover;
        c.list_active_border = p.fill_hover;
        c.tab_bar = p.bar;
        c.tab = p.bar;
        c.tab_active = p.page;
        c.tab_foreground = p.soft;
        c.tab_active_foreground = p.text;
        c.tab_bar_segmented = p.fill;
        c.input = p.line;
        c.ring = p.blue.opacity(0.5);
        c.caret = p.text;
        c.link = p.blue;
        c.link_hover = p.blue;
        c.link_active = p.blue;
        c.selection = p.blue.opacity(0.22);
        // Diffs mix this at 15 %, so it is brighter than the green of the counts.
        c.success = if dark { p.green } else { hex(0x10c45c) };
        c.danger = p.red;
        // The cross of the window button on red.
        c.danger_foreground = if dark { p.page } else { hex(0xffffff) };
        c.danger_hover = p.red.opacity(0.88);
        c.danger_active = p.red.opacity(0.78);
        c.warning = p.orange;
        c.info = p.blue;
        // The knob is dark on the dark theme.
        c.switch = if dark { p.faint } else { p.fill_hover };
        c.progress_bar = p.blue;
        c.slider_bar = p.blue;
        c.slider_thumb = if dark { p.text } else { p.card };
        c.table = p.page;
        c.table_even = p.page;
        c.table_head = p.bar;
        c.table_head_foreground = p.soft;
        c.table_foot = p.bar;
        c.table_foot_foreground = p.soft;
        c.table_hover = p.fill.opacity(0.6);
        c.table_active = p.blue.opacity(0.14);
        c.table_active_border = p.blue;
        c.table_row_border = p.line.opacity(0.6);
        c.list_even = p.page;
        c.list_head = p.bar;
        c.skeleton = p.fill;
        c.drag_border = p.blue;
        c.drop_target = p.blue.opacity(0.14);
    });
}
