//! The list behind the model name: search, Adaptive, Fusion and every model.

use crate::theme::palette;
use crate::ui::{Pick, model_label, quiet, rate, tokens, visible};
use debil_core::event::ModelInfo;
use debil_core::price::Price;
use debil_core::store::{Team, Tuning};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Models,
    /// Fusion needs two models: first the one that leads, then its helper.
    Lead,
    Sidekick,
}

pub struct ModelPicker {
    models: Vec<ModelInfo>,
    prices: HashMap<String, Price>,
    current: Option<String>,
    team: Team,
    tuning: Tuning,
    tune: Pick<Tuning>,
    /// The model that suits as a sidekick.
    helper: Option<String>,
    can_adapt: bool,
    can_fuse: bool,
    /// The row the arrow keys are at.
    marked: usize,
    scroll: ScrollHandle,
    search: Entity<InputState>,
    step: Step,
    lead: Option<String>,
    /// The entry whose description is shown beside the list.
    hovered: Option<(String, String)>,
    /// Why the list is empty.
    note: Option<String>,
    /// Enter was pressed before the list was there.
    waiting: bool,
    pick: Pick<(Option<String>, Team)>,
    _search: Subscription,
}

const ADAPTIVE: &str = "Picks a model for every message: a small one for simple questions, the chosen one for the rest.";
const FUSION: &str =
    "A strong model leads and hands routine work to a cheaper one, which saves cost on long tasks.";

/// Models with every word somewhere, those with all of them in the name first. A name may be just
/// "Haiku", and which one it is only stands in the description.
fn matching(models: &[ModelInfo], query: &str) -> Vec<ModelInfo> {
    let query = query.to_lowercase();
    let has = |text: String| query.split_whitespace().all(|word| text.contains(word));
    let named = |m: &ModelInfo| has(format!("{} {}", m.name, m.id).to_lowercase());
    let hit = |m: &&ModelInfo| has(format!("{} {} {}", m.name, m.id, m.description).to_lowercase());
    let mut found: Vec<ModelInfo> = models.iter().filter(hit).cloned().collect();
    found.sort_by_key(|m| !named(m));
    found
}

