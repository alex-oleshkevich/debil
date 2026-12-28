//! What language servers know, shown in the editor: problems, completions, definitions,
//! uses, renaming, formatting and quick fixes.

use crate::editor::{Around, EditorView, Side, read_text, with_ends};
use crate::model::{Model, ModelEvent};
use crate::question::prompt_text;
use crate::shell::agree;
use crate::symbols::Ours;
use crate::theme::palette;
use crate::ui::*;
use debil_core::assist;
use debil_core::config::Pace;
use debil_core::event::Level;
use debil_core::git::Seen;
use debil_core::host;
use debil_core::lsp::{self, Kind, Notice, Server};
use debil_core::session::workspace_name;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{
    CodeActionProvider, CompletionProvider, DefinitionProvider, EditorState, HoverProvider, Rope,
    RopeExt as _, highlight_characters,
};
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use lsp_types::{
    CodeAction, CompletionItem, CompletionResponse, CompletionTextEdit, Diagnostic,
    DiagnosticSeverity, LocationLink, TextEdit,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use tokio::sync::oneshot;

/// How long a server stays when none of its files is open any more.
const UNUSED: Duration = Duration::from_secs(300);
const MENU: usize = 80;
/// How [`fit`] rates letters that only come in the right order.
const LOOSE: u8 = 3;

type Key = (PathBuf, &'static str);
/// How long the menu waits for the imports of its first entries, and how many those are.
const IMPORTS: Duration = Duration::from_millis(250);
const FIRST: usize = 12;
/// How long an import that came too late for the menu is still waited for.
const LATE: Duration = Duration::from_secs(10);

type Answer<T> = Task<Result<T, String>>;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Starting,
    Ready,
    /// None of its programs is installed.
    Missing,
    Ended(String),
}

struct Running {
    /// Gone when it has ended.
    server: Option<Server>,
    state: State,
    can: Value,
    busy: Option<String>,
    /// Why it cannot help, although it runs.
    unwell: Option<String>,
    /// The editor that asked it to run a command last. The changes it wants are for that one.
    asked: Option<WeakEntity<EditorView>>,
    _notices: Task<()>,
}

/// Changes a server wants to make, and waits for.
struct Wanted {
    key: Key,
    /// The editor that asked for it, or any editor of the folder.
    view: Option<EntityId>,
    id: Value,
    edit: Value,
}

#[derive(Default)]
pub struct Languages {
    servers: HashMap<Key, Running>,
    /// How many editors show a file, and the folder of its server.
    open: HashMap<PathBuf, (usize, Key)>,
    problems: HashMap<PathBuf, Vec<Diagnostic>>,
    edits: Vec<Wanted>,
    /// How folders were when their servers heard of changed files last.
    seen: HashMap<PathBuf, Seen>,
}

impl Languages {
    pub fn problems(&self, path: &Path) -> &[Diagnostic] {
        self.problems.get(path).map_or(&[], Vec::as_slice)
    }

    pub fn all_problems(&self) -> impl Iterator<Item = (&PathBuf, &Diagnostic)> {
        let all = self.problems.iter();
        all.flat_map(|(path, items)| items.iter().map(move |item| (path, item)))
    }

    fn running(&self, path: &Path) -> Option<&Running> {
        self.servers.get(&self.open.get(path)?.1)
    }

    /// Whether the server of a file has a capability, like `renameProvider`.
    pub fn can(&self, path: &Path, what: &str) -> bool {
        let can = self.running(path).map(|r| &r.can[what]);
        can.is_some_and(|can| !can.is_null() && *can != json!(false))
    }

    /// Errors and warnings below a folder.
    fn counts(&self, root: &Path) -> (usize, usize) {
        let below = self.problems.iter().filter(|(p, _)| p.starts_with(root));
        let all = below.flat_map(|(_, items)| items).map(|d| d.severity);
        all.fold((0, 0), |(errors, warnings), severity| match severity {
            Some(DiagnosticSeverity::ERROR) => (errors + 1, warnings),
            Some(DiagnosticSeverity::WARNING) => (errors, warnings + 1),
            _ => (errors, warnings),
        })
    }
}

impl Model {
    /// A file is shown in an editor. Starts the server for it if there is none yet.
    pub fn language_open(
        &mut self,
        root: &Path,
        path: &Path,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = Kind::of(path) else { return };
        let key = (root.to_owned(), kind.name);
        // Another editor may show it with the server of another folder.
        let open = self.languages.open.entry(path.into());
        let open = open.or_insert((0, key));
        open.0 += 1;
        let key = open.1.clone();
        if !self.languages.servers.contains_key(&key) {
            self.start_language(kind, key.clone(), cx);
        }
        if let Some(server) = self
            .languages
            .servers
            .get(&key)
            .and_then(|r| r.server.as_ref())
        {
            server.text(path, text);
        }
        cx.notify();
    }

    pub fn language_close(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some((count, key)) = self.languages.open.get_mut(path) else {
            return;
        };
        *count -= 1;
        if *count > 0 {
            return;
        }
        let key = key.clone();
        self.languages.open.remove(path);
        if let Some(server) = self
            .languages
            .servers
            .get(&key)
            .and_then(|r| r.server.as_ref())
        {
            server.close(path);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNUSED).await;
            let _ = this.update(cx, |this, cx| {
                let languages = &mut this.languages;
                if !languages.open.values().any(|(_, used)| *used == key) {
                    languages.servers.remove(&key);
                    this.forget_problems(&key, cx);
                }
            });
        })
        .detach();
    }

    /// Nobody keeps up what a server found once it is gone.
    fn forget_problems(&mut self, key: &Key, cx: &mut Context<Self>) {
        let theirs = |path: &Path| {
            path.starts_with(&key.0) && Kind::of(path).is_some_and(|kind| kind.name == key.1)
        };
        let paths = self.languages.problems.keys();
        let paths: Vec<PathBuf> = paths.filter(|path| theirs(path)).cloned().collect();
        for path in paths {
            self.languages.problems.remove(&path);
            cx.emit(ModelEvent::Problems(path));
        }
        cx.notify();
    }

    /// Starts it again. The editors send their files once more.
    fn restart_language(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some((_, key)) = self.languages.open.get(path).cloned() else {
            return;
        };
        if let Some(kind) = Kind::of(path) {
            self.forget_problems(&key, cx);
            self.start_language(kind, key.clone(), cx);
            cx.emit(ModelEvent::LanguageStarted(key.0));
        }
    }

    fn start_language(&mut self, kind: &'static Kind, key: Key, cx: &mut Context<Self>) {
        let (server, mut notices) = lsp::start(&self.runtime, kind, &key.0);
        if !self.languages.seen.contains_key(&key.0) {
            // It reads the files as they are now, so only later changes are news.
            self.languages.seen.insert(key.0.clone(), Seen::default());
            self.look_for_touched(key.0.clone(), vec![], cx);
        }
        let at = key.clone();
        let heard = cx.spawn(async move |this, cx| {
            while let Some(notice) = notices.recv().await {
                let known = this.update(cx, |this, cx| this.language_notice(&at, notice, cx));
                if known.is_err() {
                    break;
                }
            }
        });
        self.languages.servers.insert(
            key,
            Running {
                server: Some(server),
                state: State::Starting,
                can: Value::Null,
                busy: None,
                unwell: None,
                asked: None,
                _notices: heard,
            },
        );
        cx.notify();
    }

    fn language_notice(&mut self, key: &Key, notice: Notice, cx: &mut Context<Self>) {
        let Some(running) = self.languages.servers.get_mut(key) else {
            return;
        };
        match notice {
            Notice::Ready(can) => {
                running.state = State::Ready;
                running.can = can;
            }
            Notice::Busy(what) => running.busy = what,
            Notice::Unwell(why) => {
                if let Some(why) = why.as_ref().filter(|_| running.unwell != why) {
                    log::warn!("{} in {}: {why}", key.1, key.0.display());
                }
                running.unwell = why;
            }
            Notice::Missing => {
                running.state = State::Missing;
                running.server = None;
            }
            Notice::Ended(why) => {
                log::warn!("{} in {}: {why}", key.1, key.0.display());
                running.state = State::Ended(why);
                running.server = None;
                running.busy = None;
                self.forget_problems(key, cx);
            }
            Notice::Apply(id, edit) => {
                let asked = running.asked.as_ref();
                if asked.is_some_and(|view| view.upgrade().is_none()) {
                    return self.language_applied(key, id, Err("The editor was closed.".into()));
                }
                let view = asked.map(|view| view.entity_id());
                self.languages.edits.push(Wanted {
                    key: key.clone(),
                    view,
                    id: id.clone(),
                    edit,
                });
                cx.emit(ModelEvent::Edits);
                // The editors had their turn by then.
                let (this, key) = (cx.weak_entity(), key.clone());
                cx.defer(move |cx| {
                    let _ = this.update(cx, |this, _| {
                        let left = |w: &Wanted| w.key == key && w.id == id;
                        if let Some(at) = this.languages.edits.iter().position(left) {
                            this.languages.edits.remove(at);
                            let why = "No editor shows this folder.".into();
                            this.language_applied(&key, id, Err(why));
                        }
                    });
                });
            }
            Notice::Problems(path, items) => {
                let items: Vec<Diagnostic> = parsed_all(&items);
                if items.is_empty() {
                    self.languages.problems.remove(&path);
                } else {
                    self.languages.problems.insert(path.clone(), items);
                }
                cx.emit(ModelEvent::Problems(path));
            }
        }
        cx.notify();
    }

    /// Tells a server whether the changes it wanted were made.
    fn language_applied(&self, key: &Key, id: Value, done: Result<(), String>) {
        let running = self.languages.servers.get(key);
        if let Some(server) = running.and_then(|r| r.server.as_ref()) {
            server.applied(id, done);
        }
    }

    fn language_server(&self, path: &Path) -> Option<&Server> {
        self.languages.running(path)?.server.as_ref()
    }

    pub fn language_text(&self, path: &Path, text: String) {
        if let Some(server) = self.language_server(path) {
            server.text(path, text);
        }
    }

    pub fn language_saved(&self, path: &Path) {
        if let Some(server) = self.language_server(path) {
            server.saved(path);
        }
    }

    /// Someone else, most likely an agent, wrote to files of this folder.
    pub fn language_touched(&mut self, root: &Path, cx: &mut Context<Self>) {
        let servers = self.languages.servers.iter();
        let servers: Vec<Server> = servers
            .filter(|((folder, _), _)| folder == root)
            .filter_map(|(_, running)| running.server.clone())
            .collect();
        if servers.is_empty() {
            return;
        }
        self.look_for_touched(root.to_owned(), servers, cx);
    }

    fn look_for_touched(&self, root: PathBuf, servers: Vec<Server>, cx: &mut Context<Self>) {
        let before = self.languages.seen.get(&root).cloned().unwrap_or_default();
        let work = cx.background_spawn(async move {
            let (files, now) = debil_core::git::touched(&root, &before);
            for server in servers.iter().filter(|_| !files.is_empty()) {
                server.touched(files.clone());
            }
            (root, now)
        });
        cx.spawn(async move |this, cx| {
            let (root, now) = work.await;
            let _ = this.update(cx, |this, _| this.languages.seen.insert(root, now));
        })
        .detach();
    }

    /// What the server wants to change from now on is for this editor.
    fn language_asks(&mut self, path: &Path, view: WeakEntity<EditorView>) {
        if let Some((_, key)) = self.languages.open.get(path)
            && let Some(running) = self.languages.servers.get_mut(key)
        {
            running.asked = Some(view);
        }
    }

    fn language_ask(
        &self,
        path: &Path,
        method: &'static str,
        params: Value,
        cx: &mut Context<Self>,
    ) -> Answer<Value> {
        let Some(server) = self.language_server(path) else {
            return Task::ready(Err("no language server is running".into()));
        };
        let answer = server.ask(method, params);
        cx.spawn(async move |_, _| {
            let gone = |_| Err("the language server has ended".to_owned());
            answer.await.unwrap_or_else(gone)
        })
    }
}

