//! How the panels beside a conversation are arranged: groups of tabs that can be split and
//! dragged anywhere. The library moves them, this file says how they look and how they are saved.

use crate::model::Model;
use crate::pane::{Kind, Pane};
use crate::session_view::SessionView;
use crate::theme::{HEADER, palette};
use crate::ui::*;
use crate::explorer::name_menu;
use crate::{OpenFile, SplitRight, ToggleConversation};
use gpui_kit::assets::IconName;
use gpui_kit::base::dock::{
    DockArea, DockAreaRenderer, DockLayout, DockPlacement, DragPanel, DropIndicator, NodeId,
    PaneNode, PaneRef, Panel, PanelEvent, PanelId, PanelInfo, PanelState, TabGroupContext,
    TabGroupRenderer,
};
use gpui_kit::base::{Placement, cached_unless_a11y};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// The place of one panel. What it shows belongs to the pane, so a panel that is moved keeps
/// its page, its shell and its emulator.
pub struct Slot {
    pub kind: Kind,
    pane: WeakEntity<Pane>,
    pub focus: FocusHandle,
    /// Out of sight for now. It keeps its place.
    pub hidden: bool,
    _subscriptions: Vec<Subscription>,
}

impl Slot {
    pub fn new(
        kind: Kind,
        pane: WeakEntity<Pane>,
        model: &Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        // A panel with a place to write in passes the keyboard on to it.
        let passes = cx.on_focus(&focus, window, |this, window, cx| {
            let (pane, kind) = (this.pane.clone(), this.kind);
            window.defer(cx, move |window, cx| {
                let _ = pane.update(cx, |pane, cx| pane.enter(kind, window, cx));
            });
        });
        Self {
            kind,
            pane,
            focus,
            hidden: false,
            _subscriptions: vec![
                passes,
                // It is drawn on its own, so it has to look itself.
                cx.observe(model, |_, _, cx| cx.notify()),
            ],
        }
    }
}

impl EventEmitter<PanelEvent> for Slot {}

impl Focusable for Slot {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Panel for Slot {
    fn panel_name(&self) -> &'static str {
        self.kind.label()
    }

    fn dump(&self, _: &App) -> PanelState {
        // The name alone does not tell one file from another.
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(serde_json::json!(self.kind));
        state
    }

    fn visible(&self, _: &App) -> bool {
        !self.hidden
    }

    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        if active {
            let (pane, kind) = (self.pane.clone(), self.kind);
            window.defer(cx, move |window, cx| {
                let _ = pane.update(cx, |pane, cx| pane.wake(kind, window, cx));
            });
        }
    }
}

impl Render for Slot {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = self.pane.upgrade();
        let content = pane.and_then(|pane| pane.read(cx).content(self.kind));
        div().size_full().children(content)
    }
}

/// Where the panels were, for the next start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    Split {
        /// The parts are below each other, not side by side.
        down: bool,
        sizes: Vec<f32>,
        parts: Vec<Layout>,
    },
    Tabs {
        tabs: Vec<Kind>,
        active: Option<Kind>,
    },
}

impl Layout {
    pub fn of(state: &PanelState) -> Self {
        if let Some(axis) = state.info.axis() {
            let sizes = state.info.sizes().into_iter().flatten();
            return Layout::Split {
                down: axis == Axis::Vertical,
                sizes: sizes.map(|size| f32::from(*size)).collect(),
                parts: state.children.iter().map(Layout::of).collect(),
            };
        }
        let kinds = state.children.iter().map(|child| match &child.info {
            PanelInfo::Panel(kind) => serde_json::from_value(kind.clone()).ok(),
            _ => None,
        });
        let kinds: Vec<Option<Kind>> = kinds.collect();
        let active = state.info.active_index();
        Layout::Tabs {
            active: active.and_then(|n| kinds.get(n).copied().flatten()),
            tabs: kinds.into_iter().flatten().collect(),
        }
    }

    pub fn kinds(&self) -> Vec<Kind> {
        match self {
            Layout::Tabs { tabs, .. } => tabs.clone(),
            Layout::Split { parts, .. } => parts.iter().flat_map(Layout::kinds).collect(),
        }
    }

