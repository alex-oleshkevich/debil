use super::panel::Wish;
use crate::model::Model;
use crate::terminal::{Terminal, ToChat};
use crate::theme::{palette, scaled};
use crate::ui::{busy, quiet, visible};
use debil_core::debug::plan::{self, Target};
use debil_core::event::Level;
use debil_core::testing::{Case, Hub, Look, Outcome, again, all};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

const PACE: Duration = Duration::from_millis(80);
/// With more than this, only what failed is open at first.
const MANY: usize = 60;
const MOST_FOR_AGENT: usize = 5;

type Ask = Rc<dyn Fn(Wish, &mut Window, &mut App)>;

#[derive(Clone, Debug, PartialEq)]
struct Row {
    key: String,
    depth: usize,
    name: String,
    outcome: Outcome,
    seconds: f64,
    tests: usize,
    failed: usize,
    /// None for what only holds tests.
    case: Option<usize>,
    open: bool,
}

fn worst(a: Outcome, b: Outcome) -> Outcome {
    match (a, b) {
        (Outcome::Failed, _) | (_, Outcome::Failed) => Outcome::Failed,
        (Outcome::Passed, _) | (_, Outcome::Passed) => Outcome::Passed,
        _ => Outcome::Skipped,
    }
}

fn key_of(parts: &[String]) -> String {
    parts.join("\u{1f}")
}

fn holds(key: &str, case: &Case) -> bool {
    let own = key_of(&case.path);
    own.strip_prefix(key).is_some_and(|rest| rest.is_empty() || rest.starts_with('\u{1f}'))
}

/// The tree. `turned` are those that a person opened or closed.
fn rows(cases: &[Case], bad_only: bool, word: &str, turned: &HashSet<String>) -> Vec<Row> {
    let word = word.to_lowercase();
    let fits = |case: &Case| {
        let good = !bad_only || case.outcome == Outcome::Failed;
        good && (word.is_empty()
            || case.path.iter().chain([&case.name]).any(|part| part.to_lowercase().contains(&word)))
    };
    let shown: Vec<_> = cases.iter().enumerate().filter(|(_, case)| fits(case)).collect();
    let few = shown.len() <= MANY || !word.is_empty();
    let mut nodes: Vec<(Row, Vec<usize>)> = Vec::new();
    let mut known: HashMap<String, usize> = HashMap::new();
    let mut top = Vec::new();
    for (index, case) in shown {
        let mut parent: Option<usize> = None;
        let mut attach = |nodes: &mut Vec<(Row, Vec<usize>)>, parent: Option<usize>, row: Row| {
            nodes.push((row, vec![]));
            let at = nodes.len() - 1;
            match parent {
                Some(parent) => nodes[parent].1.push(at),
                None => top.push(at),
            }
            at
        };
        for depth in 0..case.path.len() {
            let key = key_of(&case.path[..=depth]);
            let at = *known.entry(key.clone()).or_insert_with(|| {
                let row = Row {
                    key,
                    depth,
                    name: case.path[depth].clone(),
                    outcome: case.outcome,
                    seconds: 0.,
                    tests: 0,
                    failed: 0,
                    case: None,
                    open: false,
                };
                attach(&mut nodes, parent, row)
            });
            let row = &mut nodes[at].0;
            row.outcome = worst(row.outcome, case.outcome);
            row.seconds += case.seconds.unwrap_or_default();
            row.tests += 1;
            row.failed += usize::from(case.outcome == Outcome::Failed);
            parent = Some(at);
        }
        let row = Row {
            key: format!("{}\u{1f}\u{1f}{}", key_of(&case.path), case.name),
            depth: case.path.len(),
            name: case.name.clone(),
            outcome: case.outcome,
            seconds: case.seconds.unwrap_or_default(),
            tests: 1,
            failed: usize::from(case.outcome == Outcome::Failed),
            case: Some(index),
            open: false,
        };
        attach(&mut nodes, parent, row);
    }
    let mut flat = Vec::new();
    top.reverse();
    let mut left = top;
    while let Some(at) = left.pop() {
        let (mut row, inner) = std::mem::replace(
            &mut nodes[at],
            (
                Row {
                    key: String::new(),
                    depth: 0,
                    name: String::new(),
                    outcome: Outcome::Passed,
                    seconds: 0.,
                    tests: 0,
                    failed: 0,
                    case: None,
                    open: false,
                },
                vec![],
            ),
        );
        row.open = row.case.is_none() && (few || row.failed > 0) != turned.contains(&row.key);
        if row.open {
            left.extend(inner.into_iter().rev());
        }
        flat.push(row);
    }
    flat
}

