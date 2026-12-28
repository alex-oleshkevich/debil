//! Files of one folder with an editor: the whole IDE view, or what is behind the tabs of the
//! files beside a session.

use crate::lines::Line;
use crate::changes::Changes;
use crate::codemap_view::CodemapView;
use crate::csv_view::{self, is_table};
use crate::debugger::{self, Beside, DebugPanel, Dots, debug_keys, menu_beside};
use crate::diagram::diagram;
use crate::explorer::{DraggedFile, file_menu, tab_menu};
use crate::edit::Edit;
use crate::inline::{Marks, Rewrite, follow, overlay, part_buttons};
use crate::lens::{self, Lens};
use crate::language::{self, Found, Ghost, Helper, Shown};
use crate::model::{Model, ModelEvent};
use crate::next_edit::NextEdit;
use crate::page::{Finder, is_diagram};
use crate::pane::Kind;
use crate::pdf_view::{self, PdfView, is_pdf};
use crate::picture::{PictureView, Source};
use crate::player::{Player, is_media};
use crate::review_bar::ReviewBar;
use crate::editor_pages::Pages;
use crate::session_view::SessionView;
use crate::shell::{agree, confirm, save_or_lose};
use crate::symbols::Explained;
use crate::terminal::{self, Terminal};
use crate::theme::{HEADER, palette};
use crate::ui::*;
use crate::wiki::{OpenLink, WikiView};
use crate::{
    AcceptPart, AddToChat, CloseTab, CopyLineDown, CopyLineUp, DeleteLine, MoveLineDown, MoveLineUp, NextPart, NextProblem, PreviousProblem, ToggleComment, PreviousPart, RejectPart, CycleMode, FindText, FindUses, FormatFile, GoToLine, GoToSymbol,
    InlineCommand, NextChange, OpenFolder, PreviousChange, RenameSymbol, SaveFile, SmartPaste,
    OpenBrowser, ShowDebugger, StopTurn, ToggleTerminal,
};
use debil_core::config::Backend;
use debil_core::diff::Place;
use debil_core::doings::Doing;
use debil_core::event::{Level, Prompt};
use debil_core::host;
use debil_core::server::Ask;
use debil_core::session::workspace_name;
use debil_core::tools;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::highlighter::Language;
use gpui_kit::component::input::{
    Editor, EditorState, Enter, Escape, IndentInline, Input, InputEvent, InputState,
    LineDecorationCollection, MoveToNextWord, Position, RangeDecorationCollection, RopeExt as _,
    TabSize, ToggleCodeActions,
};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::tree::{TreeEvent, TreeItem, TreeState, tree};
use gpui_kit::component::{
    ActiveTheme as _, Icon, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hayro::hayro_syntax::Pdf;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// How long nobody has typed before the functions are looked for again.
const LENSES: std::time::Duration = std::time::Duration::from_millis(1200);
/// How often to look whether files have arrived on another computer.
pub const SAVING: std::time::Duration = std::time::Duration::from_millis(50);

const MAX_FILES: usize = 20_000;
const MAX_FILE_SIZE: u64 = 4_000_000;
/// Pictures and PDF files stay in memory as they are.
const MAX_LOOK_SIZE: u64 = 100_000_000;

#[derive(Clone)]
pub(crate) enum Other {
    Picture(Entity<PictureView>),
    Pdf(Entity<PdfView>),
    Media(Entity<Player>),
}

pub(crate) struct OpenFile {
    pub path: PathBuf,
    /// Shown as something else than text. The editor then stays empty and unused.
    pub other: Option<Other>,
    pub editor: Entity<EditorState>,
    /// How it was when it was opened, to tell what was changed since.
    pub before: String,
    /// Git or the project keeps it from models.
    pub private: Rc<Cell<bool>>,
    /// Where the edit goes that Tab offers.
    pub mark: RangeDecorationCollection,
    /// Places the agent changed.
    pub changed: Vec<Place>,
    /// Functions with buttons above them.
    pub lenses: Vec<Lens>,
    pub _lenses: Task<()>,
    /// The text that these and the breakpoints belong to.
    pub seen: SharedString,
    /// Cursor and length of the text when grey text was put after the cursor.
    pub inline: Shown,
    /// A language server was told about it.
    pub helped: bool,
    pub indentation: TabSize,
    /// Text with a look of its own is shown as that, not as text.
    pub preview: bool,
    /// Where that is scrolled to.
    pub scroll: ScrollHandle,
    /// Of its tab beside a session, which has more than the text in it.
    pub focus: FocusHandle,
    /// That look, for Markdown.
    pub page: Entity<TextViewState>,
    /// What is on disk, as far as we know.
    saved: String,
    /// Lines end as on Windows. The editor works without that, and saving puts it back.
    crlf: bool,
    /// Someone else wrote to the file while it has edits that are not saved.
    stale: bool,
    /// It is no longer on disk.
    pub gone: bool,
    /// Time and size on disk when it was read last. `None` reads it again.
    stamp: Option<(u64, u64)>,
    pub dirty: bool,
    /// The breakpoints before the first edit that is not saved.
    pub points: Option<Vec<debil_core::debug::Point>>,
    /// Cursor and length of the text when it was last looked at.
    pub at: (usize, usize),
    pub rewrite: Option<Rewrite>,
    /// How that is shown in the text.
    pub marks: Rc<Marks>,
    pub band: LineDecorationCollection,
    /// Its breakpoints.
    pub dots: Rc<Dots>,
    pub beside: Rc<Beside>,
    _points: LineDecorationCollection,
    _changed: Subscription,
    _moved: Subscription,
}

/// What the bar on the left of the IDE view shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Explorer,
    Search,
    Source,
    Codemaps,
    Wiki,
}

pub struct EditorView {
    pub(crate) next: Option<NextEdit>,
    pub(crate) next_task: Task<()>,
    pub(crate) model: Entity<Model>,
    /// The session whose files these are, for "add to chat".
    session: Option<WeakEntity<SessionView>>,
    session_id: Option<String>,
    /// Beside a session. Every file is a tab of its own there, and the lists are in the column
    /// on the left of the window.
    pub(crate) compact: bool,
    pub(crate) side: Side,
    pub(crate) tree_open: bool,
    pub(crate) root: Option<PathBuf>,
    /// Folders the session works in besides `root`.
    pub(crate) extra: Vec<PathBuf>,
    branch: Option<String>,
    /// All folders the repository is checked out in, the main one first.
    /// With whether the folder of the editor is inside.
    checkouts: Vec<(debil_core::git::Worktree, bool)>,
    tree: Entity<TreeState>,
    tab_scroll: ScrollHandle,
    /// Paths of folders that show their files.
    unfolded: HashSet<String>,
    /// By folder.
    files: Vec<(PathBuf, Vec<PathBuf>)>,
    truncated: bool,
    pub(crate) open: Vec<OpenFile>,
    pub(crate) active: usize,
    search: Entity<InputState>,
    /// Path, line and text of what the search found.
    pub(crate) hits: Vec<(String, u32, String)>,
    /// There are more than that.
    more: bool,
    /// What is listed if it is not what was searched for.
    pub(crate) found: Option<Found>,
    pub(crate) searching: bool,
    /// Something was searched for, so an empty list means that it is not there.
    searched: bool,
    /// What the hits are for.
    sought: String,
    /// New code is being written. Dropping the task stops the agent.
    pub(crate) rewriting: Option<Task<()>>,
    pub(crate) explained: Option<Explained>,
    pub(crate) finder: Option<Finder>,
    pub(crate) focus: FocusHandle,
    changes: Option<Entity<Changes>>,
    pub(crate) review: Option<(Entity<ReviewBar>, Subscription)>,
    codemaps: Option<Entity<CodemapView>>,
    wiki: Option<Entity<WikiView>>,
    /// One shell per folder, kept while the app runs.
    terminals: HashMap<PathBuf, Entity<Terminal>>,
    pub(crate) terminal_open: bool,
    pub(crate) debug: Entity<DebugPanel>,
    /// The browser among the files.
    pub(crate) pages: Pages,
    lenses_on: bool,
    /// What the program prints is shown below. It takes the place of the terminal.
    pub(crate) debug_open: bool,
    /// The keyboard stays where it is when a file comes to the front.
    pub(crate) quiet: bool,
    pub(crate) _debug: Task<()>,
    _load: Task<()>,
    /// Files being read, with the place to show in them.
    pub(crate) opens: HashMap<PathBuf, (Option<Position>, Task<()>)>,
    /// Why files with a tab are not shown.
    pub(crate) failed: HashMap<PathBuf, String>,
    /// The file someone asked for last. Others do not come to the front.
    wanted: Option<PathBuf>,
    _reload: Task<()>,
    /// One at a time for each file.
    saves: HashMap<PathBuf, Task<()>>,
    /// How many of them are under way.
    saving: usize,
    pub(crate) _search: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// A piece of code for the message box of the home page.
pub struct ToChat(pub Prompt);

impl EventEmitter<ToChat> for EditorView {}

/// What the files beside a session ask of the panels around them.
#[derive(Clone, Debug)]
pub enum Around {
    /// Someone wants to see this panel.
    Open(Kind),
    /// Something is there, but nobody asked for it.
    Offer(Kind),
    /// A file wants its tab in front.
    File(PathBuf),
    /// The program under the debugger stands in this file.
    Stands(PathBuf),
    /// A file was read, and its tab can show it.
    Read(PathBuf),
    Closed(PathBuf),
    /// From the first place to the second one.
    Moved(PathBuf, PathBuf),
    /// There is something in the list of results.
    Found,
    /// A command for the terminal.
    Run(String),
}

impl EventEmitter<Around> for EditorView {}

/// Folders first, then files, both by name.
fn tree_items(files: &[PathBuf], root: &Path, unfolded: &HashSet<String>) -> Vec<TreeItem> {
    let mut folders: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    let mut leaves = Vec::new();
    for file in files {
        let mut parts = file.components();
        let Some(first) = parts
            .next()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
        else {
            continue;
        };
        let rest = parts.as_path();
        if rest.as_os_str().is_empty() {
            leaves.push(first);
        } else {
            folders.entry(first).or_default().push(rest.into());
        }
    }
    let id = |name: &str| root.join(name).display().to_string();
    let folders = folders.iter().map(|(name, files)| {
        TreeItem::new(id(name), visible(name))
            .folder(true)
            .expanded(unfolded.contains(&id(name)))
            .children(tree_items(files, &root.join(name), unfolded))
    });
    folders
        .chain(
            leaves
                .iter()
                .map(|name| TreeItem::new(id(name), visible(name))),
        )
        .collect()
}

/// What is needed to show a file.
struct Loaded {
    text: String,
    crlf: bool,
    look: Option<Look>,
    private: bool,
    /// Time and size of the file.
    stamp: (u64, u64),
}

/// Something that is looked at and not edited.
enum Look {
    Picture(Arc<Image>),
    /// A sound or a film, as a file on this computer.
    Media(PathBuf),
    Pdf(Arc<Pdf>),
}

/// Whether a file is kept from models. Nobody said that one from outside of the folders may be
/// read, unless it is in a repository of its own.
fn is_private(path: &Path, folders: &[PathBuf]) -> bool {
    let kept = |path: &Path, folders: &[PathBuf]| {
        let repository = match host::of(path) {
            Some(_) => path.parent().and_then(debil_core::git::root),
            None => path
                .ancestors()
                .find(|d| d.join(".git").exists())
                .map(Path::to_owned),
        };
        let around = folders.iter().filter(|f| path.starts_with(f)).cloned();
        let roots: Vec<PathBuf> = around.chain(repository).collect();
        roots.is_empty() || roots.iter().any(|root| tools::kept_back(root, path))
    };
    // A link in the project may lead to a file that is kept back, or outside.
    let real = host::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    if real == path {
        return kept(path, folders);
    }
    let there = folders.iter().filter_map(|f| host::canonicalize(f).ok());
    kept(path, folders) || kept(&real, &there.collect::<Vec<_>>())
}

fn load(path: &Path, folders: &[PathBuf]) -> Result<Loaded, String> {
    let name = format!("“{}”", visible(&file_name(path)));
    let problem = |e: anyhow::Error| format!("{name}: {e:#}");
    // Before it is read, so that a change meanwhile is noticed the next time.
    let stamp = host::stamp(path).map_err(problem)?;
    let size = stamp.1;
    let look = |look| Loaded {
        text: String::new(),
        crlf: false,
        look: Some(look),
        private: true,
        stamp,
    };
    let far = host::of(path).is_some();
    if is_media(path) && !far {
        return Ok(look(Look::Media(path.to_owned())));
    }
    let looks = is_pdf(path) || is_picture(path) || is_media(path);
    if size > if looks { MAX_LOOK_SIZE } else { MAX_FILE_SIZE } {
        return Err(format!("{name} is too large to open here"));
    }
    let bytes = host::read(path).map_err(problem)?;
    if is_media(path) {
        let cache = debil_core::config::data_dir().join("pictures");
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let copy = cache.join(format!("{}-{file}", crate::model::uuid()));
        std::fs::create_dir_all(&cache)
            .and_then(|()| std::fs::write(&copy, bytes))
            .map_err(|e| format!("{name}: {e}"))?;
        return Ok(look(Look::Media(copy)));
    }
    if is_pdf(path) {
        let pdf = pdf_view::open(bytes).map_err(|e| format!("{name}: {e}"))?;
        return Ok(look(Look::Pdf(pdf)));
    }
    // An SVG is text that someone may want to edit.
    match text_of(bytes) {
        Ok(text) if size <= MAX_FILE_SIZE => {
            let (text, crlf) = without_crlf(text);
            Ok(Loaded {
                text,
                crlf,
                look: None,
                private: is_private(path, folders),
                stamp,
            })
        }
        Err(bytes) if looks => {
            let format = image::guess_format(&bytes).ok();
            let format = format.and_then(|f| ImageFormat::from_mime_type(f.to_mime_type()));
            let format = format.ok_or_else(|| format!("{name} is not a picture that can be shown"));
            Ok(look(Look::Picture(Arc::new(Image::from_bytes(
                format?, bytes,
            )))))
        }
        Ok(_) => Err(format!("{name} is too large to open here")),
        Err(_) => Err(format!("{name} is not a text file")),
    }
}

fn held(image: Arc<Image>, path: &Path) -> Source {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Source::Held(image, name.into_owned())
}

/// The text, or the bytes again if it is something else.
fn text_of(bytes: Vec<u8>) -> Result<String, Vec<u8>> {
    match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => Ok(text),
        Ok(text) => Err(text.into_bytes()),
        Err(error) => Err(error.into_bytes()),
    }
}

