//! The pull request of a session: its checks and comments, and opening one.

use crate::model::{Fetch, Model, ModelEvent};
use crate::question::{Question, prompt_text};
use crate::session_view::SessionView;
use crate::shell::agree;
use crate::theme::palette;
use crate::ui::*;
use debil_core::assist;
use debil_core::event::{Level, Prompt};
use debil_core::git;
use debil_core::pull::{self, Brief, Check, Kind, Login, Outcome, Pull, Remark, Site, State};
use debil_core::server::Do;
use debil_core::session::{When, slug, slug_with};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Checks take minutes, and the service counts requests.
const POLL: Duration = Duration::from_secs(45);

/// What is known about a branch without a pull request.
#[derive(Clone, Default)]
struct Branch {
    name: Option<String>,
    /// The branch everybody works from, if it is known.
    main: Option<String>,
    commits: String,
    dirty: usize,
}

pub struct PullView {
    id: String,
    model: Entity<Model>,
    session: WeakEntity<SessionView>,
    sign_in: Option<SignIn>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    base: Entity<InputState>,
    branch: Branch,
    /// Makes the name of a new branch unique.
    ending: String,
    draft: bool,
    writing: bool,
    /// Something is being sent to the service.
    busy: bool,
    /// Why the last thing that was sent did not work. Stays until the next try.
    failed: Option<String>,
    show_resolved: bool,
    /// The form for another one is open, after the last one was merged or closed.
    another: bool,
    /// It was drawn since this was set to false.
    drawn: bool,
    /// There may be news to ask for when it is drawn.
    stale: bool,
    _read: Task<()>,
    /// The others of the project, while they are looked at.
    others: Option<Others>,
    _others: Task<()>,
    _poll: Task<()>,
    _subscriptions: Vec<Subscription>,
}

pub fn state_look(state: State, failing: bool, cx: &App) -> (IconName, &'static str, Hsla) {
    let p = palette(cx);
    let purple = hsla(0.74, 0.6, 0.55, 1.);
    match state {
        State::Open if failing => (IconName::GitPullRequest, "Checks failed", p.red),
        State::Open => (IconName::GitPullRequest, "Open", p.green),
        State::Draft => (IconName::GitPullRequestDraft, "Draft", p.soft),
        State::Merged => (IconName::GitMerge, "Merged", purple),
        State::Closed => (IconName::GitPullRequestClosed, "Closed", p.red),
    }
}

/// What the agent gets to read about a comment.
fn quoted(remark: &Remark) -> String {
    let place = match &remark.place {
        Some((path, Some(line))) => format!(" on {path}:{line}"),
        Some((path, None)) => format!(" on {path}"),
        None => String::new(),
    };
    let text = remark.text.replace('\n', "\n> ");
    format!("{}{place}:\n> {text}", remark.author)
}

/// Asks the agent to deal with comments.
pub fn address(remarks: &[Remark], id: &str, model: &Entity<Model>, cx: &mut App) {
    let text = match remarks {
        [one] => format!("Address the review comment of {}", one.author),
        all => format!("Address the {} open review comments", all.len()),
    };
    let quotes: Vec<String> = remarks.iter().map(quoted).collect();
    let context = format!(
        "\n\nThese are comments of reviewers on the pull request. Change the code where they are \
         right, and say where you disagree and why.\n\n{}",
        quotes.join("\n\n")
    );
    let prompt = Prompt {
        text,
        context,
        ..Prompt::default()
    };
    model.update(cx, |model, cx| model.submit(id, prompt, When::Next, cx));
}

