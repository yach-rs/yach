use gpui::{Context, IntoElement, Render, Window, div};

use super::ChatPage;
use crate::components::model_menu::{ModelSelect, model_menu};
use crate::labels::chat as labels;

/// Model ▾ beside Commands: one popover holding a select per provider-advertised option.
#[derive(Default)]
pub(in crate::chat) struct ModelMenu {
    selects: Vec<ModelSelect>,
    trigger: Option<String>,
    loading: bool,
    failed: bool,
    disconnected: bool,
    /// Shows only the icon, with the model and effort as the tooltip.
    pub(in crate::chat) compact: bool,
}

impl ChatPage {
    /// Mirrors the bound session's options into the footer's model menu.
    pub(super) fn sync_model_menu(&mut self, disconnected: bool, cx: &mut Context<Self>) {
        let find = |key: &str| {
            self.option_selects.iter().find(|select| {
                Some(&select.option_id) != self.agent_config_option_id.as_ref()
                    && (select.category == key || select.option_id == key)
            })
        };
        let model = find("model");
        let legacy_mode = self.mode_select.as_ref().filter(|_| find("mode").is_none());
        let visible = !self.option_selects.is_empty() || legacy_mode.is_some() || self.options.error.is_some();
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
        if let Some((_, select)) = legacy_mode {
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
        model_menu(
            "chat-model-menu",
            trigger,
            self.selects.clone(),
            self.compact,
            self.disconnected,
            self.loading,
            self.failed,
        )
    }
}
