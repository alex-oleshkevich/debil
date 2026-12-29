//! What can be done with the files and folders of the Explorer.

use crate::editor::{Around, EditorView};
use crate::question::Question;
use crate::shell::confirm;
use crate::theme::palette;
use crate::ui::*;
use debil_core::event::Level;
use debil_core::host;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Component, Path, PathBuf};

/// A file or folder on its way to the message box.
#[derive(Clone)]
pub struct DraggedFile(pub PathBuf);

impl Render for DraggedFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.0.file_name().unwrap_or_default().to_string_lossy();
        card(cx)
            .px_2()
            .py_1()
            .text_size(crate::theme::scaled(13.))
            .text_color(palette(cx).text)
            .font_family(cx.theme().font_family.clone())
            .child(visible(&name))
    }
}

/// What someone typed as a name, as a path in a folder. `None` if it leads out of it.
fn inside(folder: &Path, name: &str) -> Option<PathBuf> {
    let name = Path::new(name);
    let plain = name.components().all(|c| matches!(c, Component::Normal(_)));
    (plain && name.file_name().is_some()).then(|| folder.join(name))
}

/// Why a file in a folder cannot have this name. A server is only asked when it is made there.
fn taken(folder: &Path, name: &str) -> Option<String> {
    let Some(path) = inside(folder, name) else {
        return Some("This cannot be the name of a file in this folder.".into());
    };
    let there = host::of(&path).is_none() && path.symlink_metadata().is_ok();
    // On disks that take `A` and `a` for the same name, the other one may be this file.
    let named = || path.canonicalize().is_ok_and(|real| real.ends_with(name));
    (there && named()).then(|| format!("There is “{}” already.", visible(name)))
}

/// The entries for one row of the tree.
pub(crate) fn file_menu(
    menu: PopupMenu,
    view: &WeakEntity<EditorView>,
    path: PathBuf,
    folder: bool,
    cx: &App,
) -> PopupMenu {
    // The folders of the session themselves are not files of it.
    let top = view
        .upgrade()
        .is_none_or(|v| v.read(cx).folders().contains(&path));
    let within = match folder {
        true => path.clone(),
        false => path.parent().unwrap_or(&path).to_owned(),
    };
    let entry = |label: &str,
                 run: fn(&mut EditorView, PathBuf, &mut Window, &mut Context<EditorView>),
                 path: &Path| {
        let (view, path) = (view.clone(), path.to_owned());
        PopupMenuItem::new(label.to_owned()).on_click(move |_, window, cx| {
            let _ = view.update(cx, |view, cx| run(view, path.clone(), window, cx));
        })
    };
    let near = host::of(&path).is_none();
    let menu = menu
        .item(entry("New file…", EditorView::new_file, &within))
        .item(entry("New folder…", EditorView::new_folder, &within))
        .separator()
        .item(entry("Add to the message", EditorView::mention, &path))
        .item(entry("Open in the terminal", EditorView::terminal_at, &within))
        .when(near, |menu| menu.item(entry("Show in the file manager", EditorView::show_outside, &path)))
        .separator()
        .item(entry("Copy path", EditorView::copy_path, &path));
    if top {
        return menu;
    }
    menu.item(entry("Copy relative path", EditorView::copy_short_path, &path))
        .separator()
        .when(!folder, |menu| menu.item(entry("Duplicate…", EditorView::duplicate_file, &path)))
        .item(entry("Rename…", EditorView::rename_file, &path))
        .item(entry("Delete…", EditorView::delete_file, &path))
}

/// The entries for the tab of an open file.
pub(crate) fn tab_menu(menu: PopupMenu, view: &WeakEntity<EditorView>, path: PathBuf) -> PopupMenu {
    let entry = |label: &str,
                 run: fn(&mut EditorView, PathBuf, &mut Window, &mut Context<EditorView>)| {
        let (view, path) = (view.clone(), path.clone());
        PopupMenuItem::new(label.to_owned()).on_click(move |_, window, cx| {
            let _ = view.update(cx, |view, cx| run(view, path.clone(), window, cx));
        })
    };
    let menu = menu
        .item(entry("Close", |view, path, window, cx| view.close(&path, window, cx)))
        .item(entry("Close others", |view, path, window, cx| {
            view.close_saved(|at, own| at != own, &path, window, cx)
        }))
        .item(entry("Close to the right", |view, path, window, cx| {
            view.close_saved(|at, own| at > own, &path, window, cx)
        }))
        .item(entry("Close all saved", |view, path, window, cx| {
            view.close_saved(|_, _| true, &path, window, cx)
        }))
        .separator();
    name_menu(menu, view, path)
}