    /// Without tabs that are not wanted or there twice, and without the groups this empties.
    pub fn cleaned(self, seen: &mut Vec<Kind>) -> Option<Self> {
        match self {
            Layout::Tabs { mut tabs, active } => {
                tabs.retain(|kind| {
                    let new = !seen.contains(kind);
                    seen.extend(new.then_some(*kind));
                    new
                });
                let active = active.filter(|kind| tabs.contains(kind));
                (!tabs.is_empty()).then_some(Layout::Tabs { tabs, active })
            }
            Layout::Split { down, sizes, parts } => {
                let sizes = sizes.into_iter().map(Some).chain(std::iter::repeat(None));
                let parts = parts.into_iter().zip(sizes);
                let kept = parts.filter_map(|(part, size)| Some((part.cleaned(seen)?, size)));
                let (mut parts, sizes): (Vec<_>, Vec<_>) = kept.unzip();
                match parts.len() {
                    0 => None,
                    1 => parts.pop(),
                    _ => Some(Layout::Split {
                        down,
                        // Without all of them the library divides the room evenly.
                        sizes: sizes.into_iter().collect::<Option<_>>().unwrap_or_default(),
                        parts,
                    }),
                }
            }
        }
    }

    pub fn build(&self, slot: &mut impl FnMut(Kind) -> Entity<Slot>) -> DockLayout {
        match self {
            Layout::Tabs { tabs, active } => {
                let front = tabs.iter().position(|kind| Some(*kind) == *active);
                tabs.iter()
                    .fold(DockLayout::tabs(), |group, kind| group.panel(slot(*kind)))
                    .active_index(front.unwrap_or(0))
            }
            Layout::Split { down, sizes, parts } => {
                let split = match down {
                    true => DockLayout::v_split(),
                    false => DockLayout::h_split(),
                };
                parts.iter().enumerate().fold(split, |split, (n, part)| {
                    let size = sizes.get(n).filter(|size| size.is_finite() && **size > 0.);
                    split.child(part.build(slot), size.map(|size| px(*size)))
                })
            }
        }
    }
}

/// A group of tabs: where it is, its panels and the one in front.
pub struct Group {
    pub node: NodeId,
    pub panels: Vec<PanelId>,
    pub front: PanelId,
}

/// The groups with something to see, from the left and the top.
pub fn groups(dock: &DockArea, cx: &App) -> Vec<Group> {
    let mut list = Vec::new();
    let Some(tree) = dock.layout(DockPlacement::Center) else {
        return list;
    };
    tree.root().walk(&mut |node| {
        let PaneRef::Tabs { panels, active_ix } = node.kind() else {
            return;
        };
        let seen = |id: &PanelId| dock.panel(*id).is_some_and(|panel| panel.visible(cx));
        let shown: Vec<_> = panels.iter().copied().filter(seen).collect();
        let front = panels.get(active_ix).copied().filter(seen);
        if let Some(front) = front.or(shown.first().copied()) {
            list.push(Group {
                node: node.id(),
                panels: shown,
                front,
            });
        }
    });
    list
}

/// The group in the upper right corner, which has the buttons for all of them.
fn corner(dock: &DockArea, cx: &App) -> Option<NodeId> {
    fn find(node: &PaneNode, shown: &[NodeId]) -> Option<NodeId> {
        match node.kind() {
            PaneRef::Tabs { .. } => shown.contains(&node.id()).then(|| node.id()),
            PaneRef::Split { axis, children, .. } => {
                let mut found = children.iter().filter_map(|child| find(child, shown));
                match axis {
                    Axis::Horizontal => found.next_back(),
                    Axis::Vertical => found.next(),
                }
            }
        }
    }
    if let Some(node) = dock.zoomed_group() {
        return Some(node);
    }
    let shown: Vec<_> = groups(dock, cx).iter().map(|group| group.node).collect();
    find(dock.layout(DockPlacement::Center)?.root(), &shown)
}

/// Looks for a file by its name, which then opens as a tab of this group.
pub fn find_file(menu: PopupMenu, pane: WeakEntity<Pane>, node: Option<NodeId>) -> PopupMenu {
    let item = PopupMenuItem::new("Open file…").icon(IconName::FileSearch);
    let item = item.action(Box::new(OpenFile));
    menu.item(item.on_click(move |_, window, cx| {
        let _ = pane.update(cx, |pane, _| pane.aim(node));
        window.dispatch_action(Box::new(OpenFile), cx);
    }))
    .separator()
}

/// The panels a group can get, for its buttons.
pub fn kinds(
    mut menu: PopupMenu,
    run: impl Fn(Kind, &mut Window, &mut App) + Clone + 'static,
) -> PopupMenu {
    for kind in Kind::ALL {
        let run = run.clone();
        let item = PopupMenuItem::new(kind.label()).icon(kind.icon());
        menu = menu.item(item.on_click(move |_, window, cx| run(kind, window, cx)));
    }
    menu
}

