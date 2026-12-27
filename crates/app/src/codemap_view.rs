//! Codemaps: how a part of the code works, step by step, with places to jump to.

use crate::model::{Fetch, Model, ago, slug_of};
use crate::theme::palette;
use crate::ui::*;
use debil_core::assist::Codemap;
use debil_core::server::Ask;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Shows a place of the project in the folder.
pub type OpenPlace = Rc<dyn Fn(&Path, (PathBuf, Option<u32>), &mut Window, &mut App)>;

pub struct CodemapView {
    model: Entity<Model>,
    open: OpenPlace,
    /// The project the maps belong to.
    dir: Option<PathBuf>,
    /// Where its files are read, which may be a worktree of it.
    base: PathBuf,
    topic: Entity<InputState>,
    /// The map on screen; none shows the list.
    shown: Option<String>,
    /// The newest map there was when another one was asked for here. That one is shown when it
    /// is ready, unless the person has gone on to something else.
    awaited: Option<Option<String>>,
    _subscriptions: Vec<Subscription>,
}

/// `2b` for the second node of the second group.
fn number(group: usize, node: usize) -> String {
    let letter = char::from(b'a' + (node % 26) as u8);
    format!("{}{letter}", group + 1)
}

/// Numbers of the nodes a node leads to, by their titles.
fn followers(map: &Codemap, titles: &[String]) -> Vec<String> {
    let nodes = map.groups.iter().enumerate();
    nodes
        .flat_map(|(g, group)| {
            let nodes = group.nodes.iter().enumerate();
            nodes.map(move |(n, node)| (number(g, n), node))
        })
        .filter(|(_, node)| titles.contains(&node.title))
        .map(|(number, _)| number)
        .collect()
}

