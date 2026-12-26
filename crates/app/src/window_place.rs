//! The window comes back where it was, and as large as it was.

use debil_core::store::{read_json, write_json};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// How the window was after it last changed.
pub type Last = Rc<Cell<Option<WindowBounds>>>;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Place {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    maximized: bool,
}

impl Place {
    fn of(window: WindowBounds) -> Self {
        let (bounds, maximized) = match window {
            WindowBounds::Windowed(bounds) => (bounds, false),
            WindowBounds::Maximized(bounds) | WindowBounds::Fullscreen(bounds) => (bounds, true),
        };
        Self {
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
            maximized,
        }
    }

    /// `None` if nobody could reach the title bar there, for example after a screen was unplugged.
    fn on(&self, screens: &[Bounds<Pixels>]) -> Option<Bounds<Pixels>> {
        let bar = Bounds::new(
            point(px(self.x), px(self.y)),
            size(px(self.width), crate::theme::TITLE_BAR),
        );
        let seen = screens.iter().any(|screen| {
            let part = screen.intersect(&bar);
            part.size.width >= px(100.) && part.size.height >= px(20.)
        });
        seen.then(|| Bounds::new(bar.origin, size(px(self.width), px(self.height))))
    }
}

fn file(root: &Path) -> PathBuf {
    root.join("place.json")
}

pub fn load(root: &Path, cx: &App) -> WindowBounds {
    let centered =
        |width: f32, height: f32| Bounds::centered(None, size(px(width), px(height)), cx);
    let place = file(root)
        .exists()
        .then(|| read_json::<Place>(&file(root)))
        .flatten();
    let Some(place) = place else {
        return WindowBounds::Windowed(centered(1320., 860.));
    };
    let screens: Vec<_> = cx.displays().iter().map(|d| d.bounds()).collect();
    let bounds = place
        .on(&screens)
        .unwrap_or_else(|| centered(place.width, place.height));
    match place.maximized {
        true => WindowBounds::Maximized(bounds),
        false => WindowBounds::Windowed(bounds),
    }
}

pub fn save(root: &Path, last: &Last) {
    let Some(window) = last.get() else { return };
    if let Err(error) = write_json(&file(root), &Place::of(window)) {
        log::warn!("the place of the window: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_window_does_not_come_back_out_of_reach() {
        let screen = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
        let place = |x: f32, y: f32| Place {
            x,
            y,
            width: 1000.,
            height: 700.,
            maximized: false,
        };
        let there = place(300., 200.).on(&[screen]).unwrap();
        assert_eq!(there.origin, point(px(300.), px(200.)));
        assert_eq!(there.size, size(px(1000.), px(700.)));
        assert!(place(-500., 0.).on(&[screen]).is_some());
        assert!(place(2500., 200.).on(&[screen]).is_none(), "screen is gone");
        assert!(place(300., -300.).on(&[screen]).is_none(), "above");
        assert!(place(0., 0.).on(&[]).is_none());
    }
}
