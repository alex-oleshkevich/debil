//! The icon in the system tray. It shows that agents work or wait while no window is open.

use tokio::sync::mpsc::UnboundedSender;

/// What somebody chose in the menu of the icon.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(target_os = "linux"), expect(dead_code))]
pub enum Wish {
    Show,
    New,
    Session(String),
    Quit,
}

/// What the icon has to tell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct News {
    /// Id and title of the sessions that wait for a person.
    pub waiting: Vec<(String, String)>,
    pub working: usize,
}

impl News {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn text(&self) -> String {
        let agents = |n: usize| if n == 1 { "agent" } else { "agents" };
        match (self.waiting.len(), self.working) {
            (0, 0) => "No agent is working".into(),
            (0, n) => format!("{n} {} working", agents(n)),
            (1, _) => "1 session waits for you".into(),
            (n, _) => format!("{n} sessions wait for you"),
        }
    }
}

#[cfg(target_os = "linux")]
mod icon {
    use super::*;
    use ksni::blocking::TrayMethods as _;
    use ksni::menu::StandardItem;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::Sender;

    struct Icon {
        news: News,
        wishes: UnboundedSender<Wish>,
        there: Arc<AtomicBool>,
    }

    /// Three cells around a gap, as in the window, and a dot when somebody is needed.
    fn picture(side: i32, waits: bool) -> ksni::Icon {
        let cells = [(0., 0.), (0., 0.54), (0.54, 0.27)];
        let mut data = Vec::with_capacity((side * side * 4) as usize);
        for y in 0..side {
            for x in 0..side {
                let at = |v: i32| (v as f32 + 0.5) / side as f32;
                let (x, y) = (at(x), at(y));
                let near = ((x - 0.8).powi(2) + (y - 0.8).powi(2)).sqrt();
                let inside = |&(left, top): &(f32, f32)| {
                    // How far it is outside the square without its round corners.
                    let far =
                        |v: f32, start: f32| (start + 0.15 - v).max(v - (start + 0.31)).max(0.);
                    far(x, left).hypot(far(y, top)) <= 0.15
                };
                data.extend(match () {
                    _ if waits && near <= 0.2 => [255, 0xf2, 0x8c, 0x28],
                    _ if waits && near <= 0.27 => [0; 4],
                    _ if cells.iter().any(inside) => [255, 0xdd, 0xe2, 0xe8],
                    _ => [0; 4],
                });
            }
        }
        ksni::Icon {
            width: side,
            height: side,
            data,
        }
    }

    impl ksni::Tray for Icon {
        fn id(&self) -> String {
            "debil".into()
        }

        fn title(&self) -> String {
            "debil".into()
        }

        fn status(&self) -> ksni::Status {
            ksni::Status::Active
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let waits = !self.news.waiting.is_empty();
            [22, 44].map(|side| picture(side, waits)).into()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: "debil".into(),
                description: self.news.text(),
                ..Default::default()
            }
        }

        fn activate(&mut self, _: i32, _: i32, _: Option<String>) {
            let _ = self.wishes.send(Wish::Show);
        }

        fn tray_unavailable(&self, _: ksni::Error) -> bool {
            self.there.store(false, Ordering::Relaxed);
            true
        }

        fn tray_available(&self) {
            self.there.store(true, Ordering::Relaxed);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            let item = |label: String, wish: Wish| {
                StandardItem {
                    label: label.replace('_', "__"),
                    activate: Box::new(move |this: &mut Self, _| {
                        let _ = this.wishes.send(wish.clone());
                    }),
                    ..Default::default()
                }
                .into()
            };
            let mut menu = vec![
                StandardItem {
                    label: self.news.text(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            ];
            let waiting = self.news.waiting.iter().take(8);
            menu.extend(waiting.map(|(id, title)| {
                let title = debil_core::session::first_line(title, 48);
                item(title, Wish::Session(id.clone()))
            }));
            menu.extend([
                ksni::MenuItem::Separator,
                item("Open debil".into(), Wish::Show),
                item("New session".into(), Wish::New),
                ksni::MenuItem::Separator,
                item("Quit".into(), Wish::Quit),
            ]);
            menu
        }
    }

    pub struct Tray {
        news: Sender<News>,
        there: Arc<AtomicBool>,
    }

    impl Tray {
        pub fn new(wishes: UnboundedSender<Wish>) -> Self {
            let there = Arc::new(AtomicBool::new(false));
            let (news, changes) = std::sync::mpsc::channel();
            let icon = Icon {
                news: News::default(),
                wishes,
                there: there.clone(),
            };
            let shown = there.clone();
            std::thread::spawn(move || {
                let handle = match icon.spawn() {
                    Ok(handle) => handle,
                    // Some desktops, such as GNOME without an extension, have no tray.
                    Err(error) => return log::info!("no icon in the tray: {error}"),
                };
                shown.store(true, Ordering::Relaxed);
                while let Ok(news) = changes.recv() {
                    handle.update(|icon| icon.news = news);
                }
                handle.shutdown().wait();
            });
            Self { news, there }
        }

        /// A person can see it, and so can get the window back.
        pub fn is_there(&self) -> bool {
            self.there.load(Ordering::Relaxed)
        }

        pub fn tell(&self, news: News) {
            let _ = self.news.send(news);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod icon {
    use super::*;

    pub struct Tray;

    impl Tray {
        pub fn new(_: UnboundedSender<Wish>) -> Self {
            Self
        }

        pub fn is_there(&self) -> bool {
            false
        }

        pub fn tell(&self, _: News) {}
    }
}

pub use icon::Tray;

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn says_first_what_needs_a_person() {
        let mut news = News {
            working: 2,
            ..News::default()
        };
        assert_eq!(news.text(), "2 agents working");
        news.waiting.push(("1".into(), "a".into()));
        assert_eq!(news.text(), "1 session waits for you");
    }
}
