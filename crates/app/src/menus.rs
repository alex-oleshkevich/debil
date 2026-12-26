//! The menus of the app: native ones on macOS, a bar in the title elsewhere.

use crate::*;
use gpui_kit::base::GlobalState;
use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

fn menus() -> Vec<Menu> {
    let menu = |name: &'static str, items: Vec<MenuItem>| Menu {
        name: name.into(),
        items,
        disabled: false,
    };
    let line = MenuItem::separator;
    vec![
        menu(
            if cfg!(target_os = "macos") {
                "debil"
            } else {
                "File"
            },
            vec![
                MenuItem::action("New session", NewSessionAction),
                MenuItem::action("New tab", NewTab),
                MenuItem::action("New window", NewWindow),
                line(),
                MenuItem::action("Open folder…", OpenFolder),
                MenuItem::action("Folder on a server…", OpenOnServer),
                MenuItem::action("Folder in a container…", OpenInContainer),
                MenuItem::action("Clone repository…", CloneRepository),
                line(),
                MenuItem::action("Open file…", OpenFile),
                MenuItem::action("Save file", SaveFile),
                line(),
                MenuItem::action("Settings", OpenSettings),
                line(),
                MenuItem::action("Close", CloseTab),
                MenuItem::action("Quit", Quit),
            ],
        ),
        menu(
            "Edit",
            vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
                line(),
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::os_action("Select all", SelectAll, OsAction::SelectAll),
                line(),
                MenuItem::action("Find in files", FindInFiles),
                MenuItem::action("Go to a symbol…", GoToSymbol),
                MenuItem::action("Go to a line…", GoToLine),
            ],
        ),
        menu(
            "View",
            vec![
                MenuItem::action("Search and commands…", OpenPalette),
                line(),
                MenuItem::action("Editor or agents", ToggleSurface),
                MenuItem::action("All sessions", ShowSessions),
                line(),
                MenuItem::action("List of sessions", ToggleSidebar),
                MenuItem::action("Details", TogglePane),
                MenuItem::action("Changes", ToggleChanges),
                MenuItem::action("Terminal", ToggleTerminal),
                MenuItem::action("Browser", OpenBrowser),
                line(),
                MenuItem::action("Back", GoBack),
                MenuItem::action("Forward", GoForward),
            ],
        ),
        menu(
            "Session",
            vec![
                MenuItem::action("Next one that waits for you", NextWaiting),
                MenuItem::action("Next session", NextSession),
                MenuItem::action("Previous session", PreviousSession),
                line(),
                MenuItem::action("Allow", AllowRequest),
                MenuItem::action("Always allow", AllowAlways),
                MenuItem::action("Reject", RejectRequest),
                MenuItem::action("Stop the agent", StopTurn),
                line(),
                MenuItem::action("Choose a model…", OpenModels),
                MenuItem::action("Next mode", CycleMode),
                line(),
                MenuItem::action("Mark as done", MarkDone),
                MenuItem::action("Copy link", CopyLink),
            ],
        ),
    ]
}

pub fn set(cx: &mut App) {
    cx.set_menus(menus());
    let owned = menus().into_iter().map(Menu::owned).collect();
    GlobalState::global_mut(cx).set_app_menus(owned);
}