impl CodemapView {
    pub fn new(
        model: Entity<Model>,
        open: OpenPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let topic = cx.new(|cx| {
            InputState::new(window, cx).placeholder("How does … work? Name a feature or a question")
        });
        let subscriptions =
            vec![
                cx.observe(&model, |this, _, cx| {
                    this.arrived(cx);
                    cx.notify()
                }),
                cx.subscribe_in(&topic, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => this.make(window, cx),
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    }
                }),
            ];
        Self {
            model,
            open,
            dir: None,
            base: PathBuf::new(),
            topic,
            shown: None,
            awaited: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.set_place(dir.clone(), dir, cx);
    }

    pub fn set_place(&mut self, dir: PathBuf, base: PathBuf, cx: &mut Context<Self>) {
        self.base = base;
        if self.dir.as_ref() != Some(&dir) {
            self.shown = None;
            self.awaited = None;
        }
        self.model.update(cx, |model, _| {
            model.tell(Ask::AddSpace(dir.clone()));
            model.load_codemaps(&dir);
        });
        self.dir = Some(dir);
        cx.notify();
    }

    /// Starts in the folder used last.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let first = model.spaces.first().map(|s| s.dir.clone());
        if let Some(dir) = self.dir.clone().or(model.draft.dir.clone()).or(first) {
            self.set_dir(dir, cx);
        }
    }

    fn suggest(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else { return };
        let base = self.base.clone();
        self.model.update(cx, |model, cx| {
            let seen = model.recent_files.iter().rev();
            let below = seen.filter_map(|path| path.strip_prefix(&base).ok());
            let files = below.map(|path| path.display().to_string()).collect();
            model.suggest_topics(dir, base, files, cx);
        });
    }

    /// What a codemap could be about, once somebody asked.
    fn ideas(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let state = self.model.read(cx).topics.get(self.dir.as_ref()?).cloned();
        let row = h_flex().flex_wrap().gap_2();
        let again = |label: &'static str, cx: &mut Context<Self>| {
            quiet("suggest-topics", cx)
                .small()
                .icon(IconName::Lightbulb)
                .label(label)
                .on_click(cx.listener(|this, _, _, cx| this.suggest(cx)))
        };
        let row = match state.unwrap_or_default() {
            Fetch::Idle => row.child(again("Suggest topics", cx)),
            Fetch::Loading => row
                .text_color(p.soft)
                .child(working_mark(px(14.), p.text))
                .child("Looking at what you worked on"),
            Fetch::Failed(error) => row.child(again("Suggest topics", cx)).child(
                div()
                    .text_size(crate::theme::scaled(13.))
                    .text_color(p.soft)
                    .child(format!("No topics were found: {}", visible(&error))),
            ),
            Fetch::Done(topics) => {
                let topics = topics.into_iter().enumerate().map(|(n, topic)| {
                    let label = visible(&topic);
                    Button::new(("topic", n))
                        .small()
                        .outline()
                        .label(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.topic
                                .update(cx, |input, cx| input.set_value(topic.clone(), window, cx));
                            cx.notify();
                        }))
                });
                let topics: Vec<_> = topics.collect();
                row.children(topics).child(again("Others", cx))
            }
        };
        Some(row.into_any_element())
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let topic = self.topic.read(cx).value().trim().to_owned();
        let Some(dir) = self.dir.clone().filter(|_| !topic.is_empty()) else {
            return;
        };
        self.shown = None;
        self.topic
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.awaited = Some(self.newest(&dir, cx));
        self.model.update(cx, |model, cx| {
            model.make_codemap(dir, &self.base, topic, cx)
        });
    }

    fn newest(&self, dir: &Path, cx: &App) -> Option<String> {
        let maps = self.model.read(cx).codemaps.get(dir)?;
        maps.first().map(|map| map.id.clone())
    }

    fn arrived(&mut self, cx: &App) {
        let Some((before, dir)) = self.awaited.clone().zip(self.dir.clone()) else {
            return;
        };
        if self.model.read(cx).mapping.contains_key(&dir) {
            return;
        }
        self.awaited = None;
        let newest = self.newest(&dir, cx);
        if newest != before && self.shown.is_none() {
            self.shown = newest;
        }
    }

    fn list(&self, maps: &[Codemap], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        maps.iter()
            .map(|map| {
                let (id, gone) = (map.id.clone(), map.id.clone());
                let places: usize = map.groups.iter().map(|g| g.nodes.len()).sum();
                let group = SharedString::from(format!("map-{}", map.id));
                card(cx)
                    .id(group.clone())
                    .group(group.clone())
                    .role(Role::Button)
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .aria_label(map.title.clone())
                    .test_support()
                    .p_4()
                    .gap_1()
                    .hover(|style| style.border_color(p.faint))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_medium()
                                    .child(visible(&map.title)),
                            )
                            .child(
                                quiet(SharedString::from(format!("drop-{}", map.id)), cx)
                                    .xsmall()
                                    .icon(IconName::Trash)
                                    .tooltip("Delete codemap")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(dir) = this.dir.clone() {
                                            this.model.update(cx, |model, cx| {
                                                model.remove_codemap(&dir, &gone, cx)
                                            });
                                        }
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .line_clamp(2)
                            .text_ellipsis()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(p.soft)
                            .child(visible(&map.summary)),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(p.faint)
                            .child(format!("{places} places · {}", ago(map.created))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.shown = Some(id.clone());
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    }

    fn map(&self, map: &Codemap, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let copy = map.to_markdown();
        let mention = format!("@codemap:{}", slug_of(&map.title));
        let groups = map.groups.iter().enumerate().map(|(g, group)| {
            let nodes = group.nodes.iter().enumerate().map(|(n, node)| {
                let place = (PathBuf::from(&node.file), node.line.max(1) as u32);
                let next = followers(map, &node.leads_to);
                h_flex()
                    .id(SharedString::from(format!("node-{g}-{n}")))
                    .role(Role::Button)
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                    .aria_label(node.title.clone())
                    .test_support()
                    .items_start()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded(px(6.))
                    .hover(|style| style.bg(p.fill))
                    .child(
                        div()
                            .flex_none()
                            .w(px(26.))
                            .text_center()
                            .rounded(px(6.))
                            .bg(p.blue.opacity(0.12))
                            .text_color(p.blue)
                            .text_size(crate::theme::scaled(12.))
                            .font_medium()
                            .child(number(g, n)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().child(visible(&node.title)))
                            .child(
                                div()
                                    .truncate()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(crate::theme::scaled(12.))
                                    .text_color(p.blue)
                                    .child(visible(&format!("{}:{}", node.file, node.line))),
                            )
                            .when(!node.detail.is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_size(crate::theme::scaled(13.))
                                        .text_color(p.soft)
                                        .child(visible(&node.detail)),
                                )
                            })
                            .when(!next.is_empty(), |this| {
                                this.child(
                                    h_flex()
                                        .pt_1()
                                        .gap_1()
                                        .text_size(crate::theme::scaled(12.))
                                        .text_color(p.faint)
                                        .child(Icon::new(IconName::CornerDownRight).xsmall())
                                        .child(next.join(", ")),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let dir = &this.base;
                        // The model may name a file that does not exist or lies elsewhere.
                        let path = dir.join(&place.0);
                        if debil_core::rules::inside(dir, &path) && debil_core::host::is_file(&path)
                        {
                            let open = this.open.clone();
                            open(dir, (path, Some(place.1)), window, cx);
                        } else {
                            let text = format!("{} is not there.", place.0.display());
                            this.model.update(cx, |model, cx| {
                                model.message(debil_core::event::Level::Warning, text, cx)
                            });
                        }
                    }))
            });
            v_flex()
                .children((g > 0).then(|| {
                    // The stages run one after the other.
                    div().ml(px(24.)).w(px(1.)).h(px(16.)).bg(p.faint)
                }))
                .child(
                    card(cx)
                        .p_1()
                        .child(
                            v_flex()
                                .px_3()
                                .pt_2()
                                .pb_1()
                                .child(div().font_semibold().child(format!(
                                    "{}. {}",
                                    g + 1,
                                    visible(&group.title)
                                )))
                                .when(!group.summary.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .text_size(crate::theme::scaled(13.))
                                            .text_color(p.soft)
                                            .child(visible(&group.summary)),
                                    )
                                }),
                        )
                        .children(nodes),
                )
        });
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        quiet("maps", cx)
                            .icon(IconName::ArrowLeft)
                            .label("All codemaps")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.shown = None;
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        quiet("mention", cx)
                            .icon(IconName::AtSign)
                            .tooltip("Copy the mention for a message")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(mention.clone()))
                            }),
                    )
                    .child(
                        quiet("copy-map", cx)
                            .icon(IconName::Copy)
                            .tooltip("Copy as Markdown")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                            }),
                    ),
            )
            .child(
                div()
                    .text_size(crate::theme::scaled(18.))
                    .line_height(px(26.))
                    .font_semibold()
                    .child(visible(&map.title)),
            )
            .child(div().text_color(p.soft).child(visible(&map.summary)))
            .child(v_flex().children(groups))
            .into_any_element()
    }
}

