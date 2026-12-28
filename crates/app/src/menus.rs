//! The menus of the app: native ones on macOS, and one behind the button in the title bar.

use crate::places::Place;
use crate::*;
use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};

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
                MenuItem::action("Left column", ToggleSidebar),
                MenuItem::action("Files", ShowExplorer),
                MenuItem::action("Panels", TogglePane),
                MenuItem::action("Conversation", ToggleConversation),
                MenuItem::action("Changes", ToggleChanges),
                MenuItem::action("Terminal", ToggleTerminal),
                MenuItem::action("Debugger", ShowDebugger),
                MenuItem::action("Browser", OpenBrowser),
                line(),
                MenuItem::action("Split to the right", SplitRight),
                MenuItem::action("Agent on the left", ToggleAgentSide),
                MenuItem::action("Reset the layout", ResetPanels),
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
        menu(PLACES, places().collect()),
    ]
}

const PLACES: &str = "Go";

fn places() -> impl Iterator<Item = MenuItem> {
    let all = Place::ALL.into_iter().enumerate();
    all.map(|(n, place)| MenuItem::action(place.label(), GoTo(n)))
}

/// Fills a menu with what the native ones have. `on` says which entries have a tick.
fn fill(
    menu: PopupMenu,
    items: impl IntoIterator<Item = MenuItem>,
    on: &impl Fn(&dyn Action) -> bool,
) -> PopupMenu {
    items.into_iter().fold(menu, |menu, item| match item {
        MenuItem::Separator => menu.separator(),
        MenuItem::Action { name, action, .. } => {
            let item = PopupMenuItem::new(name).checked(on(&*action));
            menu.item(item.action(action))
        }
        _ => menu,
    })
}

/// The menu behind the button: the usual things, the others in groups, and the places.
pub fn all(
    menu: PopupMenu,
    agent_left: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let on = move |action: &dyn Action| agent_left && action.partial_eq(&ToggleAgentSide);
    // Copy and the like are for what had the keyboard before.
    let menu = match window.focused(cx) {
        Some(focused) => menu.action_context(focused),
        None => menu,
    };
    let first = [
        MenuItem::action("New session", NewSessionAction),
        MenuItem::action("New window", NewWindow),
        MenuItem::action("Open folder…", OpenFolder),
        MenuItem::separator(),
    ];
    let mut menu = fill(menu.min_w(px(240.)), first, &on);
    for (n, group) in menus().into_iter().enumerate() {
        if group.name == PLACES {
            continue;
        }
        let name = if n == 0 { "File".into() } else { group.name };
        let items = std::cell::Cell::new(Some(group.items));
        menu = menu.submenu(name, window, cx, move |menu, _, _| {
            fill(menu.min_w(px(240.)), items.take().unwrap_or_default(), &on)
        });
    }
    let last = [
        MenuItem::separator(),
        MenuItem::action("All commands", OpenPalette),
        MenuItem::action("Quit", Quit),
    ];
    let rest = [MenuItem::separator()].into_iter().chain(places());
    fill(menu, rest.chain(last), &on)
}

pub fn set(cx: &mut App) {
    cx.set_menus(menus());
}