/// Shows or hides the conversation next to the panels.
pub fn whole_width(session: &WeakEntity<SessionView>, cx: &App) -> Button {
    let covered = session.upgrade().is_some_and(|s| !s.read(cx).chat_shown());
    let (icon, tip) = match covered {
        true => (IconName::Minimize2, "Show the conversation"),
        false => (IconName::Maximize2, "Use the whole width"),
    };
    let session = session.clone();
    quiet("expand", cx)
        .icon(icon)
        .tooltip_with_action(tip, &ToggleConversation, None)
        .on_click(move |_, window, cx| {
            let _ = session.update(cx, |session, cx| session.toggle_chat(window, cx));
        })
}

/// What follows the pointer while a tab is dragged.
struct Preview(SharedString);

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        h_flex()
            .h(px(28.))
            .px_3()
            .rounded(px(5.))
            .border_1()
            .border_color(p.line)
            .bg(p.card)
            .text_color(p.text)
            .text_size(crate::theme::scaled(13.))
            .shadow_md()
            .child(self.0.clone())
    }
}

/// What the look of a tab depends on.
struct Tab {
    ix: usize,
    kind: Kind,
    /// In front of the others of its group.
    on: bool,
    focused: bool,
    alone: bool,
}

/// How the groups look.
pub struct Skin {
    pub pane: WeakEntity<Pane>,
    pub session: WeakEntity<SessionView>,
    /// The group that had the keyboard last. New tabs go there.
    pub last: Rc<Cell<Option<NodeId>>>,
    /// The tab that is being dragged, and where it was.
    pub dragged: Rc<Cell<Option<(Kind, NodeId, usize)>>>,
    /// Where the tabs of a group are scrolled to, and the tab this was done for.
    pub scrolls: Rc<RefCell<HashMap<NodeId, (ScrollHandle, usize)>>>,
}

