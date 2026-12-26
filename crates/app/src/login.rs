//! Starting with the computer.

use auto_launch::{AutoLaunch, AutoLaunchBuilder, MacOSLaunchMode};

fn entry() -> Result<AutoLaunch, String> {
    // An AppImage runs from a folder that is gone afterwards.
    let program = match std::env::var("APPIMAGE") {
        Ok(program) => program.into(),
        Err(_) => std::env::current_exe().map_err(|e| e.to_string())?,
    };
    AutoLaunchBuilder::new()
        .set_app_name("debil")
        .set_app_path(&program.display().to_string())
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .build()
        .map_err(|e| e.to_string())
}

pub fn is_on() -> bool {
    entry().is_ok_and(|entry| entry.is_enabled().unwrap_or(false))
}

pub fn set(on: bool) -> Result<(), String> {
    let entry = entry()?;
    let done = match on {
        true => entry.enable(),
        false => entry.disable(),
    };
    done.map_err(|e| e.to_string())
}