fn parsed<T: DeserializeOwned>(value: Value) -> Option<T> {
    serde_json::from_value(value)
        .inspect_err(|error| log::debug!("language server: {error}"))
        .ok()
}

fn parsed_all<T: DeserializeOwned>(value: &Value) -> Vec<T> {
    let all = value.as_array().into_iter().flatten();
    all.filter_map(|item| parsed(item.clone())).collect()
}

/// Grey text after the cursor.
#[derive(Clone)]
pub(crate) struct Ghost {
    /// Cursor and length of the text when it was put there.
    pub at: (usize, usize),
    pub text: String,
    /// What is left after a word was taken, and not on screen again yet.
    pub rest: bool,
}

pub(crate) type Shown = Rc<RefCell<Option<Ghost>>>;

/// Asks the server of one file on behalf of its editor.
pub(crate) struct Helper {
    pub view: WeakEntity<EditorView>,
    pub model: WeakEntity<Model>,
    pub path: PathBuf,
    /// Its name for a model that writes on.
    pub name: String,
    pub private: Rc<Cell<bool>>,
    pub shown: Shown,
    /// Set once there is one.
    pub editor: Option<WeakEntity<EditorState>>,
}

impl Helper {
    fn ask(
        &self,
        text: &Rope,
        what: &str,
        method: &'static str,
        mut params: Value,
        cx: &mut App,
    ) -> Option<Answer<Value>> {
        params["textDocument"] = json!({ "uri": lsp::uri(&self.path) });
        let asked = self.model.update(cx, |model, cx| {
            if !model.languages.can(&self.path, what) {
                return None;
            }
            model.language_text(&self.path, text.to_string());
            Some(model.language_ask(&self.path, method, params, cx))
        });
        asked.ok().flatten()
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// How well a completion fits what was typed. Lower is better, `None` not at all.
fn fit(word: &str, name: &str) -> Option<u8> {
    if name.starts_with(word) {
        return Some(0);
    }
    let (word, name) = (word.to_lowercase(), name.to_lowercase());
    if name.starts_with(&word) {
        return Some(1);
    }
    if name.contains(&word) {
        return Some(2);
    }
    let mut letters = name.chars();
    let in_order = word.chars().all(|c| letters.any(|l| l == c));
    // Otherwise a word that has nothing to do with it often matches.
    (in_order && name.chars().next() == word.chars().next()).then_some(LOOSE)
}

/// The completions to show, best first, each replacing the word at the cursor.
fn menu(items: Vec<CompletionItem>, word: &str, typed: lsp_types::Range) -> Vec<CompletionItem> {
    let fitting = items.into_iter().filter_map(|item| {
        let name = item.filter_text.as_deref().unwrap_or(&item.label);
        Some((fit(word, name)?, item))
    });
    let mut fitting: Vec<_> = fitting.collect();
    let order = |item: &CompletionItem| item.sort_text.clone().unwrap_or(item.label.clone());
    fitting.sort_by_cached_key(|(fit, item)| (*fit, order(item)));
    // Loose matches only help when there is nothing else.
    if fitting.first().is_some_and(|(fit, _)| *fit < LOOSE) {
        fitting.retain(|(fit, _)| *fit < LOOSE);
    }
    fitting.truncate(MENU);
    let made = fitting.into_iter().map(|(_, mut item)| {
        // Its import is not known yet. The server gets back what it sent.
        let open = item.additional_text_edits.is_none() && item.label_details.is_some();
        item.data = (open && item.data.is_some()).then(|| json!(item));
        let (range, new_text) = match item.text_edit.take() {
            Some(CompletionTextEdit::Edit(edit)) => (edit.range, edit.new_text),
            Some(CompletionTextEdit::InsertAndReplace(edit)) => (edit.insert, edit.new_text),
            None => {
                let text = item.insert_text.take();
                (typed, text.unwrap_or_else(|| item.label.clone()))
            }
        };
        let edit = TextEdit { range, new_text };
        item.text_edit = Some(CompletionTextEdit::Edit(edit));
        // Where it comes from says more than its type when there is not much room.
        let more = item.label_details.as_ref();
        let import = more.and_then(|d| d.detail.as_deref()?.trim().strip_prefix("(use "));
        let import = import.map(|path| path.trim_end_matches(')').to_owned());
        let from = import.or_else(|| more?.description.clone());
        let detail = from.or(item.detail.take()).unwrap_or_default();
        let detail = detail.lines().next().unwrap_or_default();
        item.detail = Some(crate::session_view::cut_middle(detail, 40)).filter(|d| !d.is_empty());
        item.label = visible(item.label.trim());
        item.filter_text = Some(word.into());
        item
    });
    made.collect()
}

/// An entry of the menu whose import the server has not told yet.
type Import = (usize, oneshot::Receiver<Result<Value, String>>);

/// Asks what else the first ones change, which is where servers put the import of a name.
fn ask_imports(items: &mut [CompletionItem], server: &Server) -> VecDeque<Import> {
    let all = items.iter_mut().enumerate();
    let open = all.filter_map(|(n, item)| Some((n, item.data.take()?)));
    let ask = |(n, whole)| (n, server.ask("completionItem/resolve", whole));
    open.take(FIRST).map(ask).collect()
}

/// Takes what was answered. What is left can be waited for again.
async fn add_imports(items: &mut [CompletionItem], asked: &mut VecDeque<Import>) {
    while let Some((n, answer)) = asked.front_mut() {
        if let Ok(Ok(answer)) = answer.await {
            items[*n].additional_text_edits = parsed(answer["additionalTextEdits"].clone());
        }
        asked.pop_front();
    }
}

/// The import of the entry that was taken from a menu, if it was told too late for it. `before`
/// is the text in front of the word, which has to be there still.
fn late_import(items: &[CompletionItem], before: &str, now: &str) -> Option<Vec<TextEdit>> {
    let rest = now.strip_prefix(before)?;
    let taken = |item: &&CompletionItem| {
        let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else {
            return false;
        };
        let after = rest.strip_prefix(edit.new_text.as_str());
        after.is_some_and(|after| !after.starts_with(is_word))
    };
    let mut taken = items.iter().filter(taken);
    // Of two with the same name nobody can tell which one it was.
    let (Some(item), None) = (taken.next(), taken.next()) else {
        return None;
    };
    let edits = item.additional_text_edits.clone()?;
    let word = Rope::from(before);
    let word = word.offset_to_position(before.len());
    (!edits.is_empty() && edits.iter().all(|e| e.range.end <= word)).then_some(edits)
}

impl CompletionProvider for Helper {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        context: lsp_types::CompletionContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        let before = text.slice(..offset).to_string();
        let word = before.rsplit(|c| !is_word(c)).next().unwrap_or_default();
        let word = word.to_owned();
        let at = text.offset_to_position(offset);
        let start = text.offset_to_position(offset - word.len());
        let last = before[..offset - word.len()].chars().next_back();
        let context = match last.filter(|_| word.is_empty()) {
            Some(c) if context.trigger_character.is_some() => {
                json!({ "triggerKind": 2, "triggerCharacter": c.to_string() })
            }
            _ => json!({ "triggerKind": 1 }),
        };
        let params = json!({ "position": at, "context": context });
        let method = "textDocument/completion";
        let Some(answer) = self.ask(text, "completionProvider", method, params, cx) else {
            return Task::ready(Ok(CompletionResponse::Array(vec![])));
        };
        let server = self.model.read_with(cx, |model, _| {
            // Not looking at `resolveProvider`: rust-analyzer denies it to clients it does not
            // know, and still tells imports only this way.
            model.languages.running(&self.path)?.server.clone()
        });
        let (server, executor) = (server.ok().flatten(), cx.background_executor().clone());
        let editor = self.editor.clone();
        let before = before[..offset - word.len()].to_owned();
        window.spawn(cx, async move |cx| {
            let timer = executor.clone();
            let made = executor.spawn(async move {
                let answer = answer.await.unwrap_or_default();
                let items = match answer.get("items") {
                    Some(items) => parsed_all(items),
                    None => parsed_all(&answer),
                };
                let mut items = menu(items, &word, lsp_types::Range::new(start, at));
                let mut asked = match server {
                    Some(server) => ask_imports(&mut items, &server),
                    None => VecDeque::new(),
                };
                let _ = add_imports(&mut items, &mut asked)
                    .with_timeout(IMPORTS, &timer)
                    .await;
                (items, asked)
            });
            let (items, mut asked) = made.await;
            if let Some(editor) = editor.filter(|_| !asked.is_empty()) {
                let mut items = items.clone();
                cx.spawn(async move |cx| {
                    let told = add_imports(&mut items, &mut asked);
                    let _ = told.with_timeout(LATE, &executor).await;
                    // Once the menu is closed, the entry is taken or not.
                    let open = |cx: &mut AsyncWindowContext| {
                        let open = editor.read_with(cx, |e, _| e.completion_menu_state().open);
                        open.unwrap_or(false)
                    };
                    while open(cx) {
                        executor.timer(Duration::from_millis(50)).await;
                    }
                    let _ = cx.update(|window, cx| {
                        let editor = editor.upgrade()?;
                        let now = editor.read(cx).text().to_string();
                        let edits = late_import(&items, &before, &now)?;
                        change(&editor, edits, window, cx);
                        Some(())
                    });
                })
                .detach();
            }
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, cx: &mut App) -> bool {
        let mut typed = new_text.chars();
        let (Some(c), None) = (typed.next(), typed.next()) else {
            return false;
        };
        let asked = self.model.read_with(cx, |model, _| {
            let running = model.languages.running(&self.path)?;
            let signs = running.can["completionProvider"]["triggerCharacters"].as_array()?;
            // A server may name the space, which would open the menu after every word.
            Some(!c.is_whitespace() && signs.iter().any(|s| s.as_str() == Some(new_text)))
        });
        let asked = asked.ok().flatten();
        asked.is_some_and(|sign| sign || (is_word(c) && !c.is_ascii_digit()))
    }

    fn inline_completion_debounce(&self) -> std::time::Duration {
        let ready = self.shown.borrow().as_ref().is_some_and(|g| g.rest);
        // There is no way to ask for the setting here, and `inline_completion` waits as well.
        Duration::from_millis(if ready { 0 } else { 120 })
    }

    fn inline_completion(
        &self,
        text: &Rope,
        offset: usize,
        _: lsp_types::InlineCompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<lsp_types::InlineCompletionResponse>> {
        let none = || Ok(lsp_types::InlineCompletionResponse::Array(vec![]));
        if self.private.get() {
            return Task::ready(none());
        }
        let text = text.to_string();
        let (Some(before), Some(after)) = (text.get(..offset), text.get(offset..)) else {
            return Task::ready(none());
        };
        let offer = |text: String| {
            let item = lsp_types::InlineCompletionItem {
                insert_text: text,
                filter_text: None,
                range: None,
                command: None,
                insert_text_format: None,
            };
            Ok(lsp_types::InlineCompletionResponse::Array(vec![item]))
        };
        let here = (offset, text.len());
        // What is left after a word of it was taken.
        let left = self.shown.borrow().clone().filter(|g| g.at == here);
        if let Some(left) = left {
            if let Some(ghost) = self.shown.borrow_mut().as_mut() {
                ghost.rest = false;
            }
            return Task::ready(offer(left.text));
        }
        let (before, after) = (before.to_owned(), after.to_owned());
        let (shown, model) = (self.shown.clone(), self.model.clone());
        let (name, path, editor) = (self.name.clone(), self.path.clone(), self.editor.clone());
        // The text may not be on screen any more when the answer is there, or the menu is.
        let still = move |cx: &AsyncApp| {
            let editor = editor.as_ref().and_then(WeakEntity::upgrade);
            editor.is_some_and(|editor| {
                editor.read_with(cx, |editor, _| {
                    (editor.cursor(), editor.text().len()) == here
                        && !editor.completion_menu_state().open
                })
            })
        };
        cx.spawn(async move |cx| {
            let more = model.read_with(cx, |model, _| match model.settings.tab_pace {
                Pace::Eager => 0,
                Pace::Normal => 180,
                Pace::Calm => 900,
            });
            let more = Duration::from_millis(more.unwrap_or_default());
            cx.background_executor().timer(more).await;
            if !still(cx) {
                return none();
            }
            let answer = model.update(cx, |model, cx| {
                let context = model.tab_context(&path, cx);
                model.complete(&name, &before, &after, &context)
            });
            let Ok(Some(answer)) = answer else {
                return none();
            };
            match answer.await {
                Ok(Ok(text)) => {
                    let text = assist::code(&name, &text);
                    let _ = model.update(cx, |model, _| model.tab_worked());
                    if text.trim().is_empty() || !still(cx) {
                        return none();
                    }
                    let ghost = Ghost {
                        at: here,
                        text: text.clone(),
                        rest: false,
                    };
                    *shown.borrow_mut() = Some(ghost);
                    offer(text)
                }
                Ok(Err(error)) => {
                    let _ = model.update(cx, |model, cx| model.tab_failed(&error, cx));
                    none()
                }
                _ => none(),
            }
        })
    }
}

impl HoverProvider for Helper {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Option<lsp_types::Hover>>> {
        let at = text.offset_to_position(offset);
        let wrong = self.model.read_with(cx, |model, _| {
            let all = model.languages.problems(&self.path).iter();
            let here = all.filter(|d| d.range.start <= at && at <= d.range.end);
            here.map(problem_text).collect::<Vec<_>>()
        });
        let wrong = wrong.unwrap_or_default();
        let params = json!({ "position": at });
        let answer = self.ask(text, "hoverProvider", "textDocument/hover", params, cx);
        // While the program stands still, what is there now is of more interest than the type.
        let line = text.slice_line(at.line as usize).to_string();
        let column = offset - text.line_start_offset(at.line as usize);
        let value = self.model.read_with(cx, |model, _| {
            let folder = model.debugger.paused(&self.path)?;
            let name = crate::debugger::expression_at(&line, column)?.to_owned();
            let hub = model.debugger.clone();
            Some(model.runtime.run(move || async move {
                let found = hub.evaluate(&folder, &name, false).await.ok()?;
                let short: String = found.value.chars().take(2000).collect();
                Some(format!("```\n{name} = {}\n```", short.replace("```", "'''")))
            }))
        });
        let value = value.ok().flatten();
        cx.spawn(async move |_| {
            let mut wrong = wrong;
            if let Some(value) = value
                && let Ok(Some(value)) = value.await
            {
                wrong.insert(0, value);
            }
            let about = match answer {
                Some(answer) => parsed(answer.await.unwrap_or_default()),
                None => None,
            };
            Ok(with_problems(wrong, about))
        })
    }
}

/// A problem as Markdown that shows each sign as it is.
fn problem_text(problem: &Diagnostic) -> String {
    let title = match problem.severity {
        Some(DiagnosticSeverity::ERROR) => "Error",
        Some(DiagnosticSeverity::WARNING) => "Warning",
        _ => "Note",
    };
    let mut text = format!("**{title}:** ");
    for c in visible(problem.message.trim()).chars() {
        match c {
            '\n' => text.push_str("  \n"),
            c if c.is_ascii_punctuation() => text.extend(['\\', c]),
            c => text.push(c),
        }
    }
    text
}

/// What is wrong at a place stands above what the server says about it.
fn with_problems(wrong: Vec<String>, about: Option<lsp_types::Hover>) -> Option<lsp_types::Hover> {
    use lsp_types::{HoverContents, MarkedString};
    if wrong.is_empty() {
        return about;
    }
    let mut parts = wrong;
    let mut range = None;
    if let Some(about) = about {
        range = about.range;
        let said = |one| match one {
            MarkedString::String(text) => text,
            MarkedString::LanguageString(code) => {
                format!("```{}\n{}\n```", code.language, code.value)
            }
        };
        match about.contents {
            HoverContents::Scalar(one) => parts.push(said(one)),
            HoverContents::Array(all) => parts.extend(all.into_iter().map(said)),
            HoverContents::Markup(markup) => parts.push(markup.value),
        }
    }
    let contents = HoverContents::Scalar(MarkedString::String(parts.join("\n\n")));
    Some(lsp_types::Hover { contents, range })
}

/// A server may answer with one place, several, or links to places.
fn links(answer: Value) -> Vec<LocationLink> {
    let all = match answer {
        Value::Array(all) => all,
        Value::Null => vec![],
        one => vec![one],
    };
    let link = |item: Value| {
        if item.get("targetUri").is_some() {
            return parsed(item);
        }
        let place: lsp_types::Location = parsed(item)?;
        Some(LocationLink {
            origin_selection_range: None,
            target_uri: place.uri,
            target_range: place.range,
            target_selection_range: place.range,
        })
    };
    all.into_iter().filter_map(link).collect()
}

impl DefinitionProvider for Helper {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<LocationLink>>> {
        let params = json!({ "position": text.offset_to_position(offset) });
        let method = "textDocument/definition";
        match self.ask(text, "definitionProvider", method, params, cx) {
            Some(answer) => {
                cx.spawn(async move |_| Ok(links(answer.await.map_err(anyhow::Error::msg)?)))
            }
            None => Task::ready(Ok(vec![])),
        }
    }
}

impl CodeActionProvider for Helper {
    fn id(&self) -> SharedString {
        "language-server".into()
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<CodeAction>>> {
        let text = state.read(cx).text().clone();
        let start = text.offset_to_position(range.start);
        let end = text.offset_to_position(range.end);
        let problems = self.model.read_with(cx, |model, _| {
            let all = model.languages.problems(&self.path).iter();
            let here = all.filter(|d| d.range.start <= end && d.range.end >= start);
            here.cloned().collect::<Vec<_>>()
        });
        let params = json!({
            "range": { "start": start, "end": end },
            "context": { "diagnostics": problems.unwrap_or_default() },
        });
        let method = "textDocument/codeAction";
        let Some(answer) = self.ask(&text, "codeActionProvider", method, params, cx) else {
            return Task::ready(Ok(vec![]));
        };
        cx.spawn(async move |_| {
            let answer = answer.await.map_err(anyhow::Error::msg)?;
            let mut actions: Vec<CodeAction> = Vec::new();
            for item in answer.as_array().into_iter().flatten() {
                if item.get("disabled").is_some() {
                    continue;
                }
                // Older servers send a bare command.
                actions.extend(if item["command"].is_string() {
                    parsed(json!({ "title": item["title"], "command": item }))
                } else {
                    parsed(item.clone())
                });
            }
            Ok(actions)
        })
    }

    fn perform_code_action(
        &self,
        _: Entity<EditorState>,
        action: CodeAction,
        _: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<()>> {
        let (view, model, path) = (self.view.clone(), self.model.clone(), self.path.clone());
        window.spawn(cx, async move |cx| {
            let ask = |method, params, cx: &mut AsyncWindowContext| {
                model.update(cx, |model, cx| {
                    model.language_ask(&path, method, params, cx)
                })
            };
            let mut action = serde_json::to_value(action)?;
            if action["edit"].is_null() && !action["data"].is_null() {
                let full = ask("codeAction/resolve", action.clone(), cx)?.await;
                action = full.map_err(anyhow::Error::msg)?;
            }
            let edit = action["edit"].take();
            if !edit.is_null() {
                let done =
                    view.update_in(cx, |view, window, cx| view.apply(edit, false, window, cx))?;
                if let Err(error) = done.await {
                    view.update(cx, |view, cx| view.say(Level::Warning, error, cx))?;
                    return Ok(());
                }
            }
            let command = action["command"].take();
            let known = model.read_with(cx, |model, _| {
                let running = model.languages.running(&path)?;
                let known = running.can["executeCommandProvider"]["commands"].as_array()?;
                Some(known.contains(&command["command"]))
            })?;
            if known == Some(true) {
                let params = json!({
                    "command": command["command"], "arguments": command["arguments"],
                });
                model.update(cx, |model, _| model.language_asks(&path, view.clone()))?;
                let done = ask("workspace/executeCommand", params, cx)?.await;
                done.map_err(anyhow::Error::msg)?;
            }
            Ok(())
        })
    }
}

impl EditorView {
    /// The folder whose server a file belongs to, if it may be started.
    fn language_folder(&self, path: &Path, cx: &App) -> Result<PathBuf, Option<PathBuf>> {
        let mut folders = self.root.iter().chain(&self.extra);
        let folder = folders.find(|root| path.starts_with(root)).ok_or(None)?;
        let model = self.model.read(cx);
        // A session may work in a worktree of a folder that is trusted.
        let of_session = model.sessions.iter().any(|session| {
            session.meta.folders().contains(folder)
                && model.store.is_trusted(session.meta.project())
        });
        if of_session || model.store.is_trusted(folder) {
            Ok(folder.clone())
        } else {
            Err(Some(folder.clone()))
        }
    }

    /// Tells the server of a file that is shown here about it.
    pub(crate) fn start_helping(&mut self, index: usize, cx: &mut Context<Self>) {
        let path = self.open[index].path.clone();
        if self.open[index].helped || self.open[index].other.is_some() {
            return;
        }
        let Ok(root) = self.language_folder(&path, cx) else {
            return self.read_lenses(&path, Duration::ZERO, cx);
        };
        self.open[index].helped = true;
        let text = self.open[index].editor.read(cx).value().to_string();
        self.model
            .update(cx, |model, cx| model.language_open(&root, &path, text, cx));
        self.read_lenses(&path, Duration::from_millis(300), cx);
        self.show_problems(&path, cx);
    }

    pub(crate) fn stop_helping(&mut self, index: usize, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.open[index].helped) {
            let path = self.open[index].path.clone();
            self.model
                .update(cx, |model, cx| model.language_close(&path, cx));
        }
    }

    pub(crate) fn language_event(
        &mut self,
        event: &ModelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ModelEvent::Problems(path) => {
                self.show_problems(path, cx);
                if self.found.as_ref().is_some_and(Found::is_problems) {
                    self.list_problems(cx);
                }
            }
            ModelEvent::LanguageStarted(root) => {
                let mine = self.open.iter().filter(|f| f.helped && f.path.starts_with(root));
                for path in mine.map(|f| f.path.clone()).collect::<Vec<_>>() {
                    self.read_lenses(&path, Duration::from_millis(300), cx);
                }
                for file in self.open.iter().filter(|f| f.helped) {
                    if file.path.starts_with(root) {
                        let text = file.editor.read(cx).value().to_string();
                        self.model.read(cx).language_text(&file.path, text);
                    }
                }
            }
            ModelEvent::Edits => {
                let (me, folders) = (cx.entity_id(), self.folders());
                let mine = self.model.update(cx, |model, _| {
                    let edits = &mut model.languages.edits;
                    let at = edits.iter().position(|wanted| match wanted.view {
                        Some(view) => view == me,
                        None => folders.contains(&wanted.key.0),
                    })?;
                    Some(edits.remove(at))
                });
                let Some(wanted) = mine else { return };
                let done = self.apply(wanted.edit, false, window, cx);
                cx.spawn(async move |this, cx| {
                    let done = done.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Err(error) = &done {
                            this.say(Level::Warning, error.clone(), cx);
                        }
                        let model = this.model.read(cx);
                        model.language_applied(&wanted.key, wanted.id, done.map(|_| ()));
                    });
                })
                .detach();
            }
            _ => {}
        }
    }

    fn show_problems(&self, path: &Path, cx: &mut Context<Self>) {
        let Some(file) = self.open.iter().find(|f| f.path == path) else {
            return;
        };
        let problems = self.model.read(cx).languages.problems(path).to_vec();
        file.editor.update(cx, |editor, cx| {
            let text = editor.text().clone();
            editor.clear_diagnostic_popover(cx);
            if let Some(set) = editor.diagnostics_mut() {
                set.reset(&text);
                set.extend(problems);
                cx.notify();
            }
        });
    }

    /// The functions and types of a file, if its server can tell.
    pub(crate) fn ask_symbols(&self, path: &Path, cx: &mut Context<Self>) -> Option<Answer<Value>> {
        if !self
            .model
            .read(cx)
            .languages
            .can(path, "documentSymbolProvider")
        {
            return None;
        }
        let params = json!({ "textDocument": { "uri": lsp::uri(path) } });
        Some(self.model.update(cx, |model, cx| {
            model.language_ask(path, "textDocument/documentSymbol", params, cx)
        }))
    }

    pub(crate) fn say(&self, level: Level, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        self.model
            .update(cx, |model, cx| model.message(level, text, cx));
    }

    /// Something about the place of the cursor. Says so if the server cannot do it.
    fn ask_here(
        &self,
        what: &str,
        method: &'static str,
        mut params: Value,
        cx: &mut Context<Self>,
    ) -> Option<Answer<Value>> {
        let file = self.open.get(self.active)?;
        let editor = file.editor.read(cx);
        params["textDocument"] = json!({ "uri": lsp::uri(&file.path) });
        params["position"] = json!(editor.cursor_position());
        if !self.model.read(cx).languages.can(&file.path, what) {
            let name = Kind::of(&file.path).map_or("this file", |kind| kind.name);
            let text = format!("No language server that can do this is running for {name}.");
            self.say(Level::Info, text, cx);
            return None;
        }
        let path = file.path.clone();
        Some(self.model.update(cx, |model, cx| {
            model.language_ask(&path, method, params, cx)
        }))
    }

    fn word_here(&self, cx: &App) -> String {
        let Some(file) = self.open.get(self.active) else {
            return String::new();
        };
        let editor = file.editor.read(cx);
        let (text, at) = (editor.value(), editor.cursor());
        let before = text[..at].rsplit(|c| !is_word(c)).next();
        let after = text[at..].split(|c| !is_word(c)).next();
        format!(
            "{}{}",
            before.unwrap_or_default(),
            after.unwrap_or_default()
        )
    }

    /// Makes room for a list that was not searched for.
    fn show_found(&mut self, cx: &mut Context<Self>) {
        self.side = Side::Search;
        self.tree_open = true;
        self.listing = true;
        if self.outside {
            self.tell(Around::Found, cx);
        }
    }

    /// Lists where the name at the cursor is used.
    pub(crate) fn find_uses(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let word = self.word_here(cx);
        if word.is_empty() {
            return self.say(Level::Info, "Put the cursor on a name first.", cx);
        }
        let params = json!({ "context": { "includeDeclaration": true } });
        let Some(answer) =
            self.ask_here("referencesProvider", "textDocument/references", params, cx)
        else {
            return;
        };
        let root = self.root.clone().unwrap_or_default();
        self.show_found(cx);
        self.hits.clear();
        self.found = Some(Found::Uses(word));
        self.searching = true;
        let host = host::of(&root);
        self._search = cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let work = cx.background_spawn(async move {
                let mut texts: HashMap<PathBuf, String> = HashMap::new();
                let mut hits = Vec::new();
                for place in answer?.as_array().into_iter().flatten() {
                    let uri = place["uri"].as_str().unwrap_or_default();
                    let Some(path) = lsp::path_of(uri, host.as_ref()) else {
                        continue;
                    };
                    let read = |path: &PathBuf| host::read_to_string(path).unwrap_or_default();
                    let text = texts.entry(path.clone()).or_insert_with_key(read);
                    let line = place["range"]["start"]["line"].as_u64().unwrap_or(0) as u32;
                    let text = text.lines().nth(line as usize).unwrap_or_default();
                    let short = path.strip_prefix(&root).unwrap_or(&path);
                    hits.push((short.display().to_string(), line + 1, text.to_owned()));
                }
                hits.sort();
                hits.dedup();
                Ok::<_, String>(hits)
            });
            let hits = work.await;
            let _ = this.update(cx, |this, cx| {
                this.searching = false;
                match hits {
                    Ok(hits) => this.hits = hits,
                    Err(error) => this.say(Level::Warning, error, cx),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn list_problems(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let mut hits = Vec::new();
        for (path, items) in &self.model.read(cx).languages.problems {
            let Ok(short) = path.strip_prefix(&root) else {
                continue;
            };
            for item in items {
                let sign = match item.severity {
                    Some(DiagnosticSeverity::ERROR) => "error",
                    Some(DiagnosticSeverity::WARNING) => "warning",
                    _ => continue,
                };
                let text = item.message.lines().next().unwrap_or_default();
                let line = item.range.start.line + 1;
                hits.push((short.display().to_string(), line, format!("{sign}: {text}")));
            }
        }
        hits.sort();
        self.hits = hits;
        self.found = Some(Found::Problems);
        self.searching = false;
        cx.notify();
    }

    /// What is listed, as text for the message box.
    pub(crate) fn send_found(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = match &self.found {
            Some(Found::Problems) => "Fix these problems:".to_owned(),
            Some(Found::Uses(word)) => format!("`{word}` is used here:"),
            None => return,
        };
        let lines = self.hits.iter().take(50);
        let lines: Vec<String> = lines
            .map(|(path, line, text)| format!("- `{path}:{line}` {}", text.trim()))
            .collect();
        self.send_to_chat(format!("{title}\n{}\n", lines.join("\n")), window, cx);
    }

    pub(crate) fn rename_symbol(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let word = self.word_here(cx);
        let Some(file) = self.open.get(self.active).filter(|_| !word.is_empty()) else {
            return;
        };
        if !self
            .model
            .read(cx)
            .languages
            .can(&file.path, "renameProvider")
        {
            // Says why not.
            self.ask_here("renameProvider", "textDocument/rename", json!({}), cx);
            return;
        }
        let view = cx.weak_entity();
        prompt_text(
            "Rename everywhere",
            "New name",
            "Rename",
            word.clone(),
            window,
            cx,
            move |name, window, cx| {
                let name = name.trim().to_owned();
                if name.is_empty() || name == word {
                    return;
                }
                let _ = view.update(cx, |this, cx| {
                    let params = json!({ "newName": name });
                    let asked = this.ask_here("renameProvider", "textDocument/rename", params, cx);
                    let Some(answer) = asked else { return };
                    cx.spawn_in(window, async move |this, cx| {
                        let done = match answer.await {
                            Ok(edit) => {
                                let done = this.update_in(cx, |this, window, cx| {
                                    this.apply(edit, true, window, cx)
                                });
                                let Ok(done) = done else { return };
                                done.await
                            }
                            Err(error) => Err(format!("Not renamed: {error}")),
                        };
                        let _ = this.update(cx, |this, cx| match done {
                            Ok(done) => this.renamed(done, cx),
                            Err(error) => this.say(Level::Warning, error, cx),
                        });
                    })
                    .detach();
                });
            },
        );
    }

    pub(crate) fn format_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.open.get(self.active) else {
            return;
        };
        let (editor, before) = (file.editor.clone(), file.editor.read(cx).value());
        let size = file.indentation;
        let params = json!({ "options": {
            "tabSize": size.tab_size, "insertSpaces": !size.hard_tabs,
        } });
        let method = "textDocument/formatting";
        let Some(answer) = self.ask_here("documentFormattingProvider", method, params, cx) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| match answer {
                Ok(edits) => {
                    if editor.read(cx).value() == before {
                        change(&editor, parsed_all(&edits), window, cx);
                    }
                }
                Err(error) => this.say(Level::Warning, format!("Not formatted: {error}"), cx),
            });
        })
        .detach();
    }

    fn renamed(&mut self, done: Applied, cx: &mut Context<Self>) {
        for root in self.folders() {
            self.model
                .update(cx, |model, cx| model.language_touched(&root, cx));
        }
        let files = if done.files == 1 { "file" } else { "files" };
        let mut text = format!("Renamed in {} {files}.", done.files);
        if done.unsaved > 0 {
            let n = done.unsaved;
            text += &format!(" {n} had unsaved changes and still has to be saved.");
        }
        self.say(Level::Info, text, cx);
    }

    /// Makes changes to several files, or to none if one of them cannot be changed. `save` saves
    /// those that are open and had no unsaved edits.
    pub(crate) fn apply(
        &mut self,
        edit: Value,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<Applied, String>> {
        let host = self.root.as_deref().and_then(host::of);
        let files = match lsp::edits_by_file(&edit, host.as_ref()) {
            Ok(files) => files,
            Err(error) => return Task::ready(Err(format!("Nothing was changed: {error}"))),
        };
        let folders = self.folders();
        let me = self.unsaved_key();
        let elsewhere = self.model.read(cx).unsaved.iter();
        let others = elsewhere.filter(|(key, _)| **key != me);
        let others: Vec<&PathBuf> = others.flat_map(|(_, files)| files).collect();
        for (path, _) in &files {
            let why = if !folders.iter().any(|folder| path.starts_with(folder)) {
                "is not in this folder"
            } else if others.contains(&path) {
                "has unsaved changes in another tab"
            } else {
                continue;
            };
            let name = host::shown(path);
            return Task::ready(Err(format!("Nothing was changed: {name} {why}.")));
        }
        let mut done = Applied {
            files: files.len(),
            unsaved: 0,
        };
        let mut closed = Vec::new();
        for (path, edits) in files {
            let Some(file) = self.open.iter().find(|f| f.path == path) else {
                closed.push((path, edits));
                continue;
            };
            let (editor, clean) = (file.editor.clone(), !file.dirty);
            change(&editor, parsed_all(&Value::Array(edits)), window, cx);
            if clean && save {
                self.save_file(&path, window, cx);
            } else {
                done.unsaved += 1;
            }
        }
        cx.background_spawn(async move {
            for (path, edits) in closed {
                let written = read_text(&path).and_then(|(text, crlf)| {
                    let new = lsp::edited(&text, &edits).map_err(|e| format!("{e:#}"))?;
                    host::write(&path, with_ends(&new, crlf)).map_err(|e| format!("{e:#}"))
                });
                written.map_err(|error| format!("Only a part was changed: {error}"))?;
            }
            Ok(done)
        })
    }

    /// The server of the open file and the problems it found.
    pub(crate) fn language_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let file = self.open.get(self.active)?;
        let kind = Kind::of(&file.path)?;
        let p = palette(cx);
        let path = file.path.clone();
        let mut unwell = false;
        let (label, hint, action): (String, String, Option<Next>) =
            match self.language_folder(&path, cx) {
                Err(None) => return None,
                Err(Some(folder)) => (
                    format!("{}: off", kind.name),
                    "The language server runs code of this folder. Click to trust it.".into(),
                    Some(Next::Trust(folder)),
                ),
                Ok(_) => {
                    let running = self.model.read(cx).languages.running(&path)?;
                    let again = Some(Next::Restart);
                    match (&running.state, &running.busy) {
                        (State::Starting, _) => {
                            let text = "The language server is starting. Click to start it again.";
                            (format!("{}: starting", kind.name), text.into(), again)
                        }
                        (State::Missing, _) if let Some((program, _)) = kind.own => (
                            format!("No server for {}", kind.name),
                            format!(
                                "Click to download {program}, or install {} yourself and open the file again.",
                                kind.wanted()
                            ),
                            Some(Next::Fetch(program)),
                        ),
                        (State::Missing, _) => (
                            format!("No server for {}", kind.name),
                            format!("Install {}, then click to look again.", kind.wanted()),
                            again,
                        ),
                        (State::Ended(why), _) => (
                            format!("{}: stopped", kind.name),
                            format!("{why}. Click to start it again."),
                            again,
                        ),
                        (State::Ready, Some(what)) => {
                            let text = format!("{}: {}", kind.name, visible(what));
                            (text, "The language server is working.".into(), again)
                        }
                        (State::Ready, None) if running.unwell.is_some() => {
                            unwell = true;
                            let why = visible(running.unwell.as_deref().unwrap_or_default());
                            let text = format!("{}\nClick to start it again.", first_part(&why));
                            (format!("{}: in trouble", kind.name), text, again)
                        }
                        (State::Ready, None) => {
                            let text = "The language server is running. Click to restart it.";
                            (kind.name.into(), text.into(), again)
                        }
                    }
                }
            };
        let (errors, warnings) = match &self.root {
            Some(root) => self.model.read(cx).languages.counts(root),
            None => (0, 0),
        };
        let count = |icon, count: usize, color| {
            h_flex()
                .gap_1()
                .child(Icon::new(icon).xsmall().text_color(color))
                .child(count.to_string())
        };
        let problems = (errors + warnings > 0).then(|| {
            quiet("problems", cx)
                .xsmall()
                .h(px(20.))
                .tooltip("List the problems")
                .accessibility_label(format!("{errors} errors, {warnings} warnings"))
                .child(
                    h_flex()
                        .gap_2()
                        .child(count(IconName::CircleX, errors, p.red))
                        .child(count(IconName::TriangleAlert, warnings, p.orange)),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_found(cx);
                    this.list_problems(cx);
                }))
        });
        let server = quiet("language-server", cx)
            .xsmall()
            .h(px(20.))
            .label(label)
            .when(unwell, |button| button.text_color(p.orange))
            .tooltip(hint)
            .when_some(action, |button, action| {
                button.on_click(cx.listener(move |this, _, window, cx| {
                    match &action {
                        Next::Trust(folder) => this.trust(folder.clone(), window, cx),
                        Next::Fetch(program) => this.fetch_server(program, &path, window, cx),
                        Next::Restart => this
                            .model
                            .update(cx, |model, cx| model.restart_language(&path, cx)),
                    }
                }))
            });
        let all = h_flex()
            .flex_none()
            .gap_1()
            .children(problems)
            .child(server);
        Some(all.into_any_element())
    }

