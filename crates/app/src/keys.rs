//! Keyboard shortcuts, and what a person changed about them.

use gpui_kit::component::kbd::Kbd;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::rc::Rc;

/// What the parts the window is made of bind by themselves.
struct Kit(Vec<KeyBinding>);

impl Global for Kit {}

pub enum Keys {
    /// Those of an action, by its name. They can be changed.
    Of(&'static str),
    /// Part of how text is written.
    Fixed(&'static str),
}
use Keys::{Fixed, Of};

/// What the settings list. Shown with Cmd in place of Ctrl on macOS.
pub const LIST: [(&str, &[(&str, Keys)]); 7] = [
    (
        "General",
        &[
            ("Search sessions and commands", Of("debil::OpenPalette")),
            ("New session", Of("debil::NewSessionAction")),
            ("Open file by name", Of("debil::OpenFile")),
            ("Find in files", Of("debil::FindInFiles")),
            ("Settings", Of("debil::OpenSettings")),
            ("Toggle sidebar", Of("debil::ToggleSidebar")),
            ("Switch between agents and IDE", Of("debil::ToggleSurface")),
            ("New tab", Of("debil::NewTab")),
            ("Close tab", Of("debil::CloseTab")),
            ("Next tab", Of("debil::NextTab")),
            ("Previous tab", Of("debil::PreviousTab")),
            ("Back", Of("debil::GoBack")),
            ("Forward", Of("debil::GoForward")),
            ("New window", Of("debil::NewWindow")),
            ("Files of the project", Of("debil::ShowExplorer")),
            ("Debugger", Of("debil::ShowDebugger")),
            ("Open a folder", Of("debil::OpenFolder")),
            ("Agents, Editor, Wiki and the rest", Fixed("Ctrl+1 to 7")),
            ("Quit", Of("debil::Quit")),
        ],
    ),
    (
        "Sessions",
        &[
            ("Next one that waits for you", Of("debil::NextWaiting")),
            ("Session below", Of("debil::NextSession")),
            ("Session above", Of("debil::PreviousSession")),
            ("Mark as done", Of("debil::MarkDone")),
            ("Copy a link to it", Of("debil::CopyLink")),
            ("Changes", Of("debil::ToggleChanges")),
            ("Panels beside it", Of("debil::TogglePane")),
            ("Split to the right", Of("debil::SplitRight")),
            ("Terminal", Of("debil::ToggleTerminal")),
            ("Allow a request", Of("debil::AllowRequest")),
            ("Always allow it", Of("debil::AllowAlways")),
            ("Reject a request", Of("debil::RejectRequest")),
            ("Stop the agent", Of("debil::StopTurn")),
        ],
    ),
    (
        "Message box",
        &[
            ("Send", Fixed("Enter")),
            ("Queue while the agent works", Fixed("Ctrl+Enter")),
            ("New line", Fixed("Shift+Enter")),
            ("Next mode", Of("debil::CycleMode")),
            ("Choose model", Of("debil::OpenModels")),
            ("Earlier messages", Fixed("↑")),
        ],
    ),
    (
        "Changes",
        &[
            ("Next and previous line", Fixed("J, K")),
            ("Next and previous change", Fixed("N, P")),
            ("Next and previous file", Fixed("], [")),
            ("Next and previous comment", Fixed("Shift+N, Shift+P")),
            ("Comment", Fixed("C")),
            ("Suggest a change", Fixed("S")),
            ("Add the comment to the others", Fixed("Ctrl+Enter")),
            ("Send the comment now", Fixed("Ctrl+Shift+Enter")),
            ("Fold the file as viewed and go on", Fixed("V")),
            ("Stage the part and go on", Fixed("Alt+Y")),
            ("Stage the part and go back", Fixed("Alt+Shift+Y")),
            ("Stage the file", Fixed("Shift+A")),
            ("Side by side", Fixed("U")),
            ("Open the line in the editor", Fixed("Ctrl+O")),
            ("Find in the changes", Fixed("Ctrl+F")),
        ],
    ),
    (
        "Browser",
        &[
            ("Load the page again", Fixed("F5")),
            ("Page before", Fixed("Alt+←")),
            ("Page after", Fixed("Alt+→")),
            ("Find on the page", Fixed("Ctrl+F")),
            ("Print the page", Fixed("Ctrl+P")),
            ("Developer tools", Fixed("F12")),
        ],
    ),
    (
        "Editor",
        &[
            ("Save", Of("debil::SaveFile")),
            ("Change with AI", Of("debil::InlineCommand")),
            ("Add selection to the message", Of("debil::AddToChat")),
            ("Go to the definition", Of("input::GoToDefinition")),
            ("Find uses", Of("debil::FindUses")),
            ("Go to a symbol in the file", Of("debil::GoToSymbol")),
            ("Go to a line", Of("debil::GoToLine")),
            ("Rename a symbol", Of("debil::RenameSymbol")),
            ("Format the file", Of("debil::FormatFile")),
            ("Accept a suggestion, go to the next edit", Fixed("Tab")),
            ("Paste, fitted to the file", Fixed("Ctrl+Alt+V")),
            ("Explain a name", Fixed("Ctrl+Shift+Click")),
            ("Explain, refactor, fix", Fixed("Ctrl+.")),
            ("Move the line up, down", Fixed("Alt+↑, Alt+↓")),
            ("Copy the line up, down", Fixed("Ctrl+Alt+Shift+↑, ↓")),
            ("Delete the line", Fixed("Ctrl+Shift+K")),
            ("Make it a comment", Fixed("Ctrl+/")),
            ("Next, previous problem", Fixed("F8, Shift+F8")),
            ("Next change in the file", Fixed("Alt+.")),
            ("Previous change in the file", Fixed("Alt+,")),
            ("Accept the change of the agent", Fixed("Alt+Y")),
            ("Reject the change of the agent", Fixed("Ctrl+Alt+Z")),
            ("Accept the new code", Fixed("Ctrl+Enter")),
            ("Reject the new code", Fixed("Ctrl+Shift+Backspace")),
        ],
    ),
    (
        "Debugger",
        &[
            ("Run the tests", Fixed("Alt+Shift+T")),
            ("Start, or go on", Fixed("F4, F5")),
            ("Stop", Fixed("Shift+F5")),
            ("Start again", Fixed("Ctrl+Shift+F5")),
            ("Pause", Fixed("F6")),
            ("Next line", Fixed("F10")),
            ("Into the call", Fixed("F11")),
            ("Out of the function", Fixed("Shift+F11")),
            ("Add or remove a breakpoint", Fixed("F9")),
            ("Condition or message of a breakpoint", Fixed("Shift+F9")),
        ],
    ),
];

/// What VS Code and its relatives call the same thing.
const ELSEWHERE: [(&str, &str); 18] = [
    ("workbench.action.quickOpen", "debil::OpenFile"),
    ("workbench.action.showCommands", "debil::OpenPalette"),
    ("workbench.action.findInFiles", "debil::FindInFiles"),
    ("workbench.action.openSettings", "debil::OpenSettings"),
    (
        "workbench.action.toggleSidebarVisibility",
        "debil::ToggleSidebar",
    ),
    (
        "workbench.action.terminal.toggleTerminal",
        "debil::ToggleTerminal",
    ),
    ("workbench.action.closeActiveEditor", "debil::CloseTab"),
    ("workbench.action.splitEditor", "debil::SplitRight"),
    ("workbench.action.navigateBack", "debil::GoBack"),
    ("workbench.action.navigateForward", "debil::GoForward"),
    ("workbench.action.quit", "debil::Quit"),
    ("workbench.action.files.save", "debil::SaveFile"),
    ("editor.action.formatDocument", "debil::FormatFile"),
    ("editor.action.goToReferences", "debil::FindUses"),
    ("editor.action.rename", "debil::RenameSymbol"),
    ("workbench.action.gotoSymbol", "debil::GoToSymbol"),
    ("workbench.action.gotoLine", "debil::GoToLine"),
    ("editor.action.revealDefinition", "input::GoToDefinition"),
];

pub fn from_elsewhere(command: &str) -> Option<&'static str> {
    let found = ELSEWHERE.iter().find(|(theirs, _)| *theirs == command);
    found.map(|(_, ours)| *ours)
}

/// Binds all keys, with those a person changed. Can be called again after another change.
pub fn bind(changed: &BTreeMap<String, String>, cx: &mut App) {
    if !cx.has_global::<Kit>() {
        let kit = cx.key_bindings().borrow().bindings().cloned().collect();
        cx.set_global(Kit(kit));
    }
    let kit = cx.global::<Kit>().0.clone();
    let own = replaced(crate::own_keys(), changed, |keys, action, terminal| {
        let context = KeyBindingContextPredicate::parse("Terminal").ok();
        let context = context.filter(|_| terminal).map(Into::into);
        KeyBinding::load(keys, action, context, false, None, cx)
            .inspect_err(|error| log::warn!("a changed shortcut: {error}"))
            .ok()
    });
    cx.clear_key_bindings();
    cx.bind_keys(kit);
    cx.bind_keys(own);
}

/// `load` makes a binding, either for everywhere or for the terminal.
fn replaced(
    mut own: Vec<KeyBinding>,
    changed: &BTreeMap<String, String>,
    load: impl Fn(&str, Box<dyn Action>, bool) -> Option<KeyBinding>,
) -> Vec<KeyBinding> {
    for (name, keys) in changed {
        let Some(old) = own.iter().find(|b| is_of(b, name)).cloned() else {
            continue;
        };
        let Some(new) = load(keys, old.action().boxed_clone(), false) else {
            continue;
        };
        // If none of the keys works in the terminal, the new one does not either.
        let left = |old: &KeyBinding| {
            let there = |b: &KeyBinding| b.predicate().is_some_and(|place| place.to_string() == "Terminal");
            own.iter().any(|b| is_no_action(b.action()) && there(b) && b.keystrokes() == old.keystrokes())
        };
        let shell = own.iter().filter(|b| is_of(b, name)).all(left);
        own.retain(|b| !is_of(b, name));
        own.push(new);
        if shell {
            own.extend(load(keys, NoAction.boxed_clone(), true));
        }
    }
    own
}

/// Whether it is the key of this action that works everywhere.
fn is_of(binding: &KeyBinding, name: &str) -> bool {
    binding.predicate().is_none() && binding.action().name() == name
}

/// The key of an action as people read it.
pub fn shown(name: &str, cx: &App) -> String {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let first = keymap.bindings().find(|b| is_of(b, name));
    // One that only works in its own place cannot be changed, but it is a key.
    let first = first.or_else(|| keymap.bindings().find(|b| b.action().name() == name));
    let key = first.and_then(|b| b.keystrokes().first());
    key.map_or(String::new(), |key| Kbd::format(key.inner()))
}

/// The key that an action has when nobody changed it.
pub fn first(name: &str) -> Option<Keystroke> {
    let own = crate::own_keys();
    let first = own.iter().find(|b| is_of(b, name))?;
    Some(first.keystrokes().first()?.inner().clone())
}

/// Why a key cannot be the one of an action, if so.
pub fn problem(name: &str, key: &Keystroke, cx: &App) -> Option<String> {
    let m = key.modifiers;
    let function = key
        .key
        .strip_prefix('f')
        .is_some_and(|n| n.parse::<u8>().is_ok());
    if !(m.control || m.alt || m.platform || function) {
        return Some(
            "Use Ctrl, Alt or a function key with it, or you could not type any more.".into(),
        );
    }
    let keymap = cx.key_bindings();
    let hits = keymap
        .borrow()
        .all_bindings_for_input(std::slice::from_ref(key));
    let shown = Kbd::format(key);
    for hit in hits {
        if is_no_action(hit.action()) || hit.action().name() == name {
            continue;
        }
        if hit.predicate().is_none() {
            let other = label(hit.action().name());
            return Some(format!("{shown} is already used for “{other}”."));
        }
        let text = |place: Rc<KeyBindingContextPredicate>| place.to_string() == "Input";
        if hit.predicate().is_some_and(text) {
            return Some(format!("{shown} is needed to write text."));
        }
    }
    None
}

pub fn label(name: &str) -> &str {
    let mut all = LIST.iter().flat_map(|(_, keys)| keys.iter());
    let found = all.find(|(_, keys)| matches!(keys, Of(action) if *action == name));
    found.map_or(name, |(label, _)| label)
}

/// The keys of a test, with Cmd on macOS as in `cmd!`.
#[cfg(test)]
pub fn pressed(keys: &str) -> String {
    match cfg!(target_os = "macos") {
        true => keys.replace("ctrl-", "cmd-"),
        false => keys.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(keys: &str, action: Box<dyn Action>, terminal: bool) -> Option<KeyBinding> {
        let keys: &'static str = keys.to_owned().leak();
        Keystroke::parse(keys).ok()?;
        Some(match (terminal, action.name()) {
            (true, _) => KeyBinding::new(keys, NoAction, Some("Terminal")),
            (_, "debil::OpenPalette") => KeyBinding::new(keys, crate::OpenPalette, None),
            (_, "debil::OpenFile") => KeyBinding::new(keys, crate::OpenFile, None),
            _ => KeyBinding::new(keys, crate::ToggleTerminal, None),
        })
    }

    fn keys_of(own: &[KeyBinding], name: &str) -> Vec<String> {
        let own = own.iter().filter(|b| is_of(b, name));
        own.map(|b| b.keystrokes()[0].unparse(OperatingSystem::Linux))
            .collect()
    }

    #[::core::prelude::v1::test]
    fn every_listed_action_has_a_key() {
        for (_, name) in ELSEWHERE {
            assert_ne!(label(name), name, "{name} is not listed");
        }
        let own = crate::own_keys();
        for (label, keys) in LIST.iter().flat_map(|(_, keys)| keys.iter()) {
            if let Of(name) = keys {
                assert!(own.iter().any(|b| is_of(b, name)), "{label}: {name}");
            }
        }
    }

    #[::core::prelude::v1::test]
    fn a_changed_key_takes_the_place_of_the_old_ones() {
        let changed = |name: &str, keys: &str| BTreeMap::from([(name.into(), keys.into())]);
        let palette = "debil::OpenPalette";
        let free = |own: &[KeyBinding], key: &str| {
            let key = Keystroke::parse(key.to_owned().leak()).unwrap();
            own.iter().any(|b| {
                is_no_action(b.action()) && b.match_keystrokes(std::slice::from_ref(&key)).is_some()
            })
        };
        assert_eq!(keys_of(&crate::own_keys(), palette).len(), 3);

        let own = replaced(crate::own_keys(), &changed(palette, "ctrl-y"), load);
        assert_eq!(keys_of(&own, palette), ["ctrl-y"]);
        // One of its keys works in the terminal, so another one has to as well.
        assert!(!free(&own, "ctrl-y"));
        let own = replaced(crate::own_keys(), &changed("debil::OpenFile", "ctrl-y"), load);
        assert!(
            cfg!(target_os = "macos") || free(&own, "ctrl-y"),
            "the shell keeps it"
        );

        let own = replaced(
            crate::own_keys(),
            &changed("debil::ToggleTerminal", "ctrl-y"),
            load,
        );
        assert!(!free(&own, "ctrl-y"));

        let own = replaced(crate::own_keys(), &changed(palette, "nonsense-key-"), load);
        assert_eq!(keys_of(&own, palette).len(), 3);
        let own = replaced(crate::own_keys(), &changed("debil::Gone", "ctrl-y"), load);
        assert_eq!(own.len(), crate::own_keys().len());
    }
}
