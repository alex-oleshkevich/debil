//! Colours, fonts and sizes.

use debil_core::config::{Appearance, Settings};
use gpui_kit::component::highlighter::SyntaxColors;
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeColor, ThemeMode, oklch};
use gpui_kit::*;
use std::borrow::Cow;
use std::sync::{Arc, LazyLock};

pub const SANS: &str = "Inter";
pub const MONO: &str = "JetBrains Mono";

/// Width of the transcript and of the message box.
pub const COLUMN: Pixels = px(800.);
pub const TITLE_BAR: Pixels = px(34.);
pub const HEADER: Pixels = px(34.);
pub const STATUS_BAR: Pixels = px(26.);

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
    /// Title bar and status bar: the window itself.
    pub chrome: Hsla,
    /// Where the work is.
    pub page: Hsla,
    /// Lists beside the page.
    pub bar: Hsla,
    /// Chips, user messages, what is under the pointer.
    pub fill: Hsla,
    pub fill_hover: Hsla,
    /// The open row of a list.
    pub chosen: Hsla,
    /// Menus, popovers and dialogs.
    pub card: Hsla,
    pub line: Hsla,
    /// Around what one types into.
    pub edge: Hsla,
    pub text: Hsla,
    pub soft: Hsla,
    pub faint: Hsla,
    pub blue: Hsla,
    pub on_blue: Hsla,
    pub orange: Hsla,
    pub green: Hsla,
    pub red: Hsla,
    pub added: Hsla,
    pub removed: Hsla,
    keyword: Hsla,
    string: Hsla,
    number: Hsla,
    kind: Hsla,
    function: Hsla,
}

fn mix(color: Hsla, base: Hsla, weight: f32) -> Hsla {
    let (color, base) = (color.to_rgb(), base.to_rgb());
    let channel = |color: f32, base: f32| color * weight + base * (1. - weight);
    Hsla::from(Rgba {
        r: channel(color.r, base.r),
        g: channel(color.g, base.g),
        b: channel(color.b, base.b),
        a: 1.,
    })
}

// The same values as in rest-client and rever. Change them in all three.
static LIGHT: LazyLock<Palette> = LazyLock::new(|| {
    let page = oklch(0.995, 0.002, 255.);
    let blue = oklch(0.46, 0.15, 255.);
    let green = oklch(0.43, 0.11, 155.);
    let red = oklch(0.46, 0.16, 20.);
    Palette {
        chrome: oklch(0.93, 0.003, 255.),
        page,
        bar: oklch(0.965, 0.003, 255.),
        fill: oklch(0.915, 0.006, 255.),
        fill_hover: oklch(0.885, 0.012, 255.),
        chosen: mix(blue, page, 0.16),
        card: oklch(0.995, 0.002, 255.),
        line: oklch(0.87, 0.006, 255.),
        edge: oklch(0.6, 0.01, 255.),
        text: oklch(0.23, 0.01, 255.),
        soft: oklch(0.44, 0.01, 255.),
        faint: oklch(0.48, 0.01, 255.),
        blue,
        on_blue: oklch(0.99, 0.002, 255.),
        orange: oklch(0.47, 0.1, 70.),
        green,
        red,
        added: mix(green, page, 0.14),
        removed: mix(red, page, 0.14),
        keyword: oklch(0.45, 0.16, 300.),
        string: oklch(0.43, 0.1, 140.),
        number: oklch(0.45, 0.11, 60.),
        kind: oklch(0.44, 0.09, 210.),
        function: oklch(0.44, 0.14, 255.),
    }
});

static DARK: LazyLock<Palette> = LazyLock::new(|| {
    let page = oklch(0.205, 0.008, 255.);
    let blue = oklch(0.77, 0.1, 255.);
    let green = oklch(0.79, 0.11, 155.);
    let red = oklch(0.78, 0.11, 20.);
    Palette {
        chrome: oklch(0.265, 0.008, 255.),
        page,
        bar: oklch(0.232, 0.008, 255.),
        fill: oklch(0.29, 0.01, 255.),
        fill_hover: oklch(0.33, 0.012, 255.),
        chosen: mix(blue, page, 0.16),
        card: oklch(0.25, 0.009, 255.),
        line: oklch(0.33, 0.01, 255.),
        edge: oklch(0.56, 0.012, 255.),
        text: oklch(0.92, 0.006, 255.),
        soft: oklch(0.77, 0.01, 255.),
        faint: oklch(0.7, 0.01, 255.),
        blue,
        on_blue: oklch(0.2, 0.02, 255.),
        orange: oklch(0.82, 0.1, 80.),
        green,
        red,
        added: mix(green, page, 0.14),
        removed: mix(red, page, 0.14),
        keyword: oklch(0.8, 0.09, 300.),
        string: oklch(0.81, 0.08, 140.),
        number: oklch(0.81, 0.08, 60.),
        kind: oklch(0.81, 0.07, 210.),
        function: oklch(0.8, 0.08, 255.),
    }
});

