//! Shared model and provider-option popover. The caller owns the select state and applies changes.

use gpui::{Anchor, AnyElement, Entity, IntoElement as _, ParentElement as _, SharedString, div, prelude::*, px};
use gpui_kit::component::{
    Disableable as _, FocusableExt as _, IconName,
    popover::Popover,
    select::{SearchableVec, Select, SelectItem, SelectState},
};

use super::Button;
use crate::labels::chat as labels;

#[derive(Clone)]
pub(crate) struct OptionChoice<T = String> {
    pub(crate) value: T,
    pub(crate) label: SharedString,
}

impl<T: Clone + PartialEq + 'static> SelectItem for OptionChoice<T> {
    type Value = T;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &T {
        &self.value
    }
}

pub(crate) type ModelSelect<T = String> = (String, String, Entity<SelectState<SearchableVec<OptionChoice<T>>>>);

pub(crate) fn model_menu<T: Clone + PartialEq + 'static>(
    id: &'static str,
    trigger: String,
    selects: Vec<ModelSelect<T>>,
    compact: bool,
    disabled: bool,
    loading: bool,
    failed: bool,
) -> AnyElement {
    Popover::new(id)
        .anchor(Anchor::BottomLeft)
        .trigger(
            Button::new("model-trigger")
                .outline()
                .map(|button| {
                    if compact {
                        button.icon(IconName::Cpu).tooltip(trigger.clone())
                    } else {
                        button.label(trigger.clone())
                    }
                })
                .accessibility_label(trigger)
                .disabled(disabled),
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