/// What a tab offers for its file, wherever the tab is.
pub(crate) fn name_menu(menu: PopupMenu, view: &WeakEntity<EditorView>, path: PathBuf) -> PopupMenu {
    let entry = |label: &str,
                 run: fn(&mut EditorView, PathBuf, &mut Window, &mut Context<EditorView>)| {
        let (view, path) = (view.clone(), path.clone());
        PopupMenuItem::new(label.to_owned()).on_click(move |_, window, cx| {
            let _ = view.update(cx, |view, cx| run(view, path.clone(), window, cx));
        })
    };
    let near = host::of(&path).is_none();
    menu.item(entry("Add to the message", EditorView::mention))
        .item(entry("Open in the terminal", |view, path, window, cx| {
            let folder = path.parent().unwrap_or(&path).to_owned();
            view.terminal_at(folder, window, cx)
        }))
        .when(near, |menu| menu.item(entry("Show in the file manager", EditorView::show_outside)))
        .separator()
        .item(entry("Copy path", EditorView::copy_path))
        .item(entry("Copy relative path", EditorView::copy_short_path))
}

impl EditorView {
    pub(crate) fn new_file(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (view, place) = (cx.weak_entity(), folder.clone());
        Question::new("New file", "name.txt or folder/name.txt", "Create")
            .check(move |name| taken(&place, name))
            .ask(window, cx, move |name, window, cx| {
                let folder = folder.clone();
                let _ = view.update(cx, |this, cx| {
                    let Some(path) = inside(&folder, &name) else {
                        return;
                    };
                    let made = path.clone();
                    let work = move || host::create(&path);
                    this.change_files(
                        "The file was not created",
                        work,
                        window,
                        cx,
                        move |this, window, cx| this.open_file(made, None, window, cx),
                    );
                });
            });
    }

    fn new_folder(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (view, place) = (cx.weak_entity(), folder.clone());
        Question::new("New folder", "name or folder/name", "Create")
            .check(move |name| taken(&place, name))
            .ask(window, cx, move |name, window, cx| {
                let Some(path) = inside(&folder, &name) else { return };
                let _ = view.update(cx, |this, cx| {
                    let work = move || host::create_dir(&path);
                    this.change_files("The folder was not created", work, window, cx, |_, _, _| {});
                });
            });
    }

