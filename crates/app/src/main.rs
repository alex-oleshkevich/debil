//! debil: a desktop command center for coding agents.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod android_view;
mod arena;
mod automations;
mod browser_view;
mod changes;
mod codemap_view;
mod composer;
mod csv_view;
mod customize_view;
mod desktop;
mod diagram;
mod edit;
mod editor;
mod editor_pages;
mod explorer;
mod fetching;
mod file_page;
mod find;
#[cfg(all(test, feature = "driver"))]
mod headless;
mod home;
mod inline;
mod keys;
mod language;
mod lens;
mod lines;
mod login;
mod menus;
mod model;
mod model_picker;
mod needs;
mod news;
mod next_edit;
mod overview;
mod page;
mod palette;
mod pane;
mod pdf_view;
mod picture;
mod places;
mod player;
mod progress;
mod pull_view;
mod question;
mod remote;
mod report;
mod debugger;
mod review;
mod review_bar;
mod session_view;
mod sessions_page;
mod settings_view;
mod shell;
mod sidebar;
mod splits;
mod stop_window;
mod symbols;
mod terminal;
mod theme;
mod tray;
mod tui_view;
mod ui;
mod voice;
mod wiki;
mod window_place;
mod windows;

use debil_core::config;
use debil_core::host;
use debil_core::single;
use debil_core::store::Store;
use gpui_kit::component::TitleBar;
use gpui_kit::component::input::{GoToDefinition, Indent, Outdent};
use gpui_kit::*;
use model::Model;
use shell::Start;
use std::path::PathBuf;

/// Goes to one of the places, in the order of the menu.
#[derive(Clone, PartialEq, gpui_kit::Action)]
#[action(namespace = debil, no_json)]
pub struct GoTo(pub usize);

actions!(
    debil,
    [
        AddToChat,
        AllowAlways,
        AllowRequest,
        AcceptPart,
        RejectPart,
        NextPart,
        PreviousPart,
        CloseTab,
        CopyLink,
        CopyText,
        CycleMode,
        FindInFiles,
        FindText,
        FindUses,
        FormatFile,
        NextChange,
        PreviousChange,
        GoBack,
        GoForward,
        GoToLine,
        GoToSymbol,
        InlineCommand,
        MarkDone,
        NewSessionAction,
        NewTab,
        NewWindow,
        NextSession,
        NextTab,
        NextWaiting,
        OpenFile,
        OpenFolder,
        OpenOnServer,
        OpenInContainer,
        CloneRepository,
        OpenModels,
        OpenPalette,
        OpenSettings,
        OpenTools,
        PageBack,
        PageForward,
        PasteText,
        PreviousSession,
        PreviousTab,
        PrintPage,
        Quit,
        RejectRequest,
        ReloadPage,
        RenameSymbol,
        SaveFile,
        ShowSessions,
        ShowExplorer,
        ShowDebugger,
        MoveLineUp,
        MoveLineDown,
        CopyLineUp,
        CopyLineDown,
        DeleteLine,
        ToggleComment,
        NextProblem,
        PreviousProblem,
        SmartPaste,
        ResetPanels,
        SplitRight,
        StopTurn,
        ToggleAgentSide,
        ToggleChanges,
        ToggleConversation,
        OpenBrowser,
        TogglePane,
        ToggleSidebar,
        ToggleSurface,
        ToggleTerminal
    ]
);

/// Cmd on macOS, Ctrl elsewhere.
macro_rules! cmd {
    ($keys:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $keys)
        } else {
            concat!("ctrl-", $keys)
        }
    };
}
pub(crate) use cmd;

struct Pictures;

