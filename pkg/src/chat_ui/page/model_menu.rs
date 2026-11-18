use gpui::{Anchor, Context, Entity, IntoElement, ParentElement as _, Render, Window, div, prelude::*, px};
use gpui_kit::component::{
    Disableable as _, FocusableExt as _,
    popover::Popover,
    select::{SearchableVec, Select, SelectState},
};

use super::{ChatPage, OptionChoice};
use crate::application_ui::{components::Button, labels::chat as labels};

type OptionState = Entity<SelectState<SearchableVec<OptionChoice>>>;

/// Model ▾ beside Commands: one popover holding a select per provider-advertised option.
#[derive(Default)]
pub(super) struct ModelMenu {
    selects: Vec<(String, String, OptionState)>,
    trigger: Option<String>,
    loading: bool,
    failed: bool,
    disconnected: bool,
}

impl ChatPage {
    /// Mirrors the bound session's options into the footer's model menu.
    pub(super) fn sync_model_menu(&mut self, disconnected: bool, cx: &mut Context<Self>) {
        let visible = !self.option_selects.is_empty() || self.options.error.is_some();
        // The button names the session's mode (its agent); without one it falls back to the model.
        let find = |key: &str| {
            self.option_selects
                .iter()
                .find(|select| select.category == key || select.option_id == key)
        };
        let trigger = visible.then(|| match find("mode") {
            Some(mode) => mode.current_label.clone(),
            None => find("model").or(self.option_selects.first()).map_or_else(
                || labels::MODEL.to_owned(),
                |select| labels::model_button(&select.current_label),
            ),
        });
        let selects = self
            .option_selects
            .iter()
            .map(|select| (select.option_id.clone(), select.name.clone(), select.state.clone()))
            .collect();
        let (loading, failed) = (self.options.loading, self.options.error.is_some());
        self.model_menu.update(cx, |menu, cx| {
            *menu = ModelMenu {
                selects,
                trigger,
                loading,
                failed,
                disconnected,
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
                    .label(trigger)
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