fn took(seconds: f64) -> String {
    match seconds {
        s if s < 0.0005 => String::new(),
        s if s < 1. => format!("{:.0} ms", s * 1000.),
        s if s < 60. => format!("{s:.1} s"),
        s => format!("{:.0} min {:.0} s", (s / 60.).floor(), s % 60.),
    }
}

/// What an agent is asked to do about tests that failed.
fn task(command: &str, bad: &[&Case]) -> String {
    let one = again(command, bad).unwrap_or_else(|| command.to_owned());
    let mut text = match bad.len() {
        1 => "A test fails. Find out why and fix the cause, not the test, unless the test is wrong.\n".to_owned(),
        n => format!("{n} tests fail. Find out why and fix the causes, not the tests, unless a test is wrong.\n"),
    };
    text += &format!("\nRun it with: `{one}`\n");
    for case in bad.iter().take(MOST_FOR_AGENT) {
        let said = debil_core::process::ends_of(case.said.trim(), 2500);
        // What a test printed must not end the block early.
        let fence = "`".repeat(3 + said.split(|c| c != '`').map(str::len).max().unwrap_or(0).saturating_sub(2));
        text += &format!("\n{}\n{fence}\n{said}\n{fence}\n", case.id);
    }
    if bad.len() > MOST_FOR_AGENT {
        text += &format!("\nAnd {} more.\n", bad.len() - MOST_FOR_AGENT);
    }
    text
}