    fn fetch_server(
        &mut self,
        program: &'static str,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (model, path) = (self.model.clone(), path.to_owned());
        let dir = self.root.clone().unwrap_or_else(|| path.clone());
        crate::fetching::offer(program, dir, model.clone(), window, cx, move |_, cx| {
            model.update(cx, |model, cx| model.restart_language(&path, cx))
        });
    }

    fn trust(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        agree(
            "Trust this folder?",
            format!(
                "A language server may run code from {}, like build scripts. Hooks and MCP servers the folder brings may run as well.",
                visible(&workspace_name(&folder))
            ),
            "Trust folder",
            window,
            cx,
            move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    let trusted = this.model.read(cx).store.set_trusted(&folder, true);
                    if let Err(error) = trusted {
                        return this.say(Level::Error, format!("{error:#}"), cx);
                    }
                    for index in 0..this.open.len() {
                        this.start_helping(index, cx);
                    }
                    cx.notify();
                });
            },
        );
    }
}

/// As much of a long message as a tooltip can hold.
fn first_part(text: &str) -> String {
    let lines: Vec<_> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let short = lines
        .iter()
        .take(6)
        .map(|l| crate::session_view::cut_middle(l, 160));
    let mut short: Vec<_> = short.collect();
    if lines.len() > short.len() {
        short.push("…".into());
    }
    short.join("\n")
}