/// A comment on a pull request, with all that can be done about it.
pub fn remark_card(
    name: ElementId,
    remark: &Remark,
    id: &str,
    model: &Entity<Model>,
    session: &WeakEntity<SessionView>,
    cx: &App,
) -> AnyElement {
    let p = palette(cx);
    let busy = model.read(cx).pulls_busy.contains_key(id);
    let place = remark.place.as_ref().map(|(path, line)| match line {
        Some(line) => format!("{path}:{line}"),
        None => path.clone(),
    });
    let part = |what: &'static str| ElementId::NamedChild(Arc::new(name.clone()), what.into());
    let to_agent = {
        let (one, id, model) = (remark.clone(), id.to_owned(), model.clone());
        Button::new(part("address"))
            .xsmall()
            .outline()
            .label("Send to agent")
            .on_click(move |_, _, cx| address(std::slice::from_ref(&one), &id, &model, cx))
    };
    let reply = remark.thread.clone().map(|thread| {
        let (id, model, author) = (id.to_owned(), model.clone(), remark.author.clone());
        quiet(part("reply"), cx)
            .xsmall()
            .label("Answer")
            .disabled(busy)
            .on_click(move |_, window, cx| {
                let (id, model, thread) = (id.clone(), model.clone(), thread.clone());
                let title = format!("Answer {author}");
                prompt_text(
                    title,
                    "Everybody who can see the pull request can read it",
                    "Send",
                    String::new(),
                    window,
                    cx,
                    move |text, _, cx| {
                        let thread = thread.clone();
                        model.update(cx, |model, cx| {
                            let work = move |dir: &Path, pull: &Pull| {
                                pull::reply(dir, pull, &thread, &text)
                            };
                            model.change_pull(&id, work, cx)
                        })
                    },
                )
            })
    });
    let resolve = remark.thread.clone().filter(|t| t.resolvable).map(|thread| {
        let (id, model, on) = (id.to_owned(), model.clone(), !remark.resolved);
        quiet(part("resolve"), cx)
            .xsmall()
            .label(if on { "Resolve" } else { "Open again" })
            .disabled(busy)
            .on_click(move |_, _, cx| {
                let thread = thread.clone();
                model.update(cx, |model, cx| {
                    let work =
                        move |dir: &Path, pull: &Pull| pull::resolve(dir, pull, &thread, on);
                    model.change_pull(&id, work, cx)
                })
            })
    });
    let open = remark.place.clone().filter(|_| !remark.old);
    let path = div()
        .id(part("place"))
        .min_w_0()
        .truncate()
        .text_size(crate::theme::scaled(12.))
        .text_color(p.soft)
        .font_family(cx.theme().mono_font_family.clone())
        .children(place.map(|place| visible(&place)))
        .when_some(open, |this, (path, line)| {
            let (session, model, id) = (session.clone(), model.clone(), id.to_owned());
            this.hover(|style| style.text_color(p.blue))
                .on_click(move |_, window, cx| {
                    let dir = model.read(cx).session(&id).map(|s| s.meta.cwd.clone());
                    let Some(dir) = dir else { return };
                    let root = cx.background_spawn(async move { git::root(&dir).unwrap_or(dir) });
                    let (session, path) = (session.clone(), path.clone());
                    window
                        .spawn(cx, async move |cx| {
                            let file = root.await.join(&path);
                            let _ = session.update_in(cx, |session, window, cx| {
                                session.open_file(&file, line.map(|n| n as u32), window, cx)
                            });
                        })
                        .detach();
                })
        });
    let url = remark.url.clone();
    card(cx)
        .p_3()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .font_medium()
                        .child(visible(&remark.author)),
                )
                .child(path)
                .child(div().flex_1())
                .when(remark.resolved, |this| {
                    this.child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(p.faint)
                            .child("Resolved"),
                    )
                })
                .when(is_web_link(&url), |this| {
                    this.child(
                        quiet(part("link"), cx)
                            .xsmall()
                            .icon(IconName::ExternalLink)
                            .tooltip("Open in the web browser")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                }),
        )
        .child(markdown(part("text"), remark.text.clone()))
        .child(
            h_flex()
                .gap_1()
                .child(to_agent)
                .children(reply)
                .children(resolve),
        )
        .into_any_element()
}

/// What to sign in with where the pull requests cannot be read.
struct SignIn {
    site: Site,
    kind: Kind,
    address: Entity<InputState>,
    token: Entity<InputState>,
    busy: bool,
    error: Option<String>,
    _entered: [Subscription; 2],
}

enum Others {
    Loading,
    Done(Vec<Brief>),
    Failed(String),
}

pub enum PullEvent {
    /// The person wants to see the changes with the comments.
    ShowChanges,
}

impl EventEmitter<PullEvent> for PullView {}