impl AssetSource for Pictures {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        match debugger::picture(path) {
            Some(picture) => Ok(Some(picture.into())),
            None => gpui_kit::assets::AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}

fn own_keys() -> Vec<KeyBinding> {
    let copy = if cfg!(target_os = "macos") {
        ["cmd-c", "cmd-v"]
    } else {
        ["ctrl-shift-c", "ctrl-shift-v"]
    };
    let mut keys = vec![
        KeyBinding::new(cmd!("n"), NewSessionAction, None),
        KeyBinding::new(cmd!(","), OpenSettings, None),
        KeyBinding::new(cmd!("shift-p"), OpenPalette, None),
        KeyBinding::new("f1", OpenPalette, None),
        KeyBinding::new(cmd!("k"), OpenPalette, None),
        KeyBinding::new(cmd!("p"), OpenFile, None),
        KeyBinding::new(cmd!("e"), OpenFile, None),
        KeyBinding::new(cmd!("o"), OpenFile, None),
        KeyBinding::new(cmd!("alt-o"), OpenFolder, None),
        KeyBinding::new(cmd!("shift-e"), ShowExplorer, None),
        KeyBinding::new(cmd!("shift-d"), ShowDebugger, None),
        KeyBinding::new(cmd!("shift-f"), FindInFiles, None),
        KeyBinding::new(cmd!("alt--"), GoBack, None),
        KeyBinding::new(cmd!("alt-_"), GoForward, None),
        KeyBinding::new(cmd!("["), GoBack, None),
        KeyBinding::new(cmd!("]"), GoForward, None),
        KeyBinding::new(cmd!("t"), NewTab, None),
        KeyBinding::new(cmd!("w"), CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new("alt-down", NextSession, None),
        KeyBinding::new("alt-up", PreviousSession, None),
        KeyBinding::new("alt-j", NextWaiting, None),
        KeyBinding::new(cmd!("shift-n"), NewWindow, None),
        KeyBinding::new(cmd!("b"), ToggleSidebar, None),
        KeyBinding::new(cmd!("alt-b"), TogglePane, None),
        KeyBinding::new(cmd!("\\"), SplitRight, None),
        KeyBinding::new(cmd!("?"), ToggleSurface, None),
        KeyBinding::new(cmd!("shift-g"), ToggleChanges, None),
        KeyBinding::new(cmd!("alt-d"), MarkDone, None),
        KeyBinding::new(cmd!("alt-l"), CopyLink, None),
        KeyBinding::new(cmd!("j"), ToggleTerminal, None),
        KeyBinding::new("ctrl-`", ToggleTerminal, None),
        KeyBinding::new(cmd!("."), CycleMode, None),
        KeyBinding::new(cmd!("alt-/"), OpenModels, None),
        KeyBinding::new("alt-shift-a", AllowRequest, None),
        KeyBinding::new("alt-enter", AllowRequest, None),
        KeyBinding::new("alt-shift-q", AllowAlways, None),
        KeyBinding::new("alt-shift-enter", AllowAlways, None),
        KeyBinding::new("alt-shift-x", RejectRequest, None),
        // On macOS the other one deletes a word.
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-alt-backspace"
            } else {
                "alt-backspace"
            },
            RejectRequest,
            None,
        ),
        KeyBinding::new(cmd!("shift-backspace"), StopTurn, None),
        KeyBinding::new(cmd!("s"), SaveFile, None),
        KeyBinding::new("f12", GoToDefinition, None),
        KeyBinding::new("alt-shift-f12", FindUses, None),
        KeyBinding::new("shift-f12", FindUses, None),
        KeyBinding::new("f2", RenameSymbol, None),
        KeyBinding::new("alt-shift-t", debugger::RunTests, Some("Files")),
        KeyBinding::new("f4", debugger::StartDebug, Some("Files")),
        KeyBinding::new("f5", debugger::StartDebug, Some("Files")),
        KeyBinding::new("shift-f5", debugger::StopDebug, Some("Files")),
        KeyBinding::new(cmd!("shift-f5"), debugger::RestartDebug, Some("Files")),
        KeyBinding::new("f6", debugger::PauseDebug, Some("Files")),
        KeyBinding::new("f9", debugger::TogglePoint, Some("Files")),
        KeyBinding::new("shift-f9", debugger::EditPoint, Some("Files")),
        KeyBinding::new("f10", debugger::StepOver, Some("Files")),
        KeyBinding::new("f11", debugger::StepInto, Some("Files")),
        KeyBinding::new(cmd!("f11"), debugger::StepInto, Some("Files")),
        KeyBinding::new("shift-f11", debugger::StepOut, Some("Files")),
        KeyBinding::new(cmd!("shift-i"), FormatFile, None),
        KeyBinding::new("shift-alt-f", FormatFile, None),
        KeyBinding::new("alt-.", NextPart, Some("Files")),
        KeyBinding::new("alt-,", PreviousPart, Some("Files")),
        KeyBinding::new("f7", NextPart, Some("Files")),
        KeyBinding::new("shift-f7", PreviousPart, Some("Files")),
        KeyBinding::new("f8", NextProblem, Some("Files")),
        KeyBinding::new("shift-f8", PreviousProblem, Some("Files")),
        KeyBinding::new("alt-up", MoveLineUp, Some("Files > Input")),
        KeyBinding::new("alt-down", MoveLineDown, Some("Files > Input")),
        KeyBinding::new(cmd!("alt-shift-up"), CopyLineUp, Some("Files > Input")),
        KeyBinding::new(cmd!("alt-shift-down"), CopyLineDown, Some("Files > Input")),
        KeyBinding::new(cmd!("shift-k"), DeleteLine, Some("Files > Input")),
        KeyBinding::new(cmd!("/"), ToggleComment, Some("Files > Input")),
        KeyBinding::new("alt-y", AcceptPart, Some("Files")),
        KeyBinding::new(cmd!("alt-z"), RejectPart, Some("Files")),
        KeyBinding::new("alt-n", RejectPart, Some("Files")),
        KeyBinding::new("alt-l", NextChange, Some("Files")),
        KeyBinding::new("alt-h", PreviousChange, Some("Files")),
        KeyBinding::new(cmd!("g"), GoToLine, None),
        KeyBinding::new(cmd!("shift-o"), GoToSymbol, None),
        KeyBinding::new(cmd!("i"), InlineCommand, None),
        KeyBinding::new(cmd!(">"), AddToChat, None),
        KeyBinding::new(cmd!("l"), AddToChat, None),
        KeyBinding::new(cmd!("alt-v"), SmartPaste, Some("Files")),
        KeyBinding::new(cmd!("f"), FindText, Some("Files")),
        KeyBinding::new(cmd!("f"), FindText, Some("Changes")),
        KeyBinding::new(cmd!("f"), FindText, Some("Browser")),
        // A key that works everywhere only gives way to the innermost place.
        KeyBinding::new(cmd!("p"), PrintPage, Some("Browser")),
        KeyBinding::new(cmd!("p"), PrintPage, Some("Page")),
        KeyBinding::new(cmd!("p"), PrintPage, Some("Browser > Input")),
        KeyBinding::new("f12", OpenTools, Some("Browser")),
        KeyBinding::new("f12", OpenTools, Some("Page")),
        KeyBinding::new(cmd!("shift-i"), OpenTools, Some("Browser")),
        KeyBinding::new("f5", ReloadPage, Some("Browser")),
        KeyBinding::new(cmd!("r"), ReloadPage, Some("Browser")),
        KeyBinding::new(cmd!("q"), Quit, None),
        // In the editor they move lines, and everywhere else they go back and forward.
        KeyBinding::new(cmd!("["), Outdent, Some("Files > Input")),
        KeyBinding::new(cmd!("]"), Indent, Some("Files > Input")),
        KeyBinding::new(copy[0], CopyText, Some("Terminal")),
        KeyBinding::new(copy[1], PasteText, Some("Terminal")),
    ];
    keys.extend(review::bindings());
    // These belong to the program in the terminal while it has the focus.
    let shell_keys = [
        // Without this it would copy what is selected elsewhere in the window.
        "ctrl-c",
        "ctrl-n",
        "ctrl-k",
        "ctrl-p",
        "ctrl-o",
        "ctrl-[",
        "ctrl-]",
        "ctrl-t",
        "ctrl-w",
        "ctrl-b",
        "ctrl-g",
        "ctrl-/",
        "ctrl-\\",
        "ctrl-e",
        "ctrl-s",
        "ctrl-q",
        "alt-enter",
        "alt-shift-enter",
        "alt-backspace",
        "alt-up",
        "alt-down",
        "alt-left",
        "alt-right",
        "alt-l",
        "alt-h",
        "alt-shift-a",
        "alt-shift-q",
        "alt-shift-x",
        "tab",
        "shift-tab",
        "f2",
        "shift-f12",
        "shift-alt-f",
    ];
    // On macOS they move by words.
    if !cfg!(target_os = "macos") {
        keys.push(KeyBinding::new("alt-left", GoBack, None));
        keys.push(KeyBinding::new("alt-right", GoForward, None));
    }
    for place in ["Browser", "Page", "Browser > Input"] {
        keys.push(KeyBinding::new("alt-left", PageBack, Some(place)));
        keys.push(KeyBinding::new("alt-right", PageForward, Some(place)));
    }
    keys.extend(shell_keys.map(|key| KeyBinding::new(key, NoAction, Some("Terminal"))));
    // Help, Tab and a new line in many programs. The palette has another key.
    keys.extend(["f1", "ctrl-i", "ctrl-j"].map(|key| KeyBinding::new(key, NoAction, Some("TerminalApp"))));
    let places = [
        cmd!("1"),
        cmd!("2"),
        cmd!("3"),
        cmd!("4"),
        cmd!("5"),
        cmd!("6"),
        cmd!("7"),
    ];
    let places = places.iter().enumerate();
    keys.extend(places.map(|(n, key)| KeyBinding::new(key, GoTo(n), None)));
    keys
}