pub struct TestPanel {
    model: Entity<Model>,
    hub: Arc<Hub>,
    folder: Option<PathBuf>,
    ask: Ask,
    to_chat: ToChat,
    look: Look,
    rows: Vec<Row>,
    turned: HashSet<String>,
    bad_only: bool,
    picked: Option<String>,
    command: Entity<InputState>,
    targets: Vec<Target>,
    word: Entity<InputState>,
    output: Entity<Terminal>,
    /// The run and how much of what it printed is shown.
    seen: (u64, u64),
    _all: Task<()>,
    _watch: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl TestPanel {
    pub fn new(
        model: Entity<Model>,
        ask: Ask,
        to_chat: ToChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hub = model.read(cx).tests.clone();
        let mut line = |hint: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let command = line("Such as pytest tests, or go test ./...");
        let word = line("Filter");
        let subscriptions = vec![
            cx.subscribe_in(&command, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.start(window, cx);
                }
            }),
            cx.subscribe(&word, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.arrange(cx);
                }
            }),
        ];
        let mut changes = hub.watch();
        let watch = cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(PACE).await;
            }
        });
        let output = {
            let (model, to_chat) = (model.clone(), to_chat.clone());
            cx.new(|cx| Terminal::still(PathBuf::new(), model, to_chat, cx))
        };
        Self {
            model,
            hub,
            folder: None,
            ask,
            to_chat,
            look: Look::default(),
            rows: vec![],
            turned: HashSet::new(),
            bad_only: false,
            picked: None,
            command,
            targets: vec![],
            word,
            output,
            seen: (0, 0),
            _all: Task::ready(()),
            _watch: watch,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_folder(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.folder.as_ref() == Some(&folder) {
            return;
        }
        self.folder = Some(folder.clone());
        (self.picked, self.seen) = (None, (0, 0));
        self.output.update(cx, |output, _| output.clear());
        self.turned.clear();
        self.refresh(cx);
        let known = self.look.command.clone();
        self.set_command(known.clone(), window, cx);
        let found = cx.background_spawn(async move { all(&folder) });
        let place = self.folder.clone();
        self._all = cx.spawn_in(window, async move |this, cx| {
            let found = found.await.into_iter().next().unwrap_or_default();
            let _ = this.update_in(cx, |this, window, cx| {
                if this.folder == place && known.is_empty() && this.command.read(cx).value().is_empty() {
                    this.set_command(found, window, cx);
                }
            });
        });
    }

    pub fn set_targets(&mut self, targets: &[Target]) {
        self.targets = targets.iter().filter(|target| target.name.starts_with("Test")).cloned().collect();
    }

    pub fn set_command(&mut self, command: String, window: &mut Window, cx: &mut Context<Self>) {
        self.command.update(cx, |input, cx| input.set_value(command, window, cx));
    }

    pub fn last(&self, command: &str) -> Option<Outcome> {
        self.hub.last(self.folder.as_deref()?, command)
    }

    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = self.command.read(cx).value().trim().to_owned();
        if command.is_empty() {
            self.command.focus_handle(cx).focus(window, cx);
            return self.say("Type which tests to run, such as pytest tests.", cx);
        }
        self.ask_for(command, window, cx);
    }

    fn ask_for(&mut self, command: String, window: &mut Window, cx: &mut Context<Self>) {
        (self.ask.clone())(Wish::Test(command), window, cx);
    }

    /// The files are saved by now.
    pub fn run(&mut self, command: String, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        self.picked = None;
        let hub = self.hub.clone();
        let done = self.model.read(cx).runtime.run(move || async move {
            tokio::task::spawn_blocking(move || hub.run(&folder, &command)).await
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Err(error))) = done.await {
                let _ = this.update(cx, |this, cx| this.say(format!("{error:#}"), cx));
            }
        })
        .detach();
    }

    fn stop(&self) {
        if let Some(folder) = &self.folder {
            self.hub.stop(folder);
        }
    }

    fn say(&self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = crate::model::sentence(&text.into());
        self.model.update(cx, |model, cx| model.message(Level::Warning, text, cx));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        self.look = self.hub.look(&folder);
        if self.look.number != self.seen.0 {
            (self.seen, self.picked) = ((self.look.number, 0), None);
            self.turned.clear();
            self.output.update(cx, |output, _| output.clear());
        }
        if self.picked.is_none() {
            let (seen, news) = self.hub.news(&folder, self.seen.1);
            self.seen.1 = seen;
            if !news.is_empty() {
                self.show(&String::from_utf8_lossy(&news), cx);
            }
        }
        self.arrange(cx);
    }

    fn show(&mut self, text: &str, cx: &mut Context<Self>) {
        self.output.update(cx, |output, cx| {
            output.feed(text);
            cx.notify();
        });
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let word = self.word.read(cx).value();
        self.rows = rows(&self.look.cases, self.bad_only, word.trim(), &self.turned);
        cx.notify();
    }

    fn pick(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        self.picked = key;
        self.output.update(cx, |output, _| output.clear());
        let row = self.picked.as_ref().and_then(|key| self.rows.iter().find(|row| row.key == *key));
        match row.map(|row| row.case) {
            Some(Some(case)) => {
                let case = &self.look.cases[case];
                let text = match (case.said.is_empty(), case.outcome) {
                    (false, _) => case.said.clone(),
                    (_, Outcome::Passed) => "Passed. It printed nothing.".into(),
                    (_, Outcome::Skipped) => "Skipped.".into(),
                    _ => "Failed. It did not say why. Look at the whole output.".into(),
                };
                self.show(&text, cx);
            }
            Some(None) => {
                let inside: Vec<_> = self.within(self.picked.as_deref().unwrap_or_default());
                let bad = inside.iter().filter(|case| case.outcome == Outcome::Failed);
                let text: Vec<_> = bad.map(|case| format!("\x1b[1m{}\x1b[22m\n{}\n", case.name, case.said)).collect();
                let text = if text.is_empty() { "Nothing failed here.".into() } else { text.join("\n") };
                self.show(&text, cx);
            }
            None => {
                self.picked = None;
                self.seen.1 = 0;
                self.refresh(cx);
            }
        }
        cx.notify();
    }

    fn within(&self, key: &str) -> Vec<&Case> {
        self.look.cases.iter().filter(|case| holds(key, case)).collect()
    }

    fn of_row(&self, row: &Row) -> Vec<&Case> {
        match row.case {
            Some(case) => self.look.cases.get(case).into_iter().collect(),
            None => self.within(&row.key),
        }
    }

    fn failed(&self) -> Vec<&Case> {
        self.look.cases.iter().filter(|case| case.outcome == Outcome::Failed).collect()
    }

    fn again(&mut self, row: Option<&Row>, window: &mut Window, cx: &mut Context<Self>) {
        let cases = row.map_or_else(|| self.failed(), |row| self.of_row(row));
        if let Some(command) = again(&self.look.command, &cases) {
            self.ask_for(command, window, cx);
        }
    }

    fn fix(&self, bad: &[&Case], window: &mut Window, cx: &mut Context<Self>) {
        let text = task(&self.look.command, bad);
        let to_chat = self.to_chat.clone();
        window.defer(cx, move |window, cx| to_chat(text, window, cx));
    }

    fn go_to(&self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.of_row(row).first().and_then(|case| case.place.clone());
        if let Some((path, line)) = place {
            (self.ask.clone())(Wish::Show(path, line), window, cx);
        }
    }

    /// Steps to the next one that failed.
    fn turn(&mut self, on: bool, cx: &mut Context<Self>) {
        let bad: Vec<_> = self.rows.iter().filter(|r| r.case.is_some() && r.failed > 0).map(|r| r.key.clone()).collect();
        let now = bad.iter().position(|key| Some(key) == self.picked.as_ref());
        let next = match (now, on) {
            (None, _) => 0,
            (Some(at), true) => (at + 1) % bad.len(),
            (Some(at), false) => (at + bad.len() - 1) % bad.len(),
        };
        if let Some(key) = bad.get(next) {
            self.pick(Some(key.clone()), cx);
        }
    }

    // ---- How it looks ----

    /// What stands in the bar beside the tabs.
    pub fn controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let (on, bad) = (self.look.running, self.look.count(Outcome::Failed));
        let button = |id: &'static str, icon: IconName, tip: &'static str| {
            quiet(id, cx).small().icon(icon).tooltip(tip)
        };
        h_flex()
            .flex_none()
            .gap(px(2.))
            .child(match on {
                false => button("run-tests", IconName::Play, "Run the tests")
                    .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                true => button("stop-tests", IconName::Square, "Stop")
                    .on_click(cx.listener(|this, _, _, _| this.stop())),
            })
            .child(
                button("run-failed", IconName::RotateCcw, "Run those that failed again")
                    .disabled(on || bad == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.again(None, window, cx))),
            )
            .child(
                button("only-failed", IconName::Funnel, "Show only what failed")
                    .selected(self.bad_only)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bad_only = !this.bad_only;
                        this.arrange(cx);
                    })),
            )
            .child(
                button("failed-before", IconName::ArrowUp, "The failed one before")
                    .disabled(bad == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.turn(false, cx))),
            )
            .child(
                button("failed-next", IconName::ArrowDown, "The next failed one")
                    .disabled(bad == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.turn(true, cx))),
            )
            .child(
                quiet("fix-tests", cx)
                    .small()
                    .icon(IconName::Sparkles)
                    .label("Fix")
                    .tooltip("Ask the agent about those that failed")
                    .disabled(on || bad == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.fix(&this.failed(), window, cx))),
            )
            .into_any_element()
    }

    fn state_text(&self) -> Option<String> {
        let look = &self.look;
        if look.number == 0 {
            return None;
        }
        let part = |outcome, word: &str| match look.count(outcome) {
            0 => None,
            n => Some(format!("{n} {word}")),
        };
        let parts = [
            part(Outcome::Failed, "failed"),
            part(Outcome::Passed, "passed"),
            part(Outcome::Skipped, "skipped"),
        ];
        let mut text = parts.into_iter().flatten().collect::<Vec<_>>().join(", ");
        if look.running {
            text = if text.is_empty() { "Running".into() } else { format!("Running: {text}") };
        } else if look.seconds > 0. {
            text = if text.is_empty() { "No tests".into() } else { text };
            text += &format!(" in {}", took(look.seconds));
        }
        Some(text)
    }

    pub fn state(&self, cx: &App) -> Option<AnyElement> {
        let p = palette(cx);
        let text = self.state_text()?;
        let color = match (self.look.count(Outcome::Failed), self.look.running, self.look.cases.is_empty()) {
            (1.., ..) => p.red,
            (_, false, false) => p.green,
            _ => p.soft,
        };
        Some(
            h_flex()
                .id("tests-state")
                .min_w_0()
                .gap_2()
                .text_size(scaled(12.))
                .text_color(color)
                .role(Role::Status)
                .aria_label(text.clone())
                .when(self.look.running, |this| this.child(busy(px(12.), p.soft)))
                .child(div().min_w_0().truncate().child(text))
                .into_any_element(),
        )
    }

    pub fn what(&self, cx: &mut Context<Self>) -> AnyElement {
        let (targets, view, folder) = (self.targets.clone(), cx.weak_entity(), self.folder.clone());
        let picks = quiet("test-targets", cx)
            .small()
            .icon(IconName::ChevronDown)
            .tooltip("Which tests")
            .dropdown_menu(move |mut menu, _, _| {
                let every = folder.as_deref().map(all).unwrap_or_default().into_iter();
                let every = every.map(|command| Target { name: format!("All tests, {command}"), command });
                for target in every.chain(targets.iter().cloned()) {
                    let (view, command) = (view.clone(), target.command.clone());
                    menu = menu.item(PopupMenuItem::new(visible(&target.name)).on_click(
                        move |_, window, cx| {
                            let command = command.clone();
                            let _ = view.update(cx, |this, cx| {
                                this.set_command(command, window, cx);
                                this.start(window, cx);
                            });
                        },
                    ));
                }
                menu.scrollable(true).max_h(px(420.))
            });
        h_flex()
            .flex_shrink(1.)
            .w(px(280.))
            .min_w(px(90.))
            .gap(px(2.))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.command)
                        .xsmall()
                        .font_family(cx.theme().mono_font_family.clone())
                        .aria_label("Which tests to run"),
                ),
            )
            .child(picks)
            .into_any_element()
    }

    fn row_menu(menu: PopupMenu, view: &WeakEntity<Self>, row: &Row, cx: &App) -> PopupMenu {
        let Some(this) = view.upgrade() else { return menu };
        let this = this.read(cx);
        let cases = this.of_row(row);
        let command = again(&this.look.command, &cases);
        let folder = this.folder.clone().unwrap_or_default();
        let debug = command.clone().filter(|command| row.case.is_some() && plan::read(command, &folder).is_ok());
        let has_place = cases.first().is_some_and(|case| case.place.is_some());
        let act = |label: &str, run: fn(&mut Self, &Row, &mut Window, &mut Context<Self>)| {
            let (view, row) = (view.clone(), row.clone());
            PopupMenuItem::new(label.to_owned()).on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| run(this, &row, window, cx));
            })
        };
        let ask = this.ask.clone();
        let copy = |label: &str, text: String| {
            PopupMenuItem::new(label.to_owned())
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
        };
        menu.item(
            act("Run", |this, row, window, cx| this.again(Some(row), window, cx))
                .disabled(this.look.running || command.is_none()),
        )
        .item(PopupMenuItem::new("Debug").disabled(debug.is_none()).on_click(move |_, window, cx| {
            ask(Wish::Debug(debug.clone().unwrap_or_default()), window, cx)
        }))
        .item(act("Go to the code", |this, row, window, cx| this.go_to(row, window, cx)).disabled(!has_place))
        .separator()
        .item(
            act("Ask the agent to fix it", |this, row, window, cx| {
                let bad: Vec<_> =
                    this.of_row(row).into_iter().filter(|case| case.outcome == Outcome::Failed).collect();
                this.fix(&bad, window, cx)
            })
            .disabled(row.failed == 0),
        )
        .separator()
        .item(copy("Copy the name", cases.first().filter(|_| row.case.is_some()).map_or(row.name.clone(), |c| c.id.clone())))
        .item(copy("Copy the command", command.unwrap_or_default()))
        .item(copy(
            "Copy the output",
            cases.iter().map(|case| case.said.as_str()).filter(|said| !said.is_empty()).collect::<Vec<_>>().join("\n\n"),
        ))
    }

    fn row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let row = self.rows[index].clone();
        let picked = self.picked.as_ref() == Some(&row.key);
        let (icon, color, word) = match row.outcome {
            Outcome::Failed => (IconName::CircleX, p.red, "failed"),
            Outcome::Passed => (IconName::CircleCheck, p.green, "passed"),
            Outcome::Skipped => (IconName::CircleMinus, p.faint, "skipped"),
        };
        let name = visible(&row.name);
        let aside = match row.case {
            None if row.failed > 0 => format!("{} of {} failed", row.failed, row.tests),
            None => format!("{}", row.tests),
            Some(_) => took(row.seconds),
        };
        let menu = (cx.weak_entity(), row.clone());
        h_flex()
            .id(("test-row", index))
            .w_full()
            .h(px(24.))
            .pr_2()
            .pl(px(8.) + px(14.) * row.depth as f32)
            .gap_1p5()
            .text_size(scaled(12.5))
            .role(Role::TreeItem)
            .aria_label(format!("{name}, {word}"))
            .hover(|style| style.bg(p.fill))
            .when(picked, |this| this.bg(p.chosen))
            .child(div().flex_none().w(px(12.)).when(row.case.is_none(), |this| {
                let icon = if row.open { IconName::ChevronDown } else { IconName::ChevronRight };
                this.child(Icon::new(icon).xsmall().text_color(p.faint))
            }))
            .child(Icon::new(icon).xsmall().text_color(color))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(div().flex_none().text_size(scaled(11.5)).text_color(p.faint).child(aside))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 && row.case.is_some() {
                    return this.go_to(&row, window, cx);
                }
                this.pick(Some(row.key.clone()), cx);
                if row.case.is_none() {
                    if !this.turned.remove(&row.key) {
                        this.turned.insert(row.key.clone());
                    }
                    this.arrange(cx);
                }
            }))
            .context_menu(move |list, _, cx| Self::row_menu(list, &menu.0, &menu.1, cx))
            .into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let note = match (&self.look, self.rows.is_empty()) {
            (_, false) => None,
            (look, _) if look.running && look.cases.is_empty() => Some("The results appear here."),
            (look, _) if look.number == 0 => Some("Run the tests of the project, or a single one with Run above its name in the code."),
            (look, _) if look.cases.is_empty() => Some("No test ran."),
            _ => Some("No test fits the filter."),
        };
        v_flex()
            .size_full()
            .child(
                div().flex_none().w_full().px_2().py_1().border_b_1().border_color(p.line).child(
                    Input::new(&self.word)
                        .xsmall()
                        .appearance(false)
                        .prefix(Icon::new(IconName::Search).xsmall().text_color(p.faint))
                        .aria_label("Filter the tests"),
                ),
            )
            .children(note.map(|note| {
                div().px_3().py_2().text_size(scaled(12.)).text_color(p.faint).child(note)
            }))
            .child(
                uniform_list(
                    "test-rows",
                    self.rows.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range.map(|index| this.row(index, cx)).collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0()
                .w_full(),
            )
            .into_any_element()
    }

    fn printed(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let picked = self.picked.as_ref().and_then(|key| self.rows.iter().find(|row| row.key == *key));
        let place = picked.and_then(|row| self.look.cases.get(row.case?)?.place.clone());
        let short = |path: &Path| {
            let own = self.folder.as_deref().and_then(|folder| path.strip_prefix(folder).ok());
            visible(&own.unwrap_or(path).to_string_lossy())
        };
        v_flex()
            .size_full()
            .border_l_1()
            .border_color(p.line)
            .children(picked.map(|row| {
                h_flex()
                    .flex_none()
                    .w_full()
                    .h(px(28.))
                    .px_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.line)
                    .text_size(scaled(12.))
                    .child(div().min_w_0().truncate().font_medium().child(visible(&row.name)))
                    .children(place.map(|(path, line)| {
                        crate::ui::link("test-place", format!("{}:{line}", short(&path)), cx).on_click(
                            cx.listener(move |this, _, window, cx| {
                                (this.ask.clone())(Wish::Show(path.clone(), line), window, cx)
                            }),
                        )
                    }))
                    .child(div().flex_1())
                    .child(
                        crate::ui::link("whole-output", "The whole output", cx)
                            .on_click(cx.listener(|this, _, _, cx| this.pick(None, cx))),
                    )
            }))
            .child(div().flex_1().min_h_0().child(self.output.clone()))
            .into_any_element()
    }
}

