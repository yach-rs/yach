use gpui::{Anchor, Context, Entity, IntoElement, ParentElement as _, Render, Window, div, prelude::*, px};
use gpui_kit::component::{
    Disableable as _, FocusableExt as _, IconName,
    popover::Popover,
    select::{SearchableVec, Select, SelectState},
};

use super::{ChatPage, OptionChoice};
use {crate::components::Button, crate::labels::chat as labels};

type OptionState = Entity<SelectState<SearchableVec<OptionChoice>>>;

/// Model ▾ beside Commands: one popover holding a select per provider-advertised option.
#[derive(Default)]
pub(super) struct ModelMenu {
    selects: Vec<(String, String, OptionState)>,
    trigger: Option<String>,
    loading: bool,
    failed: bool,
    disconnected: bool,
    /// Shows only the icon, with the model and effort as the tooltip.
    pub(super) compact: bool,
}

impl ChatPage {
    /// Mirrors the bound session's options into the footer's model menu.
    pub(super) fn sync_model_menu(&mut self, disconnected: bool, cx: &mut Context<Self>) {
        let visible = !self.option_selects.is_empty() || self.mode_select.is_some() || self.options.error.is_some();
        let find = |key: &str| {
            self.option_selects.iter().find(|select| {
                Some(&select.option_id) != self.agent_config_option_id.as_ref()
                    && (select.category == key || select.option_id == key)
            })
        };
        let model = find("model");
        let effort = find("thought_level")
            .or_else(|| find("model_config"))
            .or_else(|| find("effort"));
        let trigger = visible.then(|| {
            labels::model_button(
                model.map(|select| select.current_label.as_str()),
                effort.map(|select| select.current_label.as_str()),
            )
        });
        let mut selects: Vec<_> = self
            .option_selects
            .iter()
            .filter(|select| Some(&select.option_id) != self.agent_config_option_id.as_ref())
            .map(|select| (select.option_id.clone(), select.name.clone(), select.state.clone()))
            .collect();
        if let Some((_, select)) = &self.mode_select {
            selects.push((select.option_id.clone(), select.name.clone(), select.state.clone()));
        }
        let (loading, failed) = (self.options.loading, self.options.error.is_some());
        let menu = self.model_menu.read(cx);
        if menu.trigger == trigger
            && menu.loading == loading
            && menu.failed == failed
            && menu.disconnected == disconnected
            && menu.selects.len() == selects.len()
            && menu
                .selects
                .iter()
                .zip(&selects)
                .all(|(old, new)| old.0 == new.0 && old.1 == new.1 && old.2.entity_id() == new.2.entity_id())
        {
            return;
        }
        self.model_menu.update(cx, |menu, cx| {
            *menu = ModelMenu {
                selects,
                trigger,
                loading,
                failed,
                disconnected,
                compact: menu.compact,
            };
            cx.notify();
        });
    }
}

impl Render for ModelMenu {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let Some(trigger) = self.trigger.clone() else {
            return div().into_any_element();
        };
        let selects = self.selects.clone();
        let (loading, failed) = (self.loading, self.failed);
        Popover::new("chat-model-menu")
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("chat-model-trigger")
                    .outline()
                    .map(|button| {
                        if self.compact {
                            button.icon(IconName::Cpu).tooltip(trigger.clone())
                        } else {
                            button.label(trigger.clone())
                        }
                    })
                    .accessibility_label(trigger)
                    .disabled(self.disconnected),
            )
            .content(move |_, _, _| {
                let mut menu = div().flex().flex_col().gap_3().w(px(300.0));
                for (option_id, name, state) in &selects {
                    menu = menu.child(
                        div().flex().flex_col().gap_1().child(name.clone()).child(
                            Select::new(state)
                                .focus_ring(false)
                                .id(labels::config_select_id(option_id))
                                .disabled(loading),
                        ),
                    );
                }
                if loading {
                    menu = menu.child(labels::OPTIONS_LOADING);
                }
                if failed {
                    menu = menu.child(labels::OPTIONS_FAILED);
                }
                menu
            })
            .into_any_element()
    }
}
