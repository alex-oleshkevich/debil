//! The debugger in the IDE view: breakpoints beside the text, a panel with the calls and the
//! variables, and the console below.

mod apart;
mod dots;
mod glue;
mod panel;
mod point;
mod testing;
mod values;

pub use apart::{Apart, debug_keys};
pub use dots::{Beside, Dots, picture};
pub use glue::menu_beside;
pub use panel::{DebugPanel, Wish};
pub use point::{edit_point, gutter_menu};
pub use values::expression_at;

use gpui_kit::actions;

actions!(
    debil,
    [
        StartDebug,
        StopDebug,
        RestartDebug,
        PauseDebug,
        StepOver,
        StepInto,
        StepOut,
        TogglePoint,
        EditPoint,
        SwitchPoint,
        RunTests
    ]
);