/// The text with plain line ends, and whether all of them were as on Windows. A text with both
/// kinds stays as it is.
fn without_crlf(text: String) -> (String, bool) {
    let ends = text.matches("\r\n").count();
    match ends > 0 && ends == text.matches('\n').count() {
        true => (text.replace("\r\n", "\n"), true),
        false => (text, false),
    }
}

/// The text with the line ends the file had.
pub(crate) fn with_ends(text: &str, crlf: bool) -> String {
    match crlf {
        true => text.replace('\n', "\r\n"),
        false => text.to_owned(),
    }
}

/// What a right click in the text of a file offers.
fn text_menu(
    menu: NativeMenu,
    model: &Entity<Model>,
    path: &Path,
    editor: &Entity<EditorState>,
    cx: &App,
) -> NativeMenu {
    use gpui_kit::component::input::{Copy, Cut, Paste, SelectAll};
    let lacks = |what| !model.read(cx).languages.can(path, what);
    let unselected = editor.read(cx).selected_range().is_empty();
    menu.menu_with_disabled(
        "Go to definition",
        lacks("definitionProvider"),
        Box::new(crate::GoToDefinition),
    )
    .menu_with_disabled(
        "Find uses",
        lacks("referencesProvider"),
        Box::new(crate::FindUses),
    )
    .menu_with_disabled(
        "Rename everywhere…",
        lacks("renameProvider"),
        Box::new(crate::RenameSymbol),
    )
    .menu_with_disabled(
        "Format file",
        lacks("documentFormattingProvider"),
        Box::new(crate::FormatFile),
    )
    .separator()
    .menu("Write or change code…", Box::new(crate::InlineCommand))
    .menu("Fix, explain, refactor…", Box::new(ToggleCodeActions))
    .menu("Add to the message", Box::new(crate::AddToChat))
    .separator()
    .menu_with_disabled("Cut", unselected, Box::new(Cut))
    .menu_with_disabled("Copy", unselected, Box::new(Copy))
    .menu("Paste", Box::new(Paste))
    .menu("Select all", Box::new(SelectAll))
}

/// Files that can be looked at as a page.
fn has_look(path: &Path) -> bool {
    let ending = path.extension().and_then(|e| e.to_str());
    is_table(path) || is_diagram(path) || ending.is_some_and(|e| matches!(e, "md" | "markdown"))
}

/// What a file is written in, by its name. The names of endings the highlighter does not know
/// are those of a language close to it.
fn language_of(path: &Path) -> Language {
    let name = file_name(path).to_lowercase();
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    let known = match (name.as_str(), ending) {
        ("makefile" | "gnumakefile" | "justfile", _) | (_, "mk") => "make",
        ("cmakelists.txt", _) => "cmake",
        ("cargo.lock" | "poetry.lock" | "uv.lock" | "pipfile", _) => "toml",
        ("gemfile" | "rakefile" | "podfile", _) | (_, "gemspec" | "rake") => "ruby",
        (".bashrc" | ".zshrc" | ".profile" | ".envrc", _) => "bash",
        (_, "zsh" | "fish" | "ksh" | "bats") => "bash",
        (_, "h") => "c",
        (_, "cc" | "cxx" | "hpp" | "hh" | "hxx" | "ino") => "cpp",
        (_, "mjs" | "cjs" | "jsx") => "javascript",
        (_, "mts" | "cts") => "typescript",
        (_, "pyi" | "pyw") => "python",
        (_, "exs") => "elixir",
        (_, "sbt" | "sc") => "scala",
        (_, "json5" | "jsonl" | "geojson" | "ipynb" | "webmanifest") => "json",
        (_, "htm" | "xhtml" | "xml" | "svg" | "vue" | "plist" | "csproj") => "html",
        (_, "less" | "sass") => "css",
        (_, "gql") => "graphql",
        (_, "patch") => "diff",
        (_, ending) => ending,
    };
    Language::from_str(known)
}

pub(crate) fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Reads a text file, or says why it cannot be edited here. The other value tells that its
/// lines end as on Windows.
pub(crate) fn read_text(path: &Path) -> Result<(String, bool), String> {
    let name = format!("“{}”", visible(&file_name(path)));
    let size = host::size(path).map_err(|e| format!("{name}: {e:#}"))?;
    if size > MAX_FILE_SIZE {
        return Err(format!("{name} is too large to edit here"));
    }
    let bytes = host::read(path).map_err(|e| format!("{name}: {e:#}"))?;
    let text = text_of(bytes).map_err(|_| format!("{name} is not a text file"))?;
    Ok(without_crlf(text))
}

/// Title, text and button of a question.
type Question = (&'static str, &'static str, &'static str);

/// Someone else, most likely an agent, may have written to a file since it was `saved` here.
fn changed_on_disk(path: &Path, saved: &(String, bool)) -> Option<Question> {
    match read_text(path) {
        Ok(now) if same(&now, saved) => None,
        Ok(_) => Some((
            "Overwrite the newer file?",
            "The file changed on disk after you opened it. Saving replaces those changes with yours.",
            "Overwrite",
        )),
        Err(_) if host::exists(path) => Some((
            "Overwrite the file?",
            "What is on disk now cannot be read as text. Saving replaces it with your text.",
            "Overwrite",
        )),
        Err(_) => Some((
            "Save it again?",
            "The file was deleted or moved after you opened it.",
            "Save",
        )),
    }
}

/// A text of one line says nothing about how lines end.
fn same(a: &(String, bool), b: &(String, bool)) -> bool {
    a.0 == b.0 && (a.1 == b.1 || !a.0.contains('\n'))
}

/// A file that is open, looked at once more.
struct Fresh {
    path: PathBuf,
    /// What was known to be on disk when it was read.
    was: (String, bool),
    private: bool,
    now: Now,
}

enum Now {
    Same,
    Gone,
    Other(Loaded),
    /// It is there, but cannot be shown any more.
    Unreadable,
}

fn look_again(
    path: PathBuf,
    was: (String, bool),
    stamp: Option<(u64, u64)>,
    folders: &[PathBuf],
    text: bool,
) -> Option<Fresh> {
    let now = match host::stamp(&path) {
        Ok(now) if Some(now) == stamp => Now::Same,
        Ok(_) => load(&path, folders).map_or(Now::Unreadable, Now::Other),
        // Without a connection nobody knows.
        Err(_) if !is_gone(&path) => return None,
        Err(_) => Now::Gone,
    };
    let private = !text || is_private(&path, folders);
    Some(Fresh {
        path,
        was,
        private,
        now,
    })
}

fn is_gone(path: &Path) -> bool {
    !host::exists(path) && host::of(path).is_none_or(|host| host.is_connected())
}

fn indentation(text: &str) -> TabSize {
    let indented = text
        .lines()
        .find(|l| l.starts_with([' ', '\t']) && !l.trim().is_empty());
    match indented {
        Some(line) if line.starts_with('\t') => TabSize {
            tab_size: 4,
            hard_tabs: true,
        },
        Some(line) => {
            let width = line.len() - line.trim_start_matches(' ').len();
            TabSize {
                tab_size: if matches!(width, 2 | 4 | 8) { width } else { 4 },
                hard_tabs: false,
            }
        }
        None => TabSize {
            tab_size: 4,
            hard_tabs: false,
        },
    }
}

impl OpenFile {
    /// What is wrong with what is on disk.
    pub(crate) fn hint(&self) -> Option<String> {
        let text = match (self.gone, self.stale) {
            (true, _) => "The file was deleted on disk. Saving writes it again.",
            (_, true) => "The file changed on disk since you opened it",
            _ => return None,
        };
        Some(text.to_owned())
    }
}

/// The name of a file, with its folder if another one has the same name.
pub(crate) fn short_name<'a>(path: &Path, mut open: impl Iterator<Item = &'a Path>) -> String {
    let name = file_name(path);
    let twice = open.any(|other| other != path && file_name(other) == name);
    match path.parent().filter(|_| twice) {
        Some(folder) => format!("{name} · {}", file_name(folder)),
        None => name,
    }
}

