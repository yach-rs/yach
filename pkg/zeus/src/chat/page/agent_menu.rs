use corv::DiscussSessionId;
use gpui::{
    Anchor, AnyElement, Context, Entity, Focusable as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    Subscription, WeakEntity, Window, div, prelude::*, px, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _,
    input::{Input, InputEvent, InputState},
    popover::Popover,
};
use serde::Deserialize;

use super::{ChatPage, OptionChoice};
use crate::application::shell::services::stored_discuss_query;
use crate::components::frame::cycled;
use hades::utils::{acp_registry, agents};
use hermes::Store;
use {
    crate::components::{Button, Icon, ProviderIcon, ProviderMark},
    crate::labels::chat as labels,
};

/// Corv's origin for a team the user defined; a machine identity, not display text.
const CUSTOM_TEAM: &str = "custom";

#[derive(Deserialize)]
struct TeamCatalog {
    entries: Vec<CatalogTeam>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogTeam {
    leader_id: String,
    name: Option<String>,
    definition_kind: String,
}

/// The user's own team leaders from the team catalog; `None` when the catalog can't be read.
pub(super) async fn load_team_leaders(store: &Store) -> Option<Vec<OptionChoice>> {
    let value = stored_discuss_query(store, "listTeamCatalog").await.ok()?;
    let catalog: TeamCatalog = serde_json::from_value(value).ok()?;
    Some(
        catalog
            .entries
            .into_iter()
            .filter(|team| team.definition_kind == CUSTOM_TEAM)
            .map(|team| OptionChoice {
                label: team.name.unwrap_or_else(|| team.leader_id.clone()).into(),
                value: team.leader_id,
            })
            .collect(),
    )
}

/// A provider's human-readable name, falling back to its identifier.
fn provider_label(name: &str) -> String {
    acp_registry::display_name(name)
        .map(crate::labels::providers::provider_name)
        .unwrap_or_else(|| name.to_owned())
}

#[derive(Default)]
pub(in crate::chat) struct AgentMenu {
    trigger: String,
    option: Option<(DiscussSessionId, String, String)>,
    choices: Vec<OptionChoice>,
    agent_owned: bool,
    disabled: bool,
    page: Option<WeakEntity<ChatPage>>,
    search: Option<Entity<InputState>>,
    /// Whether the retained search input was made for the provider list.
    search_lists_providers: bool,
    subscription: Option<Subscription>,
    query: String,
    selected: usize,
    open: bool,
    /// Shows only the icon, with the agent's name as the tooltip.
    pub(in crate::chat) compact: bool,
}

impl ChatPage {
    pub(super) fn sync_agent_menu(&mut self, disconnected: bool, cx: &mut Context<Self>) {
        // Sonya's project conversations are hers as much as the application one and the researchers'.
        let agent_owned = self.session_id.is_some_and(|id| {
            self.project_links.contains_key(&id)
                || self
                    .builtin_sessions
                    .as_ref()
                    .is_some_and(|sessions| sessions.contains(&id))
        });
        let (trigger, option, choices, disabled) = if agent_owned {
            self.provider_menu()
        } else {
            self.work_agent_menu(disconnected)
        };
        let menu = self.agent_menu.read(cx);
        if menu.trigger == trigger
            && menu.agent_owned == agent_owned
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
            menu.agent_owned = agent_owned;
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

    /// An agent-owned conversation chooses among installed providers; its agent stays fixed.
    fn provider_menu(&self) -> MenuState {
        let current = self
            .session_id
            .and_then(|id| self.session_info(id))
            .map(|session| session.agent_name.clone());
        let option = self
            .session_id
            .zip(current.clone())
            .map(|(id, current)| (id, String::new(), current));
        let choices: Vec<_> = self
            .providers_for_render()
            .into_iter()
            .map(|provider| OptionChoice {
                label: provider_label(&provider.provider_name).into(),
                value: provider.provider_name,
            })
            .collect();
        let disabled = self.switching_provider || option.is_none() || choices.is_empty();
        let trigger = current.as_deref().map(provider_label).unwrap_or_default();
        (trigger, option, choices, disabled)
    }

    /// A work-owned conversation offers the provider's agents as advertised, then the user's own team
    /// leaders the provider doesn't list.
    fn work_agent_menu(&self, disconnected: bool) -> MenuState {
        let select = self
            .option_selects
            .iter()
            .find(|option| Some(&option.option_id) == self.agent_config_option_id.as_ref());
        let trigger = select
            .map(|option| option.current_label.clone())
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
                        label: choice.label.clone().into(),
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        // Yach's built-in agents own their conversations; a work conversation never switches to one.
        let mut choices: Vec<_> = choices
            .into_iter()
            .filter(|choice| {
                !agents::library()
                    .agents_for()
                    .any(|agent| agent.id.as_ref() == choice.value)
            })
            .collect();
        let missing: Vec<_> = self
            .team_leaders
            .iter()
            .filter(|leader| !choices.iter().any(|choice| choice.value == leader.value))
            .cloned()
            .collect();
        if !choices.is_empty() {
            choices.extend(missing);
        }
        let disabled = disconnected || self.options.loading || option.is_none();
        (trigger, option, choices, disabled)
    }
}

/// Trigger label, bound option, choices and disabled state of the agent menu.
type MenuState = (
    String,
    Option<(DiscussSessionId, String, String)>,
    Vec<OptionChoice>,
    bool,
);

impl ChatPage {
    /// Switched here, not through the menu's own choice: the menu reaching back into this page while the page
    /// is being updated would update it twice at once, which panics.
    pub(crate) fn cycle_agent(&mut self, step: isize, cx: &mut Context<Self>) {
        let menu = self.agent_menu.read(cx);
        if menu.agent_owned || menu.disabled {
            return;
        }
        let Some((id, option, current)) = menu.option.clone() else {
            return;
        };
        let values: Vec<_> = menu
            .choices
            .iter()
            .map(|choice| choice.value.clone())
            .collect();
        if let Some(next) = cycled(&values, Some(&current), step).filter(|next| *next != current) {
            self.set_config_option(id, option, next, cx);
        }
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

    /// The current choice's place in the matching list, so the picker opens on it; the first row otherwise.
    fn current_index(&self) -> usize {
        let current = self.option.as_ref().map(|(_, _, current)| current.as_str());
        self.matching()
            .iter()
            .position(|choice| Some(choice.value.as_str()) == current)
            .unwrap_or(0)
    }

    fn choose(&mut self, value: String, cx: &mut Context<Self>) {
        if let (Some((id, option, current)), Some(page)) = (&self.option, &self.page)
            && &value != current
        {
            let (id, option, agent_owned) = (*id, option.clone(), self.agent_owned);
            let _ = page.update(cx, |page, cx| {
                if agent_owned {
                    page.switch_agent_provider(id, value, cx);
                } else {
                    page.set_config_option(id, option, value, cx);
                }
            });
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
        let accent = cx.theme().primary;
        let current = self.option.as_ref().map(|(_, _, current)| current.clone());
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
            let is_current = current.as_deref() == Some(choice.value.as_str());
            list = list.child(
                div()
                    .id(("chat-agent-choice", index))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px(px(12.0))
                    .py(px(8.0))
                    .cursor_pointer()
                    .when(index == self.selected, |row| row.bg(selected))
                    .hover(|row| row.bg(selected))
                    .map(|row| {
                        if self.agent_owned {
                            row.child(ProviderMark::new(
                                acp_registry::icon(&choice.value),
                                choice.label.clone(),
                            ))
                        } else {
                            row.child(choice.label.clone())
                        }
                    })
                    .when(is_current, |row| {
                        row.child(Icon::new(IconName::Check).small().text_color(accent))
                    })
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
                    .aria_label(if self.agent_owned {
                        labels::PROVIDER_SEARCH
                    } else {
                        labels::AGENT_SEARCH
                    })
                    .w_full(),
            );
        }
        picker.child(list).into_any_element()
    }
}

impl Render for AgentMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.agent_owned && self.option.is_none() {
            return div().into_any_element();
        }
        if self.search.is_none() || self.search_lists_providers != self.agent_owned {
            let placeholder = if self.agent_owned {
                labels::PROVIDER_SEARCH
            } else {
                labels::AGENT_SEARCH
            };
            self.search_lists_providers = self.agent_owned;
            self.query.clear();
            let search = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            self.subscription = Some(cx.subscribe_in(&search, window, |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.query = state.read(cx).value().to_string();
                    this.selected = this.current_index();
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
        let popover = popover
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
                        let current = self.option.as_ref().map(|(_, _, current)| current.as_str());
                        match (self.agent_owned, self.compact) {
                            // An agent with no registry icon (Sonya, a researcher) shows the agent glyph rather
                            // than an empty mark.
                            (true, true) => match current.and_then(acp_registry::icon) {
                                Some(icon) => button.child(ProviderIcon::new(Some(icon))),
                                None => button.icon(IconName::Bot),
                            },
                            (true, false) => button.child(ProviderMark::new(
                                current.and_then(acp_registry::icon),
                                self.trigger.clone(),
                            )),
                            (false, true) => button.icon(IconName::Bot),
                            (false, false) => button.label(self.trigger.clone()),
                        }
                    })
                    .accessibility_label(if self.agent_owned {
                        labels::PROVIDER
                    } else {
                        labels::AGENT
                    })
                    .disabled(self.disabled)
                    .selected(self.open)
                    .when(self.disabled, |button| {
                        button.tooltip(if self.agent_owned {
                            labels::PROVIDER_UNAVAILABLE
                        } else {
                            labels::AGENT_UNAVAILABLE
                        })
                    })
                    .when(self.compact && !self.disabled, |button| {
                        button.tooltip(self.trigger.clone())
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open = !this.open;
                        if this.open {
                            this.selected = this.current_index();
                        }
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
            });
        div().mr_2().child(popover).into_any_element()
    }
}