    fn duplicate_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = path.parent().map(Path::to_owned) else { return };
        let ending = path.extension().map(|e| format!(".{}", e.to_string_lossy()));
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let name = format!("{stem} copy{}", ending.unwrap_or_default());
        let (view, place) = (cx.weak_entity(), folder.clone());
        Question::new("Duplicate", "Name of the copy", "Duplicate")
            .file(name)
            .check(move |name| taken(&place, name))
            .ask(window, cx, move |name, window, cx| {
                let (from, Some(to)) = (path.clone(), inside(&folder, &name)) else { return };
                let _ = view.update(cx, |this, cx| {
                    let made = to.clone();
                    let work = move || host::copy(&from, &to);
                    this.change_files("It was not copied", work, window, cx, move |this, window, cx| {
                        this.open_file(made, None, window, cx)
                    });
                });
            });
    }

    fn terminal_at(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let plain = host::split(&folder).map_or(folder, |(_, path)| path);
        self.run_in_terminal(&plain, window, cx);
    }

    fn show_outside(&mut self, path: PathBuf, _: &mut Window, cx: &mut Context<Self>) {
        cx.reveal_path(&path);
    }

    /// Files with changes that are not saved stay open.
    fn close_saved(
        &mut self,
        which: fn(usize, usize) -> bool,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(own) = self.open.iter().position(|f| f.path == path) else { return };
        let front = self.open.get(self.active).map(|f| f.path.clone());
        for index in (0..self.open.len()).rev().filter(|at| which(*at, own)) {
            if !self.open[index].dirty {
                self.drop_file(index, window, cx);
            }
        }
        if let Some(at) = self.open.iter().position(|f| Some(&f.path) == front.as_ref()) {
            self.active = at;
            self.go_to(None, window, cx);
        }
    }

    fn rename_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(folder), Some(name)) = (path.parent().map(Path::to_owned), path.file_name())
        else {
            return;
        };
        let (view, name) = (cx.weak_entity(), name.to_string_lossy().into_owned());
        let (before, place) = (name.clone(), folder.clone());
        let old = name.clone();
        let wrong = move |name: &str| taken(&place, name).filter(|_| name != old);
        Question::new("Rename", "New name", "Rename")
            .file(name)
            .check(wrong)
            .ask(window, cx, move |name, window, cx| {
                if name == before {
                    return;
                }
                let (from, folder) = (path.clone(), folder.clone());
                if let Some(to) = inside(&folder, &name) {
                    let _ = view.update(cx, |this, cx| this.move_file(from, to, window, cx));
                }
            });
    }

    /// Open files follow to the new place.
    pub(crate) fn move_file(
        &mut self,
        from: PathBuf,
        to: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.keeps_edits(&from, cx) {
            return;
        }
        let (old, new) = (from.clone(), to.clone());
        let then = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let moved = |path: &Path| {
                let rest = path.strip_prefix(&old).ok()?;
                Some(match rest.as_os_str().is_empty() {
                    true => new.clone(),
                    false => new.join(rest),
                })
            };
            let front = this.open.get(this.active).map(|f| f.path.clone());
            let open = this.open.iter();
            let open = open.filter_map(|f| Some((f.path.clone(), moved(&f.path)?)));
            let open: Vec<_> = open.collect();
            for (from, to) in &open {
                this.tell(Around::Moved(from.clone(), to.clone()), cx);
            }
            this.close_below(&old, window, cx);
            let open = open.into_iter().map(|(_, to)| to);
            if this.compact {
                // Their tabs stay where they are.
                open.for_each(|path| this.bring_back(&path, window, cx));
                return;
            }
            // The last one that is opened comes to the front.
            let front = front.map(|path| moved(&path).unwrap_or(path));
            for path in open.chain(front) {
                this.open_file(path, None, window, cx);
            }
        };
        let work = move || host::rename(&from, &to);
        self.change_files("It was not renamed", work, window, cx, then);
    }

    fn delete_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.keeps_edits(&path, cx) {
            return;
        }
        let view = cx.weak_entity();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let title = format!("Delete “{}”?", visible(&name));
        // A server has no trash that can be counted on.
        let far = host::of(&path).is_some();
        let text = match (far, path.is_dir()) {
            (true, _) => {
                "It is removed from the server with all that is in it. This cannot be undone."
            }
            (false, true) => "The folder goes to the trash with all that is in it.",
            (false, false) => "It goes to the trash.",
        };
        confirm(title, text, "Delete", window, cx, move |window, cx| {
            let path = path.clone();
            let _ = view.update(cx, |this, cx| {
                let gone = path.clone();
                let work = move || match far {
                    true => host::remove(&path),
                    false => Ok(trash::delete(&path)?),
                };
                this.change_files(
                    "It was not deleted",
                    work,
                    window,
                    cx,
                    move |this, window, cx| this.close_below(&gone, window, cx),
                );
            });
        });
    }

    fn mention(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.send_to_chat(format!("@{} ", self.short(&path)), window, cx);
    }

    fn copy_path(&mut self, path: PathBuf, _: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(host::shown(&path)));
    }

    fn copy_short_path(&mut self, path: PathBuf, _: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.short(&path)));
    }

    /// Whether a file at or below a path has edits that would be lost. Says so.
    fn keeps_edits(&self, path: &Path, cx: &mut Context<Self>) -> bool {
        let mut below = self.open.iter().filter(|f| f.path.starts_with(path));
        let Some(file) = below.find(|f| f.dirty) else {
            return false;
        };
        let text = format!(
            "Save or close {} first. It has unsaved changes.",
            self.short(&file.path)
        );
        self.say(Level::Warning, text, cx);
        true
    }

    fn close_below(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(index) = self
            .open
            .iter()
            .position(|f| f.path.starts_with(path) && !f.dirty)
        {
            self.drop_file(index, window, cx);
        }
    }

    /// Does something on the disk, then reads the files again.
    fn change_files(
        &mut self,
        failed: &'static str,
        work: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let work = cx.background_spawn(async move { work() });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(()) => then(this, window, cx),
                    Err(error) => this.say(Level::Error, format!("{failed}: {error:#}"), cx),
                }
                this.reload(window, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn names_stay_in_their_folder() {
        let folder = Path::new("/p/src");
        assert_eq!(inside(folder, "a.rs"), Some("/p/src/a.rs".into()));
        assert_eq!(inside(folder, "new/a.rs"), Some("/p/src/new/a.rs".into()));
        for bad in ["../a.rs", "/etc/passwd", "a/../../b", ".", ""] {
            assert_eq!(inside(folder, bad), None, "{bad}");
        }
    }
}