impl EditorView {
    pub fn new(
        model: Entity<Model>,
        session: Option<WeakEntity<SessionView>>,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search in files"));
        let tree = cx.new(|cx| TreeState::new(cx));
        let (debug, debugged) = Self::debug_panel(&model, compact, window, cx);
        let lenses_on = model.read(cx).settings.lenses;
        let subscriptions = vec![
            debugged,
            cx.observe(&model, |this, model, cx| {
                let on = model.read(cx).settings.lenses;
                if std::mem::replace(&mut this.lenses_on, on) != on {
                    let open: Vec<_> = this.open.iter().map(|f| f.path.clone()).collect();
                    for path in open {
                        this.read_lenses(&path, std::time::Duration::ZERO, cx);
                    }
                }
            }),
            cx.subscribe(&tree, |this, _, event: &TreeEvent, _| match event {
                TreeEvent::Expanded(id) => {
                    this.unfolded.insert(id.to_string());
                }
                TreeEvent::Collapsed(id) => {
                    this.unfolded.remove(id.as_str());
                }
            }),
            cx.subscribe_in(&model, window, |this, _, event: &ModelEvent, window, cx| {
                // An agent just finished or asks something: its edits are on disk now.
                if matches!(
                    event,
                    ModelEvent::Attention(_) | ModelEvent::Halted(_) | ModelEvent::Files(_)
                ) && this.root.is_some()
                {
                    this.reload(window, cx);
                }
                if matches!(event, ModelEvent::Folders(_)) {
                    this.end_terminals(cx);
                }
                this.language_event(event, window, cx);
            }),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => this.find(cx),
                InputEvent::Change => {
                    this.searched = false;
                    cx.notify()
                }
                _ => {}
            }),
            // Another program may have changed files meanwhile.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && this.root.is_some() {
                    this.reload(window, cx);
                }
            }),
            cx.on_release(|this, cx| {
                let (key, model) = (this.unsaved_key(), this.model.clone());
                let helped = this.open.iter().filter(|f| f.helped);
                let helped: Vec<_> = helped.map(|f| f.path.clone()).collect();
                model.update(cx, |model, cx| {
                    model.unsaved.remove(&key);
                    helped
                        .iter()
                        .for_each(|path| model.language_close(path, cx));
                });
            }),
        ];
        Self {
            next: None,
            next_task: Task::ready(()),
            model,
            session,
            session_id: None,
            compact,
            side: Side::Explorer,
            tree_open: true,
            root: None,
            extra: vec![],
            branch: None,
            checkouts: vec![],
            tree,
            unfolded: HashSet::new(),
            files: vec![],
            truncated: false,
            open: vec![],
            active: 0,
            search,
            hits: vec![],
            more: false,
            found: None,
            searching: false,
            searched: false,
            sought: String::new(),
            rewriting: None,
            explained: None,
            finder: None,
            tab_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            changes: None,
            review: None,
            codemaps: None,
            wiki: None,
            terminals: HashMap::new(),
            terminal_open: false,
            lenses_on,
            debug,
            debug_open: false,
            quiet: false,
            pages: Pages::default(),
            _debug: Task::ready(()),
            _load: Task::ready(()),
            opens: HashMap::new(),
            failed: HashMap::new(),
            wanted: None,
            _reload: Task::ready(()),
            saves: HashMap::new(),
            saving: 0,
            _search: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    pub fn unsaved(&self) -> usize {
        self.open.iter().filter(|f| f.dirty).count()
    }

    /// Whether files are still on their way to another computer.
    pub fn saving(&self) -> bool {
        self.saving > 0
    }

    pub fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirty = self.open.iter().filter(|f| f.dirty);
        for path in dirty.map(|f| f.path.clone()).collect::<Vec<_>>() {
            self.save_file(&path, window, cx);
        }
    }

    /// The session shown next to the IDE view.
    pub fn set_session(
        &mut self,
        id: Option<String>,
        view: Option<WeakEntity<SessionView>>,
        cx: &mut Context<Self>,
    ) {
        if self.session_id != id {
            self.watch_changes(id.clone(), cx);
            self.session_id = id;
            self.changes = None;
            if self.side == Side::Source {
                self.side = Side::Explorer;
            }
        }
        self.session = view;
        // What the terminals ask goes to the agent of this session.
        let agent = self.agent(cx);
        for terminal in self.terminals.values() {
            terminal.update(cx, |terminal, _| terminal.agent = agent.clone());
        }
        cx.notify();
    }

    /// Shows what the agent of this session changed in the files that are open.
    pub fn watch_changes(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.review = id.map(|id| {
            let model = self.model.clone();
            let review = cx.new(|cx| ReviewBar::new(id, model, cx));
            let changed = cx.observe(&review, |this, _, cx| this.mark_changes(cx));
            (review, changed)
        });
        self.mark_changes(cx);
    }

    fn mark_changes(&mut self, cx: &mut Context<Self>) {
        for index in 0..self.open.len() {
            let file = &self.open[index];
            // The rows are those of the file on disk. Others move with what is typed.
            if !file.dirty {
                let review = self.review.as_ref().map(|(review, _)| review.read(cx));
                let places = review.map(|r| r.places(&file.path)).unwrap_or_default();
                self.open[index].changed = places.to_vec();
            }
            self.show_marks(index, cx);
        }
        cx.notify();
    }

    pub(crate) fn step_change(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.open.get(self.active).map(|f| f.path.as_path());
        let review = self.review.as_ref().map(|(review, _)| review.read(cx));
        if let Some((path, line)) = review.and_then(|review| review.step(now, back)) {
            self.open_file(path, Some(line), window, cx);
        }
    }

    pub fn toggle_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = match self.side {
            Side::Source => Side::Explorer,
            _ => Side::Source,
        };
        self.show_side(side, window, cx);
    }

    pub fn show_side(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        self.tree_open = self.side != side || !self.tree_open || side == Side::Search;
        if side != self.side && !matches!(side, Side::Explorer | Side::Search) {
            // The editor goes away, and with it what had the keyboard.
            self.focus.focus(window, cx);
        }
        self.side = side;
        match side {
            Side::Search => self.search.focus_handle(cx).focus(window, cx),
            Side::Source => {
                if let (Some(id), Some(view)) = (self.session_id.clone(), self.session.clone()) {
                    let model = self.model.clone();
                    let changes = self.changes.get_or_insert_with(|| {
                        cx.new(|cx| Changes::new(id, model, view, window, cx))
                    });
                    changes.update(cx, |changes, cx| changes.refresh(cx));
                }
            }
            Side::Codemaps => {
                let (model, view) = (self.model.clone(), cx.weak_entity());
                self.codemaps.get_or_insert_with(|| {
                    cx.new(|cx| {
                        CodemapView::new(
                            model,
                            Rc::new(move |_, (path, line), window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.open_file(path, line, window, cx);
                                });
                            }),
                            window,
                            cx,
                        )
                    })
                });
                self.point_pages(cx);
            }
            Side::Wiki => {
                let (model, view) = (self.model.clone(), cx.weak_entity());
                self.wiki.get_or_insert_with(|| {
                    let open: OpenLink = Arc::new(move |_, (path, line), window, cx| {
                        let _ = view.update(cx, |this, cx| this.open_file(path, line, window, cx));
                    });
                    cx.new(|cx| WikiView::new(model, open, cx))
                });
                self.point_pages(cx);
            }
            Side::Explorer => {}
        }
        cx.notify();
    }

    /// Codemaps and the wiki belong to the project, and their places to the folder that is open.
    fn point_pages(&self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let model = self.model.read(cx);
        let session = self.session_id.as_ref().and_then(|id| model.session(id));
        let session = session.filter(|s| s.meta.cwd == root);
        let project = session.map_or(root.clone(), |s| s.meta.project().to_owned());
        if let Some(maps) = &self.codemaps {
            maps.update(cx, |maps, cx| {
                maps.set_place(project.clone(), root.clone(), cx)
            });
        }
        if let Some(wiki) = &self.wiki {
            wiki.update(cx, |wiki, cx| wiki.set_place(project, root, cx));
        }
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value().trim().to_owned();
        let Some(root) = self.root.clone().filter(|_| !text.is_empty()) else {
            return;
        };
        let extra = self.extra.clone();
        self.found = None;
        self.hits.clear();
        self.searched = true;
        self.searching = true;
        self.sought = text.clone();
        let work = cx.background_spawn(async move {
            // Plain text unless it only works as a pattern, and no matter which case.
            let pattern = format!("(?i){}", regex::escape(&text));
            let query = serde_json::json!({ "pattern": pattern });
            let (mut hits, mut problem, mut more) = (Vec::new(), None, false);
            for (index, folder) in std::iter::once(&root).chain(&extra).enumerate() {
                let found = match tools::grep(&query, folder) {
                    Ok(found) => found,
                    Err(error) => {
                        problem = Some(format!("{error:#}"));
                        continue;
                    }
                };
                more |= found.ends_with("[more matches not shown]\n");
                hits.extend(
                    found
                        .lines()
                        .filter_map(parse_hit)
                        .map(|(path, line, text)| {
                            if index == 0 {
                                return (path, line, text);
                            }
                            (folder.join(path).display().to_string(), line, text)
                        }),
                );
            }
            (hits, problem, more)
        });
        self._search = cx.spawn(async move |this, cx| {
            let (hits, problem, more) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.searching = false;
                (this.hits, this.more) = (hits, more);
                if let Some(problem) = problem {
                    let text = format!("Not everything was searched: {problem}");
                    this.say(Level::Warning, text, cx);
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn selection(&self, cx: &App) -> Option<(String, String)> {
        let file = self.open.get(self.active)?;
        let editor = file.editor.read(cx);
        let range = editor.selected_range();
        let text = editor.value().to_string();
        let selected = text.get(range.clone())?.to_owned();
        let line = |at: usize| text[..at].matches('\n').count() + 1;
        let (first, last) = (line(range.start), line(range.end));
        let path = self.short(&file.path);
        let place = if first == last {
            format!("{path}:{first}")
        } else {
            format!("{path}:{first}-{last}")
        };
        Some((place, selected))
    }

    pub(crate) fn short(&self, path: &Path) -> String {
        let root = self.root.as_deref().unwrap_or(Path::new("/"));
        path.strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string()
    }

    /// The selected lines, or the place of the cursor, for the message box.
    /// Suggestions come from the default agent, or from the first one that is an API.
    /// Agents that can answer to Tab, the one of the next session first.
    fn tab_agents(&self, cx: &App) -> Vec<(String, String)> {
        let model = self.model.read(cx);
        let agents = model.settings.agents.iter();
        let apis = agents.filter(|a| a.enabled && a.backend == Backend::OpenAi);
        let mut apis: Vec<_> = apis.map(|a| (a.id.clone(), visible(&a.name))).collect();
        apis.sort_by_key(|(id, _)| *id != model.draft.agent);
        apis
    }

    /// Suggestions come from this agent. Without one they are off.
    fn complete_with(&mut self, agent: String, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.tab_worked();
            model.settings.tab_agent = agent;
            model.save_settings(cx);
        });
    }

    fn add_to_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A page has no lines to name.
        let page = self.page().map(|file| {
            let place = self.short(&file.path);
            (place, file.page.read(cx).selected_text())
        });
        let Some((place, text)) = page.or_else(|| self.selection(cx)) else {
            return;
        };
        let text = if text.trim().is_empty() {
            format!("`{place}` ")
        } else {
            format!("`{place}`:\n```\n{}\n```\n", text.trim_end())
        };
        self.send_to_chat(text, window, cx);
    }

    pub(crate) fn send_to_chat(
        &mut self,
        prompt: impl Into<Prompt>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = prompt.into();
        match &self.session {
            Some(session) => {
                let _ = session.update(cx, |view, cx| view.insert(prompt, window, cx));
            }
            None => cx.emit(ToChat(prompt)),
        }
    }

    /// The session these files belong to.
    pub(crate) fn session_id(&self, cx: &App) -> Option<String> {
        let view = self.session.as_ref().and_then(WeakEntity::upgrade);
        view.map(|view| view.read(cx).id.clone())
    }

    /// Whether a file is what can be seen now, and not the changes or codemaps.
    pub(crate) fn shows_file(&self) -> bool {
        !matches!(self.side, Side::Source | Side::Codemaps | Side::Wiki)
    }

    /// Ctrl+Right takes the grey text word by word.
    fn take_word(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(file) = self.open.get(self.active) else {
            return false;
        };
        let editor = file.editor.read(cx);
        let here = (editor.cursor(), editor.text().len());
        let ghost = file.inline.borrow().clone().filter(|g| g.at == here);
        let Some(ghost) = ghost.filter(|_| editor.selected_range().is_empty()) else {
            return false;
        };
        let word = first_word(&ghost.text).to_owned();
        let rest = ghost.text[word.len()..].to_owned();
        // The rest is offered again right away, without asking the model.
        let at = (here.0 + word.len(), here.1 + word.len());
        *file.inline.borrow_mut() = (!rest.trim().is_empty()).then_some(Ghost {
            at,
            text: rest,
            rest: true,
        });
        // As if it was typed: only then the editor asks what comes next.
        file.editor.update(cx, |editor, cx| {
            editor.replace_text_in_range(None, &word, window, cx)
        });
        true
    }

    /// The first of the folders is the one the terminal and the search start in.
    pub fn set_folders(&mut self, mut folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        let root = folders.remove(0);
        self.extra = folders;
        if self.root.as_ref() != Some(&root) {
            // What is being searched for is not in this folder.
            self._search = Task::ready(());
            (self.searching, self.searched, self.found) = (false, false, None);
            self.root = Some(root);
            self.place_pages(cx);
            self.terminal_open &= self
                .root
                .as_ref()
                .is_some_and(|r| self.terminals.contains_key(r));
            self.files.clear();
            self.hits.clear();
            self.branch = None;
            self.tree.update(cx, |tree, cx| tree.set_items(vec![], cx));
            self.point_pages(cx);
        }
        self.list(cx);
    }

    fn list(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let folders = self.extra.clone();
        let work = cx.background_spawn(async move {
            let branch = debil_core::git::branch(&root);
            let real = |path: &Path| match debil_core::host::split(path) {
                Some(_) => path.to_owned(),
                None => path.canonicalize().unwrap_or_else(|_| path.to_owned()),
            };
            let here = real(&root);
            let checkouts = debil_core::git::checkouts(&root).unwrap_or_default().into_iter();
            let checkouts: Vec<_> = checkouts
                .map(|tree| {
                    let on = here.starts_with(real(&tree.path));
                    (tree, on)
                })
                .collect();
            let mut truncated = false;
            let mut list = |dir: PathBuf| {
                let (files, more) = tools::files(&dir, MAX_FILES);
                truncated |= more;
                (dir, files)
            };
            let files = std::iter::once(root).chain(folders);
            let files: Vec<_> = files.map(&mut list).collect();
            ((files, truncated), branch, checkouts)
        });
        self._load = cx.spawn(async move |this, cx| {
            let ((files, truncated), branch, checkouts) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.truncated = truncated;
                this.branch = branch;
                this.checkouts = checkouts;
                if files != this.files {
                    let items = match files.as_slice() {
                        [(root, files)] => tree_items(files, root, &this.unfolded),
                        all => {
                            let folder = |(dir, files): &(PathBuf, Vec<PathBuf>)| {
                                let id = dir.display().to_string();
                                // Open at first, as an only folder would be.
                                if !this.files.iter().any(|(known, _)| known == dir) {
                                    this.unfolded.insert(id.clone());
                                }
                                TreeItem::new(id.clone(), visible(&workspace_name(dir)))
                                    .folder(true)
                                    .expanded(this.unfolded.contains(&id))
                                    .children(tree_items(files, dir, &this.unfolded))
                            };
                            all.iter().map(folder).collect()
                        }
                    };
                    this.tree.update(cx, |tree, cx| tree.set_items(items, cx));
                    this.files = files;
                    this.reveal(cx);
                }
                cx.notify();
            });
        });
    }

    fn agent(&self, cx: &App) -> Option<String> {
        let session = self.model.read(cx).session(self.session_id.as_ref()?)?;
        Some(session.meta.agent.clone())
    }

    /// Shells of folders that are gone, like a worktree that was removed, end.
    fn end_terminals(&mut self, cx: &mut Context<Self>) {
        let near = self.terminals.keys().filter(|dir| host::of(dir).is_none());
        let gone: Vec<PathBuf> = near.filter(|dir| !dir.is_dir()).cloned().collect();
        for dir in gone {
            self.terminals.remove(&dir);
            cx.notify();
        }
    }

    pub fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_open = !self.terminal_open;
        self.debug_open &= !self.terminal_open;
        if self.terminal_open
            && let Some(terminal) = self.terminal(cx)
        {
            terminal.update(cx, |terminal, cx| terminal.focus(window, cx));
        }
        cx.notify();
    }

    /// Goes to a folder in the terminal of the current one.
    pub(crate) fn run_in_terminal(&mut self, dir: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let dir = dir.to_string_lossy();
        // The terminal acts on these even inside of quotes.
        if dir.chars().any(char::is_control) {
            let text = "The terminal cannot go there, because the name of the folder has control characters.";
            return self.say(Level::Warning, text, cx);
        }
        let Ok(line) = shlex::try_join(["cd", "--", &*dir]) else {
            return;
        };
        if self.compact {
            return self.tell(Around::Run(line), cx);
        }
        (self.terminal_open, self.debug_open) = (true, false);
        if let Some(terminal) = self.terminal(cx) {
            terminal.update(cx, |terminal, cx| {
                terminal.run(&line, cx);
                terminal.focus(window, cx);
            });
        }
        cx.notify();
    }

    /// The shell of the current folder, started if there is none or it has ended.
    fn terminal(&mut self, cx: &mut Context<Self>) -> Option<Entity<Terminal>> {
        let root = self.root.clone()?;
        if let Some(terminal) = self.terminals.get(&root).filter(|t| !t.read(cx).exited) {
            return Some(terminal.clone());
        }
        let shell = self.model.read(cx).settings.shell.clone();
        match terminal::Shell::start(&root, &shell) {
            Ok(shell) => {
                let view = cx.weak_entity();
                let to_chat: terminal::ToChat = Rc::new(move |text, window, cx| {
                    let _ = view.update(cx, |this, cx| this.send_to_chat(text, window, cx));
                });
                let (model, agent) = (self.model.clone(), self.agent(cx));
                let terminal =
                    cx.new(|cx| Terminal::new(shell, root.clone(), agent, model, to_chat, cx));
                self.model.update(cx, |model, _| {
                    let key = root.to_string_lossy().into_owned();
                    model.terminals.insert(key, terminal.downgrade())
                });
                self.terminals.insert(root, terminal.clone());
                Some(terminal)
            }
            Err(error) => {
                self.model.update(cx, |model, cx| {
                    model.message(
                        Level::Error,
                        format!("The terminal could not start: {error}"),
                        cx,
                    )
                });
                None
            }
        }
    }

    /// What the model knows this editor by.
    pub(crate) fn unsaved_key(&self) -> EntityId {
        self.tree.entity_id()
    }

    pub(crate) fn folders(&self) -> Vec<PathBuf> {
        self.root.iter().chain(&self.extra).cloned().collect()
    }

    /// Picks up changes on disk for files without unsaved edits.
    pub(crate) fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list(cx);
        let folders = self.folders();
        for root in &folders {
            self.model
                .update(cx, |model, cx| model.language_touched(root, cx));
        }
        let open = self.open.iter().map(|f| {
            let was = (f.saved.clone(), f.crlf);
            (f.path.clone(), was, f.stamp, f.other.is_none())
        });
        let open: Vec<_> = open.collect();
        if open.is_empty() {
            return;
        }
        let work = cx.background_spawn(async move {
            let again = open.into_iter().filter_map(|(path, was, stamp, text)| {
                look_again(path, was, stamp, &folders, text)
            });
            again.collect::<Vec<_>>()
        });
        self._reload = cx.spawn_in(window, async move |this, cx| {
            let found = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                for fresh in found {
                    this.newer(fresh, window, cx);
                }
            });
        });
    }

    fn newer(&mut self, fresh: Fresh, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.open.iter().position(|f| f.path == fresh.path) else {
            return;
        };
        let file = &mut self.open[index];
        // It was saved while it was being read.
        if (&file.saved, file.crlf) != (&fresh.was.0, fresh.was.1) {
            return;
        }
        file.private.set(fresh.private);
        let gone = matches!(fresh.now, Now::Gone);
        if std::mem::replace(&mut file.gone, gone) != gone {
            cx.notify();
        }
        let loaded = match fresh.now {
            Now::Other(loaded) => loaded,
            Now::Unreadable => {
                // Saving asks what to do about it.
                file.stale = file.other.is_none();
                return cx.notify();
            }
            Now::Same | Now::Gone => return,
        };
        file.stamp = Some(loaded.stamp);
        if let Some(look) = loaded.look {
            if file.other.is_none() {
                file.stale = true;
                return cx.notify();
            }
            return self.show_look(index, look, cx);
        }
        let now = (loaded.text, loaded.crlf);
        let newer = !same(&now, &fresh.was);
        file.stale = newer && file.dirty;
        if file.dirty || file.other.is_some() {
            return cx.notify();
        }
        file.crlf = now.1;
        if !newer {
            return;
        }
        file.saved = now.0.clone();
        file.before = now.0.clone();
        file.rewrite = None;
        file.editor.update(cx, |editor, cx| {
            let (from, to) = (editor.selected_range().start, editor.selected_range().end);
            let places = [from, to].map(|at| editor.text().offset_to_position(at));
            let scroll = editor.scroll_offset();
            // Undo brings the text back that was there before.
            editor.replace_all(now.0, window, cx);
            let [from, to] = places.map(|at| editor.text().position_to_offset(&at));
            editor.set_selected_range(from..to.max(from), cx);
            editor.set_scroll_offset(scroll, cx);
        });
        self.show_marks(index, cx);
        cx.notify();
    }

    /// Shows a newer picture or PDF in place of the one before.
    fn show_look(&mut self, index: usize, look: Look, cx: &mut Context<Self>) {
        let file = &mut self.open[index];
        match (look, file.other.clone()) {
            (Look::Pdf(pdf), Some(Other::Pdf(view))) => {
                view.update(cx, |view, cx| view.set_pdf(pdf, cx));
            }
            (Look::Picture(picture), Some(Other::Picture(view))) => {
                let source = held(picture, &file.path);
                view.update(cx, |view, cx| view.set_source(source, cx));
            }
            (Look::Media(place), _) => {
                file.other = Some(Other::Media(cx.new(|cx| Player::new(place, cx))));
            }
            (Look::Pdf(_) | Look::Picture(_), _) => {}
        }
        cx.notify();
    }

    pub fn open_file(
        &mut self,
        path: PathBuf,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = line.map(|line| Position::new(line.saturating_sub(1), 0));
        self.open_place(path, place, window, cx);
    }

    pub(crate) fn open_place(
        &mut self,
        path: PathBuf,
        place: Option<Position>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.shows_file() {
            self.side = Side::Explorer;
        }
        // Its tab is there at once, also if it takes a while to read it.
        let asks = match self.quiet {
            true => Around::Stands(path.clone()),
            false => Around::File(path.clone()),
        };
        self.tell(asks, cx);
        self.hide_pages();
        self.wanted = Some(path.clone());
        self.model.update(cx, |model, _| model.looked_at(&path));
        if let Some(index) = self.open.iter().position(|f| f.path == path) {
            self.active = index;
            self.go_to(place, window, cx);
            return;
        }
        if let Some((at, _)) = self.opens.get_mut(&path) {
            *at = place.or(*at);
            return;
        }
        self.read(path, place, self.quiet, window, cx);
    }

    /// Reads a file that has its tab already, from the last start.
    pub(crate) fn bring_back(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let known = self.open.iter().any(|f| f.path == path) || self.opens.contains_key(path);
        if !known && !self.failed.contains_key(path) {
            self.read(path.to_owned(), None, true, window, cx);
        }
    }

    pub(crate) fn read(
        &mut self,
        path: PathBuf,
        place: Option<Position>,
        quiet: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.failed.remove(&path);
        let folders = self.folders();
        let key = path.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            // What is used once the dialog or menu that led here is gone.
            let used = cx.update(|window, cx| window.focused(cx)).ok().flatten();
            let work = cx.background_spawn(async move {
                let loaded = load(&path, &folders);
                (path, loaded)
            });
            let (path, loaded) = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let place = this.opens.remove(&path).and_then(|(place, _)| place);
                let still = !quiet && window.focused(cx) == used;
                this.show_file(path, place, loaded, still, window, cx)
            });
        });
        self.opens.insert(key, (place, task));
    }

    /// `focus` is false if someone went on to something else while it was being read.
    fn show_file(
        &mut self,
        path: PathBuf,
        place: Option<Position>,
        loaded: Result<Loaded, String>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Loaded {
            text,
            crlf,
            look,
            private,
            stamp,
        } = match loaded {
            Ok(loaded) => loaded,
            // The tab says why, since a server may only be out of reach for now.
            Err(error) if self.compact && self.wanted.as_ref() != Some(&path) => {
                self.failed.insert(path, error);
                return cx.notify();
            }
            Err(error) => {
                self.tell(Around::Closed(path), cx);
                return self.say(Level::Warning, error, cx);
            }
        };
        let language = language_of(&path);
        let other = look.map(|look| match look {
            Look::Pdf(pdf) => {
                let near = host::of(&path).is_none().then(|| path.clone());
                Other::Pdf(cx.new(|cx| PdfView::new(near, pdf, cx)))
            }
            Look::Picture(picture) => {
                let source = held(picture, &path);
                let near = host::of(&path).is_none().then(|| path.clone());
                Other::Picture(cx.new(|cx| PictureView::new(source, near, cx)))
            }
            Look::Media(file) => Other::Media(cx.new(|cx| Player::new(file, cx))),
        });
        let inline = Shown::default();
        let private = Rc::new(Cell::new(private));
        let helper = Helper {
            view: cx.weak_entity(),
            model: self.model.downgrade(),
            path: path.clone(),
            name: self.short(&path),
            private: private.clone(),
            shown: inline.clone(),
            editor: None,
        };
        let indentation = indentation(&text);
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language(language.name())
                .line_number(true)
                .indent_guides(true)
                .tab_size(indentation)
                .soft_wrap(false)
                .default_value(text.clone());
            language::help(&mut editor, helper, cx);
            editor
        });
        let key = path.clone();
        let changed = cx.subscribe(&editor, move |this, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(index) = this.open.iter().position(|f| f.path == key)
            {
                let text = editor.read(cx).value();
                let hub = this.model.read(cx).debugger.clone();
                let file = &mut this.open[index];
                let before = std::mem::replace(&mut file.seen, text.clone());
                let edited = before != text;
                if edited {
                    let edit = Edit::between(&before, &text);
                    if !file.dirty {
                        file.points = Some(hub.points(&file.path));
                    }
                    file.dots.edited(&edit, &hub);
                    follow(&mut file.changed, &edit);
                    file.lenses.retain_mut(|lens| {
                        let (row, at) = (edit.line(lens.row as u32 + 1), edit.line(lens.at.line + 1));
                        let Some((row, at)) = row.zip(at) else { return false };
                        (lens.row, lens.at.line) = (row as usize - 1, at - 1);
                        true
                    });
                }
                let was = std::mem::replace(&mut file.dirty, text != file.saved);
                let turned = was != file.dirty;
                this.model.read(cx).language_text(&key, text.to_string());
                this.count_unsaved(cx);
                this.follow_rewrite(index, cx);
                if edited {
                    this.show_marks(index, cx);
                    this.read_lenses(&key, LENSES, cx);
                }
                this.typed(index, cx);
                if turned {
                    this.mark_changes(cx);
                }
            }
        });
        let key = path.clone();
        let moved = cx.observe(&editor, move |this, editor, cx| {
            let editor = editor.read(cx);
            this.moved(&key, (editor.cursor(), editor.text().len()), cx);
        });
        let marks = Rc::new(Marks::default());
        let (mark, band) = editor.update(cx, |editor, cx| {
            let mark = editor.create_range_decorations_collection(vec![], cx);
            let band = editor.create_line_decorations_collection(marks.clone(), cx);
            (mark, band)
        });
        let dots = Dots::new(&path);
        dots.refresh(&self.model.read(cx).debugger, self.root.as_deref());
        let points = editor.update(cx, |editor, cx| {
            editor.create_line_decorations_collection(dots.clone(), cx)
        });
        let beside = Rc::new(Beside::default());
        editor.update(cx, |editor, _| {
            editor.lsp_mut().inlay_hint_provider = Some(beside.clone());
        });
        self.open.push(OpenFile {
            dots,
            beside,
            _points: points,
            before: text.clone(),
            private,
            mark,
            changed: vec![],
            lenses: vec![],
            _lenses: Task::ready(()),
            seen: text.clone().into(),
            inline,
            helped: false,
            indentation,
            // A place in a table is a line of its text.
            preview: is_table(&path) && place.is_none(),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            page: cx.new(|cx| TextViewState::markdown("", cx)),
            at: (0, text.len()),
            rewrite: None,
            marks,
            band,
            path,
            other,
            editor,
            saved: text,
            crlf,
            stale: false,
            gone: false,
            stamp: Some(stamp),
            dirty: false,
            points: None,
            _changed: changed,
            _moved: moved,
        });
        let index = self.open.len() - 1;
        self.mark_changes(cx);
        self.start_helping(index, cx);
        self.tell(Around::Read(self.open[index].path.clone()), cx);
        let front = self.wanted.as_ref() == Some(&self.open[index].path);
        if front {
            self.active = index;
        }
        if front && focus {
            return self.go_to(place, window, cx);
        }
        if let Some(place) = place {
            self.open[index].editor.update(cx, |editor, cx| {
                let at = editor.text().position_to_offset(&place);
                editor.set_selected_range(at..at, cx);
            });
        }
        self.reveal(cx);
        cx.notify();
    }

    /// Unfolds the tree up to the open file.
    pub(crate) fn reveal(&self, cx: &mut Context<Self>) {
        if let Some(file) = self.open.get(self.active) {
            let id = SharedString::from(file.path.display().to_string());
            self.tree.update(cx, |tree, cx| {
                tree.set_selected_item(Some(&TreeItem::new(id.clone(), "")), cx);
                tree.reveal_item(&id, ScrollStrategy::Center, cx)
            });
            self.tab_scroll.scroll_to_item(self.active);
        }
    }

    /// Gives the keyboard to what is in front.
    pub(crate) fn focus_file(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.open.get(self.active) {
            Some(file) if file.other.is_none() && !file.preview => {
                file.editor.focus_handle(cx).focus(window, cx)
            }
            Some(file) if self.compact => file.focus.focus(window, cx),
            _ => self.focus.focus(window, cx),
        }
    }

    pub(crate) fn go_to(&mut self, place: Option<Position>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(file) = self.open.get_mut(self.active) {
            // A place is in the text, not on the page.
            file.preview &= place.is_none();
            if let Some(place) = place.filter(|_| file.other.is_none()) {
                let quiet = self.quiet;
                file.editor.update(cx, |editor, cx| {
                    if !quiet {
                        return editor.set_cursor_position(place, window, cx);
                    }
                    let at = editor.text().position_to_offset(&place);
                    editor.set_selected_range(at..at, cx);
                });
            }
            self.reveal(cx);
            if !self.quiet {
                self.focus_file(window, cx);
            }
        }
        cx.notify();
    }

    fn count_unsaved(&self, cx: &mut Context<Self>) {
        let key = self.unsaved_key();
        let files = self.open.iter().filter(|f| f.dirty);
        let files = files.map(|f| f.path.clone()).collect();
        self.model
            .update(cx, |model, _| model.unsaved.insert(key, files));
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shows_file() {
            return;
        }
        if let Some(file) = self.open.get(self.active) {
            let path = file.path.clone();
            self.save_file(&path, window, cx);
        }
    }

    pub(crate) fn save_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.write(path, true, window, cx);
    }

    /// `look` asks first if someone else changed the file.
    fn write(&mut self, path: &Path, look: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut open = self.open.iter();
        let Some(file) = open.find(|f| f.path == path && f.other.is_none()) else {
            return;
        };
        if host::of(path).is_none() {
            let was = (file.saved.clone(), file.crlf);
            if let Some(question) = look.then(|| changed_on_disk(path, &was)).flatten() {
                return self.ask_over(path, question, window, cx);
            }
            let text = file.editor.read(cx).value().to_string();
            let result = host::write(path, with_ends(&text, file.crlf));
            return self.written(path, text, result, cx);
        }
        let path = path.to_owned();
        // One that is still under way ends first: it says what is on disk afterwards.
        let before = self.saves.remove(&path);
        let key = path.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            if let Some(before) = before {
                before.await;
            }
            let now = this.read_with(cx, |this, cx| {
                let file = this.open.iter().find(|f| f.path == path)?;
                let was = (file.saved.clone(), file.crlf);
                Some((file.editor.read(cx).value().to_string(), was))
            });
            let Ok(Some((text, was))) = now else {
                let _ = this.update(cx, |this, _| this.saving -= 1);
                return;
            };
            let place = path.clone();
            let done = cx.background_spawn(async move {
                if let Some(question) = look.then(|| changed_on_disk(&place, &was)).flatten() {
                    return Err(question);
                }
                let result = host::write(&place, with_ends(&text, was.1));
                Ok((text, result))
            });
            let done = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving -= 1;
                match done {
                    Ok((text, result)) => this.written(&path, text, result, cx),
                    Err(question) => this.ask_over(&path, question, window, cx),
                }
            });
        });
        self.saving += 1;
        self.saves.insert(key, task);
    }

    fn ask_over(
        &mut self,
        path: &Path,
        (title, text, button): Question,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (view, path) = (cx.weak_entity(), path.to_owned());
        let write = move |window: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.write(&path, false, window, cx));
        };
        match button {
            // Nothing is there that could be lost.
            "Save" => agree(title, text, button, window, cx, write),
            _ => confirm(title, text, button, window, cx, write),
        }
    }

    fn written(
        &mut self,
        path: &Path,
        text: String,
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => {
                if let Some(file) = self.open.iter_mut().find(|f| f.path == path) {
                    // Someone may have typed on while it was being written.
                    file.dirty = file.editor.read(cx).value() != text;
                    let hub = &self.model.read(cx).debugger;
                    file.points = file.dirty.then(|| hub.points(path));
                    if !file.private.get() {
                        let (before, after) = (&file.saved, &text);
                        self.model
                            .update(cx, |model, _| model.did(Doing::edited(path, before, after)));
                    }
                    file.saved = text;
                    file.stale = false;
                    file.gone = false;
                    file.stamp = None;
                    self.model.read(cx).language_saved(path);
                }
                // The changes of the session count it as well.
                let path = path.to_owned();
                self.model.read(cx).tell(Ask::Wrote(path.clone()));
            }
            Err(error) => {
                let text = format!("{} was not saved: {error:#}", host::shown(path));
                self.say(Level::Error, text, cx);
            }
        }
        self.count_unsaved(cx);
    }

    /// One that could not be saved stays open.
    fn save_and_close(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.save_file(path, window, cx);
        let path = path.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            while this.read_with(cx, |this, _| this.saving())? {
                cx.background_executor().timer(SAVING).await;
            }
            this.update_in(cx, |this, window, cx| {
                let file = this.open.iter().position(|f| f.path == path && !f.dirty);
                if let Some(index) = file {
                    this.drop_file(index, window, cx);
                }
            })
        })
        .detach_and_log_err(cx);
    }

    pub(crate) fn close(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.open.iter().position(|f| f.path == path) else {
            return;
        };
        if !self.open[index].dirty {
            return self.drop_file(index, window, cx);
        }
        let (view, path) = (cx.weak_entity(), path.to_owned());
        let (saved, place) = (view.clone(), path.clone());
        let title = format!("Save {} before it closes?", file_name(&path));
        let text = "It has changes that are only here.";
        save_or_lose(
            (title, text.into()),
            ("Save", "Discard changes"),
            window,
            cx,
            move |window, cx| {
                let _ = saved.update(cx, |this, cx| this.save_and_close(&place, window, cx));
            },
            move |window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(index) = this.open.iter().position(|f| f.path == path) {
                        if let Some(points) = this.open[index].points.take() {
                            this.model.read(cx).debugger.set_points(&path, points);
                        }
                        this.drop_file(index, window, cx);
                    }
                });
            },
        );
    }

    pub(crate) fn drop_file(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_helping(index, cx);
        let file = self.open.remove(index);
        if self.active > index || self.active == self.open.len() {
            self.active = self.active.saturating_sub(1);
        }
        match self.open.is_empty() {
            // The panels know which tab comes next, and give it the keyboard.
            _ if self.compact => {
                self.reveal(cx);
                self.tell(Around::Closed(file.path), cx)
            }
            true => self.focus.focus(window, cx),
            false => self.go_to(None, window, cx),
        }
        self.count_unsaved(cx);
    }

    fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.open.get(self.active).map(|f| f.path.clone()) {
            self.close(&path, window, cx);
        }
    }

    fn tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let tabs: Vec<AnyElement> = self
            .open
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let path = file.path.clone();
                let name = short_name(&path, self.open.iter().map(|f| &*f.path));
                let hint = file.hint().unwrap_or_else(|| host::shown(&path));
                let on = index == self.active && !self.shows_pages();
                h_flex()
                    .id(("file", index))
                    .role(Role::Tab)
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .aria_label(if file.dirty {
                        format!("{name}, unsaved")
                    } else {
                        name.clone()
                    })
                    .aria_selected(on)
                    .flex_none()
                    .h_full()
                    .pl_3()
                    .pr_1()
                    .gap_1()
                    .text_size(crate::theme::scaled(13.))
                    .border_r_1()
                    .border_color(p.line)
                    .map(|this| {
                        if on {
                            this.bg(p.page)
                        } else {
                            this.text_color(p.soft)
                        }
                    })
                    .child(visible(&name))
                    .when(file.dirty, |this| this.child(dot(p.orange)))
                    .when(file.hint().is_some(), |this| {
                        let icon = Icon::new(IconName::TriangleAlert).xsmall();
                        this.child(icon.text_color(p.orange))
                    })
                    .tooltip(tip(hint))
                    .child(
                        quiet(("close-file", index), cx)
                            .xsmall()
                            .icon(IconName::X)
                            .tooltip("Close")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close(&path, window, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.active = index;
                        this.hide_pages();
                        this.go_to(None, window, cx);
                    }))
                    .context_menu({
                        let (view, path) = (cx.weak_entity(), file.path.clone());
                        move |menu, _, _| tab_menu(menu, &view, path.clone())
                    })
                    .into_any_element()
            })
            .collect();
        let has_file = !self.open.is_empty() && !self.shows_pages();
        h_flex()
            .flex_none()
            .w_full()
            .h(px(34.))
            .bg(p.bar)
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .id("file-tabs")
                    .role(Role::TabList)
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .track_scroll(&self.tab_scroll)
                    .overflow_x_scroll()
                    .children(tabs)
                    .children(self.pages_tab(cx)),
            )
            .when(has_file, |this| this.child(self.tools(cx)))
            .into_any_element()
    }

    /// What can be done with the file, on the right above it.
    pub(crate) fn tools(&self, cx: &mut Context<Self>) -> Div {
        let preview = (self.open.get(self.active))
            .filter(|file| has_look(&file.path))
            .map(|file| (file.preview, is_table(&file.path), is_diagram(&file.path)));
        h_flex()
            .flex_none()
            .px_1()
            // Otherwise it is in the bar at the bottom.
            .children((self.compact).then(|| self.language_status(cx)).flatten())
            .children(preview.map(|(on, table, drawn)| {
                quiet("preview", cx)
                    .xsmall()
                    .icon(if on { IconName::Pencil } else { IconName::Eye })
                    .tooltip(if on {
                        "Edit the text"
                    } else if table {
                        "Show it as a table"
                    } else if drawn {
                        "Show the picture"
                    } else {
                        "Show it as a page"
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(file) = this.open.get_mut(this.active) {
                            file.preview = !on;
                            this.focus_file(window, cx);
                            cx.notify();
                        }
                    }))
            }))
            .child(
                quiet("inline-command", cx)
                    .xsmall()
                    .icon(IconName::WandSparkles)
                    .loading(self.rewriting.is_some())
                    .tooltip_with_action(
                        "Change with a description",
                        &InlineCommand,
                        None,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.inline_command(window, cx)
                    })),
            )
            .child(
                quiet("add-to-chat", cx)
                    .xsmall()
                    .icon(IconName::MessageSquarePlus)
                    .tooltip_with_action(
                        "Add selection to the message",
                        &AddToChat,
                        None,
                    )
                    .on_click(
                        cx.listener(|this, _, window, cx| this.add_to_chat(window, cx)),
                    ),
            )
            .child(
                quiet("save-file", cx)
                    .xsmall()
                    .icon(IconName::Save)
                    .tooltip_with_action("Save", &SaveFile, None)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
    }

    /// Icons on the far left of the IDE view.
    /// Opens and closes what is beside and below the text, from the bar at the bottom.
    fn panels(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let icons = [
            (Side::Explorer, IconName::Files, "Explorer"),
            (Side::Search, IconName::Search, "Search in files"),
            (Side::Source, IconName::GitBranch, "Changes of the session"),
            (Side::Codemaps, IconName::Waypoints, "Codemaps"),
            (Side::Wiki, IconName::BookOpen, "Wiki"),
        ];
        let small =
            |button: Button, on: bool| button.xsmall().size(px(20.)).rounded(px(4.)).selected(on);
        h_flex()
            .gap(px(2.))
            .px(px(3.))
            .children(icons.map(|(side, icon, label)| {
                small(quiet(label, cx), self.side == side)
                    .icon(icon)
                    .tooltip(label)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.show_side(side, window, cx)),
                    )
            }))
            .child(
                small(quiet("ide-tests", cx), self.debug_open && self.debug.read(cx).shows_tests())
                    .icon(IconName::FlaskConical)
                    .tooltip_with_action("Tests", &debugger::RunTests, None)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let shown = this.debug_open && this.debug.read(cx).shows_tests();
                        this.show_tests(!shown, cx)
                    })),
            )
            .child(
                small(quiet("ide-debugger", cx), self.debug_open && !self.debug.read(cx).shows_tests())
                    .icon(IconName::Bug)
                    .tooltip_with_action("Debugger", &ShowDebugger, None)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let shown = this.debug_open && !this.debug.read(cx).shows_tests();
                        this.debug.update(cx, |panel, cx| panel.show_tests(false, cx));
                        this.show_debugger(!shown, cx)
                    })),
            )
            .child(
                small(quiet("ide-terminal", cx), self.terminal_open)
                    .icon(IconName::SquareTerminal)
                    .tooltip_with_action("Terminal", &ToggleTerminal, None)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx))),
            )
            .child(
                small(quiet("ide-browser", cx), self.shows_pages())
                    .icon(IconName::Globe)
                    .tooltip_with_action("Browser", &OpenBrowser, None)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_pages(window, cx))),
            )
    }

    /// The name of the folder, with the other places the repository is checked out in.
    fn places(&self, root: &Path, cx: &mut Context<Self>) -> AnyElement {
        let model = self.model.clone();
        let sessions = &model.read(cx).sessions;
        let places = self.checkouts.iter().map(|(tree, on)| {
            let mut inside = sessions.iter().filter(|s| s.meta.cwd == tree.path);
            let session = inside.find(|s| !s.meta.archived).map(|s| s.title());
            (tree.clone(), session, *on)
        });
        let mut places: Vec<_> = places.collect();
        // The main one may hold the others, such as in a folder named `.worktrees`.
        let own = places.iter().filter(|(.., on)| *on);
        let own = own.map(|(tree, ..)| tree.path.components().count()).max();
        for (tree, _, on) in &mut places {
            *on &= Some(tree.path.components().count()) == own;
        }
        let main = places.first().map(|(tree, ..)| tree.path.clone());
        let menu = move |mut menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            menu = menu.label("Worktrees of this repository");
            for (tree, session, on) in &places {
                let name = visible(&workspace_name(&tree.path));
                let branch = visible(tree.branch.as_deref().unwrap_or("no branch"));
                let mut text = format!("{name} · {branch}");
                if let Some(session) = session {
                    let short = debil_core::session::first_line(session, 40);
                    text.push_str(&format!(" · “{}”", visible(&short)));
                }
                let (model, path) = (model.clone(), tree.path.clone());
                let item = PopupMenuItem::new(text).checked(*on);
                menu = menu.item(item.on_click(move |_, _, cx| {
                    let path = path.clone();
                    model.update(cx, |_, cx| cx.emit(ModelEvent::Visit(path)));
                }));
            }
            let mut linked = places.iter().skip(1);
            let (Some((tree, ..)), Some(main)) = (linked.find(|(.., on)| *on), &main) else {
                return menu.scrollable(true).max_h(px(420.));
            };
            let tree = debil_core::store::WorktreeInfo {
                path: tree.path.clone(),
                branch: tree.branch.clone(),
                origin: main.clone(),
            };
            let model = model.clone();
            let remove = PopupMenuItem::new("Remove this worktree…");
            let menu = menu.separator().item(remove.on_click(move |_, window, cx| {
                let (model, tree) = (model.clone(), tree.clone());
                crate::shell::ask_removal(window, cx, move |_, cx| {
                    let tree = tree.clone();
                    model.read(cx).tell(Ask::TakeWorktree(tree, None, true));
                });
            }));
            menu.scrollable(true).max_h(px(420.))
        };
        div()
            .flex_1()
            .min_w_0()
            .child(
                quiet("places", cx)
                    .xsmall()
                    .label(visible(&workspace_name(root)))
                    .dropdown_caret(true)
                    .tooltip("Worktrees of this repository")
                    .dropdown_menu(menu),
            )
            .into_any_element()
    }

    /// The list of files or what was found, for the column on the left of the window.
    pub fn column(&self, side: Side, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let Some(root) = &self.root else {
            return div().into_any_element();
        };
        if side != Side::Search {
            return self.explorer(root, cx);
        }
        let head = h_flex()
            .flex_none()
            .h(HEADER)
            .px_3()
            .border_b_1()
            .border_color(p.line)
            .font_medium()
            .child("Search");
        v_flex()
            .size_full()
            .child(head)
            .child(div().flex_1().min_h_0().child(self.results(cx)))
            .into_any_element()
    }

    pub fn write_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.focus_handle(cx).focus(window, cx);
    }

    fn explorer(&self, root: &Path, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let view = cx.weak_entity();
        let active = self
            .open
            .get(self.active)
            .map(|f| f.path.display().to_string());
        let files = tree(&self.tree, move |index, entry, _, _, cx| {
            let item = entry.item().clone();
            let icon = match (entry.is_folder(), entry.is_expanded()) {
                (false, _) => IconName::File,
                (true, true) => IconName::ChevronDown,
                (true, false) => IconName::ChevronRight,
            };
            let view = view.clone();
            let on = active.as_deref() == Some(item.id.as_str());
            ListItem::new(index)
                .w_full()
                .h(px(24.))
                .py_0()
                .when(on, |row| row.bg(palette(cx).fill).font_medium())
                .pl(px(14.) * entry.depth() + px(10.))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .text_size(crate::theme::scaled(13.))
                        .child(Icon::new(icon).xsmall().text_color(palette(cx).faint))
                        .child(div().min_w_0().truncate().child(item.label.clone())),
                )
                .on_drag(DraggedFile(item.id.as_str().into()), |file, _, _, cx| {
                    cx.new(|_| file.clone())
                })
                .on_click(move |_, window, cx| {
                    if !item.is_folder() {
                        let _ = view.update(cx, |this, cx| {
                            this.open_file(PathBuf::from(item.id.as_str()), None, window, cx)
                        });
                    }
                })
        });
        let view = cx.weak_entity();
        let files = files.context_menu(move |_, entry, menu, _, cx| {
            let path = PathBuf::from(entry.item().id.as_str());
            file_menu(menu, &view, path, entry.is_folder(), cx)
        });
        let folder = root.to_owned();
        let (view, top) = (cx.weak_entity(), folder.clone());
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .id("explorer-head")
                    .context_menu(move |menu, _, cx| file_menu(menu, &view, top.clone(), true, cx))
                    .map(|this| match self.compact {
                        true => this.h(HEADER).border_b_1().border_color(p.line),
                        false => this.h(px(34.)),
                    })
                    .flex_none()
                    .px_3()
                    .text_size(crate::theme::scaled(13.))
                    .child(match self.checkouts.len() {
                        0 | 1 => div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_medium()
                            .child(visible(&workspace_name(root)))
                            .into_any_element(),
                        _ => self.places(root, cx),
                    })
                    .child(
                        quiet("new-file", cx)
                            .xsmall()
                            .icon(IconName::FilePlus)
                            .tooltip("New file")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.new_file(folder.clone(), window, cx)
                            })),
                    )
                    .child(
                        quiet("refresh-files", cx)
                            .xsmall()
                            .icon(IconName::RefreshCw)
                            .tooltip("Read files again")
                            .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                    ),
            )
            .when(self.truncated, |this| {
                this.child(
                    div()
                        .px_3()
                        .pb_1()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(p.soft)
                        .child(format!("Only the first {MAX_FILES} files are listed.")),
                )
            })
            .child(div().flex_1().min_h_0().child(files))
            .into_any_element()
    }

    fn results(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let mut last = String::new();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (n, (path, line, text)) in self.hits.iter().enumerate() {
            if *path != last {
                last = path.clone();
                rows.push(
                    div()
                        .px_3()
                        .pt_2()
                        .truncate()
                        .font_medium()
                        .child(visible(path))
                        .into_any_element(),
                );
            }
            let (path, line) = (path.clone(), *line);
            let sought = match self.found {
                Some(_) => "",
                None => &self.sought,
            };
            let problem = matches!(self.found, Some(Found::Problems));
            let whole = text.trim().to_owned();
            let (text, at, mark) = match problem {
                // Its kind stands in front.
                true => {
                    let text = visible(text);
                    let kind = text.find(':').unwrap_or_default();
                    let color = match &text[..kind] {
                        "error" => p.red,
                        _ => p.orange,
                    };
                    (text, Some(0..kind), HighlightStyle::color(color))
                }
                false => {
                    let (text, at) = excerpt(&visible(text.trim()), sought);
                    let mark = HighlightStyle {
                        background_color: Some(p.orange.opacity(0.3)),
                        ..Default::default()
                    };
                    (text, at, mark)
                }
            };
            let named = path.clone();
            rows.push(
                h_flex()
                    .id(("hit", n))
                    .role(Role::Button)
                    .aria_label(format!("{path}:{line} {text}"))
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .px_3()
                    .min_h(px(22.))
                    .gap_2()
                    .when(problem, |this| this.items_start().py(px(2.)))
                    .hover(|style| style.bg(p.fill))
                    .child(
                        div()
                            .flex_none()
                            .text_color(p.faint)
                            .child(line.to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .map(|this| match problem {
                                true => this.line_clamp(4),
                                false => this.truncate(),
                            })
                            .child(
                                StyledText::new(text)
                                    .with_highlights(at.map(|range| (range, mark))),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(root) = this.root.clone() {
                            this.open_file(root.join(&path), Some(line), window, cx);
                        }
                    }))
                    .test_support()
                    .context_menu({
                        let (view, path, whole) = (cx.weak_entity(), named, whole);
                        move |menu, _, _| {
                            let (view, place) = (view.clone(), format!("@{path} (line {line}) "));
                            let (copied, whole) = (format!("{path}:{line}"), whole.clone());
                            menu.item(PopupMenuItem::new("Add to the message").on_click(
                                move |_, window, cx| {
                                    let text = place.clone();
                                    let _ = view.update(cx, |this, cx| {
                                        this.send_to_chat(text, window, cx)
                                    });
                                },
                            ))
                            .separator()
                            .item(PopupMenuItem::new("Copy the line").on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(whole.clone()))
                            }))
                            .item(PopupMenuItem::new("Copy its place").on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                            }))
                        }
                    })
                    .into_any_element(),
            );
        }
        let note = if let Some(found) = self.found.as_ref().filter(|_| !self.searching) {
            Some(found.title(self.hits.len()))
        } else if self.searching {
            Some("Searching…".to_string())
        } else if self.hits.is_empty() && self.searched {
            Some("No matches.".into())
        } else if self.hits.is_empty() {
            Some("Press Enter to search. Files that git ignores are left out.".into())
        } else if self.more {
            Some(format!(
                "Only the first {} lines are shown.",
                self.hits.len()
            ))
        } else {
            None
        };
        v_flex()
            .size_full()
            .text_size(crate::theme::scaled(13.))
            .child(
                div().flex_none().p_2().child(
                    Input::new(&self.search)
                        .small()
                        .aria_label("Search in files"),
                ),
            )
            .children(note.map(|text| {
                h_flex()
                    .px_3()
                    .pb_1()
                    .text_color(p.soft)
                    .child(div().flex_1().child(text))
                    .when(self.found.is_some() && !self.hits.is_empty(), |row| {
                        row.child(
                            quiet("send-found", cx)
                                .xsmall()
                                .icon(IconName::MessageSquarePlus)
                                .tooltip("Add the list to the message")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.send_found(window, cx)),
                                ),
                        )
                    })
            }))
            .child(
                v_flex()
                    .id("hits")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    /// What the bar at the bottom of the window says about the editor: its left and its right part.
    pub fn status(&self, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let file = self.open.get(self.active).filter(|f| f.other.is_none());
        let server = self.language_status(cx);
        let shown = file.filter(|file| !(file.preview && is_table(&file.path)));
        let place = shown.map(|file| {
            let at = file.editor.read(cx).cursor_position();
            let place = format!("Ln {}, Col {}", at.line + 1, at.character + 1);
            let line = quiet("place", cx)
                .xsmall()
                .h(px(20.))
                .label(place)
                .tooltip("Go to a line")
                .on_click(cx.listener(|this, _, window, cx| this.go_to_line(window, cx)));
            // The language server says the same.
            let name = (server.is_none()).then(|| language_of(&file.path).name());
            h_flex().gap(px(8.)).child(line).children(name)
        });
        // Ignored files are kept from models.
        let file = self.open.get(self.active).filter(|f| f.other.is_none());
        let private = file.is_some_and(|f| f.private.get());
        let branch = self.branch.clone().map(|branch| {
            h_flex()
                .gap_1()
                .child(Icon::new(IconName::GitBranch).xsmall())
                .child(visible(&branch))
        });
        let left = h_flex().gap(px(8.)).child(self.panels(cx)).children(branch);
        let right = h_flex()
            .gap(px(12.))
            .children(server)
            .children(place)
            .child(self.tab_button(private, cx));
        [left.into_any_element(), right.into_any_element()]
    }

    /// Turns the suggestions of Tab on and off, or off for a while.
    fn tab_button(&self, private: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let model = self.model.read(cx);
        let on = !model.settings.tab_agent.is_empty();
        let left = model.tab_snoozed().map(|until| {
            let left = until.duration_since(std::time::Instant::now());
            left.as_secs().div_ceil(60)
        });
        let broken = model.tab_broken.clone().filter(|_| on);
        let label = match left {
            _ if !on => "Tab completion off".to_owned(),
            Some(left) => format!("Tab completion quiet for {left} min"),
            None if private => "No Tab completion in this file".into(),
            None if broken.is_some() => "Tab completion fails".into(),
            None => "Tab completion on".into(),
        };
        let (view, model, agents) = (cx.weak_entity(), self.model.clone(), self.tab_agents(cx));
        let orange = palette(cx).orange;
        quiet("tab-completion", cx)
            .xsmall()
            .h(px(20.))
            .label(label)
            .when_some(broken, |button, why| {
                button.text_color(orange).tooltip(visible(&why))
            })
            .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
                let view = view.clone();
                let choice = |label: String, agent: String| {
                    let view = view.clone();
                    PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.complete_with(agent.clone(), cx));
                    })
                };
                if !on && agents.is_empty() {
                    let text = "It needs an OpenAI-compatible API, see Settings, Agents";
                    return menu.item(PopupMenuItem::new(text).disabled(true));
                }
                if !on {
                    let ways = agents
                        .iter()
                        .map(|(id, name)| (format!("Turn on with {name}"), id));
                    return ways.fold(menu, |menu, (label, id)| {
                        menu.item(choice(label, id.clone()))
                    });
                }
                menu = menu.item(choice("Turn off".into(), String::new()));
                let again = left
                    .is_some()
                    .then(|| ("Suggest again now".to_owned(), None));
                let quiet = [5, 15, 60].map(|m| (format!("Quiet for {m} minutes"), Some(m)));
                for (label, minutes) in again.into_iter().chain(quiet) {
                    let model = model.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        model.update(cx, |model, cx| model.snooze_tab(minutes, cx))
                    }));
                }
                menu
            })
    }

    /// Tab takes the marked completion of the menu, like Enter.
    fn take_completion(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.open.get(self.active).is_some_and(|file| {
            file.editor.update(cx, |editor, cx| {
                editor.completion_menu_state().open
                    && editor.route_overlay_action(
                        Box::new(Enter {
                            secondary: false,
                            shift: false,
                        }),
                        window,
                        cx,
                    )
            })
        })
    }

    /// Markdown as a page, a diagram as a picture. With what is not saved yet.
    fn look(&self, file: &OpenFile, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let text = file.editor.read(cx).value();
        let id = SharedString::from(file.path.display().to_string());
        if is_table(&file.path) {
            let table = csv_view::table(id, text, window, cx);
            return div().flex_1().min_h_0().child(table).into_any_element();
        }
        let content = if is_diagram(&file.path) {
            diagram(id, text, window, cx)
        } else {
            file.page.update(cx, |page, cx| page.set_text(&text, cx));
            self.page_view(file, cx)
        };
        div()
            .id("look")
            .flex_1()
            .min_h_0()
            .track_scroll(&file.scroll)
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .max_w(px(820.))
                    .mx_auto()
                    .p_6()
                    .child(content),
            )
            .into_any_element()
    }

    fn editor(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let Some(file) = self.open.get(self.active) else {
            let none = blank(
                IconName::FileCode,
                "No file open",
                format!(
                    "Open a file from the list, or press {} to find one by name.",
                    crate::keys::shown("debil::OpenFile", cx)
                ),
                cx,
            );
            return match self.pages.open {
                true => v_flex().size_full().child(self.tabs(cx)).child(none),
                false => none,
            }
            .into_any_element();
        };
        v_flex()
            .size_full()
            .child(self.tabs(cx))
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .h(px(24.))
                    .line_height(px(24.))
                    .truncate()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(p.soft)
                    .child(self.crumbs(&file.path)),
            )
            .child(self.body(file, true, window, cx))
            .into_any_element()
    }

    /// The folders a file is in, and its name.
    pub(crate) fn crumbs(&self, path: &Path) -> String {
        visible(&self.short(path).replace('/', " › "))
    }

    /// The file itself, which has to be the active one for now. `front` is false if it only is
    /// that while it is drawn.
    pub(crate) fn body(
        &self,
        file: &OpenFile,
        front: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .when_some(file.other.clone(), |this, other| {
                let view = match other {
                    Other::Picture(picture) => picture.into_any_element(),
                    Other::Pdf(pdf) => pdf.into_any_element(),
                    Other::Media(player) => player.into_any_element(),
                };
                this.child(div().flex_1().min_h_0().child(view))
            })
            .when(file.preview, |this| {
                this.children(self.find_bar(file))
                    .child(self.look(file, window, cx))
            })
            .when(file.other.is_none() && !file.preview, |this| {
                this.child(
                    div()
                        .id("file-text")
                        .flex_1()
                        .min_h_0()
                        // The editor itself does not notice that the pointer left it.
                        .on_hover({
                            let (editor, view) = (file.editor.clone(), cx.weak_entity());
                            let path = file.path.clone();
                            move |over: &bool, _, cx| {
                                if !over {
                                    editor.update(cx, |e, cx| e.clear_diagnostic_popover(cx));
                                    let _ = view.update(cx, |this, cx| this.over_gutter(&path, None, cx));
                                }
                            }
                        })
                        // Nor that there is no text below the last line, where it shows the last problem.
                        .on_mouse_move({
                            let (editor, view) = (file.editor.clone(), cx.weak_entity());
                            let path = file.path.clone();
                            move |event, _, cx| {
                                let at = Some(event.position);
                                let _ = view.update(cx, |this, cx| this.over_gutter(&path, at, cx));
                                editor.update(cx, |editor, cx| {
                                    let end = editor.text().len();
                                    let end = editor.range_to_bounds(&(end..end));
                                    if end.is_some_and(|end| event.position.y > end.bottom()) {
                                        editor.clear_diagnostic_popover(cx);
                                    }
                                });
                            }
                        })
                        // The editor would only go to the definition.
                        .capture_any_mouse_down(cx.listener(
                            |this, event: &MouseDownEvent, window, cx| {
                                if this.press_gutter(event, window, cx) {
                                    return cx.stop_propagation();
                                }
                                let keys = event.modifiers;
                                if event.button == MouseButton::Left
                                    && keys.secondary(cx)
                                    && keys.shift
                                    && this.explain_at(event.position, window, cx)
                                {
                                    cx.stop_propagation();
                                }
                            },
                        ))
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(cx.theme().mono_font_size)
                        .child(
                            Editor::new(&file.editor)
                                .bordered(false)
                                .h_full()
                                .context_menu({
                                    let (model, path) = (self.model.clone(), file.path.clone());
                                    let (editor, dots) = (file.editor.clone(), file.dots.clone());
                                    let hub = model.read(cx).debugger.clone();
                                    move |menu, window, cx| {
                                        menu_beside(menu, &hub, &path, &dots, &editor, window, cx)
                                            .unwrap_or_else(|menu| {
                                                text_menu(menu, &model, &path, &editor, cx)
                                            })
                                    }
                                })
                                .aria_label("File content"),
                        )
                        .relative()
                        .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                            if this.take_completion(window, cx) {
                                cx.stop_propagation();
                            } else if this.can_take(cx) {
                                cx.stop_propagation();
                                this.take_next(window, cx);
                            }
                        }))
                        .capture_action(cx.listener(|this, _: &MoveToNextWord, window, cx| {
                            if this.take_word(window, cx) {
                                cx.stop_propagation();
                            }
                        }))
                        .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                            if let Some(file) = this.open.get(this.active) {
                                file.inline.take();
                            }
                            this.drop_next(cx);
                        }))
                        .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
                            if enter.secondary && this.decides() {
                                cx.stop_propagation();
                                this.decide(true, window, cx);
                            }
                        }))
                        .child(overlay(file, self.next_note(cx)))
                        .when(!file.lenses.is_empty(), |this| {
                            {
                                let tests = self.debug.read(cx).tests().read(cx);
                                let ends = file.lenses.iter().map(|lens| tests.last(lens.test.as_ref()?));
                                this.child(lens::buttons(file, ends.collect(), cx.weak_entity()))
                            }
                        })
                        .when(self.can_decide_parts(cx), |this| {
                            this.child(part_buttons(file, cx.weak_entity()))
                        })
                        .children(self.next_card(cx))
                        // What is being written is for the file with the cursor.
                        .children((front || self.decides()).then(|| self.rewrite_card(cx)).flatten())
                        .children(self.explained_card(&file.path, cx)),
                )
            })
            .into_any_element()
    }
}

