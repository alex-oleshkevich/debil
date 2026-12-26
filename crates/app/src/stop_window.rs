//! A small window above all others while an agent uses the computer, with a button that ends it.

use crate::model::{Model, ModelEvent};
use crate::theme::palette;
use crate::ui::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::*;
use std::time::Duration;

const SIZE: Size<Pixels> = size(px(340.), px(44.));

struct StopWindow {
    model: Entity<Model>,
}

/// Shows the window whenever an agent begins, and takes it away when it is done.
pub fn watch(model: Entity<Model>, cx: &mut App) {
    let computer = model.read(cx).computer.clone();
    let mut changes = computer.watch();
    cx.spawn(async move |cx| {
        while changes.changed().await.is_ok() {
            if computer.user().is_none() {
                continue;
            }
            let window = open(&model, cx).await;
            if window.is_none() {
                model.update(cx, |_, cx| cx.emit(ModelEvent::Using(true)));
            }
            // It is done once it has not used it for a while.
            while computer.user().is_some() {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                if let Some(window) = &window {
                    // Another agent may be at it now.
                    let _ = window.update(cx, |_, _, cx| cx.notify());
                }
            }
            match window {
                Some(window) => {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                }
                None => model.update(cx, |_, cx| cx.emit(ModelEvent::Using(false))),
            }
        }
    })
    .detach();
}

fn options(kind: WindowKind, cx: &App) -> WindowOptions {
    let screen = cx.primary_display().map(|screen| screen.bounds());
    let screen = screen.unwrap_or_else(|| Bounds::new(Point::default(), size(px(1280.), px(800.))));
    let left = screen.origin.x + (screen.size.width - SIZE.width) / 2.;
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(left, screen.origin.y + px(8.)),
            SIZE,
        ))),
        titlebar: None,
        // The keyboard stays with the program the agent uses.
        focus: false,
        is_movable: false,
        is_resizable: false,
        kind,
        app_id: Some("debil-stop".into()),
        window_background: WindowBackgroundAppearance::Transparent,
        ..WindowOptions::default()
    }
}

async fn open(model: &Entity<Model>, cx: &mut AsyncApp) -> Option<WindowHandle<StopWindow>> {
    let mut kinds = Vec::new();
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty()) {
        use gpui_kit::layer_shell::{
            Anchor, KeyboardInteractivity, Layer, LayerShellOptions,
        };
        kinds.push(WindowKind::LayerShell(LayerShellOptions {
            namespace: "debil-stop".into(),
            layer: Layer::Overlay,
            anchor: Anchor::TOP,
            margin: Some((px(8.), px(0.), px(0.), px(0.))),
            keyboard_interactivity: KeyboardInteractivity::None,
            ..LayerShellOptions::default()
        }));
    }
    // On Wayland it would be a usual window that takes the keyboard from the other program.
    if kinds.is_empty() {
        kinds.push(WindowKind::PopUp);
    }
    for kind in kinds {
        let model = model.clone();
        let window = cx.update(|cx| {
            let options = options(kind, cx);
            cx.open_window(options, |_, cx| cx.new(|_| StopWindow { model }))
        });
        match window.await {
            Ok(window) => return Some(window),
            // GNOME has no such place.
            Err(error) => log::info!("no window to stop the agent: {error:#}"),
        }
    }
    None
}

impl Render for StopWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let model = self.model.read(cx);
        let session = model.computer.user().and_then(|id| model.session(&id));
        let title = session.map(|session| session.title()).unwrap_or_default();
        h_flex()
            .size_full()
            .pl_3()
            .pr_2()
            .gap_2()
            .rounded(px(10.))
            .border_1()
            .border_color(p.line)
            .bg(p.card)
            .text_color(p.text)
            .child(Icon::new(IconName::MousePointer2).small().text_color(p.blue))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(match title.is_empty() {
                        true => "An agent uses this computer".to_owned(),
                        false => format!("Uses this computer: {}", visible(&title)),
                    }),
            )
            .child(
                solid("stop-agent", cx)
                    .label("Stop")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.read(cx).computer.stop();
                    })),
            )
    }
}