impl Skin {
    fn tab(&self, group: &Rc<TabGroupContext>, tab: Tab, cx: &mut App) -> AnyElement {
        let Tab {
            ix,
            kind,
            on,
            focused,
            alone,
        } = tab;
        let p = palette(cx);
        let id = SharedString::from(format!("tab-{}", kind.key()));
        let (open, middle, close, menu) = (
            self.pane.clone(),
            self.pane.clone(),
            self.pane.clone(),
            self.pane.clone(),
        );
        let filled = group.is_zoomed();
        let pane = self.pane.upgrade();
        let used = (pane.as_ref()).is_some_and(|pane| pane.read(cx).is_used(kind, cx));
        let title = pane.as_ref().map(|pane| pane.read(cx).title(kind, cx));
        let title = title.unwrap_or_default();
        // A file has more to offer in its menu.
        let file = pane.and_then(|pane| {
            let pane = pane.read(cx);
            Some((pane.files()?.downgrade(), pane.path(kind)?.to_owned()))
        });
        let said: SharedString = match title.unsaved {
            true => format!("{}, unsaved", title.name).into(),
            false => title.name.clone(),
        };
        let shown = title.name.clone();
        let (drag, target) = (group.drag_panel(ix, cx), group.clone());
        let (dragged, from) = (self.dragged.clone(), group.node());
        h_flex()
            .id(id)
            .role(Role::Tab)
            .tab_index(0)
            .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
            .aria_label(said)
            .aria_selected(on)
            .relative()
            .flex_none()
            .h_full()
            .pl(px(12.))
            .pr(px(if on { 6. } else { 12. }))
            .gap(px(6.))
            .border_r_1()
            .border_color(p.line)
            .text_size(crate::theme::scaled(13.))
            .map(|this| match on {
                true => this.bg(p.page).text_color(p.text),
                false => this
                    .border_b_1()
                    .text_color(p.soft)
                    .hover(|style| style.text_color(p.text)),
            })
            .when(focused, |this| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(2.))
                        .bg(p.blue),
                )
            })
            .when(used, |this| {
                let sign = div().id("used").flex_none();
                let icon = Icon::new(IconName::Bot).xsmall().text_color(p.blue);
                this.child(sign.child(icon).tooltip(tip("The agent is using it")))
            })
            .child(title.name)
            .when(title.unsaved, |this| this.child(dot(p.orange)))
            .when(title.wrong, |this| {
                let icon = Icon::new(IconName::TriangleAlert).xsmall();
                this.child(icon.text_color(p.orange))
            })
            .when_some(title.hint, |this, hint| this.tooltip(tip(hint)))
            // The others keep their room for the name.
            .children(on.then(|| {
                quiet(SharedString::from(format!("close-{}", kind.key())), cx)
                    .xsmall()
                    .icon(IconName::X)
                    .tooltip("Close")
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = close.update(cx, |pane, cx| pane.close(kind, window, cx));
                    })
            }))
            .on_mouse_up(MouseButton::Middle, move |_, window, cx| {
                let _ = middle.update(cx, |pane, cx| pane.close(kind, window, cx));
            })
            .on_click(move |_, window, cx| {
                let _ = open.update(cx, |pane, cx| pane.pick(kind, window, cx));
            })
            .when_some(drag.filter(|_| group.is_draggable()), |this, drag| {
                this.on_drag(drag, move |drag, offset, _, cx| {
                    cx.stop_propagation();
                    dragged.set(Some((kind, from, ix)));
                    drag.set_drag_offset(offset);
                    drag.set_preview_size(size(px(96.), px(28.)));
                    cx.new(|_| Preview(shown.clone()))
                })
            })
            .when(group.is_droppable(), |this| {
                this.drag_over::<DragPanel>(move |style, _, _, _| {
                    style.border_l_2().border_color(p.blue)
                })
                .on_drop(move |drag: &DragPanel, window, cx| {
                    target.drop_panel(drag.clone(), Some(ix), true, window, cx);
                })
            })
            .test_support()
            .context_menu(move |popup, _, _| {
                type Run = fn(&mut Pane, Kind, &mut Window, &mut Context<Pane>);
                let item = |label: &'static str, icon: IconName, run: Run| {
                    let pane = menu.clone();
                    PopupMenuItem::new(label)
                        .icon(icon)
                        .on_click(move |_, window, cx| {
                            let _ = pane.update(cx, |pane, cx| run(pane, kind, window, cx));
                        })
                };
                let right = item(
                    "Split right",
                    IconName::PanelRight,
                    |pane, kind, window, cx| pane.split(kind, Placement::Right, window, cx),
                );
                let left = item(
                    "Split left",
                    IconName::PanelLeft,
                    |pane, kind, window, cx| pane.split(kind, Placement::Left, window, cx),
                );
                let up = item("Split up", IconName::PanelTop, |pane, kind, window, cx| {
                    pane.split(kind, Placement::Top, window, cx)
                });
                let down = item(
                    "Split down",
                    IconName::PanelBottom,
                    |pane, kind, window, cx| pane.split(kind, Placement::Bottom, window, cx),
                );
                // A tab that is alone has nothing to be split from.
                let alone = alone || filled;
                let popup = popup
                    .item(right.action(Box::new(SplitRight)).disabled(alone))
                    .item(left.disabled(alone))
                    .item(up.disabled(alone))
                    .item(down.disabled(alone))
                    .separator();
                let fill = match filled {
                    true => item("Back to the others", IconName::Minimize2, Pane::unfill),
                    false => item("Fill the window", IconName::Maximize2, Pane::fill),
                };
                let close = item("Close", IconName::X, Pane::close);
                let popup = popup.item(fill).separator().item(close);
                let Some((files, path)) = file.clone() else {
                    return popup;
                };
                let others = item("Close other files", IconName::CopyX, |pane, kind, window, cx| {
                    pane.close_files(kind, false, window, cx)
                });
                let after = item(
                    "Close files to the right",
                    IconName::PanelRightClose,
                    |pane, kind, window, cx| pane.close_files(kind, true, window, cx),
                );
                let popup = popup.item(others).item(after).separator();
                name_menu(popup, &files, path)
            })
            .into_any_element()
    }
}