impl Render for TestPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let error = self.look.error.as_deref().map(crate::model::sentence);
        v_flex()
            .size_full()
            .children(error.map(|error| {
                div()
                    .id("tests-error")
                    .flex_none()
                    .px_3()
                    .py_1()
                    .bg(p.removed)
                    .text_size(scaled(12.))
                    .role(Role::Alert)
                    .aria_label(visible(&error))
                    .child(visible(&error))
            }))
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("test-columns")
                        .child(
                            resizable_panel()
                                .size(px(380.))
                                .size_range(px(180.)..px(1200.))
                                .child(self.list(cx)),
                        )
                        .child(resizable_panel().size_range(px(160.)..px(4000.)).child(self.printed(cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(path: &[&str], name: &str, outcome: Outcome) -> Case {
        Case {
            id: format!("{}::{name}", path.join("::")),
            path: path.iter().map(|part| part.to_string()).collect(),
            name: name.into(),
            outcome,
            seconds: Some(0.5),
            said: "said ``` this".into(),
            place: None,
        }
    }

    #[::core::prelude::v1::test]
    fn tests_make_a_tree() {
        let cases = [
            case(&["a.py", "One"], "x", Outcome::Passed),
            case(&["b.py"], "y", Outcome::Skipped),
            case(&["a.py", "One"], "z", Outcome::Failed),
        ];
        let show = |bad: bool, word: &str, turned: &HashSet<String>| {
            let rows = rows(&cases, bad, word, turned);
            rows.iter().map(|r| format!("{}{}", " ".repeat(r.depth), r.name)).collect::<Vec<_>>()
        };
        let none = HashSet::new();
        assert_eq!(show(false, "", &none), ["a.py", " One", "  x", "  z", "b.py", " y"]);
        assert_eq!(show(true, "", &none), ["a.py", " One", "  z"]);
        assert_eq!(show(false, "Y", &none), ["a.py", " One", "  x", "  z", "b.py", " y"], "all are in .py");
        assert_eq!(show(false, "b.p", &none), ["b.py", " y"]);
        let turned = HashSet::from(["a.py".to_owned()]);
        assert_eq!(show(false, "", &turned), ["a.py", "b.py", " y"]);
        let all = rows(&cases, false, "", &none);
        assert_eq!((all[0].outcome, all[0].failed, all[0].tests, all[0].seconds), (Outcome::Failed, 1, 2, 1.));
        assert!(holds("a.py", &cases[0]) && !holds("a.p", &cases[0]));
    }

    #[::core::prelude::v1::test]
    fn the_agent_gets_the_command_and_the_output() {
        let bad = case(&["a.py"], "x", Outcome::Failed);
        let text = task("pytest", &[&bad]);
        assert!(text.contains("python -m pytest a.py::x"), "{text}");
        assert!(text.contains("\n````\nsaid ``` this\n````\n"), "{text}");
    }
}