impl Render for CodemapView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let model = self.model.read(cx);
        let maps = self
            .dir
            .as_ref()
            .and_then(|dir| model.codemaps.get(dir))
            .cloned()
            .unwrap_or_default();
        let making = self
            .dir
            .as_ref()
            .and_then(|d| model.mapping.get(d))
            .map(|(topic, _)| topic.clone());
        let failed = self
            .dir
            .as_ref()
            .and_then(|d| model.unmapped.get(d))
            .cloned();
        let spaces = model.spaces.clone();
        let shown = self
            .shown
            .as_ref()
            .and_then(|id| maps.iter().find(|m| m.id == *id));
        let view = cx.weak_entity();
        let pick: Pick<PathBuf> = Rc::new(move |dir, _, cx| {
            let _ = view.update(cx, |this, cx| this.set_dir(dir, cx));
        });
        let ready = self.dir.is_some()
            && making.is_none()
            && !self.topic.read(cx).value().trim().is_empty();
        let content = match shown {
            Some(map) => self.map(map, cx),
            None => {
                let none = maps.is_empty() && making.is_none() && failed.is_none();
                v_flex()
                    .gap_3()
                    .child(
                        card(cx)
                            .p_2()
                            .gap_1()
                            .child(
                                Input::new(&self.topic)
                                    .appearance(false)
                                    .aria_label("Topic of a new codemap"),
                            )
                            .child(
                                h_flex()
                                    .child(dir_button("maps-dir", &spaces, self.dir.as_deref(), pick, cx))
                                    .child(div().flex_1())
                                    .child(
                                        solid("make-map", cx)
                                            .label("Create")
                                            .disabled(!ready)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.make(window, cx)
                                            })),
                                    ),
                            ),
                    )
                    .children(making.is_none().then(|| self.ideas(cx)).flatten())
                    .children(making.map(|topic| {
                        card(cx).p_4().child(
                            h_flex()
                                .gap_3()
                                .child(working_mark(px(14.), p.text))
                                .child(div().flex_1().min_w_0().child(format!(
                                    "Reading the code for “{}”",
                                    visible(&topic)
                                )))
                                .child(quiet("stop-map", cx).small().label("Cancel").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        if let Some(dir) = this.dir.clone() {
                                            this.model
                                                .update(cx, |model, cx| model.stop_codemap(&dir, cx));
                                        }
                                    }),
                                )),
                        )
                    }))
                    .children(failed.map(|(topic, error)| {
                        let again = topic.clone();
                        card(cx).p_4().child(
                            h_flex()
                                .gap_3()
                                .child(Icon::new(IconName::CircleX).small().text_color(p.red))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(format!("No codemap of “{}”", visible(&topic)))
                                        .child(
                                            div()
                                                .text_size(crate::theme::scaled(13.))
                                                .text_color(p.soft)
                                                .child(visible(&error)),
                                        ),
                                )
                                .child(
                                    Button::new("map-again")
                                        .small()
                                        .outline()
                                        .label("Try again")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let Some(dir) = this.dir.clone() else { return };
                                            this.model.update(cx, |model, cx| {
                                                model.make_codemap(dir, &this.base, again.clone(), cx)
                                            });
                                        })),
                                ),
                        )
                    }))
                    .children(self.list(&maps, cx))
                    .when(none, |this| {
                        this.child(div().h(px(220.)).child(blank(
                            IconName::Waypoints,
                            "No codemaps yet",
                            "A codemap follows one feature through the code and lists the places that matter. Mention it in a message as @codemap.",
                            cx,
                        )))
                    })
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .child(page_header("Codemaps", cx))
            .child(
                div()
                    .id("codemaps")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(720.))
                            .mx_auto()
                            .px_4()
                            .pt_5()
                            .pb_8()
                            .child(content),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use debil_core::assist::{Group, Node};

    #[::core::prelude::v1::test]
    fn nodes_are_numbered_and_linked() {
        let node = |title: &str, next: &[&str]| Node {
            title: title.into(),
            leads_to: next.iter().map(|s| s.to_string()).collect(),
            ..Node::default()
        };
        let map = Codemap {
            groups: vec![
                Group {
                    nodes: vec![node("read", &["parse", "nowhere"])],
                    ..Group::default()
                },
                Group {
                    nodes: vec![node("check", &[]), node("parse", &[])],
                    ..Group::default()
                },
            ],
            ..Codemap::default()
        };
        assert_eq!(followers(&map, &map.groups[0].nodes[0].leads_to), ["2b"]);
    }
}