impl ModelPicker {
    pub fn new(
        models: Vec<ModelInfo>,
        (current, team, tuning): (Option<String>, Team, Tuning),
        helper: Option<String>,
        (can_adapt, can_fuse): (bool, bool),
        (pick, tune): (Pick<(Option<String>, Team)>, Pick<Tuning>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models"));
        search.focus_handle(cx).focus(window, cx);
        let changed = cx.subscribe_in(
            &search,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.waiting = false;
                    this.mark_current(cx);
                    cx.notify()
                }
                InputEvent::PressEnter { .. } => this.enter(window, cx),
                _ => {}
            },
        );
        let mut this = Self {
            models,
            prices: HashMap::new(),
            current,
            team,
            tuning,
            tune,
            helper,
            can_adapt,
            can_fuse,
            marked: 0,
            scroll: ScrollHandle::new(),
            search,
            step: Step::Models,
            lead: None,
            hovered: None,
            note: None,
            waiting: false,
            pick,
            _search: changed,
        };
        this.mark_current(cx);
        this
    }

    pub fn fill(
        &mut self,
        models: Vec<ModelInfo>,
        prices: HashMap<String, Price>,
        note: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.note = note;
        self.prices = prices;
        if self.models != models {
            self.models = models;
            self.mark_current(cx);
            if std::mem::take(&mut self.waiting) {
                self.enter(window, cx);
            }
        }
        cx.notify();
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let extras = self.extras(cx);
        match extras.get(self.marked) {
            Some(true) => self.adapt(window, cx),
            Some(false) => self.fuse(window, cx),
            None => {
                let at = self.marked.saturating_sub(extras.len());
                match self.found(cx).get(at).map(|m| m.id.clone()) {
                    Some(id) => self.choose(id, window, cx),
                    None => self.waiting = self.models.is_empty(),
                }
            }
        }
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }

    /// The arrow keys start at the choice in use, or at the first model.
    fn mark_current(&mut self, cx: &App) {
        let extras = self.extras(cx);
        self.marked = match &self.team {
            Team::Adaptive if !extras.is_empty() => 0,
            Team::Fusion { .. } if !extras.is_empty() => extras.len() - 1,
            _ => {
                let same = |m: &ModelInfo| m.id == self.current();
                let searching = self.is_searching(cx) || self.step != Step::Models;
                let at = self.found(cx).iter().position(same).filter(|_| !searching);
                extras.len() + at.unwrap_or(0)
            }
        };
    }

    fn current(&self) -> &str {
        self.current.as_deref().unwrap_or("default")
    }

    /// The rows before the models: `true` for Adaptive, `false` for Fusion.
    fn extras(&self, cx: &App) -> Vec<bool> {
        let shown = self.step == Step::Models && !self.is_searching(cx);
        [(self.can_adapt, true), (self.can_fuse, false)]
            .into_iter()
            .filter(|(can, _)| *can && shown)
            .map(|(_, which)| which)
            .collect()
    }

    fn adapt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pick = self.pick.clone();
        window.defer(cx, move |window, cx| {
            pick((None, Team::Adaptive), window, cx)
        });
    }

    fn fuse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step = Step::Lead;
        self.restart(window, cx);
    }

    fn found(&self, cx: &App) -> Vec<ModelInfo> {
        let mut found = matching(&self.models, &self.search.read(cx).value());
        if self.step == Step::Sidekick {
            found.sort_by_key(|m| !self.is_recommended(m));
        }
        found
    }

    fn is_recommended(&self, model: &ModelInfo) -> bool {
        self.step == Step::Sidekick && self.helper.as_ref() == Some(&model.id)
    }

    /// The model whose effort and speed can be set: the one in use, or the one that leads.
    fn tuned(&self) -> Option<&ModelInfo> {
        let id = match &self.team {
            Team::Single => self.current(),
            Team::Fusion { lead, .. } => lead,
            Team::Adaptive => return None,
        };
        let model = self.models.iter().find(|m| m.id == id)?;
        (!model.efforts.is_empty() || model.fast.is_some()).then_some(model)
    }

    fn set_tuning(&mut self, tuning: Tuning, window: &mut Window, cx: &mut Context<Self>) {
        self.tuning = tuning.clone();
        (self.tune)(tuning, window, cx);
        cx.notify();
    }

    fn tuning(&self, model: &ModelInfo, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let first = match &model.default_effort {
            Some(effort) => format!("Default ({})", effort_name(effort)),
            None => "Default".into(),
        };
        let efforts = model.efforts.iter();
        let efforts = efforts.map(|e| (Some(e.clone()), effort_name(e)));
        let efforts = std::iter::once((None, first)).chain(efforts);
        let buttons: Vec<_> = efforts
            .map(|(effort, name)| {
                let on = self.tuning.effort == effort;
                quiet(SharedString::from(format!("effort-{name}")), cx)
                    .xsmall()
                    .label(name)
                    .when(on, |this| this.bg(p.fill))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let effort = effort.clone();
                        let fast = this.tuning.fast;
                        this.set_tuning(Tuning { effort, fast }, window, cx);
                    }))
            })
            .collect();
        let title = |text: String| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(crate::theme::scaled(12.))
                .text_color(p.soft)
                .child(visible(&text))
        };
        v_flex()
            .mt_1()
            .px_2()
            .py_2()
            .gap_1()
            .border_t_1()
            .border_color(p.line)
            .when(!model.efforts.is_empty(), |this| {
                this.child(title(format!("Effort of {}", model.name)))
                    .child(h_flex().flex_wrap().gap_1().children(buttons))
            })
            .when(model.fast.is_some(), |this| {
                this.child(
                    h_flex()
                        .gap_2()
                        .child(title("Fast mode: quicker answers at a higher price".into()))
                        .child(
                            Switch::new("fast-mode")
                                .small()
                                .checked(self.tuning.fast)
                                .accessibility_label("Fast mode")
                                .on_change(cx.listener(|this, on: &bool, window, cx| {
                                    let effort = this.tuning.effort.clone();
                                    this.set_tuning(Tuning { effort, fast: *on }, window, cx);
                                })),
                        ),
                )
            })
    }

    fn choose(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let pick = self.pick.clone();
        let choice = match self.step {
            Step::Models => (Some(id), Team::Single),
            Step::Lead => {
                self.lead = Some(id);
                self.step = Step::Sidekick;
                self.restart(window, cx);
                return;
            }
            Step::Sidekick => {
                let lead = self.lead.clone().unwrap_or_default();
                (None, Team::Fusion { lead, sidekick: id })
            }
        };
        window.defer(cx, move |window, cx| pick(choice, window, cx));
    }

    /// Another list begins, so what was typed for the last one goes.
    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked = 0;
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        cx.notify();
    }

    fn step_by(&mut self, down: bool, cx: &mut Context<Self>) {
        let extras = self.extras(cx).len();
        let count = extras + self.found(cx).len();
        if count > 0 {
            let at = self.marked.min(count - 1);
            self.marked = (at + if down { 1 } else { count - 1 }) % count;
            // The title stands between the two groups.
            let title = usize::from(self.marked >= extras);
            self.scroll.scroll_to_item(self.marked + title);
        }
        cx.notify();
    }

    fn is_searching(&self, cx: &App) -> bool {
        !self.search.read(cx).value().trim().is_empty()
    }

    fn row(
        &self,
        (id, icon, checked, marked): (String, Option<IconName>, bool, bool),
        name: String,
        detail: String,
        price: Option<Price>,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let p = palette(cx);
        let detail = match &price {
            Some(price) => format!("{detail}\n\n{}", in_words(price)),
            None => detail,
        };
        let about = (name.clone(), detail);
        h_flex()
            .id(SharedString::from(format!("model-{id}")))
            .role(Role::ListBoxOption)
            .aria_label(name.clone())
            .aria_selected(checked)
            .flex_none()
            .h(px(28.))
            .px_2()
            .gap_2()
            .rounded(px(6.))
            .hover(|style| style.bg(p.fill))
            .when(marked, |this| this.bg(p.fill))
            .children(icon.map(|i| Icon::new(i).small().text_color(p.soft)))
            .child(div().flex_1().min_w_0().truncate().child(visible(&name)))
            .children(price.map(|price| {
                div()
                    .flex_none()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(p.faint)
                    .child(rate(&price))
            }))
            .when(checked, |this| {
                this.child(Icon::new(IconName::Check).small())
            })
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                if *on {
                    this.hovered = Some(about.clone());
                } else if this.hovered.as_ref() == Some(&about) {
                    this.hovered = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))
            .into_any_element()
    }
}