pub fn palette(cx: &App) -> Palette {
    if cx.theme().is_dark() { *DARK } else { *LIGHT }
}

/// The colours to draw with on a light or a dark ground, whatever the window has.
pub fn palette_on(light: bool) -> Palette {
    if light { *LIGHT } else { *DARK }
}

/// The theme with the colours a terminal takes from it, on the background that is wanted.
pub fn with_light(light: bool, cx: &App) -> Theme {
    let mut theme = cx.theme().clone();
    if theme.is_dark() != light {
        return theme;
    }
    let (mode, colours, p) = match light {
        true => (ThemeMode::Light, ThemeColor::light(), &*LIGHT),
        false => (ThemeMode::Dark, ThemeColor::dark(), &*DARK),
    };
    theme.mode = mode;
    theme.colors = *colours;
    theme.background = p.page;
    theme.foreground = p.text;
    theme.muted = p.fill;
    theme.muted_foreground = p.soft;
    theme.selection = p.blue.opacity(0.22);
    theme
}

fn code_colours(p: &Palette) -> SyntaxColors {
    let color = |c: Hsla| {
        let c = c.to_rgb();
        let [r, g, b] = [c.r, c.g, c.b].map(|v| (v * 255.).round() as u8);
        serde_json::json!({ "color": format!("#{r:02x}{g:02x}{b:02x}") })
    };
    let with = |c: Hsla, key: &str, value: serde_json::Value| {
        let mut style = color(c);
        style[key] = value;
        style
    };
    serde_json::from_value(serde_json::json!({
        "keyword": color(p.keyword),
        "operator": color(p.text),
        "preproc": color(p.keyword),
        "attribute": color(p.kind),
        "boolean": color(p.keyword),
        "constant": color(p.keyword),
        "number": color(p.number),
        "property": color(p.function),
        "embedded": color(p.text),
        "function": color(p.function),
        "constructor": color(p.kind),
        "title": with(p.function, "font_weight", 600.into()),
        "string": color(p.string),
        "string.escape": color(p.number),
        "string.regex": color(p.string),
        "string.special": color(p.string),
        "string.special.symbol": color(p.number),
        "text.literal": color(p.string),
        "link_text": color(p.function),
        "link_uri": color(p.string),
        "type": color(p.kind),
        "enum": color(p.kind),
        "variant": color(p.kind),
        "variable": color(p.text),
        "variable.special": color(p.number),
        "tag": color(p.function),
        "label": color(p.function),
        "comment": with(p.faint, "font_style", "italic".into()),
        "comment.doc": with(p.faint, "font_style", "italic".into()),
        "punctuation": color(p.text),
        "punctuation.bracket": color(p.text),
        "punctuation.delimiter": color(p.text),
        "punctuation.special": color(p.keyword),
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
        theme.mono_font_size = px(settings.code_font_size.unwrap_or(font_size - 1.));
        theme.radius = px(5.);
        theme.radius_lg = px(6.);
        theme.shadow = true;
        theme.focus_ring = false;
        // Over the end of the session list, where they hide nothing one works with.
        theme.notification.placement = Anchor::BottomLeft;
        theme.notification.margins.left = px(8.);
        theme.notification.margins.bottom = STATUS_BAR + px(8.);
        theme.notification.width = px(272.);
        let mut code = (*theme.highlight_theme).clone();
        code.style.syntax = code_colours(&p);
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
        c.accent = p.chosen;
        c.window_border = p.edge;
        c.accent_foreground = p.text;
        c.secondary = p.fill;
        c.secondary_hover = p.fill_hover;
        c.secondary_active = p.fill_hover;
        c.secondary_foreground = p.text;
        c.primary = p.blue;
        c.primary_foreground = p.on_blue;
        c.primary_hover = p.blue.opacity(0.88);
        c.primary_active = p.blue.opacity(0.78);
        c.button = transparent_black();
        c.button_foreground = p.text;
        c.button_hover = p.fill;
        c.button_active = p.fill_hover;
        c.button_primary = p.blue;
        c.button_primary_foreground = p.on_blue;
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
        c.list_active = p.chosen;
        c.list_active_border = p.chosen;
        c.tab_bar = p.bar;
        c.tab = p.bar;
        c.tab_active = p.page;
        c.tab_foreground = p.soft;
        c.tab_active_foreground = p.text;
        c.tab_bar_segmented = p.fill;
        c.input = p.edge;
        c.ring = p.blue.opacity(0.5);
        c.caret = p.text;
        c.link = p.blue;
        c.link_hover = p.blue;
        c.link_active = p.blue;
        c.selection = p.blue.opacity(0.22);
        c.success = p.green;
        c.danger = p.red;
        c.danger_foreground = p.page;
        c.danger_hover = p.red.opacity(0.88);
        c.danger_active = p.red.opacity(0.78);
        c.warning = p.orange;
        c.info = p.blue;
        // The knob is dark on the dark theme.
        c.switch = if dark { p.edge } else { p.fill_hover };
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