impl PullView {
    pub fn new(
        id: String,
        model: Entity<Model>,
        session: WeakEntity<SessionView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title"));
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(5, 14)
                .placeholder("Description")
        });
        let base = cx.new(|cx| InputState::new(window, cx).placeholder("main"));
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe_in(&model, window, |this, _, event, window, cx| match event {
                // The agent may have committed, pushed or opened one itself.
                ModelEvent::Attention(id) | ModelEvent::Halted(id) if *id == this.id => {
                    this.stale = true;
                    cx.notify();
                }
                // A person may have committed.
                ModelEvent::Files(id) if *id == this.id && this.drawn => {
                    this.read_branch(window, cx)
                }
                _ => {}
            }),
            cx.subscribe_in(&base, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.read_branch(window, cx);
                }
            }),
        ];
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                // Only what is on screen is drawn again, and only that is worth asking for.
                let asked = this.update(cx, |this: &mut Self, cx| {
                    this.drawn = false;
                    cx.notify();
                });
                if asked.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let alive = this.update(cx, |this: &mut Self, cx| {
                    if this.drawn && this.pull(cx).is_some_and(|p| p.open()) {
                        this.refresh(cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        Self {
            id,
            model,
            session,
            sign_in: None,
            title,
            body,
            base,
            branch: Branch::default(),
            ending: slug(""),
            draft: false,
            writing: false,
            busy: false,
            failed: None,
            show_resolved: false,
            another: false,
            drawn: false,
            stale: false,
            _read: Task::ready(()),
            others: None,
            _others: Task::ready(()),
            _poll: poll,
            _subscriptions: subscriptions,
        }
    }

    fn dir(&self, cx: &App) -> Option<PathBuf> {
        let session = self.model.read(cx).session(&self.id)?;
        Some(session.meta.cwd.clone())
    }

    fn pull<'a>(&self, cx: &'a App) -> Option<&'a Pull> {
        match self.model.read(cx).pulls.get(&self.id)? {
            Fetch::Done(pull) => pull.as_ref(),
            _ => None,
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let id = self.id.clone();
        self.model.update(cx, |model, cx| model.load_pull(&id, cx));
    }

    /// Fills the form for a new pull request with what git knows.
    pub fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh(cx);
        self.read_branch(window, cx);
    }

    fn read_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.dir(cx) else { return };
        let typed = self.base.read(cx).value().trim().to_owned();
        let work = async move {
            let main = pull::default_branch(&dir);
            let base = match typed.is_empty() {
                true => main.clone().unwrap_or_else(|| "main".into()),
                false => typed,
            };
            let branch = Branch {
                name: git::branch(&dir),
                commits: known_commits(&dir, &base).unwrap_or_default().0,
                dirty: git::dirty_files(&dir).unwrap_or(0),
                main,
            };
            (base, branch)
        };
        // An earlier answer would be for another branch.
        self._read = cx.spawn_in(window, async move |this, cx| {
            // While somebody types, only what they end with is looked up.
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let (base, branch) = cx.background_spawn(work).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let first = branch
                    .commits
                    .lines()
                    .next()
                    .map(|l| l.trim_start_matches("- "));
                if this.title.read(cx).value().is_empty()
                    && let Some(first) = first
                {
                    let first = first.to_owned();
                    this.title
                        .update(cx, |input, cx| input.set_value(first, window, cx));
                }
                let typing = this.base.focus_handle(cx).is_focused(window);
                if this.base.read(cx).value().is_empty() && !typing {
                    this.base
                        .update(cx, |input, cx| input.set_value(base, window, cx));
                }
                this.branch = branch;
                cx.notify();
            });
        });
    }

    /// Lets a small model write title and description.
    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.dir(cx) else { return };
        let base = self.base.read(cx).value().trim().to_owned();
        self.writing = true;
        let id = self.id.clone();
        let (old_title, old_body) = (self.title.read(cx).value(), self.body.read(cx).value());
        let read = cx.background_spawn({
            let dir = dir.clone();
            async move { known_commits(&dir, &base) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = read.await;
            let answer = this.update(cx, |this, cx| {
                let (commits, diff) = match found {
                    Ok(found) => found,
                    Err(error) => return Task::ready(Err(format!("{error:#}"))),
                };
                this.model.update(cx, |model, cx| {
                    let agent = model.session(&id).map(|s| s.meta.agent.clone());
                    let prompt = assist::pull_request(&commits, &diff);
                    model.assist(&dir, agent.as_deref(), prompt, cx)
                })
            });
            let Ok(answer) = answer else { return };
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.writing = false;
                match answer {
                    Ok(text) => {
                        let text = assist::unfence(&text);
                        let (title, body) = text.split_once('\n').unwrap_or((&text, ""));
                        let title = title.trim_start_matches('#').trim().to_owned();
                        let body = body.trim().to_owned();
                        // What was typed meanwhile stays.
                        if this.title.read(cx).value() == old_title {
                            this.title
                                .update(cx, |input, cx| input.set_value(title, window, cx));
                        }
                        if this.body.read(cx).value() == old_body {
                            this.body
                                .update(cx, |input, cx| input.set_value(body, window, cx));
                        }
                    }
                    Err(error) => this.message(Level::Error, error, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn message(&self, level: Level, text: impl Into<String>, cx: &mut Context<Self>) {
        self.model
            .update(cx, |model, cx| model.message(level, text, cx));
    }

    /// Changes something on the service, then looks again.
    fn act(
        &mut self,
        work: impl FnOnce(PathBuf) -> anyhow::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(dir) = self.dir(cx) else { return };
        self.busy = true;
        self.failed = None;
        let work = cx.background_spawn(async move { work(dir) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => {
                        this.another = false;
                        this.others = None;
                        let id = this.id.clone();
                        this.model.read(cx).to(&id, Do::Count);
                    }
                    Err(error) => this.failed = Some(format!("{error:#}")),
                }
                // Part of it may be done: the branch is there, but nobody may open anything.
                this.stale = true;
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn new_branch(&self, cx: &App) -> String {
        let base = self.base.read(cx).value().trim().to_owned();
        match &self.branch.name {
            // Everybody works from the main branch, so nothing is pushed there.
            Some(name) if *name != base && self.branch.main.as_ref() != Some(name) => name.clone(),
            _ => slug_with(&self.title.read(cx).value(), &self.ending),
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let new = pull::New {
            title: self.title.read(cx).value().trim().to_owned(),
            body: self.body.read(cx).value().trim().to_owned(),
            base: self.base.read(cx).value().trim().to_owned(),
            branch: self.new_branch(cx),
            from: self.branch.name.clone(),
            draft: self.draft,
        };
        self.act(move |dir| pull::create(&dir, &new), cx);
    }

    /// Gets the branch of somebody's pull request into the folder.
    fn check_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        Question::new("Check out a pull request", "Its number", "Check out")
            .check(|text| match pull_number(text) {
                Some(_) => None,
                None => Some("Write its number, such as 12, or its address.".into()),
            })
            .ask(window, cx, move |text, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(number) = pull_number(&text) {
                        this.take(number, cx);
                    }
                });
            });
    }

    fn take(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(dir) = self.dir(cx) else { return };
        if let Some(text) = self.model.read(cx).busy(&self.id, &[dir]) {
            return self.message(Level::Warning, text, cx);
        }
        self.act(move |dir| pull::change(&dir, number, "checkout"), cx);
    }

    fn list_others(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.dir(cx) else { return };
        self.others = Some(Others::Loading);
        let work = cx.background_spawn(async move { pull::open(&dir) });
        self._others = cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.others = Some(match found {
                    Ok(list) => Others::Done(list),
                    Err(error) => Others::Failed(format!("{error:#}")),
                });
                cx.notify();
            });
        });
        cx.notify();
    }

    fn other(&self, brief: &Brief, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let state = if brief.draft { State::Draft } else { State::Open };
        let (icon, _, color) = state_look(state, false, cx);
        let (number, url, name) = (brief.number, brief.url.clone(), brief.head.clone());
        let now = self.branch.name.as_ref() == Some(&brief.head);
        let review = match brief.review.as_str() {
            "Approved" => Some(p.green),
            "Changes requested" => Some(p.red),
            "" => None,
            _ => Some(p.orange),
        };
        let menu_url = url.clone();
        let view = cx.weak_entity();
        h_flex()
            .id(("other-pull", number))
            .role(Role::Button)
            .aria_label(format!("{number} {}", visible(&brief.title)))
            .w_full()
            .min_h(px(44.))
            .px_3()
            .py_1p5()
            .gap_2()
            .items_start()
            .border_b_1()
            .border_color(p.line)
            .hover(|style| style.bg(p.fill))
            .when(self.busy, |this| this.opacity(0.6))
            .child(div().flex_none().pt(px(2.)).child(Icon::new(icon).small().text_color(color)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(visible(&brief.title)))
                    .child(
                        h_flex()
                            .gap_2()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(p.faint)
                            .child(div().min_w_0().truncate().child(format!(
                                "{number}, {} on {}, {}",
                                visible(&brief.author),
                                brief.day,
                                visible(&brief.head)
                            )))
                            .when(now, |this| this.child(div().flex_none().text_color(p.blue).child("Checked out")))
                            .children(review.map(|color| {
                                div().flex_none().text_color(color).child(brief.review.clone())
                            })),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.busy {
                    this.take(number, cx);
                }
            }))
            .context_menu(move |menu, _, _| {
                let (view, url, link, name) = (view.clone(), menu_url.clone(), menu_url.clone(), name.clone());
                menu.item(PopupMenuItem::new("Check out and review").on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.take(number, cx));
                }))
                .item(
                    PopupMenuItem::new("Open in the web browser")
                        .disabled(!is_web_link(&url))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
                .separator()
                .item(PopupMenuItem::new("Copy the link").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(link.clone()))
                }))
                .item(PopupMenuItem::new("Copy the branch").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(name.clone()))
                }))
            })
            .into_any_element()
    }

    fn all(&self, others: &Others, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let note = |text: String| {
            div().p_4().text_color(p.soft).child(visible(&text)).into_any_element()
        };
        let list = match others {
            Others::Loading => return note("Looking for the open pull requests…".into()),
            Others::Failed(error) => return note(crate::model::sentence(error)),
            Others::Done(list) if list.is_empty() => return note("No pull request is open.".into()),
            Others::Done(list) => list,
        };
        v_flex()
            .id("other-pulls")
            .size_full()
            .overflow_y_scroll()
            .text_size(crate::theme::scaled(13.))
            .children(list.iter().map(|brief| self.other(brief, cx)))
            .into_any_element()
    }

    fn tell(&self, text: String, context: String, cx: &mut Context<Self>) {
        let id = self.id.clone();
        let prompt = Prompt {
            text,
            context,
            ..Prompt::default()
        };
        self.model
            .update(cx, |model, cx| model.submit(&id, prompt, When::Next, cx));
    }

    /// Hands the end of a failed check's log to the agent.
    fn fix(&mut self, check: Check, cx: &mut Context<Self>) {
        let Some(dir) = self.dir(cx) else { return };
        self.busy = true;
        let work = cx.background_spawn({
            let check = check.clone();
            async move { pull::log_of(&dir, &check) }
        });
        cx.spawn(async move |this, cx| {
            let log = work.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                let context = match log {
                    Ok(log) => format!("\n\nThe log ends with:\n```\n{log}\n```"),
                    Err(error) => {
                        format!(
                            "\n\nIts log could not be read ({error:#}). See {}",
                            check.url
                        )
                    }
                };
                let text = format!("Fix the failing check “{}”", check.name);
                this.tell(text, context, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ---- Drawing ----

    /// The form follows what is known about the server.
    fn ask_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let site = self.model.read(cx).pull_sites.get(&self.id).cloned();
        let site = site.filter(|s| s.kind != Some(Kind::GitHub) && !s.host.is_empty());
        let Some(site) = site else {
            self.sign_in = None;
            return;
        };
        if self.sign_in.as_ref().is_some_and(|s| s.site == site) {
            return;
        }
        let address = site.address.clone();
        let address = cx.new(|cx| InputState::new(window, cx).default_value(address));
        let token = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Paste the token")
        });
        let entered = [&address, &token].map(|input| {
            cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.enter(cx);
                }
            })
        });
        self.sign_in = Some(SignIn {
            kind: site.kind.unwrap_or(Kind::GitLab),
            site,
            address,
            token,
            busy: false,
            error: None,
            _entered: entered,
        });
    }

    fn enter(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.sign_in.as_mut().filter(|form| !form.busy) else {
            return;
        };
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let login = Login {
            kind: form.kind,
            address: text(&form.address).trim_end_matches('/').to_owned(),
            token: Some(text(&form.token)).filter(|t| !t.is_empty()),
        };
        form.error = None;
        // Its own program keeps the sign-in.
        if form.kind != Kind::GitHub && login.token.is_none() {
            form.error = Some("Paste a token first.".into());
            return cx.notify();
        }
        form.busy = true;
        let host = form.site.host.clone();
        let done = self
            .model
            .update(cx, |model, cx| model.sign_in_forge(host, login, cx));
        cx.spawn(async move |this, cx| {
            let result = done.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = &mut this.sign_in {
                    form.busy = false;
                    form.error = result.err();
                    if form.error.is_none() {
                        this.sign_in = None;
                        this.model.update(cx, |model, _| {
                            model.pulls.remove(&this.id);
                        });
                        this.stale = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn sign_in_form(&self, form: &SignIn, reason: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let address = form.address.read(cx).value().trim().to_owned();
        let page = form.site.token_page(form.kind, &address);
        let page = page.filter(|page| is_web_link(page));
        let kinds = Kind::ALL.map(|kind| {
            quiet(kind.label(), cx)
                .small()
                .label(kind.label())
                .selected(kind == form.kind)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.sign_in {
                        form.kind = kind;
                        form.error = None;
                    }
                    cx.notify();
                }))
        });
        let label = |text: &'static str| div().text_color(p.soft).child(text);
        v_flex()
            .id("forge-sign-in")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .map(|this| {
                let title = format!("Sign in to {}", form.site.host);
                let same = reason.starts_with(&title);
                let head = if same { reason } else { &title };
                this.child(div().font_medium().child(visible(head)))
                    .when(!same, |this| this.child(div().text_color(p.soft).child(visible(reason))))
            })
            .child(h_flex().flex_wrap().gap_1().children(kinds))
            .map(|this| match form.kind {
                Kind::GitHub => this.child(
                    "GitHub works through its own program. Run `gh auth login` in a terminal, then look again.",
                ),
                _ => this
                    .child(label("Address of its web pages"))
                    .child(Input::new(&form.address).aria_label("Address"))
                    .child(label("Token"))
                    .child(Input::new(&form.token).mask_toggle().aria_label("Token"))
                    .child(label(match form.kind {
                        Kind::GitLab => "It needs the scope “api”.",
                        _ => "It needs to read and write repositories and issues, and to read the user.",
                    }))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                solid("forge-enter", cx)
                                    .label("Sign in")
                                    .loading(form.busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.enter(cx))),
                            )
                            .children(page.map(|page| {
                                quiet("forge-token", cx)
                                    .icon(IconName::ExternalLink)
                                    .label("Make a token")
                                    .on_click(move |_, _, cx| cx.open_url(&page))
                            })),
                    ),
            })
            .children(
                form.error
                    .as_ref()
                    .map(|error| div().text_color(p.red).child(visible(error))),
            )
            .into_any_element()
    }

    fn form(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let branch = self.new_branch(cx);
        let base = self.base.read(cx).value().trim().to_owned();
        let count = self.branch.commits.lines().count();
        let ready = count > 0
            && !self.busy
            && !base.is_empty()
            && !self.title.read(cx).value().trim().is_empty();
        let commits = match count {
            0 => "There are no commits to send yet. Commit in the Changes tab first.".into(),
            // Its name is made from the title.
            _ if branch == self.ending => "Give it a title.".into(),
            1 => format!("1 commit goes from {branch} into {base}."),
            n => format!("{n} commits go from {branch} into {base}."),
        };
        let left = match self.branch.dirty {
            0 => None,
            1 => Some("1 changed file is not committed and stays here.".to_string()),
            n => Some(format!(
                "{n} changed files are not committed and stay here."
            )),
        };
        v_flex()
            .id("new-pull")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .child(div().font_medium().child("Open a pull request"))
            .child(Input::new(&self.title).aria_label("Title"))
            .child(Textarea::new(&self.body).aria_label("Description"))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_none().text_color(p.soft).child("Into"))
                    .child(
                        div()
                            .w(px(160.))
                            .child(Input::new(&self.base).small().aria_label("Into branch")),
                    )
                    .child(div().flex_1())
                    .child(
                        quiet("write-pull", cx)
                            .icon(IconName::Sparkles)
                            .label("Write it for me")
                            .loading(self.writing)
                            .disabled(count == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.write(window, cx))),
                    ),
            )
            .child(
                v_flex()
                    .text_size(crate::theme::scaled(13.))
                    .text_color(p.soft)
                    .child(visible(&commits))
                    .children(left),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        solid("create-pull", cx)
                            .label("Push and open")
                            .loading(self.busy)
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                    )
                    .child(
                        Checkbox::new("draft")
                            .label("As a draft")
                            .checked(self.draft)
                            .on_change(cx.listener(|this, on: &bool, _, cx| {
                                this.draft = *on;
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        quiet("check-out", cx)
                            .label("Check out another one…")
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.check_out(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn check_row(&self, n: usize, check: &Check, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let (icon, color) = match check.outcome {
            Outcome::Failed => (IconName::CircleX, p.red),
            Outcome::Pending => (IconName::CircleDashed, p.orange),
            Outcome::Passed => (IconName::CircleCheck, p.green),
            Outcome::Skipped => (IconName::CircleSlash, p.faint),
        };
        let (url, failed) = (check.url.clone(), check.clone());
        h_flex()
            .h(px(30.))
            .gap_2()
            .child(Icon::new(icon).small().text_color(color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(visible(&check.name)),
            )
            .when(check.outcome == Outcome::Failed, |this| {
                this.child(
                    Button::new(("fix", n))
                        .xsmall()
                        .outline()
                        .label("Fix")
                        .tooltip("Sends the end of the log to the agent")
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.fix(failed.clone(), cx))),
                )
            })
            .when(is_web_link(&url), |this| {
                this.child(
                    quiet(("check-link", n), cx)
                        .xsmall()
                        .icon(IconName::ExternalLink)
                        .tooltip("Open in the web browser")
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            })
            .into_any_element()
    }

    fn overview(&self, pull: &Pull, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let (icon, state, color) = state_look(pull.state, false, cx);
        let count = |outcome| pull.checks.iter().filter(|c| c.outcome == outcome).count();
        let checks = match (
            pull.checks.len(),
            count(Outcome::Failed),
            count(Outcome::Pending),
        ) {
            (0, ..) => "No checks".to_string(),
            (all, 0, 0) => format!("All {all} checks are done"),
            (all, 0, n) => format!("{n} of {all} checks are running"),
            (all, n, _) => format!("{n} of {all} checks failed"),
        };
        let open: Vec<Remark> = pull
            .remarks
            .iter()
            .filter(|r| !r.resolved)
            .cloned()
            .collect();
        let resolved = pull.remarks.len() - open.len();
        // Only discussions of lines can be marked as resolved, so only they are "open".
        let todo: Vec<Remark> = open.iter().filter(|r| r.place.is_some()).cloned().collect();
        let shown: Vec<AnyElement> = pull
            .remarks
            .iter()
            .enumerate()
            .filter(|(_, r)| self.show_resolved || !r.resolved)
            .map(|(n, remark)| {
                let name = ElementId::from(("remark", n));
                remark_card(name, remark, &self.id, &self.model, &self.session, cx)
            })
            .collect();
        let list = (pull.checks.iter().enumerate())
            .map(|(n, check)| self.check_row(n, check, cx))
            .collect::<Vec<_>>();
        let (url, number) = (pull.url.clone(), pull.number);
        let left = match pull.unpushed {
            0 => None,
            1 => Some("1 commit is only on this computer.".to_owned()),
            n => Some(format!("{n} commits are only on this computer.")),
        };
        let badge = |text: SharedString, color: Hsla| {
            div()
                .flex_none()
                .px_2()
                .rounded(px(6.))
                .bg(p.fill)
                .text_size(crate::theme::scaled(12.))
                .text_color(color)
                .child(text)
        };
        v_flex()
            .id("pull")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(crate::theme::scaled(16.))
                            .font_medium()
                            .child(visible(&format!(
                                "{} {}{}",
                                pull.title,
                                pull.service.sign(),
                                pull.number
                            ))),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(p.soft)
                            .child(
                                h_flex()
                                    .gap_1()
                                    .text_color(color)
                                    .child(Icon::new(icon).small())
                                    .child(state),
                            )
                            .child(visible(&format!("{} into {}", pull.head, pull.base)))
                            .when(!pull.review.is_empty() && pull.open(), |this| {
                                let color = match pull.review.as_str() {
                                    "Approved" => p.green,
                                    "Changes requested" => p.red,
                                    _ => p.soft,
                                };
                                this.child(badge(pull.review.clone().into(), color))
                            })
                            .when(pull.conflicts && pull.open(), |this| {
                                this.child(badge("Has conflicts".into(), p.red))
                            }),
                    ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("pull-changes")
                            .small()
                            .outline()
                            .icon(IconName::Diff)
                            .label("Review changes")
                            .tooltip("The diff with the comments, where you can write your own")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PullEvent::ShowChanges))),
                    )
                    .child(
                        Button::new("open-pull")
                            .small()
                            .outline()
                            .icon(IconName::ExternalLink)
                            .label("Open on the web")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                    .when(pull.state == State::Draft, |this| {
                        this.child(
                            Button::new("ready")
                                .small()
                                .outline()
                                .label("Ready for review")
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.act(move |dir| pull::change(&dir, number, "ready"), cx)
                                })),
                        )
                    })
                    .when(pull.conflicts && pull.open(), |this| {
                        let base = pull.base.clone();
                        this.child(
                            Button::new("conflicts")
                                .small()
                                .outline()
                                .label("Solve conflicts")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let text = format!(
                                        "Merge the latest {base} into this branch and solve the conflicts. \
                                         Keep what both sides wanted, and run the tests."
                                    );
                                    this.tell(text, String::new(), cx)
                                })),
                        )
                    })
                    .when(pull.state == State::Open, |this| this.child(self.merge_menu(pull, cx)))
                    .when(pull.open(), |this| {
                        this.child(
                            Button::new("close-pull")
                                .small()
                                .outline()
                                .label("Close")
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.close(number, window, cx)
                                })),
                        )
                    })
                    .when(pull.state == State::Closed, |this| {
                        this.child(
                            Button::new("reopen")
                                .small()
                                .outline()
                                .label("Reopen")
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.act(move |dir| pull::change(&dir, number, "reopen"), cx)
                                })),
                        )
                    })
                    .when(!pull.open(), |this| {
                        this.child(
                            Button::new("another")
                                .small()
                                .outline()
                                .label("Open another one")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.another = true;
                                    // What the last one said is not about the next one.
                                    this.title
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                    this.body
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                    this.read_branch(window, cx);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(pull.open(), |this| {
                this.children(left.map(|text| {
                    h_flex()
                        .gap_2()
                        .text_color(p.orange)
                        .child(text)
                        .child(
                            Button::new("push")
                                .xsmall()
                                .outline()
                                .label("Push")
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.act(|dir| pull::push(&dir), cx)
                                })),
                        )
                }))
            })
            .child(
                v_flex()
                    .child(div().font_medium().child(checks))
                    .children(list),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().font_medium().child("Comments"))
                    .child(div().flex_1())
                    .child(
                        quiet("say", cx)
                            .xsmall()
                            .icon(IconName::MessageSquare)
                            .label("Write one")
                            .disabled(self.model.read(cx).pulls_busy.contains_key(&self.id))
                            .on_click(cx.listener(|this, _, window, cx| this.say(window, cx))),
                    )
                    .when(resolved > 0, |this| {
                        let label = match self.show_resolved {
                            true => "Hide resolved".to_string(),
                            false => format!("Show {resolved} resolved"),
                        };
                        this.child(quiet("resolved", cx).xsmall().label(label).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.show_resolved = !this.show_resolved;
                                cx.notify();
                            }),
                        ))
                    })
                    .when(todo.len() > 1, |this| {
                        this.child(
                            Button::new("address-all")
                                .xsmall()
                                .outline()
                                .label(format!("Send all {} open ones to agent", todo.len()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    address(&todo, &this.id, &this.model, cx)
                                })),
                        )
                    }),
            )
            .children(pull.unread.as_ref().map(|error| {
                let text = format!("The comments on lines could not be read: {error}");
                div().text_color(p.red).child(visible(&text))
            }))
            .when(shown.is_empty() && pull.unread.is_none(), |this| {
                this.child(div().text_color(p.soft).child("Nobody said anything."))
            })
            .children(shown)
            .into_any_element()
    }

    /// A comment on all of it.
    fn say(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (model, id) = (self.model.clone(), self.id.clone());
        prompt_text(
            "Comment on the pull request",
            "Everybody who can see the pull request can read it",
            "Send",
            String::new(),
            window,
            cx,
            move |text, _, cx| {
                model.update(cx, |model, cx| {
                    let work =
                        move |dir: &Path, pull: &Pull| pull::comment(dir, pull, None, &text);
                    model.change_pull(&id, work, cx)
                })
            },
        );
    }

    fn close(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        agree(
            "Close this pull request?",
            format!(
                "#{number} is closed without being merged. The branch stays, and you can open it again."
            ),
            "Close it",
            window,
            cx,
            move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.act(move |dir| pull::change(&dir, number, "close"), cx)
                });
            },
        );
    }

    fn merge_menu(&self, pull: &Pull, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        let (number, commit) = (pull.number, pull.commit.clone());
        // GitLab does what the settings of the project say.
        let rebases = pull.service != Kind::GitLab;
        let count = |outcome| pull.checks.iter().filter(|c| c.outcome == outcome).count();
        let mut text = format!(
            "#{number} goes into {} on the server, for everyone.",
            pull.base
        );
        for (n, one, more) in [
            (count(Outcome::Failed), "check failed", "checks failed"),
            (
                count(Outcome::Pending),
                "check still runs",
                "checks still run",
            ),
            (
                pull.unpushed,
                "commit is only on this computer and will not be in it",
                "commits are only on this computer and will not be in it",
            ),
        ] {
            match n {
                0 => {}
                1 => text.push_str(&format!(" 1 {one}.")),
                n => text.push_str(&format!(" {n} {more}.")),
            }
        }
        Button::new("merge")
            .small()
            .outline()
            .icon(IconName::GitMerge)
            .label("Merge")
            .dropdown_caret(true)
            .disabled(self.busy)
            .dropdown_menu(move |mut menu, _, _| {
                for (how, label) in [
                    ("squash", "Squash into one commit"),
                    ("merge", "Keep all commits"),
                    ("rebase", "Rebase the commits"),
                ] {
                    if how == "rebase" && !rebases {
                        continue;
                    }
                    let (view, commit, text) = (view.clone(), commit.clone(), text.clone());
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let (view, commit) = (view.clone(), commit.clone());
                        agree(
                            "Merge this pull request?",
                            text.clone(),
                            "Merge",
                            window,
                            cx,
                            move |_, cx| {
                                let commit = commit.clone();
                                let _ = view.update(cx, |this, cx| {
                                    this.act(move |dir| pull::merge(&dir, number, how, &commit), cx)
                                });
                            },
                        );
                    }));
                }
                menu
            })
            .into_any_element()
    }
}

