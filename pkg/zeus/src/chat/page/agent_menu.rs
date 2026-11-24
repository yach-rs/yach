use corv::DiscussSessionId;
use gpui::{
    Anchor, AnyElement, Context, Entity, Focusable as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    Subscription, WeakEntity, Window, div, prelude::*, px, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _,
    input::{Input, InputEvent, InputState},
    popover::Popover,
};

use super::{ChatPage, OptionChoice};
use {crate::components::Button, crate::labels::chat as labels};

#[derive(Default)]
pub(super) struct AgentMenu {
    trigger: String,
    option: Option<(DiscussSessionId, String, String)>,
    choices: Vec<OptionChoice>,
    disabled: bool,
    page: Option<WeakEntity<ChatPage>>,
    search: Option<Entity<InputState>>,
    subscription: Option<Subscription>,
    query: String,
    selected: usize,
    open: bool,
    /// Shows only the icon, with the agent's name as the tooltip.
    pub(super) compact: bool,
}

impl ChatPage {
    pub(super) fn sync_agent_menu(&mut self, disconnected: bool, cx: &mut Context<Self>) {
        let select = self
            .option_selects
            .iter()
            .find(|option| Some(&option.option_id) == self.agent_config_option_id.as_ref());
        let trigger = select
            .map(|option| labels::agent_label(&option.current_label))
            .or_else(|| {
                self.session_id
                    .and_then(|id| self.session_info(id))
                    .map(labels::agent_display_name)
            })
            .unwrap_or_else(|| labels::DEFAULT_AGENT_NAME.to_owned());
        let option = select.and_then(|option| {
            self.session_id
                .map(|id| (id, option.option_id.clone(), option.current.clone()))
        });
        let choices = self
            .options
            .options
            .as_ref()
            .and_then(|options| {
                options
                    .iter()
                    .find(|option| Some(&option.id) == self.agent_config_option_id.as_ref())
            })
            .map(|option| {
                option
                    .options
                    .iter()
                    .map(|choice| OptionChoice {
                        value: choice.value.clone(),
                        label: labels::agent_label(&choice.label).into(),
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let disabled = disconnected || self.options.loading || option.is_none();
        let menu = self.agent_menu.read(cx);
        if menu.trigger == trigger
            && menu.disabled == disabled
            && menu.option == option
            && menu.choices.len() == choices.len()
            && menu
                .choices
                .iter()
                .zip(&choices)
                .all(|(a, b)| a.value == b.value && a.label == b.label)
        {
            return;
        }
        let page = cx.weak_entity();
        self.agent_menu.update(cx, |menu, cx| {
            menu.trigger = trigger;
            menu.disabled = disabled;
            menu.option = option;
            menu.choices = choices;
            menu.page = Some(page);
            if disabled {
                menu.open = false;
            }
            cx.notify();
        });
    }
}

impl AgentMenu {
    fn matching(&self) -> Vec<&OptionChoice> {
        let query = self.query.trim().to_lowercase();
        self.choices
            .iter()
            .filter(|choice| choice.label.to_lowercase().contains(&query))
            .collect()
    }

    fn choose(&mut self, value: String, cx: &mut Context<Self>) {
        if let (Some((id, option, current)), Some(page)) = (&self.option, &self.page)
            && &value != current
        {
            let (id, option) = (*id, option.clone());
            let _ = page.update(cx, |page, cx| page.set_config_option(id, option, value, cx));
        }
        self.open = false;
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "up" | "down" => {
                let len = self.matching().len();
                self.selected = if event.keystroke.key == "up" {
                    self.selected.saturating_sub(1)
                } else {
                    (self.selected + 1).min(len.saturating_sub(1))
                };
                cx.stop_propagation();
                cx.notify();
            }
            "enter" if !event.keystroke.modifiers.modified() => {
                if let Some(value) = self
                    .matching()
                    .get(self.selected)
                    .map(|choice| choice.value.clone())
                {
                    self.choose(value, cx);
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = cx.theme().selection;
        let mut list = div()
            .id("chat-agent-list")
            .flex()
            .flex_col()
            .max_h(px(320.0))
            .overflow_y_scroll();
        let choices = self.matching();
        if choices.is_empty() {
            list = list.child(labels::AGENT_NO_MATCHES);
        }
        for (index, choice) in choices.into_iter().enumerate() {
            let value = choice.value.clone();
            list = list.child(
                div()
                    .id(("chat-agent-choice", index))
                    .px(px(12.0))
                    .py(px(8.0))
                    .cursor_pointer()
                    .when(index == self.selected, |row| row.bg(selected))
                    .hover(|row| row.bg(selected))
                    .child(choice.label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(value.clone(), cx))),
            );
        }
        let mut picker = div()
            .flex()
            .flex_col()
            .gap_2()
            .w(rems(20.0))
            .capture_key_down(cx.listener(Self::key_down));
        if let Some(search) = &self.search {
            picker = picker.child(
                Input::new(search)
                    .focus_bordered(false)
                    .aria_label(labels::AGENT_SEARCH)
                    .w_full(),
            );
        }
        picker.child(list).into_any_element()
    }
}

impl Render for AgentMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.search.is_none() {
            let search = cx.new(|cx| InputState::new(window, cx).placeholder(labels::AGENT_SEARCH));
            self.subscription = Some(cx.subscribe_in(&search, window, |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.query = state.read(cx).value().to_string();
                    this.selected = 0;
                    cx.notify();
                }
            }));
            self.search = Some(search);
        }
        let focus = self
            .search
            .as_ref()
            .map(|search| search.read(cx).focus_handle(cx));
        let menu = cx.weak_entity();
        let close = cx.weak_entity();
        let mut popover = Popover::new("chat-agent-menu")
            .anchor(Anchor::BottomLeft)
            .open(self.open);
        if let Some(focus) = focus {
            popover = popover.track_focus(&focus);
        }
        popover
            .on_open_change(move |open, _, cx| {
                if !*open {
                    let _ = close.update(cx, |this, cx| {
                        this.open = false;
                        cx.notify();
                    });
                }
            })
            .trigger(
                Button::new("chat-agent-trigger")
                    .outline()
                    .map(|button| {
                        if self.compact {
                            button.icon(IconName::Bot)
                        } else {
                            button.label(self.trigger.clone())
                        }
                    })
                    .accessibility_label(labels::AGENT)
                    .disabled(self.disabled)
                    .selected(self.open)
                    .when(self.disabled, |button| button.tooltip(labels::AGENT_UNAVAILABLE))
                    .when(self.compact && !self.disabled, |button| {
                        button.tooltip(self.trigger.clone())
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open = !this.open;
                        if this.open
                            && let Some(search) = &this.search
                        {
                            window.focus(&search.read(cx).focus_handle(cx), cx);
                        }
                        cx.notify();
                    })),
            )
            .content(move |_, _, cx| {
                menu.update(cx, |this, cx| this.picker(cx))
                    .unwrap_or_else(|_| div().into_any_element())
            })
    }
}