/// How many files were changed, and how many of them are not saved yet.
pub(crate) struct Applied {
    files: usize,
    unsaved: usize,
}

enum Next {
    Trust(PathBuf),
    /// One of the programs debil can fetch.
    Fetch(&'static str),
    Restart,
}

/// What the list beside the editor shows instead of search results.
pub(crate) enum Found {
    Uses(String),
    Problems,
}

impl Found {
    fn is_problems(&self) -> bool {
        matches!(self, Self::Problems)
    }

    pub fn title(&self, count: usize) -> String {
        match self {
            Self::Uses(word) if count == 1 => format!("1 use of {}", visible(word)),
            Self::Uses(word) => format!("{count} uses of {}", visible(word)),
            Self::Problems if count == 0 => "No problems left".into(),
            Self::Problems if count == 1 => "1 problem".into(),
            Self::Problems => format!("{count} problems"),
        }
    }
}

/// Edits from a server refer to the text as it is before any of them.
fn change(
    editor: &Entity<EditorState>,
    mut edits: Vec<TextEdit>,
    window: &mut Window,
    cx: &mut App,
) {
    edits.sort_by_key(|edit| edit.range.start);
    edits.reverse();
    editor.update(cx, |editor, cx| {
        // The cursor stays at the same piece of text.
        let (text, was) = (editor.text().clone(), editor.cursor());
        let mut at = was;
        for edit in &edits {
            let start = text.position_to_offset(&edit.range.start);
            let end = text.position_to_offset(&edit.range.end);
            if end <= was {
                at = at + edit.new_text.len() - (end - start);
            }
        }
        editor.apply_lsp_edits(&edits, window, cx);
        let at = at.min(editor.text().len());
        // Another file than the one in front may change as well, so the keyboard stays.
        editor.set_selected_range(at..at, cx);
    });
}

/// Sets everything up that an editor asks a server for.
pub(crate) fn help(editor: &mut EditorState, mut helper: Helper, cx: &mut Context<EditorState>) {
    helper.editor = Some(cx.weak_entity());
    let view = helper.view.clone();
    let path = helper.path.clone();
    let helper = Rc::new(helper);
    let lsp = editor.lsp_mut();
    lsp.completion_provider = Some(helper.clone());
    lsp.hover_provider = Some(helper.clone());
    lsp.definition_provider = Some(helper.clone());
    let ours = Ours {
        view: view.clone(),
        path: path.clone(),
    };
    lsp.code_action_providers = vec![helper, Rc::new(ours)];
    lsp.completion_menu.max_width = px(480.);
    lsp.set_completion_highlighter(Rc::new(|_, item| {
        highlight_characters(item.filter_text.as_deref().unwrap_or_default(), item)
    }));
    lsp.show_document = Some(Rc::new(move |place, window, cx| {
        let target = lsp::path_of(place.uri.as_str(), host::of(&path).as_ref());
        let Some(target) = target.filter(|target| *target != path) else {
            return false;
        };
        let at = place.selection.map(|s| s.start).unwrap_or_default();
        let view = view.clone();
        // The editor that asks is still being updated.
        window.defer(cx, move |window, cx| {
            let _ = view.update(cx, |view, cx| view.open_place(target, Some(at), window, cx));
        });
        true
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::input::Position;

    fn item(label: &str) -> CompletionItem {
        CompletionItem {
            label: label.into(),
            ..Default::default()
        }
    }

    #[::core::prelude::v1::test]
    fn the_menu_shows_what_fits_best_first() {
        let at = Position::new(0, 2);
        let typed = lsp_types::Range::new(Position::new(0, 0), at);
        let all = ["map", "Apply", "apple", "wrap", "a_p", "zap_a"].map(item);
        let shown = menu(all.into(), "ap", typed);
        let labels: Vec<_> = shown.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["apple", "Apply", "map", "wrap", "zap_a"]);
        assert_eq!(menu(vec![item("a_p"), item("p_a")], "ap", typed).len(), 1);
        let Some(CompletionTextEdit::Edit(edit)) = &shown[0].text_edit else {
            panic!("no edit");
        };
        assert_eq!((edit.range, edit.new_text.as_str()), (typed, "apple"));
        assert_eq!(menu(vec![item("x")], "", typed).len(), 1);
    }

    #[::core::prelude::v1::test]
    fn places_come_in_several_shapes() {
        let range =
            json!({ "start": { "line": 1, "character": 2 }, "end": { "line": 1, "character": 3 } });
        let one = json!({ "uri": "file:///a", "range": range });
        assert_eq!(links(one.clone()).len(), 1);
        assert_eq!(links(json!([one.clone(), one])).len(), 2);
        assert!(links(Value::Null).is_empty());
        let link = json!([{ "targetUri": "file:///a", "targetRange": range, "targetSelectionRange": range }]);
        assert_eq!(links(link)[0].target_uri.as_str(), "file:///a");
    }

    #[::core::prelude::v1::test]
    fn an_import_that_came_late_goes_to_the_name_that_was_taken() {
        let place = |line, at| lsp_types::Position::new(line, at);
        let item = |name: &str, import: &str| CompletionItem {
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: lsp_types::Range::new(place(1, 8), place(1, 12)),
                new_text: name.into(),
            })),
            additional_text_edits: Some(vec![TextEdit {
                range: lsp_types::Range::new(place(0, 0), place(0, 0)),
                new_text: import.into(),
            }]),
            ..Default::default()
        };
        let items = [
            item("HashMap", "one"),
            item("HashSet", "two"),
            item("Map", "a"),
        ];
        let before = "fn a() {\nlet x = ";
        let import = |now: &str| late_import(&items, before, now).map(|e| e[0].new_text.clone());
        assert_eq!(
            import("fn a() {\nlet x = HashSet::<").as_deref(),
            Some("two")
        );
        // Not taken, something longer, and a text that is another one now.
        assert_eq!(import("fn a() {\nlet x = Hash"), None);
        assert_eq!(import("fn a() {\nlet x = HashMapped"), None);
        assert_eq!(import("use b;\nfn a() {\nlet x = HashMap"), None);
        let twice = [item("Map", "a"), item("Map", "b")];
        assert_eq!(late_import(&twice, before, "fn a() {\nlet x = Map"), None);
    }
}