/// A found line that begins close enough to the match for it to be seen, and where that is.
fn excerpt(text: &str, sought: &str) -> (String, Option<Range<usize>>) {
    let found = regex::RegexBuilder::new(&regex::escape(sought))
        .case_insensitive(true)
        .build()
        .ok()
        .filter(|_| !sought.is_empty())
        .and_then(|pattern| pattern.find(text).map(|m| m.range()));
    let Some(at) = found else {
        return (text.to_owned(), None);
    };
    let before = text[..at.start].char_indices().rev().nth(19);
    let Some((cut, _)) = before.filter(|(cut, _)| *cut > 0) else {
        return (text.to_owned(), Some(at));
    };
    let short = format!("…{}", &text[cut..]);
    let moved = |n: usize| n - cut + '…'.len_utf8();
    (short, Some(moved(at.start)..moved(at.end)))
}

/// `src/a.rs:12: text`
fn parse_hit(line: &str) -> Option<(String, u32, String)> {
    // A name may have a colon in it, too.
    line.match_indices(':').find_map(|(at, _)| {
        let (number, text) = line[at + 1..].split_once(": ")?;
        Some((line[..at].into(), number.parse().ok()?, text.into()))
    })
}

/// With what is in front of it: a dot alone would open the menu of the language server, and
/// that would hide the rest.
fn first_word(text: &str) -> &str {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let begin = text.find(word).unwrap_or(text.len());
    let rest = &text[begin..];
    let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
    &text[..begin + end]
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_debug(window, cx);
        let p = palette(cx);
        let Some(root) = self.root.clone() else {
            return blank(
                IconName::FolderOpen,
                "No folder open",
                "Open a folder or a session. Its files show up here.",
                cx,
            )
            .child(
                Button::new("open-folder")
                    .outline()
                    .label("Open folder…")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFolder), cx)),
            )
            .into_any_element();
        };
        let side = match self.side {
            Side::Explorer => Some(self.explorer(&root, cx)),
            Side::Search => Some(self.results(cx)),
            _ => None,
        }
        .filter(|_| self.tree_open);
        let pages = self.pages_shown(window, cx);
        let content = match self.side {
            Side::Source => match &self.changes {
                Some(changes) => changes.clone().into_any_element(),
                None => blank(
                    IconName::GitBranch,
                    "No session",
                    "Open a session next to the editor to see its changes here.",
                    cx,
                )
                .into_any_element(),
            },
            Side::Codemaps => self
                .codemaps
                .clone()
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| div().into_any_element()),
            Side::Wiki => self
                .wiki
                .clone()
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| div().into_any_element()),
            _ => {
                let open = self.open.get(self.active);
                let open = open.map(|f| (f.path.as_path(), f.dirty));
                let review = self.review.as_ref();
                let view = cx.weak_entity();
                let step = move |back, window: &mut Window, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.step_change(back, window, cx));
                };
                if let Some(pages) = pages {
                    v_flex()
                        .size_full()
                        .child(self.tabs(cx))
                        .child(div().flex_1().min_h_0().w_full().child(pages))
                        .into_any_element()
                } else {
                v_flex()
                    .size_full()
                    .child(div().flex_1().min_h_0().child(self.editor(window, cx)))
                    .children(review.and_then(|(review, _)| ReviewBar::bar(review, open, step, cx)))
                    .into_any_element()
                }
            }
        };
        let content = match side {
            None => content,
            Some(side) if is_small(window) => h_resizable("editor-side-small")
                .child(
                    resizable_panel()
                        .size(px(150.))
                        .size_range(px(120.)..px(240.))
                        .fixed()
                        .child(
                            div()
                                .size_full()
                                .bg(p.bar)
                                .border_r_1()
                                .border_color(p.line)
                                .child(side),
                        ),
                )
                .child(resizable_panel().child(content))
                .into_any_element(),
            Some(side) => h_resizable("editor-files")
            .child(
                resizable_panel()
                    .size(px(240.))
                    .size_range(px(120.)..px(480.))
                    .fixed()
                    .child(
                        div()
                            .size_full()
                            .bg(p.bar)
                            .border_r_1()
                            .border_color(p.line)
                            .child(side),
                    ),
            )
            .child(resizable_panel().child(content))
            .into_any_element(),
        };
        let shell = self
            .terminals
            .get(&root)
            .filter(|_| self.terminal_open)
            .cloned();
        let below = match shell {
            Some(terminal) => Some(terminal.into_any_element()),
            None if self.debug_open => Some(self.debug.clone().into_any_element()),
            None => None,
        };
        let content = match below {
            None => content,
            Some(below) => v_resizable("editor-terminal")
                .child(
                    resizable_panel()
                        .size_range(px(100.)..px(4000.))
                        .child(content),
                )
                .child(
                    resizable_panel()
                        .size(px(300.))
                        .size_range(px(80.)..px(2000.))
                        .fixed()
                        .child(
                            div()
                                .size_full()
                                .border_t_1()
                                .border_color(p.line)
                                .child(below),
                        ),
                )
                .into_any_element(),
        };
        self.keys(v_flex(), cx)
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if this.shows_pages() {
                    this.close_pages(window, cx);
                } else if this.open.is_empty() {
                    cx.propagate();
                } else {
                    this.close_active(window, cx);
                }
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(div().flex_1().min_w_0().h_full().child(content)),
            )
            .into_any_element()
    }
}