impl TabGroupRenderer for Skin {
    fn frame(&self, group: &TabGroupContext, _: &mut Window, cx: &mut App) -> Stateful<Div> {
        // The ids of its buttons are there once in every group.
        let id = ("panels", group.node().as_u64());
        div().id(id).bg(palette(cx).page)
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let p = palette(cx);
        let (node, group) = (group.node(), Rc::new(group.clone()));
        let front = group.active_panel().map(|panel| panel.panel_id(cx));
        let pane = self.pane.upgrade();
        let tabs: Vec<_> = (group.panels().iter().enumerate())
            .filter(|(_, panel)| panel.visible(cx))
            .filter_map(|(ix, panel)| {
                let id = panel.panel_id(cx);
                let kind = pane.as_ref()?.read(cx).kind_of(id, cx)?;
                Some((ix, kind, Some(id) == front))
            })
            .collect();
        let active = tabs.iter().find(|tab| tab.2).map(|tab| tab.1);
        let focused = group
            .active_panel()
            .is_some_and(|panel| panel.focus_handle(cx).contains_focused(window, cx));
        if focused {
            self.last.set(Some(node));
        }
        // The tab that came to the front is brought into view, once.
        let shown = tabs.iter().position(|tab| tab.2).unwrap_or(0);
        let scroll = {
            let mut scrolls = self.scrolls.borrow_mut();
            let (scroll, at) = scrolls
                .entry(node)
                .or_insert_with(|| (ScrollHandle::new(), 0));
            if std::mem::replace(at, shown) != shown {
                scroll.scroll_to_item(shown);
            }
            scroll.clone()
        };
        let alone = tabs.len() < 2;
        let tabs: Vec<_> = tabs
            .into_iter()
            .map(|(ix, kind, on)| {
                let tab = Tab {
                    ix,
                    kind,
                    on,
                    focused: on && focused,
                    alone,
                };
                self.tab(&group, tab, cx)
            })
            .collect();
        let area = pane.and_then(|pane| pane.read(cx).area());
        let last = area.is_some_and(|dock| corner(dock.read(cx), cx) == Some(node));
        let (add, beside, fresh, end) = (
            self.pane.clone(),
            self.pane.clone(),
            self.pane.clone(),
            group.clone(),
        );
        h_flex()
            .flex_none()
            .w_full()
            .h(HEADER)
            .items_stretch()
            .bg(p.chrome)
            .child(
                h_flex()
                    .id("pane-tabs")
                    .role(Role::TabList)
                    .min_w_0()
                    .h_full()
                    .items_stretch()
                    .overflow_x_scroll()
                    .track_scroll(&scroll)
                    .children(tabs),
            )
            .child(
                h_flex()
                    .id("tabs-end")
                    .flex_1()
                    .h_full()
                    .px(px(6.))
                    .gap_1()
                    .border_b_1()
                    .border_color(p.line)
                    .when(group.is_droppable(), |this| {
                        this.drag_over::<DragPanel>(move |style, _, _, _| {
                            style.bg(p.blue.opacity(0.12))
                        })
                        .on_drop(move |drag: &DragPanel, window, cx| {
                            // One of its own goes to the last place.
                            let own = drag.source() == node;
                            let ix = own.then(|| end.panels().len().saturating_sub(1));
                            end.drop_panel(drag.clone(), ix, true, window, cx);
                        })
                    })
                    .child(
                        quiet("add-tab", cx)
                            .icon(IconName::Plus)
                            .tooltip("Open a tab")
                            .dropdown_menu(move |menu, _, _| {
                                let pane = add.clone();
                                let menu = find_file(menu, pane.clone(), Some(node));
                                kinds(menu, move |kind, window, cx| {
                                    let _ = pane.update(cx, |pane, cx| {
                                        pane.open_in(kind, node, window, cx)
                                    });
                                })
                            }),
                    )
                    .child(div().flex_1())
                    .when(active == Some(Kind::SideChat), |this| {
                        this.child(
                            quiet("new-side", cx)
                                .icon(IconName::MessageCirclePlus)
                                .tooltip("New side chat")
                                .on_click(move |_, window, cx| {
                                    let _ = fresh
                                        .update(cx, |pane, cx| pane.open_side(true, window, cx));
                                }),
                        )
                    })
                    .when(!group.is_zoomed(), |this| {
                        this.child(
                            quiet("split", cx)
                                .icon(IconName::Columns2)
                                .tooltip("Open to the right")
                                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                    let pane = beside.clone();
                                    kinds(menu, move |kind, window, cx| {
                                        let _ = pane.update(cx, |pane, cx| {
                                            pane.open_beside(kind, node, window, cx)
                                        });
                                    })
                                }),
                        )
                    })
                    .when(last, |this| this.child(whole_width(&self.session, cx))),
            )
            .into_any_element()
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        _: &TabGroupContext,
        window: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        // Drawn again only if something in it changed, not with every key in the message box.
        let style = StyleRefinement::default().size_full();
        cached_unless_a11y(panel, style, window)
    }

    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let (p, to) = (palette(cx), indicator.to());
        let place = div()
            .absolute()
            .left(to.origin().x)
            .top(to.origin().y)
            .w(to.size().width)
            .h(to.size().height)
            .border_1()
            .border_color(p.blue)
            .bg(p.blue.opacity(0.14));
        Some(place.into_any_element())
    }
}

/// Gives every group the same look.
pub struct Look(pub Rc<Skin>);

impl DockAreaRenderer for Look {
    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        self.0.clone()
    }
}