const HELP: &str = "\
Usage: debil [FOLDER | FILE | SERVER:/FOLDER | docker:CONTAINER:/FOLDER | debil://session/ID]

Opens the window. With FILE in the editor, a new session in FOLDER, on SERVER over ssh or in a container if
there is one, or with the session of a link.

  DEBIL_CONFIG_DIR  settings, rules and the local ACP registry (default ~/.config/debil)
  DEBIL_DATA_DIR    sessions and worktrees (default ~/.local/share/debil)
  RUST_LOG=debug    log what agents print";

fn main() {
    if let Some(done) = debil_core::askpass::answer() {
        if done.is_err() {
            // ssh takes this for "no answer".
            std::process::exit(1);
        }
        return;
    }
    let argument = std::env::args_os().nth(1);
    let text = argument.as_ref().and_then(|a| a.to_str());
    match text {
        Some("-h" | "--help") => return println!("{HELP}"),
        Some("-V" | "--version") => return println!("debil {}", env!("CARGO_PKG_VERSION")),
        Some("--mcp") => {
            if let Err(error) = debil_core::bridge::pipe() {
                eprintln!("{error:#}");
                std::process::exit(1);
            }
            return;
        }
        _ => {}
    }
    report::start_log(&config::data_dir());
    let session = text
        .and_then(|a| a.strip_prefix(ui::SESSION_LINK))
        .map(|id| Start::Session(id.to_owned()));
    let folder = argument.map(PathBuf::from).filter(|_| session.is_none());
    let start = match folder
        .map(|f| match host::from_shown(&f) {
            // Looked at once there is a window that can say what went wrong.
            Some(far) if !f.exists() => Ok(far),
            _ => f
                .canonicalize()
                .map_err(|e| format!("{}: {e}", f.display())),
        })
        .transpose()
    {
        Ok(folder) => session.or(folder.map(Start::at)),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    let root = config::data_dir();
    let argument = match &start {
        Some(Start::Folder(path) | Start::File(path)) => path.display().to_string(),
        Some(Start::Session(id)) => format!("{}{id}", ui::SESSION_LINK),
        Some(Start::New) | None => String::new(),
    };
    let mut store = Store::open(root.clone());
    for _ in 0..20 {
        if store.is_ok() {
            break;
        }
        // The window that is open does it, unless it is about to be gone.
        if single::forward(&root, &argument).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
        store = Store::open(root.clone());
    }
    let store = match store {
        Ok(store) => store,
        Err(error) => {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
    };
    config::load_shell_path();
    let config_dir = config::config_dir();
    if let Err(error) = config::ensure_local_registry(&config_dir) {
        log::error!("{error:#}");
    }

    gpui_kit::application()
        .with_assets(Pictures)
        .run(move |cx| {
            debil_core::host::mark_window_thread();
            gpui_kit::init(cx);
            theme::load_fonts(cx);
            let model = cx.new(|cx| Model::new(store, config_dir, cx));
            model.update(cx, |model, cx| model.keep_prices(cx));
            picture::init(&model, cx);
            let changed = model.read(cx).settings.keys.clone();
            keys::bind(&changed, cx);
            menus::set(cx);
            let closing = model.clone();
            let place = window_place::Last::default();
            let (last, place_dir) = (place.clone(), root.clone());
            cx.on_app_quit(move |cx| {
                closing.update(cx, |model, _| model.shutdown());
                window_place::save(&place_dir, &last);
                async {}
            })
            .detach();
            windows::set_up(model, root, start, place, cx);
        });
}