/// `12`, `#12`, `!12` or the address of a pull request or of a page of it.
fn pull_number(text: &str) -> Option<u64> {
    let text = text.trim();
    let marks = ["/pull/", "/pulls/", "/merge_requests/"];
    let start = marks.iter().find_map(|mark| Some(text.split_once(mark)?.1));
    let digits = start.unwrap_or(text.trim_start_matches(['#', '!']));
    let (digits, rest) = digits.split_at(digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len()));
    let ends = rest.is_empty() || start.is_some() && rest.starts_with(['/', '?', '#']);
    digits.parse().ok().filter(|_| ends)
}

/// Commits ahead of the main branch as it is on the server, or here if it is not known.
fn known_commits(dir: &std::path::Path, base: &str) -> anyhow::Result<(String, String)> {
    let remote = git::remotes(dir).into_iter().next().unwrap_or_default();
    git::ahead(dir, &format!("{remote}/{base}")).or_else(|_| git::ahead(dir, base))
}

impl Render for PullView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn = true;
        if std::mem::take(&mut self.stale) {
            cx.defer_in(window, |this, window, cx| this.look(window, cx));
        }
        self.ask_sign_in(window, cx);
        let p = palette(cx);
        let found = self.model.read(cx).pulls.get(&self.id).cloned();
        let loading = self.model.read(cx).pulls_loading.contains(&self.id);
        let old = self.model.read(cx).pulls_failed.get(&self.id).cloned();
        let failed = self.failed.clone().or(old);
        let branch = match self.pull(cx) {
            Some(pull) => pull.head.clone(),
            None => self.branch.name.clone().unwrap_or_default(),
        };
        let content = match found {
            _ if self.others.is_some() => self.all(self.others.as_ref().expect("just checked"), cx),
            Some(Fetch::Done(Some(pull))) if pull.open() || !self.another => {
                self.overview(&pull, cx)
            }
            Some(Fetch::Done(_)) => self.form(cx),
            Some(Fetch::Failed(error)) if self.sign_in.is_some() => {
                let form = self.sign_in.as_ref().expect("just checked");
                self.sign_in_form(form, &error, cx)
            }
            Some(Fetch::Failed(error)) => blank(
                IconName::GitPullRequest,
                "No pull request to show",
                error,
                cx,
            )
            .into_any_element(),
            _ => div()
                .p_4()
                .text_color(p.soft)
                .child("Looking for the pull request…")
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .min_w_0()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(36.))
                    .px_3()
                    .border_b_1()
                    .border_color(p.line)
                    .text_size(crate::theme::scaled(13.))
                    .text_color(p.soft)
                    .child(div().min_w_0().truncate().child(match self.others {
                        Some(_) => "A click checks it out here for the review".into(),
                        None => visible(&branch),
                    }))
                    .child(div().flex_1())
                    .child(
                        quiet("other-pulls-button", cx)
                            .icon(IconName::ListFilter)
                            .label("All open")
                            .selected(self.others.is_some())
                            .on_click(cx.listener(|this, _, _, cx| match this.others.take() {
                                Some(_) => cx.notify(),
                                None => this.list_others(cx),
                            })),
                    )
                    .child(
                        quiet("pull-refresh", cx)
                            .icon(IconName::RefreshCw)
                            .loading(loading)
                            .tooltip("Look again")
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.others.is_some() {
                                    this.list_others(cx);
                                }
                                this.look(window, cx);
                            })),
                    ),
            )
            .children(failed.map(|error| {
                h_flex()
                    .id("pull-failed")
                    .flex_none()
                    .items_start()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(p.line)
                    .text_size(crate::theme::scaled(13.))
                    .child(Icon::new(IconName::CircleX).small().text_color(p.red))
                    .child(div().flex_1().min_w_0().child(visible(&error)))
                    .child(
                        quiet("pull-failed-close", cx)
                            .xsmall()
                            .icon(IconName::X)
                            .tooltip("Close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.failed = None;
                                let id = this.id.clone();
                                this.model.update(cx, |model, cx| {
                                    model.pulls_failed.remove(&id);
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    )
            }))
            .child(div().flex_1().min_h_0().child(content))
            .font_family(cx.theme().font_family.clone())
    }
}