impl EditorView {
    /// What the keys do in a file, wherever it is shown.
    pub(crate) fn keys(&self, part: Div, cx: &mut Context<Self>) -> Div {
        debug_keys(part, cx.weak_entity())
            .key_context("Files")
            .on_action(cx.listener(|this, _: &SaveFile, window, cx| this.save(window, cx)))
            .on_action(cx.listener(|this, _: &AddToChat, window, cx| this.add_to_chat(window, cx)))
            .on_action(cx.listener(|this, _: &debugger::TogglePoint, _, cx| this.toggle_point(cx)))
            .on_action(cx.listener(|this, _: &debugger::SwitchPoint, _, cx| this.switch_point(cx)))
            .on_action(
                cx.listener(|this, _: &debugger::EditPoint, window, cx| this.change_point(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &InlineCommand, window, cx| this.inline_command(window, cx)),
            )
            // The same key does both, depending on where the cursor is.
            .on_action(cx.listener(|this, _: &CycleMode, window, cx| {
                let file = this.open.get(this.active);
                if file.is_some_and(|f| f.editor.focus_handle(cx).is_focused(window)) {
                    window.dispatch_action(Box::new(ToggleCodeActions), cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &FindText, window, cx| this.find_in_page(window, cx)))
            .on_action(cx.listener(|this, _: &SmartPaste, window, cx| this.smart_paste(window, cx)))
            // Otherwise the key stops the agent.
            .on_action(
                cx.listener(|this, _: &StopTurn, window, cx| match this.decides() {
                    true => this.decide(false, window, cx),
                    false => cx.propagate(),
                }),
            )
            .on_action(cx.listener(|this, _: &MoveLineUp, window, cx| {
                this.change_lines(Line::MoveUp, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveLineDown, window, cx| {
                this.change_lines(Line::MoveDown, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyLineUp, window, cx| {
                this.change_lines(Line::CopyUp, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyLineDown, window, cx| {
                this.change_lines(Line::CopyDown, window, cx)
            }))
            .on_action(cx.listener(|this, _: &DeleteLine, window, cx| {
                this.change_lines(Line::Delete, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleComment, window, cx| {
                this.change_lines(Line::Comment, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &NextProblem, window, cx| this.step_problem(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &PreviousProblem, window, cx| {
                this.step_problem(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FindUses, window, cx| this.find_uses(window, cx)))
            .on_action(cx.listener(|this, _: &GoToLine, window, cx| this.go_to_line(window, cx)))
            .on_action(
                cx.listener(|this, _: &GoToSymbol, window, cx| this.go_to_symbol(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &RenameSymbol, window, cx| this.rename_symbol(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NextChange, window, cx| this.step_change(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &PreviousChange, window, cx| {
                this.step_change(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AcceptPart, window, cx| {
                this.decide_here(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RejectPart, window, cx| {
                this.decide_here(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextPart, window, cx| {
                this.step_part(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PreviousPart, window, cx| {
                this.step_part(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FormatFile, window, cx| this.format_file(window, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_match_far_to_the_right_is_seen() {
        let (text, at) = super::excerpt("let Alpha = 1;", "alpha");
        assert_eq!(
            (&text[at.unwrap()], text.starts_with("let")),
            ("Alpha", true)
        );
        let long = format!("{}ü alpha end", "é".repeat(50));
        let (text, at) = super::excerpt(&long, "Alpha");
        assert_eq!(&text[at.unwrap()], "alpha");
        assert!(text.starts_with('…') && text.chars().count() < 40, "{text}");
        assert_eq!(super::excerpt("a.b", "").1, None);
    }

    #[::core::prelude::v1::test]
    fn tree_has_folders_first() {
        let files = ["b.txt", "src/a.rs", "src/x/y.rs", "a.txt"].map(PathBuf::from);
        let items = tree_items(&files, Path::new("/r"), &HashSet::from(["/r/src".into()]));
        let labels: Vec<_> = items.iter().map(|i| i.label.to_string()).collect();
        assert_eq!(labels, ["src", "b.txt", "a.txt"]);
        assert!(items[0].is_folder());
        assert_eq!(items[0].children[0].id.as_ref(), "/r/src/x");
    }

    #[::core::prelude::v1::test]
    fn indentation_follows_the_file() {
        assert!(indentation("a\n\tb").hard_tabs);
        assert_eq!(indentation("a:\n  b").tab_size, 2);
        assert_eq!(indentation("a").tab_size, 4);
    }

    #[::core::prelude::v1::test]
    fn grey_text_comes_word_by_word() {
        assert_eq!(first_word(" foo_1(bar)"), " foo_1");
        assert_eq!(first_word("(bar)"), "(bar");
        assert_eq!(first_word(")"), ")");
        assert_eq!(first_word("\n  ä b"), "\n  ä");
        assert_eq!(first_word("end"), "end");
    }

    #[::core::prelude::v1::test]
    fn line_ends_are_taken_off_and_noted() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        let read = |text: &str| {
            std::fs::write(&file, text).unwrap();
            read_text(&file).ok()
        };
        assert_eq!(read("a\r\nb\r\n"), Some(("a\nb\n".into(), true)));
        assert_eq!(read("a\r\nb\n"), Some(("a\r\nb\n".into(), false)));
        assert_eq!(read("a\0b"), None);
    }

    #[::core::prelude::v1::test]
    fn search_takes_text_as_it_is() {
        assert_eq!(regex::escape("a.b(c)"), "a\\.b\\(c\\)");
        let hit = parse_hit("src/a.rs:12: let x: u8;").unwrap();
        assert_eq!(hit, ("src/a.rs".into(), 12, "let x: u8;".into()));
        let hit = parse_hit("a:b.rs:3: x").unwrap();
        assert_eq!(hit, ("a:b.rs".into(), 3, "x".into()));
        assert!(parse_hit("[no matches]").is_none());
    }
}