fn in_words(price: &Price) -> String {
    let mut text = format!(
        "A million tokens: ${} in, ${} out",
        price.input, price.output
    );
    if let Some(cached) = price.cache_read {
        text.push_str(&format!(", ${cached} in from the cache"));
    }
    if let Some((size, above)) = price.tiers.first() {
        text.push_str(&format!(
            ". With more than {} tokens in one request ${} and ${}",
            tokens(*size),
            above.input,
            above.output
        ));
    }
    text + "."
}

/// `xhigh` as people read it.
pub fn effort_name(effort: &str) -> String {
    if effort == "xhigh" {
        return "Extra high".into();
    }
    let mut letters = effort.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

impl Render for ModelPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let label = |text: &'static str| {
            div()
                .px_2()
                .pt_2()
                .pb_1()
                .text_size(crate::theme::scaled(12.))
                .text_color(p.faint)
                .child(text)
        };
        let extras = self.extras(cx);
        let last = (extras.len() + self.found(cx).len()).saturating_sub(1);
        self.marked = self.marked.min(last);
        let mut rows: Vec<AnyElement> = Vec::new();
        if extras.contains(&true) {
            rows.push(self.row(
                (
                    "adaptive".into(),
                    Some(IconName::Wand),
                    self.team == Team::Adaptive,
                    self.marked == 0,
                ),
                "Adaptive".into(),
                ADAPTIVE.into(),
                None,
                cx,
                Self::adapt,
            ));
        }
        if extras.contains(&false) {
            let detail = match &self.team {
                Team::Fusion { lead, sidekick } => format!(
                    "{} leads, {} helps. {FUSION}",
                    model_label(&self.models, Some(lead)),
                    model_label(&self.models, Some(sidekick))
                ),
                _ => FUSION.into(),
            };
            rows.push(self.row(
                (
                    "fusion".into(),
                    Some(IconName::Blend),
                    matches!(self.team, Team::Fusion { .. }),
                    self.marked + 1 == extras.len(),
                ),
                "Fusion".into(),
                detail,
                None,
                cx,
                Self::fuse,
            ));
        }
        let title = match self.step {
            Step::Models => "Models",
            Step::Lead => "Fusion: the model that leads",
            Step::Sidekick => "Fusion: the model that helps",
        };
        rows.push(label(title).into_any_element());
        let found = self.found(cx);
        if found.is_empty() {
            rows.push(
                div()
                    .px_2()
                    .py_2()
                    .text_color(p.soft)
                    .child(self.note.clone().unwrap_or("No model matches".into()))
                    .into_any_element(),
            );
        }
        for (n, model) in found.into_iter().enumerate() {
            let checked = self.step == Step::Models
                && self.team == Team::Single
                && self.current() == model.id;
            let id = model.id.clone();
            let detail = if model.description.is_empty() {
                model.id.clone()
            } else {
                model.description.clone()
            };
            let name = match self.is_recommended(&model) {
                true => format!("{} (recommended)", model.name),
                false => model.name,
            };
            let price = self.prices.get(&model.id).cloned();
            rows.push(self.row(
                (model.id, None, checked, self.marked == extras.len() + n),
                name,
                detail,
                price,
                cx,
                move |this, window, cx| this.choose(id.clone(), window, cx),
            ));
        }
        let footer = self.tuned().filter(|_| self.step == Step::Models).cloned();
        let footer = footer.map(|model| self.tuning(&model, cx));
        let about = self.hovered.clone().map(|(name, detail)| {
            v_flex()
                .absolute()
                .right(px(300.))
                .bottom_0()
                .w(px(240.))
                .p_3()
                .gap_1()
                .rounded(px(6.))
                .border_1()
                .border_color(p.line)
                .bg(p.card)
                .shadow_lg()
                .child(div().font_medium().child(visible(&name)))
                .child(
                    div()
                        .text_size(crate::theme::scaled(13.))
                        .text_color(p.soft)
                        .child(visible(&detail)),
                )
        });
        div()
            .relative()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                cx.stop_propagation();
                this.step_by(false, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                cx.stop_propagation();
                this.step_by(true, cx);
            }))
            .children(about)
            .child(
                v_flex()
                    .w(px(292.))
                    .p_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.card)
                    .shadow_lg()
                    .child(
                        div().border_b_1().border_color(p.line).pb_1().child(
                            Input::new(&self.search)
                                .appearance(false)
                                .small()
                                .aria_label("Search models")
                                .prefix(Icon::new(IconName::Search).small().text_color(p.faint)),
                        ),
                    )
                    .child(
                        v_flex()
                            .id("model-list")
                            .role(Role::ListBox)
                            .pt_1()
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(rows),
                    )
                    .children(footer),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{ModelInfo, matching};

    #[test]
    fn a_version_from_the_description_finds_the_model() {
        let model = |id: &str, name: &str, description: &str| ModelInfo {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            efforts: Vec::new(),
            default_effort: None,
            fast: None,
        };
        let list = [
            model("default", "Default", "Opus 5.6, best for daily work"),
            model("opus", "Opus", "Opus 5.6"),
            model("haiku", "Haiku", "Haiku 5.5, fastest"),
        ];
        let ids = |query: &str| -> Vec<String> {
            let found = matching(&list, query);
            found.into_iter().map(|m| m.id).collect()
        };
        assert_eq!(ids("haiku 5.5"), ["haiku"]);
        assert_eq!(ids("Opus"), ["opus", "default"]);
        assert_eq!(ids("").len(), 3);
    }
}
