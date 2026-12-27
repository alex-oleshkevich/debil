//! Asks a person before a language server or a debugger is downloaded, and shows how far it is.

use crate::model::Model;
use crate::shell::agree;
use crate::ui::visible;
use debil_core::event::Level;
use debil_core::host;
use debil_core::programs::{self, Offer};
use gpui_kit::component::button::Button;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::*;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

struct Progress;

/// What is looked up or downloaded now, with the computer it is for.
static AT_IT: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

type Done = Rc<dyn Fn(&mut Window, &mut App)>;

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

/// All that is known about a file before it is downloaded.
fn about(offer: &Offer, place: Option<&str>) -> String {
    let size = offer.size.map(megabytes);
    let size = size.unwrap_or_else(|| "of unknown size".into());
    let check = match offer.checksum {
        Some(_) => "The file is compared with the checksum its source has published.",
        None if offer.url.starts_with("https://proxy.golang.org/") => {
            "Go compares it with its public list of checksums and builds it here."
        }
        None => "Its source has published no checksum, so the file cannot be compared with one.",
    };
    let to = match place {
        Some(host) => format!("{host}, in the folder of debil there"),
        None => "the folder of debil".to_owned(),
    };
    let gone = match place {
        Some(_) => String::new(),
        None => " and can be removed in the settings".to_owned(),
    };
    visible(&format!(
        "{} {}, {size}, from {}.\n\n{}\n\n{check} It goes into {to}{gone}. It runs with your rights.",
        offer.name, offer.version, offer.source, offer.url
    ))
}

/// Looks up a program for the computer a folder is on, asks, and fetches it. `done` runs when
/// it is there.
pub fn offer(
    id: impl Into<String>,
    dir: PathBuf,
    model: Entity<Model>,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (id, done) = (id.into(), Rc::new(done) as Done);
    let key = format!("{id} {}", host::split(&dir).map_or(String::new(), |(host, _)| host.name().to_owned()));
    if !AT_IT.lock().expect("not poisoned").insert(key.clone()) {
        return;
    }
    let place = dir.clone();
    let found = cx.background_spawn(async move { programs::offer_for(&place, &id) });
    window
        .spawn(cx, async move |cx| {
            let found = found.await;
            AT_IT.lock().expect("not poisoned").remove(&key);
            let _ = cx.update(|window, cx| match found {
                Ok(offer) => {
                    let there = host::split(&dir).map(|(host, _)| host.name().to_owned());
                    let text = about(&offer, there.as_deref());
                    let title = format!("Download {}?", visible(&offer.name));
                    agree(title, text, "Download", window, cx, move |window, cx| {
                        fetch(key.clone(), offer.clone(), dir.clone(), &model, done.clone(), window, cx)
                    });
                }
                Err(error) => {
                    let text = format!("{error:#}");
                    model.update(cx, |model, cx| model.message(Level::Error, text, cx));
                }
            });
        })
        .detach();
}

fn fetch(
    key: String,
    offer: Offer,
    dir: PathBuf,
    model: &Entity<Model>,
    done: Done,
    window: &mut Window,
    cx: &mut App,
) {
    if !AT_IT.lock().expect("not poisoned").insert(key.clone()) {
        return;
    }
    let key = SharedString::from(key);
    let (got, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
    let far = host::split(&dir).is_some();
    let (name, size) = (offer.name.clone(), offer.size);
    let work = cx.background_spawn({
        let (got, stop) = (got.clone(), stop.clone());
        async move {
            programs::fetch_for(&dir, &offer, |bytes| {
                got.store(bytes, Ordering::Relaxed);
                !stop.load(Ordering::Relaxed)
            })
        }
    });
    let note = {
        let (name, stop, got, key) = (name.clone(), stop.clone(), got.clone(), key.clone());
        Notification::info(format!("Downloading {name}"))
            .id1::<Progress>(key.clone())
            .autohide(false)
            .content(move |_, window, _| {
                let done = got.load(Ordering::Relaxed);
                let text = match size {
                    _ if far => "The other computer is at it.".to_owned(),
                    Some(size) => format!("{} of {}", megabytes(done), megabytes(size)),
                    None => megabytes(done),
                };
                let (stop, key) = (stop.clone(), key.clone());
                window.request_animation_frame();
                let button = Button::new("stop-download").small().label("Stop").on_click(
                    move |_, window, cx| {
                        stop.store(true, Ordering::Relaxed);
                        window.remove_notification1::<Progress>(key.clone(), cx);
                    },
                );
                gpui_kit::component::h_flex()
                    .pt_1()
                    .gap_2()
                    .justify_between()
                    .child(text)
                    .children((!far).then_some(button))
                    .into_any_element()
            })
    };
    window.push_notification(note, cx);
    let model = model.clone();
    window
        .spawn(cx, async move |cx| {
            let result = work.await;
            AT_IT.lock().expect("not poisoned").remove(key.as_ref());
            cx.background_executor().timer(Duration::from_millis(50)).await;
            let _ = cx.update(|window, cx| {
                window.remove_notification1::<Progress>(key.clone(), cx);
                match result {
                    Ok(()) => {
                        let text = format!("{name} is ready");
                        model.update(cx, |model, cx| model.message(Level::Info, text, cx));
                        done(window, cx);
                    }
                    Err(_) if stop.load(Ordering::Relaxed) => {}
                    Err(error) => {
                        let text = format!("{name} was not installed: {error:#}");
                        model.update(cx, |model, cx| model.message(Level::Error, text, cx));
                    }
                }
            });
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_person_reads_what_is_downloaded() {
        let offer = Offer {
            id: "clangd".into(),
            name: "clangd".into(),
            version: "22.1.0".into(),
            source: "github.com/clangd/clangd".into(),
            url: "https://github.com/clangd/clangd/releases/x.zip".into(),
            size: Some(31_400_000),
            checksum: None,
        };
        let text = about(&offer, None);
        assert!(text.contains("22.1.0, 31.4 MB, from github.com/clangd/clangd"));
        assert!(text.contains("https://github.com/clangd/clangd/releases/x.zip"));
        assert!(text.contains("no checksum"));
        let url = "https://proxy.golang.org/x/@v/v1.zip".to_owned();
        assert!(about(&Offer { url, ..offer.clone() }, None).contains("list of checksums"));
        assert!(about(&offer, Some("box")).contains("box, in the folder of debil there"));
    }
}
